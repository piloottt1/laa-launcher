use crate::core::{AppConfig, Artifact, Catalog, Pack, Paths};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use zip::ZipArchive;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileRef {
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3Pack {
    pub name_key: String,
    pub profile: FileRef,
    pub snapshots: HashMap<String, FileRef>,
    pub update: UpdatePolicy,
    pub accent_color: String,
    pub appearance: Value,
    pub translations: HashMap<String, HashMap<String, String>>,
    pub default_language: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePolicy {
    pub user_wins: bool,
    pub keep: Vec<String>,
    pub pack_wins: Vec<String>,
    pub conflicts: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    schema: u32,
    id: String,
    version: String,
    instance_id: String,
    archive: FileRef,
    profile: FileRef,
    snapshots: HashMap<String, FileRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    schema: u32,
    pack_id: String,
    languages: Vec<String>,
    default_language: String,
    name_key: String,
    java: u8,
    server: String,
    accent_color: String,
    update: UpdatePolicy,
    appearance: Value,
}

fn read_json(url: &str) -> Result<Value> {
    let response = ureq::get(url)
        .timeout(std::time::Duration::from_secs(20))
        .call()?;
    if !response.get_url().starts_with("https://") {
        bail!("insecurePackRedirect");
    }
    let bytes = response
        .into_reader()
        .take(1024 * 1024 + 1)
        .bytes()
        .collect::<std::io::Result<Vec<_>>>()?;
    if bytes.len() > 1024 * 1024 {
        bail!("catalogTooLarge");
    }
    Ok(serde_json::from_slice(&bytes)?)
}

fn zip_text(zip: &mut ZipArchive<File>, name: &str, limit: u64) -> Result<String> {
    let entry = zip.by_name(name)?;
    if entry.size() > limit {
        bail!("invalidPackProfile");
    }
    let mut bytes = Vec::new();
    entry.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        bail!("invalidPackProfile");
    }
    Ok(String::from_utf8(bytes)?)
}

pub fn asset_dir(paths: &Paths, pack: &Pack) -> std::path::PathBuf {
    let sha = &pack.v3.as_ref().unwrap().profile.sha256;
    paths
        .data
        .join("profiles")
        .join(&pack.id)
        .join(sha)
        .join("assets")
}

fn extract_assets(zip: &mut ZipArchive<File>, root: &Path) -> Result<()> {
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let raw = entry.name().trim_end_matches('/');
        if !safe_path(raw)
            || !seen.insert(raw.to_ascii_lowercase())
            || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000)
        {
            bail!("invalidPackProfile");
        }
        if entry.is_dir() || !raw.starts_with("assets/") {
            continue;
        }
        total = total
            .checked_add(entry.size())
            .context("invalidPackProfile")?;
        if total > 256 * 1024 * 1024 {
            bail!("invalidPackProfile");
        }
        let destination = root.join(raw);
        std::fs::create_dir_all(destination.parent().unwrap())?;
        let mut output = File::create(destination)?;
        std::io::copy(&mut entry, &mut output)?;
    }
    Ok(())
}

fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\\')
        && !path.contains(':')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn valid_ref(file: &FileRef) -> bool {
    file.url.starts_with("https://")
        && file.sha256.len() == 64
        && file.sha256.bytes().all(|c| c.is_ascii_hexdigit())
        && file.size > 0
        && file.size <= 12 * 1024 * 1024 * 1024
}

