#[cfg(windows)]
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(windows)]
use std::sync::OnceLock;
use std::sync::{Arc, Mutex};

pub const MAX_MEDIA_BYTES: u64 = 1024 * 1024 * 1024;
pub const WIDTH: u32 = 960;
pub const HEIGHT: u32 = 540;
const FRAME_BYTES: usize = WIDTH as usize * HEIGHT as usize * 3;

#[derive(Clone)]
pub enum MediaSource {
    File(PathBuf),
    Archive { path: PathBuf, asset: String },
}

impl MediaSource {
    fn attach(&self, command: &mut Command) {
        match self {
            Self::File(path) => {
                command.arg(path).stdin(Stdio::null());
            }
            Self::Archive { .. } => {
                command.arg("pipe:0").stdin(Stdio::piped());
            }
        }
    }

    fn feed(&self, child: &mut Child) {
        let Self::Archive { path, asset } = self else {
            return;
        };
        let (path, asset) = (path.clone(), asset.clone());
        let Some(mut stdin) = child.stdin.take() else {
            return;
        };
        std::thread::spawn(move || {
            let Ok(file) = std::fs::File::open(path) else {
                return;
            };
            let Ok(mut archive) = zip::ZipArchive::new(file) else {
                return;
            };
            let Ok(mut entry) = archive.by_name(&format!("assets/{asset}")) else {
                return;
            };
            if entry.size() > MAX_MEDIA_BYTES {
                return;
            }
            let _ = std::io::copy(&mut entry, &mut stdin);
            let _ = stdin.flush();
        });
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

#[cfg(windows)]
pub fn ensure_ffmpeg() -> anyhow::Result<PathBuf> {
    use anyhow::{bail, Context};
    let found = ffmpeg();
    let mut check = Command::new(&found);
    hidden(&mut check);
    if check
        .arg("-version")
        .output()
        .is_ok_and(|value| value.status.success())
    {
        return Ok(found);
    }
    static DOWNLOAD: OnceLock<Mutex<()>> = OnceLock::new();
    let _guard = DOWNLOAD.get_or_init(|| Mutex::new(())).lock().unwrap();
    let found = ffmpeg();
    if found.is_file() {
        return Ok(found);
    }
    let current = std::env::current_exe()?;
    let config = current
        .ancestors()
        .take(4)
        .map(|parent| parent.join("config/editor-media.json"))
        .find(|file| file.is_file())
        .context("editor-media.json missing")?;
    let settings: serde_json::Value = serde_json::from_slice(&std::fs::read(&config)?)?;
    let release_api = settings["ffmpegWindowsReleaseApi"]
        .as_str()
        .context("FFmpeg release API missing")?;
    if !release_api.starts_with("https://api.github.com/") {
        bail!("FFmpeg download requires HTTPS");
    }
    let release: serde_json::Value = ureq::get(release_api)
        .timeout(std::time::Duration::from_secs(30))
        .call()?
        .into_reader()
        .take(1_000_000)
        .bytes()
        .collect::<std::io::Result<Vec<_>>>()
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(std::io::Error::other))?;
    let asset = release["assets"]
        .as_array()
        .and_then(|assets| {
            assets.iter().find(|asset| {
                asset["name"]
                    .as_str()
                    .is_some_and(|name| name.ends_with("-essentials_build.zip"))
            })
        })
        .context("FFmpeg release ZIP missing")?;
    let url = asset["browser_download_url"]
        .as_str()
        .context("FFmpeg asset URL missing")?;
    let expected = asset["digest"]
        .as_str()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .context("FFmpeg SHA-256 missing")?
        .to_ascii_lowercase();
    if !url.starts_with("https://github.com/GyanD/codexffmpeg/releases/download/") {
        bail!("Invalid FFmpeg asset URL");
    }
    if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        bail!("Invalid FFmpeg checksum");
    }
    let root = config
        .parent()
        .and_then(Path::parent)
        .context("Invalid editor config")?;
    let destination = root.join("bin/ffmpeg/ffmpeg.exe");
    std::fs::create_dir_all(destination.parent().unwrap())?;
    let mut archive_file = tempfile::NamedTempFile::new_in(destination.parent().unwrap())?;
    let response = ureq::get(url)
        .timeout(std::time::Duration::from_secs(300))
        .call()?;
    let mut input = response.into_reader().take(200_000_001);
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        if total > 200_000_000 {
            bail!("FFmpeg archive too large");
        }
        archive_file.write_all(&buffer[..count])?;
        digest.update(&buffer[..count]);
    }
    if format!("{:x}", digest.finalize()) != expected {
        bail!("FFmpeg checksum mismatch");
    }
    let mut archive = zip::ZipArchive::new(std::fs::File::open(archive_file.path())?)?;
    let index = (0..archive.len())
        .find(|&index| {
            archive
                .by_index(index)
                .is_ok_and(|entry| entry.name().replace('\\', "/").ends_with("/bin/ffmpeg.exe"))
        })
        .context("FFmpeg executable missing")?;
    let mut entry = archive.by_index(index)?;
    if entry.size() > 300_000_000 {
        bail!("FFmpeg executable too large");
    }
    let mut staged = tempfile::NamedTempFile::new_in(destination.parent().unwrap())?;
    std::io::copy(&mut entry, &mut staged)?;
    staged.persist(&destination)?;
    Ok(destination)
}

