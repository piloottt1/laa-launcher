use crate::core::{self, Pack, Paths};
use anyhow::{bail, Context, Result};
use crc32fast::Hasher;
use serde_json::json;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use zip::ZipArchive;

type ConfigIndex = HashMap<String, (u64, u32)>;
const KEEP: &[&str] = &[
    "saves",
    "journeymap",
    "screenshots",
    "visualprospecting",
    "TCNodeTracker",
    "serverutilities",
    "shaderpacks",
    "resourcepacks",
    "servers.dat",
];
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
    if path.exists() && core::sha256_file(path)?.eq_ignore_ascii_case(&pack.sha256) {
        return Ok(());
    }
    if path.exists() {
        fs::remove_file(path)?;
    }
    fs::create_dir_all(path.parent().unwrap())?;
    let part = path.with_extension("zip.part");
    let result = (|| -> Result<()> {
        let response = ureq::get(&pack.url)
            .timeout(std::time::Duration::from_secs(60))
            .call()?;
        if !response.get_url().starts_with("https://") {
            bail!("insecurePackRedirect");
        }
        let expected = pack.size.or_else(|| {
            response
                .header("Content-Length")
                .and_then(|value| value.parse::<u64>().ok())
        });
        let mut reader = response.into_reader();
        let mut writer = File::create(&part)?;
        let mut buf = [0u8; 1024 * 1024];
        let mut total = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            writer.write_all(&buf[..n])?;
            total += n as u64;
            if total % (4 * 1024 * 1024) < n as u64 {
                let mut args = vec![("mb", (total / 1_048_576).to_string())];
                if let Some(expected) = expected {
                    args.push(("totalMb", expected.div_ceil(1_048_576).to_string()));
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
                    .with_progress(total, expected),
                );
            }
            if total > 12 * 1024 * 1024 * 1024 {
                bail!("archiveTooLarge");
            }
        }
        writer.sync_all()?;
        let mut args = vec![("mb", (total / 1_048_576).to_string())];
        if let Some(expected) = expected {
            args.push(("totalMb", expected.div_ceil(1_048_576).to_string()));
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
            .with_progress(total, expected),
        );
        if pack.size.is_some_and(|size| size != total) {
            bail!("archiveSizeMismatch");
        }
        if !core::sha256_file(&part)?.eq_ignore_ascii_case(&pack.sha256) {
            bail!("archiveHashMismatch");
        }
        fs::rename(&part, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(part);
    }
    result
}
pub(crate) fn extract(archive: &Path, dest: &Path, status: &impl Fn(UpdateEvent)) -> Result<()> {
    let mut zip = ZipArchive::new(File::open(archive)?)?;
    if zip.len() > 60_000 {
        bail!("archiveTooManyFiles");
    }
    let mut total = 0u64;
    let count = zip.len();
    for i in 0..count {
        let mut entry = zip.by_index(i)?;
        total = total.checked_add(entry.size()).context("archiveTooLarge")?;
        if total > 12 * 1024 * 1024 * 1024 {
            bail!("archiveTooLarge");
        }
        let relative = safe_relative(entry.name())?;
        let target = dest.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            bail!("archiveSymlink");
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
    config_index: Option<&ConfigIndex>,
    mods_index: Option<&ConfigIndex>,
) -> Result<()> {
    let old = previous.join(".minecraft");
    let new = next.join(".minecraft");
    for name in KEEP {
        copy_tree(&old.join(name), &new.join(name))?;
    }
    if old.exists() {
        for entry in fs::read_dir(&old)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            if name.to_ascii_lowercase().starts_with("options")
                && name.to_ascii_lowercase().ends_with(".txt")
            {
                copy_tree(&entry.path(), &new.join(name))?;
            }
        }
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
    visit(&old.join("config"), previous, next, config_index)?;
    // Retain jars that were added by the player, but let the new pack replace official mods.
    if let Some(index) = mods_index {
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
        extras(&mods, previous, next, index)?;
    }
    Ok(())
}
pub fn install(pack: &Pack, paths: &Paths, status: impl Fn(UpdateEvent)) -> Result<()> {
    let downloads = paths.data.join("downloads");
    let archive = downloads.join(format!("{}-{}.zip", pack.id, pack.version));
    let current_state = core::pack_state(paths);
    let old_archive = current_state[&pack.id]["version"]
        .as_str()
        .map(|v| downloads.join(format!("{}-{v}.zip", pack.id)));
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
    let target = paths.instance(pack);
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
    fs::create_dir_all(target.parent().unwrap())?;
    let moved_old = target.exists();
    if moved_old {
        fs::create_dir_all(backup.parent().unwrap())?;
        fs::rename(&target, &backup)?;
    }
    let result = (|| -> Result<()> {
        fs::rename(&stage, &target)?;
        if moved_old {
            status(UpdateEvent::new("copyingSettings", &[]));
            let config_index = old_archive
                .as_deref()
                .and_then(|a| archive_index(a, ".minecraft/config/"));
            let mods_index = old_archive
                .as_deref()
                .and_then(|a| archive_index(a, ".minecraft/mods/"));
            preserve(&backup, &target, config_index.as_ref(), mods_index.as_ref())?;
        }
        let mut state = core::pack_state(paths);
        state[&pack.id] = json!({"version": pack.version, "instanceId": pack.instance_id, "updatedAt": now.to_string()});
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
            ".minecraft/mods/official.jar",
            zip::write::SimpleFileOptions::default(),
        )?;
        zip.write_all(b"official-old")?;
        zip.finish()?;
        let previous = temp.path().join("previous");
        let next = temp.path().join("next");
        fs::create_dir_all(previous.join(".minecraft/config"))?;
        fs::create_dir_all(previous.join(".minecraft/mods"))?;
        fs::create_dir_all(next.join(".minecraft/mods"))?;
        fs::write(previous.join(".minecraft/config/player.cfg"), "changed")?;
        fs::write(previous.join(".minecraft/mods/custom.jar"), "custom")?;
        fs::write(
            previous.join(".minecraft/mods/official.jar"),
            "official-old",
        )?;
        fs::write(next.join(".minecraft/mods/official.jar"), "official-new")?;
        let config_index = archive_index(&old_zip, ".minecraft/config/");
        let mods_index = archive_index(&old_zip, ".minecraft/mods/");
        preserve(&previous, &next, config_index.as_ref(), mods_index.as_ref())?;
        assert_eq!(
            fs::read_to_string(next.join(".minecraft/config/player.cfg"))?,
            "changed"
        );
        assert_eq!(
            fs::read_to_string(next.join(".minecraft/mods/custom.jar"))?,
            "custom"
        );
        assert_eq!(
            fs::read_to_string(next.join(".minecraft/mods/official.jar"))?,
            "official-new"
        );
        Ok(())
    }
}
