//! Windows playback for packaged videos. FFmpeg is only used by Pack Editor.
use std::cell::RefCell;
use std::collections::HashMap;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::core::{Result as WinResult, PCWSTR};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

pub const MAX_MEDIA_BYTES: u64 = 1024 * 1024 * 1024;

pub fn supported(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    [".mp4", ".webm", ".mov", ".mkv", ".gif"]
        .iter()
        .any(|extension| path.ends_with(extension))
}

#[derive(Clone)]
pub enum MediaSource {
    File(PathBuf),
    Archive { path: PathBuf, asset: String },
}

fn prepare_source(source: MediaSource) -> Option<(PathBuf, Option<Arc<tempfile::NamedTempFile>>)> {
    match source {
        MediaSource::File(path) => Some((path, None)),
        MediaSource::Archive { path, asset } => {
            let extension = Path::new(&asset).extension()?.to_str()?;
            if !matches!(
                extension.to_ascii_lowercase().as_str(),
                "mp4" | "mov" | "mkv" | "webm" | "gif"
            ) {
                return None;
            }
            let file = std::fs::File::open(path).ok()?;
            let mut archive = zip::ZipArchive::new(file).ok()?;
            let mut entry = archive.by_name(&format!("assets/{asset}")).ok()?;
            if entry.size() > MAX_MEDIA_BYTES {
                return None;
            }
            let mut output = tempfile::Builder::new()
                .suffix(&format!(".{extension}"))
                .tempfile()
                .ok()?;
            std::io::copy(&mut entry, &mut output).ok()?;
            let output = Arc::new(output);
            Some((output.path().to_owned(), Some(output)))
        }
    }
}

struct ComSession;
impl ComSession {
    fn start() -> WinResult<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            static STARTUP: OnceLock<bool> = OnceLock::new();
            if !*STARTUP.get_or_init(|| MFStartup(MF_VERSION, 0).is_ok()) {
                CoUninitialize();
                return Err(windows::core::Error::new(
                    windows::core::HRESULT(0x80004005u32 as i32),
                    "Media Foundation startup failed",
                ));
            }
        }
        Ok(Self)
    }
}
impl Drop for ComSession {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

fn reader(path: &Path, audio: bool) -> WinResult<IMFSourceReader> {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.unwrap();
        if !audio {
            attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        }
        MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), &attributes)
    }
}

fn configure(reader: &IMFSourceReader, audio: bool) -> WinResult<IMFMediaType> {
    let stream = if audio {
        MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32
    } else {
        MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32
    };
    unsafe {
        let media = MFCreateMediaType()?;
        media.SetGUID(
            &MF_MT_MAJOR_TYPE,
            if audio {
                &MFMediaType_Audio
            } else {
                &MFMediaType_Video
            },
        )?;
        media.SetGUID(
            &MF_MT_SUBTYPE,
            if audio {
                &MFAudioFormat_PCM
            } else {
                &MFVideoFormat_RGB32
            },
        )?;
        reader.SetCurrentMediaType(stream, None, &media)?;
        reader.SetStreamSelection(stream, true)?;
        reader.GetCurrentMediaType(stream)
    }
}

fn read_sample(reader: &IMFSourceReader, stream: u32) -> WinResult<Option<(i64, Vec<u8>)>> {
    unsafe {
        let mut flags = 0u32;
        let mut timestamp = 0i64;
        let mut sample = None;
        reader.ReadSample(
            stream,
            0,
            None,
            Some(&mut flags),
            Some(&mut timestamp),
            Some(&mut sample),
        )?;
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return Ok(None);
        }
        let Some(sample) = sample else {
            return Ok(Some((timestamp, Vec::new())));
        };
        let buffer = sample.ConvertToContiguousBuffer()?;
        let mut pointer = std::ptr::null_mut();
        let mut size = 0u32;
        buffer.Lock(&mut pointer, None, Some(&mut size))?;
        let bytes = std::slice::from_raw_parts(pointer, size as usize).to_vec();
        buffer.Unlock()?;
        Ok(Some((timestamp, bytes)))
    }
}

