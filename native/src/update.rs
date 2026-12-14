use crate::core::{self, Pack, Paths};
use anyhow::{bail, Context, Result};
use serde_json::json;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use zip::ZipArchive;

pub struct UpdateEvent {
    pub key: &'static str,
    pub args: Vec<(String, String)>,
    pub progress: Option<(u64, u64)>,
}
impl UpdateEvent {
    fn new(key: &'static str, args: &[(&str, String)]) -> Self {
        Self {
            key,
            args: args.iter().map(|(k, v)| ((*k).into(), v.clone())).collect(),
            progress: None,
        }
    }
    fn with_progress(mut self, done: u64, total: Option<u64>) -> Self {
        self.progress = total.filter(|total| *total > 0).map(|total| (done, total));
        self
    }
}

fn safe_relative(raw: &str) -> Result<PathBuf> {
    let normalized = raw.replace('\\', "/");
    let path = Path::new(&normalized);
    if path.is_absolute()
        || normalized.contains(':')
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        bail!("unsafeArchivePath|path={raw}");
    }
    Ok(path.to_path_buf())
}
fn download(pack: &Pack, path: &Path, status: &impl Fn(UpdateEvent)) -> Result<()> {
    crate::transfer::fetch_verified(
        &pack.url,
        path,
        pack.size,
        &pack.sha256,
        12 * 1024 * 1024 * 1024,
        |done, expected| {
            let mut args = vec![("mb", (done / 1_048_576).to_string())];
            if let Some(total) = expected {
                args.push(("totalMb", total.div_ceil(1_048_576).to_string()));
            }
            status(
                UpdateEvent::new(
                    if expected.is_some() {
                        "downloadedOf"
                    } else {
                        "downloaded"
                    },
                    &args,
                )
                .with_progress(done, expected),
            );
        },
    )
}

pub fn cleanup_installed_downloads(
    paths: &Paths,
    id: &str,
    version: &str,
    previous: Option<&str>,
) -> Result<()> {
    let safe = |value: &str| {
        !value.is_empty()
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    };
    if !safe(id) || !safe(version) || previous.is_some_and(|v| !safe(v)) {
        bail!("invalidPackRecord");
    }
    let downloads = paths.data.join("downloads");
    for version in std::iter::once(version).chain(previous) {
        for suffix in ["zip", "laahash", "part"] {
            let file = downloads.join(format!("{id}-{version}.{suffix}"));
            if fs::symlink_metadata(&file).is_ok_and(|meta| meta.file_type().is_file()) {
                fs::remove_file(file)?;
            }
        }
    }
    Ok(())
}
pub(crate) fn extract(archive: &Path, dest: &Path, status: &impl Fn(UpdateEvent)) -> Result<()> {
    let mut zip = ZipArchive::new(File::open(archive)?)?;
    if zip.len() > 60_000 {
        bail!("archiveTooManyFiles");
    }
    let mut total = 0u64;
    let mut seen = std::collections::HashSet::new();
    let count = zip.len();
    for i in 0..count {
        let mut entry = zip.by_index(i)?;
        total = total.checked_add(entry.size()).context("archiveTooLarge")?;
        if total > 12 * 1024 * 1024 * 1024 {
            bail!("archiveTooLarge");
        }
        let relative = safe_relative(entry.name())?;
        let normalized = relative
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase();
        if !seen.insert(normalized) {
            bail!("invalidPackArchive");
        }
        let target = dest.join(relative);
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            bail!("archiveSymlink");
        }
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        fs::create_dir_all(target.parent().unwrap())?;
        let mut out = File::create(&target)?;
        io::copy(&mut entry, &mut out)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Some(mode) = entry.unix_mode() {
                fs::set_permissions(
                    &target,
                    fs::Permissions::from_mode(if mode & 0o111 != 0 { 0o755 } else { 0o644 }),
                )?;
            }
        }
        if i % 100 == 0 || i + 1 == count {
            status(
                UpdateEvent::new(
                    "extracted",
                    &[("done", (i + 1).to_string()), ("total", count.to_string())],
                )
                .with_progress((i + 1) as u64, Some(count as u64)),
            );
        }
    }
    Ok(())
}
fn walk_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_symlink() {
            bail!("unsafePath");
        }
        let path = entry.path();
        if ty.is_dir() {
            walk_files(root, &path, out)?;
        } else if ty.is_file() {
            out.push(path.strip_prefix(root)?.to_path_buf());
        } else {
            bail!("unsafePath");
        }
        if out.len() > 100_000 {
            bail!("archiveTooManyFiles");
        }
    }
    Ok(())
}

fn under_rule(path: &str, rules: &[String]) -> bool {
    rules
        .iter()
        .any(|rule| path == rule || path.starts_with(&format!("{rule}/")))
}

