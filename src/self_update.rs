use crate::core::{AppConfig, Paths};
use crate::update;
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Deserialize)]
struct Release {
    schema: u32,
    version: String,
    assets: HashMap<String, Asset>,
}
#[derive(Deserialize)]
struct Asset {
    url: String,
    sha256: String,
    size: u64,
}

fn platform() -> &'static str {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "windows-x64"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "linux-x64"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "linux-arm64"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "macos-x64"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "macos-arm64"
    } else {
        "unsupported"
    }
}
fn fetch_asset(
    asset: &Asset,
    dest: &std::path::Path,
    progress: &impl Fn(UpdateProgress),
) -> Result<()> {
    if !asset.url.starts_with("https://")
        || asset.sha256.len() != 64
        || !asset.sha256.bytes().all(|c| c.is_ascii_hexdigit())
    {
        bail!("invalidUpdateAsset");
    }
    fs::create_dir_all(dest.parent().unwrap())?;
    if dest.exists() {
        fs::remove_file(dest)?;
    }
    let part = dest.with_extension("zip.part");
    let result = (|| -> Result<()> {
        let response = crate::transfer::get(&asset.url)
            .timeout(std::time::Duration::from_secs(60))
            .call()?;
        if !response.get_url().starts_with("https://") {
            bail!("insecureUpdateRedirect");
        }
        let mut reader = response.into_reader();
        let mut writer = File::create(&part)?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 1024 * 1024];
        let mut received = 0u64;
        let mut last_update = std::time::Instant::now();
        progress(UpdateProgress::Downloading(0, asset.size));
        loop {
            let n = reader.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            writer.write_all(&buffer[..n])?;
            hasher.update(&buffer[..n]);
            received += n as u64;
            if received == asset.size
                || last_update.elapsed() >= std::time::Duration::from_millis(100)
            {
                progress(UpdateProgress::Downloading(received, asset.size));
                last_update = std::time::Instant::now();
            }
            if received > 12 * 1024 * 1024 * 1024 {
                bail!("updateTooLarge");
            }
        }
        writer.sync_all()?;
        if received != asset.size
            || format!("{:x}", hasher.finalize()) != asset.sha256.to_lowercase()
        {
            bail!("updateHashMismatch");
        }
        fs::rename(&part, dest)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(part);
    }
    result
}

fn cleanup_directory(parent: &Path, data: &Path, matches: impl Fn(&str) -> bool) -> Result<()> {
    if !parent.exists() {
        return Ok(());
    }
    let base = fs::canonicalize(parent)?;
    if base.parent() != Some(data) {
        bail!("invalidUpdateCleanupPath");
    }
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || entry.file_type()?.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !matches(name) {
            continue;
        }
        let target = fs::canonicalize(entry.path())?;
        if target.parent() != Some(base.as_path()) {
            bail!("invalidUpdateCleanupPath");
        }
        fs::remove_dir_all(target)?;
    }
    let _ = fs::remove_dir(parent);
    Ok(())
}

pub fn cleanup_artifacts(paths: &Paths) -> Result<()> {
    if !paths.data.exists() {
        return Ok(());
    }
    let data = fs::canonicalize(&paths.data)?;
    cleanup_directory(&paths.data.join("launcher-staging"), &data, |name| {
        name.rsplit_once('-').is_some_and(|(version, stamp)| {
            semver::Version::parse(version).is_ok()
                && !stamp.is_empty()
                && stamp.bytes().all(|b| b.is_ascii_digit())
        })
    })?;
    cleanup_directory(&paths.data.join("launcher-backups"), &data, |name| {
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit())
    })?;
    let downloads = paths.data.join("downloads");
    if downloads.exists() {
        let base = fs::canonicalize(&downloads)?;
        if base.parent() != Some(data.as_path()) {
            bail!("invalidUpdateCleanupPath");
        }
        for entry in fs::read_dir(&downloads)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() || entry.file_type()?.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let Some(version) = name
                .to_str()
                .and_then(|s| s.strip_prefix("laa-native-"))
                .and_then(|s| s.strip_suffix(".zip"))
            else {
                continue;
            };
            if semver::Version::parse(version).is_err() {
                continue;
            }
            let target = fs::canonicalize(entry.path())?;
            if target.parent() != Some(base.as_path()) {
                bail!("invalidUpdateCleanupPath");
            }
            fs::remove_file(target)?;
        }
        let _ = fs::remove_dir(downloads);
    }
    Ok(())
}
pub enum UpdateProgress {
    Downloading(u64, u64),
    Installing,
}

