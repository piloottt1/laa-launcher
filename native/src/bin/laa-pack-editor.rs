#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

#[path = "../editor.rs"]
mod editor;
#[path = "../template.rs"]
mod template;

use anyhow::{bail, Context, Result};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use zip::ZipArchive;

slint::include_modules!();

fn safe_path(raw: &str) -> bool {
    !raw.is_empty()
        && !raw.contains('\\')
        && !raw.contains(':')
        && raw
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn import_project(project: &Path, archive: &Path) -> Result<()> {
    if project.exists() {
        if project.join("profile.json").is_file() {
            return Ok(());
        }
        bail!(
            "Project directory exists without profile.json: {}",
            project.display()
        );
    }
    let parent = project
        .parent()
        .context("Project has no parent directory")?;
    fs::create_dir_all(parent)?;
    let staging = parent.join(format!(".laa-editor-import-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&staging)?;
    let mut zip = ZipArchive::new(File::open(archive)?)?;
    if zip.len() > 5000 {
        bail!("Profile archive contains too many files");
    }
    let mut total = 0u64;
    let mut seen = std::collections::HashSet::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let raw = entry.name().trim_end_matches('/');
        if !safe_path(raw)
            || !seen.insert(raw.to_ascii_lowercase())
            || entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            bail!("Unsafe profile archive path");
        }
        if !matches!(raw, "profile.json" | "lang/ru.json" | "lang/en.json")
            && !raw.starts_with("assets/")
            && raw != "assets"
            && raw != "lang"
        {
            bail!("Unexpected profile archive path: {raw}");
        }
        total = total
            .checked_add(entry.size())
            .context("Profile size overflow")?;
        if total > 256 * 1024 * 1024 {
            bail!("Profile archive is too large");
        }
        let destination = staging.join(raw);
        if entry.is_dir() {
            fs::create_dir_all(destination)?;
        } else {
            fs::create_dir_all(destination.parent().unwrap())?;
            let mut output = File::create(destination)?;
            std::io::copy(&mut entry, &mut output)?;
            output.flush()?;
        }
    }
    for required in ["profile.json", "lang/ru.json", "lang/en.json"] {
        if !staging.join(required).is_file() {
            bail!("Missing {required} in profile archive");
        }
    }
    fs::rename(staging, project)?;
    Ok(())
}

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let project = PathBuf::from(
        args.next()
            .context("Project directory argument is missing")?,
    );
    if let Some(archive) = args.next() {
        import_project(&project, &PathBuf::from(archive))?;
    }
    if !project.join("profile.json").is_file() {
        bail!("Project profile.json is missing: {}", project.display());
    }
    editor::run(project)
}

fn main() {
    if let Err(error) = run() {
        eprintln!("LAA Pack Editor: {error:#}");
        #[cfg(target_os = "windows")]
        {
            #[link(name = "user32")]
            extern "system" {
                fn MessageBoxW(
                    hwnd: isize,
                    text: *const u16,
                    caption: *const u16,
                    flags: u32,
                ) -> i32;
            }
            let message = format!("LAA Pack Editor: {error:#}\0")
                .encode_utf16()
                .collect::<Vec<_>>();
            let caption = "LAA Pack Editor\0".encode_utf16().collect::<Vec<_>>();
            unsafe {
                MessageBoxW(0, message.as_ptr(), caption.as_ptr(), 0x10);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_once_and_preserves_local_edits() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let archive = temp.path().join("profile.laapack");
        let mut zip = zip::ZipWriter::new(File::create(&archive)?);
        for (name, content) in [
            ("profile.json", "{\"schema\":1}"),
            ("lang/ru.json", "{}"),
            ("lang/en.json", "{}"),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())?;
            zip.write_all(content.as_bytes())?;
        }
        zip.finish()?;
        let project = temp.path().join("project");
        import_project(&project, &archive)?;
        fs::write(project.join("lang/ru.json"), "{\"edited\":true}")?;
        import_project(&project, &archive)?;
        assert_eq!(
            fs::read_to_string(project.join("lang/ru.json"))?,
            "{\"edited\":true}"
        );
        assert!(!safe_path("../escape"));
        assert!(!safe_path("C:/escape"));
        Ok(())
    }
}
