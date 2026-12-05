use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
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
fn hidden(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn hidden(_command: &mut Command) {}

pub fn valid_video(path: &Path) -> bool {
    let mut command = Command::new(ffmpeg());
    hidden(&mut command);
    let output = command
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-an", "-frames:v", "1", "-f", "null", "-"])
        .output();
    output.is_ok_and(|result| result.status.success())
}

pub struct VideoPlayback {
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

pub fn restart(key: &str) {
    PLAYBACKS.with(|players| {
        players.borrow_mut().remove(key);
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
        let latest = Arc::new(Mutex::new(None));
        let paused = Arc::new(AtomicBool::new(false));
        let muted = Arc::new(AtomicBool::new(false));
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
                let Ok(mut device) = rodio::OutputStreamBuilder::open_default_stream() else {
                    return;
                };
                device.log_on_drop(false);
                let sink = rodio::Sink::connect_new(device.mixer());
                while !stop.load(Ordering::Relaxed) {
                    let mut process = Command::new(ffmpeg());
                    hidden(&mut process);
                    process.args(["-nostdin", "-v", "error", "-re", "-i"]);
                    source.attach(&mut process);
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
            while !stop.load(Ordering::Relaxed) {
                let mut process = Command::new(ffmpeg());
                hidden(&mut process);
                process.args(["-nostdin", "-v", "error", "-re", "-i"]);
                source.attach(&mut process);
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
                let mut received = false;
                while !stop.load(Ordering::Relaxed) {
                    if pause.load(Ordering::Relaxed) {
                        std::thread::sleep(std::time::Duration::from_millis(30));
                        continue;
                    }
                    if stdout.read_exact(&mut frame).is_err() {
                        break;
                    }
                    received = true;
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
