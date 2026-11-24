use crate::core::{AppConfig, Paths};
use crate::update;
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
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
fn fetch_asset(asset: &Asset, dest: &std::path::Path) -> Result<()> {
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
        let response = ureq::get(&asset.url)
            .timeout(std::time::Duration::from_secs(60))
            .call()?;
        if !response.get_url().starts_with("https://") {
            bail!("insecureUpdateRedirect");
        }
        let mut reader = response.into_reader();
        let mut writer = File::create(&part)?;
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 1024 * 1024];
        let mut received = 0u64;
        loop {
            let n = reader.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            writer.write_all(&buffer[..n])?;
            hasher.update(&buffer[..n]);
            received += n as u64;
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
pub fn prepare(paths: &Paths, config: &AppConfig) -> Result<bool> {
    let url = config.sibling_url(&config.updates_manifest)?;
    let release: Release = serde_json::from_reader(
        ureq::get(&url)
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
    fetch_asset(asset, &file)?;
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
