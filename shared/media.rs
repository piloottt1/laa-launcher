use slint::{Rgb8Pixel, SharedPixelBuffer};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub const MAX_MEDIA_BYTES: u64 = 1024 * 1024 * 1024;
pub const WIDTH: u32 = 960;
pub const HEIGHT: u32 = 540;

#[derive(Clone)]
pub enum MediaSource {
    File(PathBuf),
    Archive { path: PathBuf, asset: String },
}

struct PlaybackSource {
    source: MediaSource,
    extracted: OnceLock<Option<tempfile::NamedTempFile>>,
}

impl PlaybackSource {
    fn path(&self) -> Option<&Path> {
        match &self.source {
            MediaSource::File(path) => Some(path),
            MediaSource::Archive { path, asset } => {
                // Older MP4 files may need to seek to metadata at the end of the asset.
                let extracted = self.extracted.get_or_init(|| {
                    if !supported(asset) {
                        return None;
                    }
                    let file = std::fs::File::open(path).ok()?;
                    let mut archive = zip::ZipArchive::new(file).ok()?;
                    let entry = archive.by_name(&format!("assets/{asset}")).ok()?;
                    let size = entry.size();
                    if size > MAX_MEDIA_BYTES {
                        return None;
                    }
                    let mut output = tempfile::NamedTempFile::new().ok()?;
                    let written = std::io::copy(&mut entry.take(size + 1), &mut output).ok()?;
                    (written == size).then_some(output)
                });
                Some(extracted.as_ref()?.path())
            }
        }
    }
}

pub fn supported(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    [".mp4", ".webm", ".mov", ".mkv", ".gif"]
        .iter()
        .any(|extension| path.ends_with(extension))
}