fn validate_profile(
    profile: &Profile,
    translations: &HashMap<String, HashMap<String, String>>,
    zip: &mut ZipArchive<File>,
) -> Result<()> {
    let default = translations
        .get(&profile.default_language)
        .context("invalidPackProfile")?;
    let keys = default.keys().collect::<HashSet<_>>();
    if !keys.contains(&profile.name_key)
        || translations
            .values()
            .any(|strings| strings.keys().collect::<HashSet<_>>() != keys)
    {
        bail!("invalidPackProfile");
    }
    let appearance = &profile.appearance;
    let scenes = appearance["scenes"]
        .as_array()
        .context("invalidPackProfile")?;
    if scenes.is_empty() || scenes.len() > 10 {
        bail!("invalidPackProfile");
    }
    let mut scene_ids = HashSet::new();
    let mut assigned_versions = HashSet::new();
    for scene in scenes {
        let scene_id = scene["id"].as_str().context("invalidPackProfile")?;
        if scene_id.is_empty() || !scene_ids.insert(scene_id) {
            bail!("invalidPackProfile");
        }
        if let Some(versions) = scene["versions"].as_array() {
            for version in versions {
                let version = version.as_str().context("invalidPackProfile")?;
                if version.is_empty() || !assigned_versions.insert(version) {
                    bail!("invalidPackProfile");
                }
            }
        }
        let mut layer_ids = HashSet::new();
        let layers = scene["layers"].as_array().context("invalidPackProfile")?;
        if layers.len() > 100 {
            bail!("invalidPackProfile");
        }
        for layer in layers {
            let id = layer["id"].as_str().context("invalidPackProfile")?;
            if !layer_ids.insert(id) {
                bail!("invalidPackProfile");
            }
            let rect = layer["rect"].as_array().context("invalidPackProfile")?;
            if rect.len() != 4
                || rect.iter().any(|v| {
                    !v.as_f64()
                        .is_some_and(|n| n.is_finite() && (0.0..=1.0).contains(&n))
                })
            {
                bail!("invalidPackProfile");
            }
            match layer["type"].as_str().context("invalidPackProfile")? {
                "text" => {
                    let key = layer["textKey"].as_str().context("invalidPackProfile")?;
                    let random_prefix = key
                        .strip_prefix("{random:")
                        .and_then(|value| value.strip_suffix('}'));
                    let valid_random = random_prefix.is_some_and(|prefix| {
                        !prefix.is_empty()
                            && keys.iter().any(|candidate| {
                                candidate.starts_with(prefix) && candidate.len() > prefix.len()
                            })
                    });
                    if !keys.contains(&key.to_owned()) && !valid_random {
                        bail!("invalidPackProfile");
                    }
                }
                "image" => {
                    let asset = layer["asset"].as_str().context("invalidPackProfile")?;
                    if !safe_path(asset) || zip.by_name(&format!("assets/{asset}")).is_err() {
                        bail!("invalidPackProfile");
                    }
                }
                "gif" | "video" => {
                    let frames = layer["frames"].as_array().context("invalidPackProfile")?;
                    if frames.is_empty()
                        || frames.len() > 300
                        || !layer["fps"]
                            .as_u64()
                            .is_some_and(|fps| (1..=20).contains(&fps))
                    {
                        bail!("invalidPackProfile");
                    }
                    for frame in frames {
                        let asset = frame.as_str().context("invalidPackProfile")?;
                        if !safe_path(asset) || zip.by_name(&format!("assets/{asset}")).is_err() {
                            bail!("invalidPackProfile");
                        }
                    }
                }
                _ => bail!("invalidPackProfile"),
            }
        }
    }
    for font in appearance["fonts"].as_array().into_iter().flatten() {
        let asset = font["asset"].as_str().context("invalidPackProfile")?;
        if !safe_path(asset) || zip.by_name(&format!("assets/{asset}")).is_err() {
            bail!("invalidPackProfile");
        }
    }
    Ok(())
}

pub fn validate(pack: &Pack, info: &V3Pack) -> Result<()> {
    if !valid_ref(&info.profile)
        || info.snapshots.is_empty()
        || !info.snapshots.values().all(valid_ref)
        || !info.snapshots.contains_key(&pack.version)
        || !info.update.user_wins
        || info.update.conflicts != "report"
        || !info.accent_color.starts_with('#')
        || info.accent_color.len() != 7
        || !info.accent_color[1..]
            .bytes()
            .all(|c| c.is_ascii_hexdigit())
        || !info.translations.contains_key(&info.default_language)
        || !info.appearance.is_object()
    {
        bail!("invalidPackRecord|id={}", pack.id);
    }
    let mut seen = HashSet::new();
    for path in info.update.keep.iter().chain(&info.update.pack_wins) {
        if !safe_path(path) || !seen.insert(path.to_ascii_lowercase()) {
            bail!("invalidPackRecord|id={}", pack.id);
        }
    }
    Ok(())
}

