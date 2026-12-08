use crate::core::{self, Pack, Paths};
use anyhow::{bail, Context, Result};
use crc32fast::Hasher;
use serde_json::json;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use zip::ZipArchive;

type ConfigIndex = HashMap<String, (u64, u32)>;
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
    pack: &Pack,
    previous: Option<&str>,
) -> Result<()> {
    let safe = |value: &str| {
        !value.is_empty()
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    };
    if !safe(&pack.id) || !safe(&pack.version) || previous.is_some_and(|v| !safe(v)) {
        bail!("invalidPackRecord");
    }
    let downloads = paths.data.join("downloads");
    for version in std::iter::once(pack.version.as_str()).chain(previous) {
        for suffix in ["zip", "laahash", "part"] {
            let file = downloads.join(format!("{}-{version}.{suffix}", pack.id));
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
fn archive_index(archive: &Path, prefix: &str) -> Option<ConfigIndex> {
    let mut zip = ZipArchive::new(File::open(archive).ok()?).ok()?;
    let mut index = ConfigIndex::new();
    for i in 0..zip.len() {
        let entry = zip.by_index(i).ok()?;
        if entry.name().starts_with(prefix) && !entry.is_dir() {
            index.insert(entry.name().to_string(), (entry.size(), entry.crc32()));
        }
    }
    Some(index)
}
fn previous_index(
    state: &serde_json::Value,
    archive: Option<&Path>,
    field: &str,
    prefix: &str,
) -> Option<ConfigIndex> {
    serde_json::from_value(state["baseline"][field].clone())
        .ok()
        .or_else(|| archive.and_then(|path| archive_index(path, prefix)))
}
fn crc(path: &Path) -> Result<u32> {
    let mut file = File::open(path)?;
    let mut hasher = Hasher::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize())
}
fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    if from
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink())
    {
        return Ok(());
    }
    if from.is_file() {
        fs::create_dir_all(to.parent().unwrap())?;
        fs::copy(from, to)?;
        return Ok(());
    }
    if !from.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let src = entry.path();
        if entry.file_type()?.is_symlink() {
            continue;
        }
        copy_tree(&src, &to.join(entry.file_name()))?;
    }
    Ok(())
}
fn preserve(
    previous: &Path,
    next: &Path,
    policy: &core::PreservePolicy,
    config_index: Option<&ConfigIndex>,
    mods_index: Option<&ConfigIndex>,
) -> Result<()> {
    let old = previous.join(".minecraft");
    let new = next.join(".minecraft");
    for name in &policy.paths {
        let source = old.join(name);
        if let (Ok(root), Ok(resolved)) = (old.canonicalize(), source.canonicalize()) {
            if !resolved.starts_with(root) {
                bail!("unsafePath");
            }
        }
        copy_tree(&source, &new.join(name))?;
    }
    fn visit(dir: &Path, old: &Path, new: &Path, index: Option<&ConfigIndex>) -> Result<()> {
        if !dir.exists() {
            return Ok(());
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let src = entry.path();
            if entry.file_type()?.is_symlink() {
                continue;
            }
            if src.is_dir() {
                visit(&src, old, new, index)?;
                continue;
            }
            let rel = src.strip_prefix(old)?.to_string_lossy().replace('\\', "/");
            if let Some((size, original_crc)) = index.and_then(|i| i.get(&rel)) {
                if fs::metadata(&src)?.len() == *size && crc(&src)? == *original_crc {
                    continue;
                }
            }
            let target = new.join(src.strip_prefix(old)?);
            fs::create_dir_all(target.parent().unwrap())?;
            fs::copy(src, target)?;
        }
        Ok(())
    }
    if policy.modified_configs
        && !old
            .join("config")
            .symlink_metadata()
            .is_ok_and(|meta| meta.file_type().is_symlink())
    {
        visit(&old.join("config"), previous, next, config_index)?;
    }
    // Retain jars that were added by the player, but let the new pack replace official mods.
    if let Some(index) = mods_index.filter(|_| policy.added_mods) {
        let mods = old.join("mods");
        fn extras(dir: &Path, old: &Path, new: &Path, index: &ConfigIndex) -> Result<()> {
            if !dir.exists() {
                return Ok(());
            }
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                if entry.file_type()?.is_symlink() {
                    continue;
                }
                let src = entry.path();
                if src.is_dir() {
                    extras(&src, old, new, index)?;
                    continue;
                }
                let relative = src.strip_prefix(old)?.to_string_lossy().replace('\\', "/");
                if index.contains_key(&relative) {
                    continue;
                }
                let target = new.join(src.strip_prefix(old)?);
                if !target.exists() {
                    fs::create_dir_all(target.parent().unwrap())?;
                    fs::copy(src, target)?;
                }
            }
            Ok(())
        }
        if !mods
            .symlink_metadata()
            .is_ok_and(|meta| meta.file_type().is_symlink())
        {
            extras(&mods, previous, next, index)?;
        }
    }
    Ok(())
}
pub fn install(pack: &Pack, paths: &Paths, status: impl Fn(UpdateEvent)) -> Result<()> {
    if let Some(info) = &pack.v3 {
        return install_v3(pack, info, paths, status);
    }
    let downloads = paths.data.join("downloads");
    let archive = downloads.join(format!("{}-{}.zip", pack.id, pack.version));
    let current_state = core::pack_state(paths);
    let previous_version = current_state[&pack.id]["version"].as_str();
    let old_archive = current_state[&pack.id]["version"]
        .as_str()
        .map(|v| downloads.join(format!("{}-{v}.zip", pack.id)));
    let target = paths.instance(pack);
    let policy = pack.preserve.as_ref().context("invalidPackRecord")?;
    let config_index = if policy.modified_configs {
        previous_index(
            &current_state[&pack.id],
            old_archive.as_deref(),
            "config",
            ".minecraft/config/",
        )
    } else {
        None
    };
    let mods_index = if policy.added_mods {
        previous_index(
            &current_state[&pack.id],
            old_archive.as_deref(),
            "mods",
            ".minecraft/mods/",
        )
    } else {
        None
    };
    if target.exists()
        && ((policy.modified_configs && config_index.is_none())
            || (policy.added_mods && mods_index.is_none()))
    {
        bail!("missingPackBaseline");
    }
    status(UpdateEvent::new(
        "downloading",
        &[("pack", pack.name.clone())],
    ));
    download(pack, &archive, &status)?;
    let baseline = json!({
        "config": archive_index(&archive, ".minecraft/config/").context("invalidPackArchive")?,
        "mods": archive_index(&archive, ".minecraft/mods/").context("invalidPackArchive")?,
    });
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let stage = paths
        .data
        .join("staging")
        .join(format!("{}-{now}", pack.id));
    let backup = paths
        .data
        .join("backups")
        .join(format!("{}-{now}", pack.id));
    fs::create_dir_all(target.parent().unwrap())?;
    if !target.exists() {
        // On Windows a freshly extracted directory can still be held open by
        // an antivirus scanner. Extracting into its final location avoids a
        // rename that would fail with AccessDenied after a complete download.
        status(UpdateEvent::new("extracting", &[]));
        let result = (|| -> Result<()> {
            extract(&archive, &target, &status)?;
            if !target.join("mmc-pack.json").exists() || !target.join("instance.cfg").exists() {
                bail!("invalidPackArchive");
            }
            let mut state = core::pack_state(paths);
            state[&pack.id] = json!({"version": pack.version, "instanceId": pack.instance_id, "updatedAt": now.to_string(), "baseline": baseline});
            core::save_pack_state(paths, &state)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&target);
        }
        result?;
        if let Err(error) = cleanup_installed_downloads(paths, pack, previous_version) {
            eprintln!("LAA pack download cleanup: {error:#}");
        }
        status(UpdateEvent::new(
            "packReady",
            &[("pack", pack.name.clone())],
        ));
        return Ok(());
    }
    fs::create_dir_all(stage.parent().unwrap())?;
    status(UpdateEvent::new("extracting", &[]));
    if let Err(error) = extract(&archive, &stage, &status) {
        let _ = fs::remove_dir_all(&stage);
        return Err(error);
    }
    if !stage.join("mmc-pack.json").exists() || !stage.join("instance.cfg").exists() {
        let _ = fs::remove_dir_all(stage);
        bail!("invalidPackArchive");
    }
    let moved_old = target.exists();
    if moved_old {
        fs::create_dir_all(backup.parent().unwrap())?;
        fs::rename(&target, &backup)?;
    }
    let result = (|| -> Result<()> {
        fs::rename(&stage, &target)?;
        if moved_old {
            status(UpdateEvent::new("copyingSettings", &[]));
            preserve(
                &backup,
                &target,
                policy,
                config_index.as_ref(),
                mods_index.as_ref(),
            )?;
        }
        let mut state = core::pack_state(paths);
        state[&pack.id] = json!({"version": pack.version, "instanceId": pack.instance_id, "updatedAt": now.to_string(), "baseline": baseline});
        core::save_pack_state(paths, &state)?;
        Ok(())
    })();
    if let Err(error) = result {
        if moved_old && backup.exists() {
            if target.exists() {
                let _ = fs::rename(&target, stage.with_extension("failed"));
            }
            let _ = fs::rename(backup, target);
        }
        return Err(error);
    }
    if let Err(error) = cleanup_installed_downloads(paths, pack, previous_version) {
        eprintln!("LAA pack download cleanup: {error:#}");
    }
    status(UpdateEvent::new(
        "packReady",
        &[("pack", pack.name.clone())],
    ));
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

fn install_v3(
    pack: &Pack,
    info: &crate::format_v3::V3Pack,
    paths: &Paths,
    status: impl Fn(UpdateEvent),
) -> Result<()> {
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
    if let Err(error) = cleanup_installed_downloads(paths, pack, old_version) {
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
    use std::io::Write;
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
        let pack: Pack = serde_json::from_value(json!({
            "id":"gtnh", "instanceId":"GTNH", "name":"GTNH", "version":"2.9.1",
            "server":"", "url":"https://example.com/gtnh.zip", "sha256":"0".repeat(64)
        }))?;
        cleanup_installed_downloads(&paths, &pack, Some("2.9.0"))?;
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
    #[test]
    fn keeps_player_config_and_added_mods_without_replacing_pack_mods() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let old_zip = temp.path().join("old.zip");
        let mut zip = zip::ZipWriter::new(File::create(&old_zip)?);
        zip.start_file(
            ".minecraft/config/player.cfg",
            zip::write::SimpleFileOptions::default(),
        )?;
        zip.write_all(b"default")?;
        zip.start_file(
            ".minecraft/config/untouched.cfg",
            zip::write::SimpleFileOptions::default(),
        )?;
        zip.write_all(b"old-default")?;
        zip.start_file(
            ".minecraft/mods/official.jar",
            zip::write::SimpleFileOptions::default(),
        )?;
        zip.write_all(b"official-old")?;
        zip.start_file(
            ".minecraft/mods/removed.jar",
            zip::write::SimpleFileOptions::default(),
        )?;
        zip.write_all(b"removed-old")?;
        zip.finish()?;
        let previous = temp.path().join("previous");
        let next = temp.path().join("next");
        fs::create_dir_all(previous.join(".minecraft/config"))?;
        fs::create_dir_all(previous.join(".minecraft/mods"))?;
        fs::create_dir_all(next.join(".minecraft/mods"))?;
        fs::create_dir_all(previous.join(".minecraft/saves/world"))?;
        fs::write(previous.join(".minecraft/saves/world/level.dat"), "world")?;
        fs::write(previous.join(".minecraft/servers.dat"), "servers")?;
        fs::write(previous.join(".minecraft/options.txt"), "settings")?;
        fs::write(previous.join(".minecraft/optionsof.txt"), "not-listed")?;
        fs::write(previous.join(".minecraft/config/player.cfg"), "changed")?;
        fs::write(
            previous.join(".minecraft/config/untouched.cfg"),
            "old-default",
        )?;
        fs::write(previous.join(".minecraft/config/added.cfg"), "custom")?;
        fs::write(previous.join(".minecraft/mods/custom.jar"), "custom")?;
        fs::write(previous.join(".minecraft/mods/removed.jar"), "removed-old")?;
        fs::write(
            previous.join(".minecraft/mods/official.jar"),
            "official-old",
        )?;
        fs::write(next.join(".minecraft/mods/official.jar"), "official-new")?;
        fs::write(next.join(".minecraft/mods/new.jar"), "new-mod")?;
        fs::create_dir_all(next.join(".minecraft/config"))?;
        fs::write(next.join(".minecraft/config/untouched.cfg"), "new-default")?;
        let config_index = archive_index(&old_zip, ".minecraft/config/");
        let mods_index = archive_index(&old_zip, ".minecraft/mods/");
        let policy = core::PreservePolicy {
            paths: vec!["saves".into(), "servers.dat".into(), "options.txt".into()],
            modified_configs: true,
            added_mods: true,
        };
        preserve(
            &previous,
            &next,
            &policy,
            config_index.as_ref(),
            mods_index.as_ref(),
        )?;
        assert_eq!(
            fs::read_to_string(next.join(".minecraft/config/player.cfg"))?,
            "changed"
        );
        assert_eq!(
            fs::read_to_string(next.join(".minecraft/config/untouched.cfg"))?,
            "new-default"
        );
        assert_eq!(
            fs::read_to_string(next.join(".minecraft/config/added.cfg"))?,
            "custom"
        );
        assert_eq!(
            fs::read_to_string(next.join(".minecraft/mods/custom.jar"))?,
            "custom"
        );
        assert_eq!(
            fs::read_to_string(next.join(".minecraft/mods/official.jar"))?,
            "official-new"
        );
        assert_eq!(
            fs::read_to_string(next.join(".minecraft/mods/new.jar"))?,
            "new-mod"
        );
        assert!(!next.join(".minecraft/mods/removed.jar").exists());
        assert_eq!(
            fs::read_to_string(next.join(".minecraft/saves/world/level.dat"))?,
            "world"
        );
        assert_eq!(
            fs::read_to_string(next.join(".minecraft/servers.dat"))?,
            "servers"
        );
        assert_eq!(
            fs::read_to_string(next.join(".minecraft/options.txt"))?,
            "settings"
        );
        assert!(!next.join(".minecraft/optionsof.txt").exists());
        Ok(())
    }

    #[test]
    fn compares_with_saved_baseline_when_old_archive_was_deleted() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let old_zip = temp.path().join("old.zip");
        let mut zip = zip::ZipWriter::new(File::create(&old_zip)?);
        zip.start_file(
            ".minecraft/mods/official.jar",
            zip::write::SimpleFileOptions::default(),
        )?;
        zip.write_all(b"official")?;
        zip.finish()?;
        let original = archive_index(&old_zip, ".minecraft/mods/").unwrap();
        let state = json!({"baseline": {"mods": original}});
        fs::remove_file(&old_zip)?;
        let loaded = previous_index(&state, Some(&old_zip), "mods", ".minecraft/mods/").unwrap();
        assert!(loaded.contains_key(".minecraft/mods/official.jar"));
        Ok(())
    }

    #[test]
    fn policy_can_disable_all_preservation() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let old = temp.path().join("old");
        let new = temp.path().join("new");
        fs::create_dir_all(old.join(".minecraft/saves"))?;
        fs::write(old.join(".minecraft/saves/world.dat"), "world")?;
        fs::write(old.join(".minecraft/options.txt"), "settings")?;
        let policy = core::PreservePolicy {
            paths: vec![],
            modified_configs: false,
            added_mods: false,
        };
        preserve(&old, &new, &policy, None, None)?;
        assert!(!new.join(".minecraft/saves/world.dat").exists());
        assert!(!new.join(".minecraft/options.txt").exists());
        Ok(())
    }
}