pub fn ffmpeg() -> PathBuf {
    let executable = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    if let Ok(path) = std::env::var("LAA_FFMPEG") {
        if !path.is_empty() {
            return PathBuf::from(path);
        }
    }
    if let Ok(current) = std::env::current_exe() {
        for parent in current.ancestors().take(4) {
            let candidate = parent.join("bin").join("ffmpeg").join(executable);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from(executable)
}

pub fn ffmpeg_command() -> Command {
    let mut command = Command::new(ffmpeg());
    command.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

pub fn valid_video(path: &Path) -> bool {
    ffmpeg_command()
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-an", "-frames:v", "1", "-f", "null", "-"])
        .output()
        .is_ok_and(|result| result.status.success())
}

fn probe_duration(path: &Path) -> Option<u64> {
    let output = ffmpeg_command()
        .args(["-nostdin", "-i"])
        .arg(path)
        .output()
        .ok()?;
    let log = String::from_utf8_lossy(&output.stderr);
    let time = log.split_once("Duration: ")?.1.split_once(',')?.0;
    let mut seconds = 0.;
    for part in time.split(':') {
        seconds = seconds * 60. + part.parse::<f64>().ok()?;
    }
    Some((seconds * 1000.) as u64)
}

fn playback_command(path: &Path, offset: u64) -> Command {
    let mut command = ffmpeg_command();
    command.args(["-nostdin", "-v", "error", "-re"]);
    if offset != 0 {
        command.args(["-ss", &format!("{:.3}", offset as f64 / 1000.)]);
    }
    command.arg("-i").arg(path);
    command
}

pub struct VideoPlayback {
    source: Arc<PlaybackSource>,
    looping: bool,
    audio: bool,
    position: Arc<AtomicU64>,
    duration: Arc<AtomicU64>,
    latest: Arc<Mutex<Option<SharedPixelBuffer<Rgb8Pixel>>>>,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    children: Arc<Mutex<Vec<Arc<Mutex<Child>>>>>,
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
                player.position.load(Ordering::Relaxed) as f32 / 1000.,
                player.duration.load(Ordering::Relaxed) as f32 / 1000.,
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
            player.set_paused(paused);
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
        let source = Arc::new(PlaybackSource {
            source,
            extracted: OnceLock::new(),
        });
        Self::start_at(source, looping, audio, 0, false, false, 0)
    }

    fn start_at(
        source: Arc<PlaybackSource>,
        looping: bool,
        audio: bool,
        offset: u64,
        initial_pause: bool,
        initial_mute: bool,
        known_duration: u64,
    ) -> Self {
        let position = Arc::new(AtomicU64::new(offset));
        let duration = Arc::new(AtomicU64::new(known_duration));
        let (worker_position, worker_duration) = (position.clone(), duration.clone());
        let worker_source = source.clone();
        let latest = Arc::new(Mutex::new(None));
        let paused = Arc::new(AtomicBool::new(initial_pause));
        let muted = Arc::new(AtomicBool::new(initial_mute));
        let stopped = Arc::new(AtomicBool::new(false));
        let children: Arc<Mutex<Vec<Arc<Mutex<Child>>>>> = Arc::new(Mutex::new(Vec::new()));
        let (frames, pause, stop) = (latest.clone(), paused.clone(), stopped.clone());
        if audio {
            let (source, pause, mute, stop) = (
                source.clone(),
                paused.clone(),
                muted.clone(),
                stopped.clone(),
            );
            let children = children.clone();
            std::thread::spawn(move || {
                let Some(path) = source.path() else {
                    return;
                };
                let Ok(mut device) = rodio::OutputStreamBuilder::open_default_stream() else {
                    return;
                };
                device.log_on_drop(false);
                let sink = rodio::Sink::connect_new(device.mixer());
                while !stop.load(Ordering::Relaxed) {
                    let mut process = playback_command(path, offset);
                    let Ok(mut child) = process
                        .args(["-vn", "-ac", "2", "-ar", "44100", "-f", "f32le", "pipe:1"])
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .spawn()
                    else {
                        break;
                    };
                    let mut stdout = child.stdout.take().unwrap();
                    let child = Arc::new(Mutex::new(child));
                    children.lock().unwrap().push(child.clone());
                    let mut chunk = vec![0u8; 35_280];
                    let mut received = false;
                    while !stop.load(Ordering::Relaxed) {
                        if pause.load(Ordering::Relaxed) {
                            sink.pause();
                            std::thread::sleep(std::time::Duration::from_millis(30));
                            continue;
                        }
                        sink.play();
                        sink.set_volume(if mute.load(Ordering::Relaxed) {
                            0.0
                        } else {
                            1.0
                        });
                        if sink.len() > 2 {
                            std::thread::sleep(std::time::Duration::from_millis(20));
                            continue;
                        }
                        if stdout.read_exact(&mut chunk).is_err() {
                            break;
                        }
                        received = true;
                        let samples: Vec<f32> = chunk
                            .chunks_exact(4)
                            .map(|v| f32::from_le_bytes(v.try_into().unwrap()))
                            .collect();
                        sink.append(rodio::buffer::SamplesBuffer::new(2, 44_100, samples));
                    }
                    let _ = child.lock().unwrap().kill();
                    let _ = child.lock().unwrap().wait();
                    children
                        .lock()
                        .unwrap()
                        .retain(|item| !Arc::ptr_eq(item, &child));
                    if !looping || !received || stop.load(Ordering::Relaxed) {
                        break;
                    }
                }
            });
        }
        let video_children = children.clone();
        std::thread::spawn(move || {
            let Some(path) = worker_source.path() else {
                return;
            };
            if audio && known_duration == 0 {
                if let Some(duration) = probe_duration(path) {
                    worker_duration.store(duration, Ordering::Relaxed);
                }
            }
            while !stop.load(Ordering::Relaxed) {
                let mut process = playback_command(path, offset);
                let Ok(mut child) = process.args([
                        "-an", "-vf", "fps=24,scale=960:540:force_original_aspect_ratio=decrease,pad=960:540:(ow-iw)/2:(oh-ih)/2",
                        "-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1",
                    ])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn() else { break };
                let mut stdout = child.stdout.take().unwrap();
                let child = Arc::new(Mutex::new(child));
                video_children.lock().unwrap().push(child.clone());
                let mut frame_index = 0;
                let mut received = false;
                while !stop.load(Ordering::Relaxed) {
                    if received && pause.load(Ordering::Relaxed) {
                        std::thread::sleep(std::time::Duration::from_millis(30));
                        continue;
                    }
                    let mut frame = SharedPixelBuffer::new(WIDTH, HEIGHT);
                    if stdout.read_exact(frame.make_mut_bytes()).is_err() {
                        break;
                    }
                    received = true;
                    worker_position.store(offset + frame_index * 1000 / 24, Ordering::Relaxed);
                    frame_index += 1;
                    *frames.lock().unwrap() = Some(frame);
                }
                let _ = child.lock().unwrap().kill();
                let _ = child.lock().unwrap().wait();
                video_children
                    .lock()
                    .unwrap()
                    .retain(|item| !Arc::ptr_eq(item, &child));
                if !looping || !received || stop.load(Ordering::Relaxed) {
                    break;
                }
            }
        });
        Self {
            source,
            looping,
            audio,
            position,
            duration,
            latest,
            paused,
            muted,
            stopped,
            children,
        }
    }

    pub fn frame(&self) -> Option<slint::Image> {
        Some(slint::Image::from_rgb8(self.latest.lock().ok()?.clone()?))
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }
}

impl Drop for VideoPlayback {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        for child in self.children.lock().unwrap().iter() {
            let _ = child.lock().unwrap().kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plays_and_seeks_in_an_archived_mp4() {
        if ffmpeg_command().arg("-version").output().is_err() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let video = directory.path().join("clip.mp4");
        let result = ffmpeg_command()
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x64:rate=5",
                "-t",
                "1",
                "-c:v",
                "libx264",
            ])
            .arg(&video)
            .output()
            .unwrap();
        assert!(result.status.success());
        let packed = directory.path().join("profile.laapack");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&packed).unwrap());
        zip.start_file(
            "assets/media/clip.mp4",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        std::io::copy(&mut std::fs::File::open(&video).unwrap(), &mut zip).unwrap();
        zip.finish().unwrap();
        assert_eq!(probe_duration(&video), Some(1000));
        let source = MediaSource::Archive {
            path: packed,
            asset: "media/clip.mp4".to_owned(),
        };
        let key = "seek-test";
        let _ = frame(key, || Some(source), false, true);
        for _ in 0..100 {
            if timeline(key).1 > 0. {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(timeline(key).1, 1.);
        pause(key, true);
        muted(key, true);
        seek(key, 0.5);
        for _ in 0..100 {
            if frame(key, || None, false, true).is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(frame(key, || None, false, true).is_some());
        assert_eq!(timeline(key).0, 0.5);
        assert_eq!(state(key), (true, true));
        clear();
    }
}