pub fn load(index: &Value, paths: &Paths, config: &AppConfig) -> Result<Catalog> {
    let entries = index["packs"].as_array().context("catalogMissingPacks")?;
    if entries.len() > 100 {
        bail!("catalogTooLarge");
    }
    let launcher: Artifact =
        serde_json::from_value(read_json(&config.sibling_url("launcher.json")?)?)?;
    let mut packs = Vec::new();
    for entry in entries {
        let id = entry["id"].as_str().context("packIdMissing")?;
        let manifest_path = entry["manifest"].as_str().context("packManifestMissing")?;
        if !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || !manifest_path.starts_with("packs/")
            || !manifest_path.ends_with(".json")
            || !safe_path(manifest_path)
        {
            bail!("invalidManifestPath");
        }
        let manifest: Manifest =
            serde_json::from_value(read_json(&config.sibling_url(manifest_path)?)?)?;
        if manifest.schema != 3
            || manifest.id != id
            || !valid_ref(&manifest.archive)
            || !valid_ref(&manifest.profile)
        {
            bail!("invalidPackRecord|id={id}");
        }
        let profile_path = paths.data.join("profiles").join(format!("{id}.laapack"));
        crate::transfer::fetch_verified(
            &manifest.profile.url,
            &profile_path,
            Some(manifest.profile.size),
            &manifest.profile.sha256,
            256 * 1024 * 1024,
            |_, _| {},
        )?;
        let mut zip = ZipArchive::new(File::open(&profile_path)?)?;
        if zip.len() > 5000 {
            bail!("invalidPackProfile");
        }
        let assets_root = paths
            .data
            .join("profiles")
            .join(id)
            .join(&manifest.profile.sha256);
        extract_assets(&mut zip, &assets_root)?;
        let profile: Profile =
            serde_json::from_str(&zip_text(&mut zip, "profile.json", 512 * 1024)?)?;
        if profile.schema != 1
            || profile.pack_id != id
            || !matches!(profile.java, 8 | 25)
            || !profile.languages.contains(&profile.default_language)
            || profile.languages.len() > 20
            || profile.appearance.get("canvas").is_some()
        {
            bail!("invalidPackProfile");
        }
        let mut translations = HashMap::new();
        for lang in &profile.languages {
            if !lang.bytes().all(|c| c.is_ascii_alphabetic() || c == b'-') {
                bail!("invalidPackProfile");
            }
            let strings: HashMap<String, String> = serde_json::from_str(&zip_text(
                &mut zip,
                &format!("lang/{lang}.json"),
                128 * 1024,
            )?)?;
            translations.insert(lang.clone(), strings);
        }
        validate_profile(&profile, &translations, &mut zip)?;
        let default_strings = &translations[&profile.default_language];
        let name = default_strings
            .get(&profile.name_key)
            .context("invalidPackProfile")?
            .clone();
        let selected = crate::core::settings(paths).language;
        let pack = Pack {
            id: manifest.id,
            instance_id: manifest.instance_id,
            name: translations
                .get(&selected)
                .and_then(|v| v.get(&profile.name_key))
                .cloned()
                .unwrap_or(name.clone()),
            subtitle: name.to_uppercase(),
            description: String::new(),
            version: manifest.version,
            server: profile.server,
            java: Some(profile.java),
            url: manifest.archive.url,
            sha256: manifest.archive.sha256,
            size: Some(manifest.archive.size),
            splashes: Vec::new(),
            splashes_en: Vec::new(),
            preserve: None,
            v3: Some(V3Pack {
                name_key: profile.name_key,
                profile: manifest.profile,
                snapshots: manifest.snapshots,
                update: profile.update,
                accent_color: profile.accent_color,
                appearance: profile.appearance,
                translations,
                default_language: profile.default_language,
            }),
        };
        validate(&pack, pack.v3.as_ref().unwrap())?;
        packs.push(pack);
    }
    Ok(Catalog {
        schema: 1,
        launcher,
        packs,
    })
}

pub fn snapshot_archive(path: &Path) -> Result<HashMap<String, String>> {
    let mut zip = ZipArchive::new(File::open(path)?)?;
    if zip.len() > 60_000 {
        bail!("archiveTooManyFiles");
    }
    let mut index = HashMap::new();
    let mut seen = HashSet::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let path = entry.name().to_string();
        if !safe_path(&path)
            || !seen.insert(path.to_ascii_lowercase())
            || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000)
            || entry.size() > 65
        {
            bail!("invalidSnapshot");
        }
        let mut hash = String::new();
        entry.read_to_string(&mut hash)?;
        let hash = hash.trim_end_matches('\n');
        if hash.len() != 64
            || !hash.bytes().all(|c| c.is_ascii_hexdigit())
            || index.insert(path, hash.to_owned()).is_some()
        {
            bail!("invalidSnapshot");
        }
    }
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn reads_hash_snapshot_and_rejects_duplicate_entries() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("pack.laahash");
        let hash = "a".repeat(64);
        {
            let mut zip = zip::ZipWriter::new(File::create(&path)?);
            zip.start_file(
                ".minecraft/mods/a.jar",
                zip::write::SimpleFileOptions::default(),
            )?;
            zip.write_all(format!("{hash}\n").as_bytes())?;
            zip.finish()?;
        }
        assert_eq!(snapshot_archive(&path)?[".minecraft/mods/a.jar"], hash);
        {
            let mut zip = zip::ZipWriter::new(File::create(&path)?);
            for name in [".minecraft/mods/a.jar", ".minecraft/mods/A.jar"] {
                zip.start_file(name, zip::write::SimpleFileOptions::default())?;
                zip.write_all(format!("{hash}\n").as_bytes())?;
            }
            zip.finish()?;
        }
        assert!(snapshot_archive(&path).is_err());
        Ok(())
    }
}