fn rename_retry(from: &Path, to: &Path) -> io::Result<()> {
    for attempt in 0..8 {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error) if attempt < 7 && error.kind() == io::ErrorKind::PermissionDenied => {
                std::thread::sleep(std::time::Duration::from_millis(300 * (attempt + 1)));
            }
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

fn reconcile_v3(
    current: &Path,
    stage: &Path,
    old_index: &HashMap<String, String>,
    new_index: &HashMap<String, String>,
    policy: &crate::format_v3::UpdatePolicy,
) -> Result<Vec<serde_json::Value>> {
    let mut changes = Vec::new();
    let mut paths_in_instance = Vec::new();
    walk_files(current, current, &mut paths_in_instance)?;
    let present: std::collections::HashSet<String> = paths_in_instance
        .iter()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect();
    for path in old_index.keys() {
        if !present.contains(path) && !under_rule(path, &policy.pack_wins) {
            let staged = stage.join(path);
            if staged.exists() {
                fs::remove_file(staged)?;
                changes.push(json!({"path":path,"action":"player-deleted"}));
            }
        }
    }
    for relative in paths_in_instance {
        let path = relative.to_string_lossy().replace('\\', "/");
        let source = current.join(&relative);
        let keep = under_rule(&path, &policy.keep);
        let changed = old_index.get(&path).is_none_or(|hash| {
            core::sha256_file(&source)
                .map(|actual| !actual.eq_ignore_ascii_case(hash))
                .unwrap_or(true)
        });
        if !keep && !changed {
            continue;
        }
        if under_rule(&path, &policy.pack_wins) {
            changes.push(json!({"path":path,"action":"pack-wins"}));
            continue;
        }
        let conflict = new_index.contains_key(&path) && changed;
        let destination = stage.join(&relative);
        fs::create_dir_all(destination.parent().unwrap())?;
        fs::copy(&source, &destination)?;
        changes.push(json!({"path":path,"action": if conflict { "player-wins-conflict" } else { "player-preserved" }}));
    }
    Ok(changes)
}

pub fn install(pack: &Pack, paths: &Paths, status: impl Fn(UpdateEvent)) -> Result<()> {
    let info = &pack.v3;
    let downloads = paths.data.join("downloads");
    let archive = downloads.join(format!("{}-{}.zip", pack.id, pack.version));
    let current_state = core::pack_state(paths);
    let target = paths.instance(pack);
    let old_version = current_state[&pack.id]["version"].as_str();
    let old_index = if target.exists() {
        let version = old_version.context("missingPackBaseline")?;
        let reference = info.snapshots.get(version).context("missingPackBaseline")?;
        let old_path = downloads.join(format!("{}-{version}.laahash", pack.id));
        crate::transfer::fetch_verified(
            &reference.url,
            &old_path,
            Some(reference.size),
            &reference.sha256,
            64 * 1024 * 1024,
            |_, _| {},
        )?;
        Some(crate::format_v3::snapshot_archive(&old_path)?)
    } else {
        None
    };
    let new_reference = info
        .snapshots
        .get(&pack.version)
        .context("missingPackBaseline")?;
    let new_path = downloads.join(format!("{}-{}.laahash", pack.id, pack.version));
    crate::transfer::fetch_verified(
        &new_reference.url,
        &new_path,
        Some(new_reference.size),
        &new_reference.sha256,
        64 * 1024 * 1024,
        |_, _| {},
    )?;
    let new_index = crate::format_v3::snapshot_archive(&new_path)?;
    status(UpdateEvent::new(
        "downloading",
        &[("pack", pack.name.clone())],
    ));
    download(pack, &archive, &status)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let stage = paths
        .data
        .join("staging")
        .join(format!("{}-{now}", pack.id));
    let backup = paths
        .data
        .join("backups")
        .join(format!("{}-{now}", pack.id));
    fs::create_dir_all(stage.parent().unwrap())?;
    status(UpdateEvent::new("extracting", &[]));
    if let Err(error) = extract(&archive, &stage, &status) {
        let _ = fs::remove_dir_all(&stage);
        return Err(error);
    }
    let result = (|| -> Result<()> {
        if !stage.join("mmc-pack.json").is_file() || !stage.join("instance.cfg").is_file() {
            bail!("invalidPackArchive");
        }
        let mut staged_paths = Vec::new();
        walk_files(&stage, &stage, &mut staged_paths)?;
        if staged_paths.len() != new_index.len() {
            bail!("invalidSnapshot");
        }
        for relative in &staged_paths {
            let path = relative.to_string_lossy().replace('\\', "/");
            let hash = new_index.get(&path).context("invalidSnapshot")?;
            if !core::sha256_file(&stage.join(relative))?.eq_ignore_ascii_case(hash) {
                bail!("invalidSnapshot");
            }
        }
        let mut changes = if let Some(old_index) = old_index.as_ref() {
            reconcile_v3(&target, &stage, old_index, &new_index, &info.update)?
        } else {
            Vec::new()
        };
        if let Some(old_index) = old_index.as_ref() {
            for path in old_index.keys() {
                if !new_index.contains_key(path) && !changes.iter().any(|c| c["path"] == *path) {
                    changes.push(json!({"path":path,"action":"removed-from-pack"}));
                }
            }
            for path in new_index.keys() {
                if !old_index.contains_key(path) && !changes.iter().any(|c| c["path"] == *path) {
                    changes.push(json!({"path":path,"action":"added-by-pack"}));
                }
            }
        }
        let report = paths
            .data
            .join("reports")
            .join(format!("{}-{now}.json", pack.id));
        core::atomic_json(
            &report,
            &json!({"packId":pack.id,"from":old_version,"to":pack.version,"changes":changes}),
        )?;
        fs::create_dir_all(target.parent().unwrap())?;
        if target.exists() {
            fs::create_dir_all(backup.parent().unwrap())?;
            rename_retry(&target, &backup)?;
        }
        if let Err(error) = rename_retry(&stage, &target) {
            if backup.exists() {
                let _ = rename_retry(&backup, &target);
            }
            return Err(error.into());
        }
        let mut state = core::pack_state(paths);
        state[&pack.id] = json!({"version":pack.version,"instanceId":pack.instance_id,"updatedAt":now.to_string(),"snapshotSha256":new_reference.sha256});
        if let Err(error) = core::save_pack_state(paths, &state) {
            if backup.exists() {
                let _ = rename_retry(&target, &stage);
                let _ = rename_retry(&backup, &target);
            }
            return Err(error);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result?;
    if let Err(error) = cleanup_installed_downloads(paths, &pack.id, &pack.version, old_version) {
        eprintln!("LAA pack download cleanup: {error:#}");
    }
    status(UpdateEvent::new(
        "packReady",
        &[("pack", pack.name.clone())],
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn successful_install_cleans_only_its_downloads() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let paths = Paths {
            root: dir.path().to_path_buf(),
            data: dir.path().join("data"),
        };
        let downloads = paths.data.join("downloads");
        fs::create_dir_all(&downloads)?;
        for name in [
            "gtnh-2.9.1.zip",
            "gtnh-2.9.1.laahash",
            "gtnh-2.9.0.zip",
            "gtnh-2.9.0.part",
            "another-2.9.1.zip",
            "notes.txt",
        ] {
            fs::write(downloads.join(name), name)?;
        }
        cleanup_installed_downloads(&paths, "gtnh", "2.9.1", Some("2.9.0"))?;
        assert!(downloads.is_dir());
        assert!(downloads.join("another-2.9.1.zip").is_file());
        assert!(downloads.join("notes.txt").is_file());
        assert!(!downloads.join("gtnh-2.9.1.zip").exists());
        assert!(!downloads.join("gtnh-2.9.1.laahash").exists());
        assert!(!downloads.join("gtnh-2.9.0.zip").exists());
        assert!(!downloads.join("gtnh-2.9.0.part").exists());
        Ok(())
    }
    #[test]
    fn v3_reconcile_keeps_player_changes_and_removes_deleted_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let old = temp.path().join("old");
        let next = temp.path().join("next");
        for dir in [&old, &next] {
            fs::create_dir_all(dir.join(".minecraft/mods"))?;
        }
        fs::write(old.join(".minecraft/options.txt"), b"player options")?;
        fs::write(old.join(".minecraft/mods/official.jar"), b"old official")?;
        fs::write(old.join(".minecraft/mods/extra.jar"), b"player mod")?;
        fs::write(old.join("mmc-pack.json"), b"player edit")?;
        fs::write(next.join(".minecraft/options.txt"), b"new defaults")?;
        fs::write(next.join(".minecraft/mods/official.jar"), b"new official")?;
        fs::write(next.join(".minecraft/mods/deleted.jar"), b"new duplicate")?;
        fs::write(next.join("mmc-pack.json"), b"new metadata")?;
        let old_index = HashMap::from([
            (".minecraft/options.txt".into(), "0".repeat(64)),
            (
                ".minecraft/mods/official.jar".into(),
                core::sha256_file(&old.join(".minecraft/mods/official.jar"))?,
            ),
            (".minecraft/mods/deleted.jar".into(), "a".repeat(64)),
            ("mmc-pack.json".into(), "0".repeat(64)),
        ]);
        let new_index = HashMap::from([
            (".minecraft/options.txt".into(), "b".repeat(64)),
            (".minecraft/mods/official.jar".into(), "c".repeat(64)),
            (".minecraft/mods/deleted.jar".into(), "d".repeat(64)),
            ("mmc-pack.json".into(), "e".repeat(64)),
        ]);
        let policy = crate::format_v3::UpdatePolicy {
            user_wins: true,
            keep: vec![".minecraft/options.txt".into()],
            pack_wins: vec!["mmc-pack.json".into()],
            conflicts: "report".into(),
        };
        let report = reconcile_v3(&old, &next, &old_index, &new_index, &policy)?;
        assert_eq!(
            fs::read(next.join(".minecraft/options.txt"))?,
            b"player options"
        );
        assert_eq!(
            fs::read(next.join(".minecraft/mods/official.jar"))?,
            b"new official"
        );
        assert_eq!(
            fs::read(next.join(".minecraft/mods/extra.jar"))?,
            b"player mod"
        );
        assert!(!next.join(".minecraft/mods/deleted.jar").exists());
        assert_eq!(fs::read(next.join("mmc-pack.json"))?, b"new metadata");
        assert!(report.iter().any(|v| v["action"] == "player-wins-conflict"));
        Ok(())
    }
}
