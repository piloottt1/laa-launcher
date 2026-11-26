use crate::core::{Pack, Paths};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use zip::ZipArchive;

#[derive(Clone, Serialize, Deserialize)]
pub struct Choice {
    pub project: PathBuf,
    pub archive: Option<PathBuf>,
    pub label: String,
}

fn selection_file(paths: &Paths) -> PathBuf {
    paths.data.join("editor-profile-selections.json")
}

fn load(paths: &Paths) -> HashMap<String, Choice> {
    fs::read(selection_file(paths))
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default()
}

pub fn current(paths: &Paths, pack: &Pack) -> Choice {
    load(paths).remove(&pack.id).unwrap_or_else(|| Choice {
        project: paths.data.join("editor-projects").join(&pack.id),
        archive: Some(
            paths
                .data
                .join("profiles")
                .join(format!("{}.laapack", pack.id)),
        ),
        label: pack.name.clone(),
    })
}

fn from_path(paths: &Paths, pack: &Pack, path: &Path) -> Result<Choice> {
    let path = path.canonicalize()?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .context("Invalid profile name")?
        .to_owned();
    if name.eq_ignore_ascii_case("profile.json") {
        let project = path
            .parent()
            .context("Invalid profile folder")?
            .to_path_buf();
        for required in ["lang/ru.json", "lang/en.json"] {
            if !project.join(required).is_file() {
                bail!("Missing {required} next to profile.json");
            }
        }
        return Ok(Choice {
            project,
            archive: None,
            label: project_name(&path),
        });
    }
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("laapack"))
    {
        bail!("Select profile.json or a .laapack archive");
    }
    if fs::metadata(&path)?.len() > 256 * 1024 * 1024 {
        bail!("Profile archive is too large");
    }
    let mut zip = ZipArchive::new(File::open(&path)?)?;
    for required in ["profile.json", "lang/ru.json", "lang/en.json"] {
        zip.by_name(required)
            .with_context(|| format!("Missing {required} in archive"))?;
    }
    let mut file = File::open(&path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    let digest = format!("{:x}", hash.finalize());
    let project = paths
        .data
        .join("editor-projects")
        .join("imports")
        .join(format!("{}-{}", pack.id, &digest[..16]));
    Ok(Choice {
        project,
        archive: Some(path),
        label: name,
    })
}

fn project_name(path: &Path) -> String {
    path.parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("profile")
        .to_owned()
}

pub fn choose(paths: &Paths, pack: &Pack) -> Result<Option<Choice>> {
    let mut dialog = rfd::FileDialog::new().add_filter("LAA profile", &["laapack", "json"]);
    let directory = paths.data.join("editor-projects");
    if directory.is_dir() {
        dialog = dialog.set_directory(directory);
    }
    let Some(path) = dialog.pick_file() else {
        return Ok(None);
    };
    let choice = from_path(paths, pack, &path)?;
    let mut choices = load(paths);
    choices.insert(pack.id.clone(), choice.clone());
    fs::create_dir_all(&paths.data)?;
    let target = selection_file(paths);
    let temp = target.with_extension("json.tmp");
    fs::write(&temp, serde_json::to_vec_pretty(&choices)?)?;
    fs::rename(temp, target)?;
    Ok(Some(choice))
}