pub fn prepare(
    paths: &Paths,
    config: &AppConfig,
    progress: impl Fn(UpdateProgress),
) -> Result<bool> {
    let url = config.sibling_url(&config.updates_manifest)?;
    let release: Release = serde_json::from_reader(
        crate::transfer::get(&url)
            .timeout(std::time::Duration::from_secs(15))
            .call()?
            .into_reader(),
    )?;
    if release.schema != 1 {
        bail!("invalidUpdateManifest");
    }
    let current = semver::Version::parse(env!("CARGO_PKG_VERSION"))?;
    let latest = semver::Version::parse(&release.version)?;
    if latest <= current {
        return Ok(false);
    }
    let asset = release
        .assets
        .get(platform())
        .context("noUpdateForPlatform")?;
    let file = paths
        .data
        .join("downloads")
        .join(format!("laa-native-{}.zip", latest));
    fetch_asset(asset, &file, &progress)?;
    progress(UpdateProgress::Installing);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let stage = paths
        .data
        .join("launcher-staging")
        .join(format!("{latest}-{stamp}"));
    fs::create_dir_all(&stage)?;
    update::extract(&file, &stage, &|_| {})?;
    let exe = if cfg!(windows) {
        "laa-launcher.exe"
    } else {
        "laa-launcher"
    };
    let helper = if cfg!(windows) {
        "laa-updater.exe"
    } else {
        "laa-updater"
    };
    let java_dir = stage.join("bin/java");
    let unexpected_java =
        java_dir.exists() && (!java_dir.is_dir() || fs::read_dir(&java_dir)?.next().is_some());
    if !stage.join(exe).is_file()
        || !stage.join("bin").join(helper).is_file()
        || stage.join("data").exists()
        || stage.join("java").exists()
        || unexpected_java
    {
        bail!("invalidUpdatePackage");
    }
    Command::new(stage.join("bin").join(helper))
        .arg(&paths.root)
        .arg(&stage)
        .arg(std::process::id().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn removes_only_launcher_update_artifacts() -> Result<()> {
        let root = tempfile::tempdir()?;
        let paths = Paths {
            root: root.path().to_path_buf(),
            data: root.path().join("data"),
        };
        let stage = paths.data.join("launcher-staging/0.3.14-123456");
        let backup = paths.data.join("launcher-backups/123456");
        let unrelated = paths.data.join("launcher-staging/notes");
        fs::create_dir_all(&stage)?;
        fs::create_dir_all(&backup)?;
        fs::create_dir_all(&unrelated)?;
        fs::create_dir_all(paths.data.join("downloads"))?;
        fs::write(stage.join("laa-launcher.exe"), b"new")?;
        fs::write(backup.join("laa-launcher.exe"), b"old")?;
        fs::write(unrelated.join("readme.txt"), b"keep")?;
        fs::write(
            paths.data.join("downloads/laa-native-0.3.14.zip"),
            b"temporary",
        )?;
        fs::write(paths.data.join("downloads/gtnh-2.9.1.zip"), b"keep")?;
        cleanup_artifacts(&paths)?;
        assert!(!stage.exists());
        assert!(!backup.exists());
        assert!(!paths.data.join("downloads/laa-native-0.3.14.zip").exists());
        assert!(unrelated.join("readme.txt").exists());
        assert!(paths.data.join("downloads/gtnh-2.9.1.zip").exists());
        Ok(())
    }
}