fn video_frame(bytes: &[u8], width: u32, height: u32, stride: i32) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || width > 8192 || height > 8192 {
        return None;
    }
    let source_stride = stride.unsigned_abs() as usize;
    if source_stride < width as usize * 4
        || bytes.len() < source_stride.checked_mul(height as usize)?
    {
        return None;
    }
    const OUT_WIDTH: usize = 960;
    const OUT_HEIGHT: usize = 540;
    let scale = (OUT_WIDTH as f64 / width as f64).min(OUT_HEIGHT as f64 / height as f64);
    let drawn_width = (width as f64 * scale).round().max(1.0) as usize;
    let drawn_height = (height as f64 * scale).round().max(1.0) as usize;
    let x0 = (OUT_WIDTH - drawn_width) / 2;
    let y0 = (OUT_HEIGHT - drawn_height) / 2;
    let mut result = vec![0u8; OUT_WIDTH * OUT_HEIGHT * 3];
    for y in 0..drawn_height {
        let sy = (y * height as usize / drawn_height).min(height as usize - 1);
        let row = if stride >= 0 {
            sy
        } else {
            height as usize - 1 - sy
        };
        for x in 0..drawn_width {
            let sx = (x * width as usize / drawn_width).min(width as usize - 1);
            let src = row * source_stride + sx * 4;
            let dst = ((y + y0) * OUT_WIDTH + x + x0) * 3;
            result[dst] = bytes[src + 2];
            result[dst + 1] = bytes[src + 1];
            result[dst + 2] = bytes[src];
        }
    }
    Some(result)
}

fn position_reader(source: &IMFSourceReader, offset: u64) {
    if offset != 0 {
        let position =
            windows::Win32::System::Com::StructuredStorage::PROPVARIANT::from(offset as i64);
        let _ = unsafe { source.SetCurrentPosition(&windows::core::GUID::zeroed(), &position) };
    }
}

fn play_audio(
    path: PathBuf,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    looping: bool,
    offset: u64,
    _keep: Option<Arc<tempfile::NamedTempFile>>,
) {
    let Ok(_com) = ComSession::start() else {
        return;
    };
    let Ok(mut device) = rodio::OutputStreamBuilder::open_default_stream() else {
        return;
    };
    device.log_on_drop(false);
    let sink = rodio::Sink::connect_new(device.mixer());
    loop {
        if stopped.load(Ordering::Relaxed) {
            break;
        }
        let Ok(source) = reader(&path, true) else {
            break;
        };
        let Ok(format) = configure(&source, true) else {
            break;
        };
        position_reader(&source, offset);
        let channels = unsafe { format.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) }.unwrap_or(2) as u16;
        let rate = unsafe { format.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND) }.unwrap_or(44_100);
        if channels == 0 || channels > 8 || rate == 0 {
            break;
        }
        let mut received = false;
        while !stopped.load(Ordering::Relaxed) {
            if paused.load(Ordering::Relaxed) {
                sink.pause();
                std::thread::sleep(Duration::from_millis(30));
                continue;
            }
            sink.play();
            sink.set_volume(if muted.load(Ordering::Relaxed) {
                0.0
            } else {
                1.0
            });
            if sink.len() > 2 {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            let Ok(sample) = read_sample(&source, MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32)
            else {
                break;
            };
            let Some((_, bytes)) = sample else { break };
            if bytes.is_empty() {
                continue;
            }
            received = true;
            let samples: Vec<f32> = bytes
                .chunks_exact(2)
                .map(|part| i16::from_le_bytes([part[0], part[1]]) as f32 / 32768.0)
                .collect();
            sink.append(rodio::buffer::SamplesBuffer::new(channels, rate, samples));
        }
        if !looping || !received {
            break;
        }
    }
    sink.stop();
}