#[cfg(not(windows))]
pub fn ensure_ffmpeg() -> anyhow::Result<PathBuf> {
    Ok(ffmpeg())
}

#[cfg(windows)]
fn hidden(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn hidden(_command: &mut Command) {}

pub fn valid_video(path: &Path) -> bool {
    let Ok(executable) = ensure_ffmpeg() else {
        return false;
    };
    let mut command = Command::new(executable);
    hidden(&mut command);
    let output = command
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-an", "-frames:v", "1", "-f", "null", "-"])
        .output();
    output.is_ok_and(|result| result.status.success())
}

fn probe_duration(executable: &Path, source: &MediaSource) -> Option<u64> {
    let mut command = Command::new(executable);
    hidden(&mut command);
    command.args(["-nostdin", "-i"]);
    source.attach(&mut command);
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    source.feed(&mut child);
    let output = child.wait_with_output().ok()?;
    let log = String::from_utf8_lossy(&output.stderr);
    let time = log.split_once("Duration: ")?.1.split_once(',')?.0;
    let mut seconds = 0.;
    for part in time.split(':') {
        seconds = seconds * 60. + part.parse::<f64>().ok()?;
    }
    Some((seconds * 1000.) as u64)
}

fn playback_input(command: &mut Command, source: &MediaSource, offset: u64) {
    command.args(["-nostdin", "-v", "error", "-re"]);
    let offset_arg = format!("{:.3}", offset as f64 / 1000.);
    if offset != 0 && matches!(source, MediaSource::File(_)) {
        command.args(["-ss", &offset_arg]);
    }
    command.arg("-i");
    source.attach(command);
    if offset != 0 && matches!(source, MediaSource::Archive { .. }) {
        command.args(["-ss", &offset_arg]);
    }
}

pub struct VideoPlayback {
    source: MediaSource,
    looping: bool,
    audio: bool,
    position: Arc<AtomicU64>,
    duration: Arc<AtomicU64>,
    latest: Arc<Mutex<Option<Vec<u8>>>>,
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
                let Ok(executable) = ensure_ffmpeg() else {
                    return;
                };
                let Ok(mut device) = rodio::OutputStreamBuilder::open_default_stream() else {
                    return;
                };
                device.log_on_drop(false);
                let sink = rodio::Sink::connect_new(device.mixer());
                while !stop.load(Ordering::Relaxed) {
                    let mut process = Command::new(&executable);
                    hidden(&mut process);
                    playback_input(&mut process, &source, offset);
                    let Ok(mut child) = process
                        .args(["-vn", "-ac", "2", "-ar", "44100", "-f", "f32le", "pipe:1"])
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .spawn()
                    else {
                        break;
                    };
                    source.feed(&mut child);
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
            let Ok(executable) = ensure_ffmpeg() else {
                return;
            };
            let source = worker_source;
            if audio && known_duration == 0 {
                if let Some(duration) = probe_duration(&executable, &source) {
                    worker_duration.store(duration, Ordering::Relaxed);
                }
            }
            while !stop.load(Ordering::Relaxed) {
                let mut process = Command::new(&executable);
                hidden(&mut process);
                playback_input(&mut process, &source, offset);
                let Ok(mut child) = process.args([
                        "-an", "-vf", "fps=24,scale=960:540:force_original_aspect_ratio=decrease,pad=960:540:(ow-iw)/2:(oh-ih)/2",
                        "-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1",
                    ])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn() else { break };
                source.feed(&mut child);
                let mut stdout = child.stdout.take().unwrap();
                let child = Arc::new(Mutex::new(child));
                video_children.lock().unwrap().push(child.clone());
                let mut frame = vec![0; FRAME_BYTES];
                let mut frame_index = 0;
                let mut received = false;
                while !stop.load(Ordering::Relaxed) {
                    if received && pause.load(Ordering::Relaxed) {
                        std::thread::sleep(std::time::Duration::from_millis(30));
                        continue;
                    }
                    if stdout.read_exact(&mut frame).is_err() {
                        break;
                    }
                    received = true;
                    worker_position.store(offset + frame_index * 1000 / 24, Ordering::Relaxed);
                    frame_index += 1;
                    *frames.lock().unwrap() = Some(frame.clone());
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
        let frame = self.latest.lock().ok()?.clone()?;
        let pixels =
            slint::SharedPixelBuffer::<slint::Rgb8Pixel>::clone_from_slice(&frame, WIDTH, HEIGHT);
        Some(slint::Image::from_rgb8(pixels))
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
    fn decodes_a_video_file_without_expanding_it_into_frames() {
        if Command::new(ffmpeg()).arg("-version").output().is_err() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let video = directory.path().join("clip.mp4");
        let result = Command::new(ffmpeg())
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
                "mpeg4",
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
        let source = MediaSource::File(video);
        assert_eq!(probe_duration(&ffmpeg(), &source), Some(1000));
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

        let decoder = VideoPlayback::start(
            MediaSource::Archive {
                path: packed,
                asset: "media/clip.mp4".to_owned(),
            },
            false,
            false,
        );
        for _ in 0..30 {
            if decoder.frame().is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("FFmpeg produced no video frame");
    }
}
