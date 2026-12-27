use crate::core::{self, AppConfig, Paths};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::fs;
#[cfg(not(target_os = "windows"))]
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

struct Release {
    name: String,
    url: String,
    sha256: String,
    size: u64,
}

#[cfg(target_os = "windows")]
const OS: &str = "windows";
#[cfg(target_os = "linux")]
const OS: &str = "linux";
#[cfg(target_os = "macos")]
const OS: &str = "mac";
#[cfg(target_arch = "x86_64")]
const ARCH: &str = "x64";
#[cfg(target_arch = "aarch64")]
const ARCH: &str = "aarch64";

fn binary(root: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let names = &["javaw.exe"][..];
    #[cfg(not(target_os = "windows"))]
    let names = &["java"][..];
    core::find_file(root, names, 9)
}

pub fn installed_path(paths: &Paths, major: u8) -> Option<PathBuf> {
    let runtimes = paths.root.join("bin/java");
    let data: Value =
        serde_json::from_slice(&fs::read(runtimes.join(format!("java{major}.json"))).ok()?).ok()?;
    let directory = data["directory"].as_str()?;
    if !directory.starts_with(&format!("java{major}-"))
        || directory.contains('/')
        || directory.contains('\\')
        || directory.contains("..")
    {
        return None;
    }
    binary(&runtimes.join(directory))
}

fn latest(config: &AppConfig, major: u8) -> Result<Release> {
    let url = config
        .java_api_url
        .replace("{major}", &major.to_string())
        .replace("{os}", OS)
        .replace("{arch}", ARCH);
    if !url.starts_with("https://") {
        bail!("invalidJavaSource");
    }
    let response = crate::transfer::get(&url)
        .timeout(Duration::from_secs(25))
        .call()?;
    if !response.get_url().starts_with("https://") {
        bail!("insecureDownloadRedirect");
    }
    let bytes = response
        .into_reader()
        .take(512 * 1024 + 1)
        .bytes()
        .collect::<std::io::Result<Vec<_>>>()?;
    if bytes.len() > 512 * 1024 {
        bail!("invalidJavaMetadata");
    }
    let releases: Value = serde_json::from_slice(&bytes)?;
    let match_asset = releases
        .as_array()
        .context("invalidJavaMetadata")?
        .iter()
        .find(|item| {
            item["binary"]["os"] == OS
                && item["binary"]["architecture"] == ARCH
                && item["binary"]["image_type"] == "jdk"
        })
        .context("javaNotAvailable")?;
    let package = &match_asset["binary"]["package"];
    let url = package["link"].as_str().context("invalidJavaMetadata")?;
    let sha256 = package["checksum"]
        .as_str()
        .context("invalidJavaMetadata")?;
    let size = package["size"].as_u64().context("invalidJavaMetadata")?;
    let name = match_asset["release_name"]
        .as_str()
        .context("invalidJavaMetadata")?;
    if !url.starts_with("https://")
        || sha256.len() != 64
        || !sha256.bytes().all(|c| c.is_ascii_hexdigit())
        || size == 0
        || size > 1024 * 1024 * 1024
    {
        bail!("invalidJavaMetadata");
    }
    Ok(Release {
        name: name.into(),
        url: url.into(),
        sha256: sha256.into(),
        size,
    })
}

#[cfg(not(target_os = "windows"))]
fn extract_tar_gz(archive: &Path, stage: &Path) -> Result<()> {
    use std::path::Component;
    let reader = flate2::read::GzDecoder::new(File::open(archive)?);
    let mut tar = tar::Archive::new(reader);
    let mut total = 0u64;
    let mut count = 0usize;
    for entry in tar.entries()? {
        let mut entry = entry?;
        count += 1;
        total = total.checked_add(entry.size()).context("archiveTooLarge")?;
        if count > 40_000 || total > 3 * 1024 * 1024 * 1024 {
            bail!("archiveTooLarge");
        }
        let kind = entry.header().entry_type();
        if !kind.is_file() && !kind.is_dir() && !kind.is_symlink() && !kind.is_hard_link() {
            bail!("invalidJavaArchive");
        }
        let path = entry.path()?;
        if path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            bail!("unsafeArchivePath");
        }
        if !entry.unpack_in(stage)? {
            bail!("unsafeArchivePath");
        }
    }
    Ok(())
}

pub fn ensure(
    paths: &Paths,
    config: &AppConfig,
    major: u8,
    status: impl Fn(&str, u8, Option<(u64, u64)>),
) -> Result<PathBuf> {
    if !matches!(major, 8 | 25) {
        bail!("invalidJavaVersion");
    }
    let runtimes = paths.root.join("bin/java");
    let manifest = runtimes.join(format!("java{major}.json"));
    fs::create_dir_all(&runtimes)?;
    let current: Value = fs::read(&manifest)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    let previous_dir = current["directory"].as_str().filter(|name| {
        name.starts_with(&format!("java{major}-"))
            && name.len() == format!("java{major}-").len() + 12
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    });
    let installed = previous_dir.and_then(|name| binary(&runtimes.join(name)));
    status("checkingJava", major, None);
    let release = match latest(config, major) {
        Ok(release) => release,
        Err(error) => return installed.ok_or(error),
    };
    if current["sha256"] == release.sha256 && installed.is_some() {
        return Ok(installed.unwrap());
    }
    let directory = format!("java{major}-{}", &release.sha256[..12]);
    let target = runtimes.join(&directory);
    #[cfg(target_os = "windows")]
    let extension = "zip";
    #[cfg(not(target_os = "windows"))]
    let extension = "tar.gz";
    if !release.url.ends_with(extension) {
        bail!("invalidJavaMetadata");
    }
    let archive = runtimes
        .join(".downloads")
        .join(format!("temurin-{major}-{}.{}", release.sha256, extension));
    status("downloadingJava", major, Some((0, release.size)));
    if let Err(error) = crate::transfer::fetch_verified(
        &release.url,
        &archive,
        Some(release.size),
        &release.sha256,
        1024 * 1024 * 1024,
        |done, _| status("downloadingJava", major, Some((done, release.size))),
    ) {
        return installed.ok_or(error);
    }
    status("installingJava", major, None);
    if target.exists() {
        fs::remove_dir_all(&target)?;
    }
    fs::create_dir_all(&target)?;
    let result = (|| -> Result<PathBuf> {
        #[cfg(target_os = "windows")]
        crate::update::extract(&archive, &target, &|_| {}).context("extracting Java archive")?;
        #[cfg(not(target_os = "windows"))]
        extract_tar_gz(&archive, &target)?;
        let java = binary(&target).context("invalidJavaArchive")?;
        let metadata = json!({"major": major, "release": release.name, "sha256": release.sha256, "directory": directory});
        core::atomic_json(&manifest, &metadata)?;
        let _ = fs::remove_file(&archive);
        if let Some(old) = previous_dir.filter(|old| *old != directory) {
            let _ = fs::remove_dir_all(runtimes.join(old));
        }
        Ok(java)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&target);
    }
    match result {
        Ok(java) => Ok(java),
        Err(error) => installed.ok_or(error),
    }
}