fn play_video(
    duration: Arc<AtomicU64>,
    position: Arc<AtomicU64>,
    path: PathBuf,
    latest: Arc<Mutex<Option<Vec<u8>>>>,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    looping: bool,
    offset: u64,
    _keep: Option<Arc<tempfile::NamedTempFile>>,
) {
    let Ok(_com) = ComSession::start() else {
        return;
    };
    loop {
        if stopped.load(Ordering::Relaxed) {
            break;
        }
        let Ok(source) = reader(&path, false) else {
            break;
        };
        let Ok(format) = configure(&source, false) else {
            break;
        };
        if let Ok(value) = unsafe {
            source.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
        } {
            if let Ok(ticks) = u64::try_from(&value) {
                duration.store(ticks, Ordering::Relaxed);
            }
        }
        position_reader(&source, offset);
        let Ok(size) = (unsafe { format.GetUINT64(&MF_MT_FRAME_SIZE) }) else {
            break;
        };
        let (width, height) = ((size >> 32) as u32, size as u32);
        let stride = unsafe { format.GetUINT32(&MF_MT_DEFAULT_STRIDE) }.unwrap_or(width * 4) as i32;
        let mut origin = Instant::now();
        let mut first_timestamp = None;
        let mut received = false;
        while !stopped.load(Ordering::Relaxed) {
            let Ok(sample) = read_sample(&source, MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
            else {
                break;
            };
            let Some((timestamp, bytes)) = sample else {
                break;
            };
            if bytes.is_empty() || timestamp < offset as i64 {
                continue;
            }
            let first = *first_timestamp.get_or_insert(timestamp);
            let target = Duration::from_nanos(timestamp.saturating_sub(first).max(0) as u64 * 100);
            while !stopped.load(Ordering::Relaxed) {
                if received && paused.load(Ordering::Relaxed) {
                    let start = Instant::now();
                    while paused.load(Ordering::Relaxed) && !stopped.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    origin += start.elapsed();
                }
                let remaining = target.saturating_sub(origin.elapsed());
                if remaining.is_zero() {
                    break;
                }
                std::thread::sleep(remaining.min(Duration::from_millis(20)));
            }
            if let Some(frame) = video_frame(&bytes, width, height, stride) {
                received = true;
                position.store(timestamp.max(0) as u64, Ordering::Relaxed);
                *latest.lock().unwrap() = Some(frame);
            }
        }
        if !looping || !received {
            break;
        }
    }
}

pub struct VideoPlayback {
    source: MediaSource,
    looping: bool,
    audio: bool,
    duration: Arc<AtomicU64>,
    position: Arc<AtomicU64>,
    latest: Arc<Mutex<Option<Vec<u8>>>>,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
}

thread_local! {
    static PLAYBACKS: RefCell<HashMap<String, VideoPlayback>> = RefCell::new(HashMap::new());
}

pub fn frame(
    key: &str,
    source: impl FnOnce() -> Option<MediaSource>,
    looping: bool,
    audio: bool,
) -> Option<slint::Image> {
    PLAYBACKS.with(|players| {
        let mut players = players.borrow_mut();
        if !players.contains_key(key) {
            players.insert(
                key.to_owned(),
                VideoPlayback::start(source()?, looping, audio),
            );
        }
        players.get(key)?.frame()
    })
}
pub fn retain(prefix: &str) {
    PLAYBACKS.with(|players| {
        players
            .borrow_mut()
            .retain(|key, _| key.starts_with(prefix))
    });
}
pub fn clear() {
    PLAYBACKS.with(|players| players.borrow_mut().clear());
}
pub fn timeline(key: &str) -> (f32, f32) {
    PLAYBACKS.with(|players| {
        players.borrow().get(key).map_or((0., 0.), |player| {
            (
                player.position.load(Ordering::Relaxed) as f32 / 1e7,
                player.duration.load(Ordering::Relaxed) as f32 / 1e7,
            )
        })
    })
}
pub fn restart(key: &str) {
    seek(key, 0.);
}
pub fn seek(key: &str, fraction: f32) {
    if !fraction.is_finite() {
        return;
    }
    PLAYBACKS.with(|players| {
        let mut players = players.borrow_mut();
        if let Some(player) = players.get_mut(key) {
            let duration = player.duration.load(Ordering::Relaxed);
            let offset = (duration as f64 * f64::from(fraction.clamp(0., 0.999))) as u64;
            *player = VideoPlayback::start_at(
                player.source.clone(),
                player.looping,
                player.audio,
                offset,
                player.paused.load(Ordering::Relaxed),
                player.muted.load(Ordering::Relaxed),
                duration,
            );
        }
    });
}
pub fn pause(key: &str, paused: bool) {
    PLAYBACKS.with(|players| {
        if let Some(player) = players.borrow().get(key) {
            player.paused.store(paused, Ordering::Relaxed);
        }
    });
}
pub fn muted(key: &str, muted: bool) {
    PLAYBACKS.with(|players| {
        if let Some(player) = players.borrow().get(key) {
            player.muted.store(muted, Ordering::Relaxed);
        }
    });
}
pub fn state(key: &str) -> (bool, bool) {
    PLAYBACKS.with(|players| {
        players.borrow().get(key).map_or((false, false), |player| {
            (
                player.paused.load(Ordering::Relaxed),
                player.muted.load(Ordering::Relaxed),
            )
        })
    })
}

impl VideoPlayback {
    pub fn start(source: MediaSource, looping: bool, audio: bool) -> Self {
        Self::start_at(source, looping, audio, 0, false, false, 0)
    }
    fn start_at(
        source: MediaSource,
        looping: bool,
        audio: bool,
        offset: u64,
        initial_pause: bool,
        initial_mute: bool,
        known_duration: u64,
    ) -> Self {
        let worker_source = source.clone();
        let duration = Arc::new(AtomicU64::new(known_duration));
        let position = Arc::new(AtomicU64::new(offset));
        let (worker_duration, worker_position) = (duration.clone(), position.clone());
        let latest = Arc::new(Mutex::new(None));
        let paused = Arc::new(AtomicBool::new(initial_pause));
        let muted = Arc::new(AtomicBool::new(initial_mute));
        let stopped = Arc::new(AtomicBool::new(false));
        let (frames, pause, mute, stop) = (
            latest.clone(),
            paused.clone(),
            muted.clone(),
            stopped.clone(),
        );
        std::thread::spawn(move || {
            let Some((path, keep)) = prepare_source(worker_source) else {
                return;
            };
            if audio {
                let (path, pause, mute, stop, keep) = (
                    path.clone(),
                    pause.clone(),
                    mute.clone(),
                    stop.clone(),
                    keep.clone(),
                );
                std::thread::spawn(move || {
                    play_audio(path, pause, mute, stop, looping, offset, keep)
                });
            }
            play_video(
                worker_duration,
                worker_position,
                path,
                frames,
                pause,
                stop,
                looping,
                offset,
                keep,
            );
        });
        Self {
            source,
            looping,
            audio,
            duration,
            position,
            latest,
            paused,
            muted,
            stopped,
        }
    }
    pub fn frame(&self) -> Option<slint::Image> {
        let frame = self.latest.lock().ok()?.clone()?;
        let pixels =
            slint::SharedPixelBuffer::<slint::Rgb8Pixel>::clone_from_slice(&frame, 960, 540);
        Some(slint::Image::from_rgb8(pixels))
    }
}
impl Drop for VideoPlayback {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn plays_packaged_mp4_without_ffmpeg_at_runtime() {
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("clip.mp4");
        let result = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=64x64:r=5",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=44100",
                "-t",
                "1",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(&video)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let packed = dir.path().join("profile.laapack");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&packed).unwrap());
        zip.start_file(
            "assets/media/clip.mp4",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        std::io::copy(&mut std::fs::File::open(&video).unwrap(), &mut zip).unwrap();
        zip.finish().unwrap();
        let playback = VideoPlayback::start(
            MediaSource::Archive {
                path: packed,
                asset: "media/clip.mp4".to_owned(),
            },
            false,
            false,
        );
        let mut frame = None;
        for _ in 0..50 {
            frame = playback.latest.lock().unwrap().clone();
            if frame.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let frame = frame.expect("Media Foundation returned no video frame");
        let center = (270 * 960 + 480) * 3;
        assert!(frame[center] > 150 && frame[center + 1] < 100 && frame[center + 2] < 100);

        let source = MediaSource::File(video.clone());
        let key = "seek-test";
        let _ = super::frame(key, || Some(source), false, true);
        for _ in 0..100 {
            if timeline(key).1 > 0. {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!((timeline(key).1 - 1.).abs() < 0.1);
        pause(key, true);
        muted(key, true);
        seek(key, 0.5);
        for _ in 0..100 {
            if super::frame(key, || None, false, true).is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(super::frame(key, || None, false, true).is_some());
        assert!((0.5..=0.8).contains(&timeline(key).0));
        assert_eq!(state(key), (true, true));
        clear();

        let _com = ComSession::start().unwrap();
        let audio = reader(&video, true).unwrap();
        configure(&audio, true).unwrap();
        let sample = read_sample(&audio, MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32).unwrap();
        assert!(sample.is_some_and(|(_, bytes)| !bytes.is_empty()));
    }
}
