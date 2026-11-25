use std::path::Path;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

fn same_game_dir(data: &Path, candidate: &Path) -> bool {
    let Ok(root) = data.join("instances").canonicalize() else {
        return false;
    };
    let Ok(candidate) = candidate.canonicalize() else {
        return false;
    };
    let root = root.to_string_lossy().replace('\\', "/").to_lowercase();
    let candidate = candidate
        .to_string_lossy()
        .replace('\\', "/")
        .to_lowercase();
    let Some(relative) = candidate.strip_prefix(&(root + "/")) else {
        return false;
    };
    let parts: Vec<_> = relative.split('/').collect();
    parts.len() == 2 && !parts[0].is_empty() && matches!(parts[1], "minecraft" | ".minecraft")
}

pub fn running(system: &mut System, data: &Path) -> Vec<Pid> {
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::OnlyIfNotSet)
            .with_cwd(UpdateKind::OnlyIfNotSet)
            .with_exe(UpdateKind::OnlyIfNotSet)
            .without_tasks(),
    );
    system
        .processes()
        .iter()
        .filter_map(|(pid, process)| {
            let name = process.name().to_string_lossy().to_lowercase();
            if !matches!(name.as_str(), "java" | "javaw" | "java.exe" | "javaw.exe") {
                return None;
            }
            let cwd_matches = process.cwd().is_some_and(|cwd| same_game_dir(data, cwd));
            let args = process.cmd();
            let arg_matches = args
                .windows(2)
                .any(|pair| pair[0] == "--gameDir" && same_game_dir(data, Path::new(&pair[1])));
            (cwd_matches || arg_matches).then_some(*pid)
        })
        .collect()
}

pub fn stop(system: &System, pids: &[Pid]) {
    for pid in pids {
        if let Some(process) = system.process(*pid) {
            process.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::same_game_dir;

    #[test]
    fn matches_only_instance_game_folders() {
        let temp = tempfile::tempdir().unwrap();
        let instances = temp.path().join("instances");
        let game = instances.join("gtnh").join("minecraft");
        let other = temp.path().join("other").join("minecraft");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        assert!(same_game_dir(temp.path(), &game));
        assert!(!same_game_dir(temp.path(), &other));
        assert!(!same_game_dir(temp.path(), &instances.join("gtnh")));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn finds_and_stops_only_our_game_process() {
        use super::{running, stop};
        use std::process::{Command, Stdio};
        use sysinfo::{Pid, System};

        let temp = tempfile::tempdir().unwrap();
        let game = temp
            .path()
            .join("instances")
            .join("sample")
            .join("minecraft");
        std::fs::create_dir_all(&game).unwrap();
        let ping = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap())
            .join("System32")
            .join("PING.EXE");
        let java = temp.path().join("java.exe");
        std::fs::copy(ping, &java).unwrap();
        let mut child = Command::new(&java)
            .args(["-n", "30", "127.0.0.1"])
            .current_dir(&game)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let mut system = System::new().unwrap();
        let pid = Pid::from_u32(child.id());
        let found = running(&mut system, temp.path());
        if !found.contains(&pid) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("game process not found");
        }
        stop(&system, &[pid]);
        assert!(!child.wait().unwrap().success());
    }
}
