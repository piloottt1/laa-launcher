#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use sysinfo::{Pid, ProcessesToUpdate, System};

struct Replacement {
    target: PathBuf,
    backup: Option<PathBuf>,
}
fn rollback(done: Vec<Replacement>) {
    for replacement in done.into_iter().rev() {
        let _ = fs::remove_file(&replacement.target);
        if let Some(backup) = replacement.backup {
            let _ = fs::rename(backup, replacement.target);
        }
    }
}

fn apply_file(
    src: &Path,
    target: &Path,
    backup: &Path,
    done: &mut Vec<Replacement>,
) -> std::io::Result<()> {
    fs::create_dir_all(target.parent().unwrap())?;
    let new = target.with_extension("laa-new");
    fs::copy(src, &new)?;
    if target.is_dir() {
        let _ = fs::remove_file(new);
        return Err(std::io::Error::other("targetIsDirectory"));
    }
    let old = if target.exists() {
        fs::create_dir_all(backup.parent().unwrap())?;
        fs::rename(target, backup)?;
        Some(backup.to_path_buf())
    } else {
        None
    };
    if let Err(error) = fs::rename(&new, target) {
        if let Some(ref previous) = old {
            let _ = fs::rename(previous, target);
        }
        let _ = fs::remove_file(new);
        return Err(error);
    }
    done.push(Replacement {
        target: target.to_path_buf(),
        backup: old,
    });
    Ok(())
}
fn apply_tree(
    stage: &Path,
    current: &Path,
    root: &Path,
    backups: &Path,
    done: &mut Vec<Replacement>,
) -> std::io::Result<()> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        if entry.file_type()?.is_symlink() {
            return Err(std::io::Error::other("symlinkInUpdate"));
        }
        let source = entry.path();
        let relative = source.strip_prefix(stage).map_err(std::io::Error::other)?;
        if relative == Path::new("bin/java") && source.is_dir() {
            if fs::read_dir(&source)?.next().is_some() {
                return Err(std::io::Error::other("runtimeInUpdate"));
            }
            continue;
        }
        if relative.starts_with("data")
            || relative.starts_with("java")
            || relative.starts_with("bin/java")
        {
            return Err(std::io::Error::other("runtimeOrDataInUpdate"));
        }
        if source.is_dir() {
            apply_tree(stage, &source, root, backups, done)?;
        } else {
            apply_file(&source, &root.join(relative), &backups.join(relative), done)?;
        }
    }
    Ok(())
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args_os().collect::<Vec<_>>();
    if args.len() != 4 {
        return Err("usage".into());
    }
    let root = fs::canonicalize(&args[1])?;
    let stage = fs::canonicalize(&args[2])?;
    let parent_pid: u32 = args[3].to_string_lossy().parse()?;
    let allowed = root.join("data").join("launcher-staging");
    if !stage.starts_with(&allowed) || stage == allowed || !root.is_dir() {
        return Err("invalidPaths".into());
    }
    let pid = Pid::from_u32(parent_pid);
    let mut system = System::new()?;
    for _ in 0..480 {
        system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
        if system.process(pid).is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    if system.process(pid).is_some() {
        return Err("launcherStillRunning".into());
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let backups = root
        .join("data")
        .join("launcher-backups")
        .join(stamp.to_string());
    let mut done = Vec::new();
    if let Err(error) = apply_tree(&stage, &stage, &root, &backups, &mut done) {
        rollback(done);
        return Err(error.into());
    }
    let exe = if cfg!(windows) {
        "laa-launcher.exe"
    } else {
        "laa-launcher"
    };
    if let Err(error) = Command::new(root.join(exe))
        .current_dir(&root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        rollback(done);
        return Err(error.into());
    }
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        if let Some(root) = std::env::args_os().nth(1) {
            let file = PathBuf::from(root).join("data").join("launcher-update.log");
            if let Ok(mut log) = File::create(file) {
                let _ = writeln!(log, "{error:?}");
            }
        }
        std::process::exit(1);
    }
}
