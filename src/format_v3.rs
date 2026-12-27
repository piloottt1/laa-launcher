use crate::core::{AppConfig, Catalog, Pack, Paths};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use zip::ZipArchive;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FileRef {
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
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

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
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
    #[serde(default)]
    version: String,
    #[serde(default)]
    instance_id: String,
    archive: Option<FileRef>,
    profile: FileRef,
    #[serde(default)]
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
    #[serde(default)]
    content_only: bool,
    #[serde(default)]
    java: u8,
    #[serde(default)]
    server: String,
    accent_color: String,
    #[serde(default)]
    update: UpdatePolicy,
    appearance: Value,
}

pub fn read_json(url: &str) -> Result<Value> {
    let mut url = url::Url::parse(url)?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    url.query_pairs_mut()
        .append_pair("t", &now.as_millis().to_string());
    let response = crate::transfer::get(url.as_str())
        .timeout(std::time::Duration::from_secs(20))
        .call()?;
    if !catalog_url_allowed(response.get_url()) {
        bail!("insecurePackRedirect");
    }
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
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

fn versioned_path(paths: &Paths, id: &str, hash: &str) -> std::path::PathBuf {
    paths
        .data
        .join("profiles")
        .join(format!("{id}-{}.laapack", hash.to_ascii_lowercase()))
}

pub fn asset_path(paths: &Paths, pack: &Pack) -> std::path::PathBuf {
    let path = versioned_path(paths, &pack.id, &pack.v3.profile.sha256);
    if path.is_file() {
        path
    } else {
        paths
            .data
            .join("profiles")
            .join(format!("{}.laapack", pack.id))
    }
}

pub fn asset_archive(paths: &Paths, pack: &Pack) -> Result<ZipArchive<File>> {
    Ok(ZipArchive::new(File::open(asset_path(paths, pack))?)?)
}

fn validate_asset_entries(zip: &mut ZipArchive<File>) -> Result<()> {
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for index in 0..zip.len() {
        let entry = zip.by_index(index)?;
        let raw = entry.name().trim_end_matches('/');
        if !safe_path(raw)
            || !seen.insert(raw.to_ascii_lowercase())
            || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000)
        {
            bail!("invalidPackProfile");
        }
        if !entry.is_dir() && raw.starts_with("assets/") {
            total = total
                .checked_add(entry.size())
                .context("invalidPackProfile")?;
            if total > crate::media::MAX_MEDIA_BYTES + 256 * 1024 * 1024 {
                bail!("invalidPackProfile");
            }
        }
    }
    Ok(())
}

pub fn asset_bytes(zip: &mut ZipArchive<File>, asset: &str, limit: u64) -> Option<Vec<u8>> {
    if !safe_path(asset) {
        return None;
    }
    let entry = zip.by_name(&format!("assets/{asset}")).ok()?;
    if entry.is_dir()
        || entry.size() > limit
        || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000)
    {
        return None;
    }
    let mut bytes = Vec::new();
    entry.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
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
    catalog_url_allowed(&file.url)
        && file.sha256.len() == 64
        && file.sha256.bytes().all(|c| c.is_ascii_hexdigit())
        && file.size > 0
        && file.size <= 12 * 1024 * 1024 * 1024
}

fn catalog_url_allowed(url: &str) -> bool {
    url.starts_with("https://") || (cfg!(test) && url.starts_with("http://127.0.0.1:"))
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
    for scene in scenes {
        let scene_id = scene["id"].as_str().context("invalidPackProfile")?;
        if scene_id.is_empty() || !scene_ids.insert(scene_id) {
            bail!("invalidPackProfile");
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
                "svg" => {
                    if let Some(source) = layer["source"].as_str() {
                        if source.len() > 256 * 1024 || !source.trim_start().starts_with("<svg") {
                            bail!("invalidPackProfile");
                        }
                    } else {
                        let asset = layer["asset"].as_str().context("invalidPackProfile")?;
                        if !safe_path(asset)
                            || !asset.to_ascii_lowercase().ends_with(".svg")
                            || zip.by_name(&format!("assets/{asset}")).is_err()
                        {
                            bail!("invalidPackProfile");
                        }
                    }
                }
                "gif" | "video" => {
                    if layer["player"].as_bool().is_none() && !layer["player"].is_null() {
                        bail!("invalidPackProfile");
                    }
                    let asset = layer["asset"].as_str().context("invalidPackProfile")?;
                    if !safe_path(asset) || !crate::media::supported(asset) {
                        bail!("invalidPackProfile");
                    }
                    let entry = zip
                        .by_name(&format!("assets/{asset}"))
                        .context("invalidPackProfile")?;
                    if entry.size() > crate::media::MAX_MEDIA_BYTES {
                        bail!("invalidPackProfile");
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
        || (!pack.content_only
            && (!info.snapshots.values().all(valid_ref)
                || !info.snapshots.contains_key(&pack.version)
                || !info.update.user_wins
                || info.update.conflicts != "report"))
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

pub fn load(
    index: &Value,
    paths: &Paths,
    config: &AppConfig,
    previous: Option<&Catalog>,
) -> Result<Catalog> {
    if index["schema"] != 3 {
        bail!("invalidCatalog");
    }
    let entries = index["packs"].as_array().context("catalogMissingPacks")?;
    let cards: &[Value] = match index.get("cards") {
        Some(cards) => cards.as_array().context("invalidCatalog")?,
        None => &[],
    };
    if entries.len() + cards.len() > 100 {
        bail!("catalogTooLarge");
    }
    let mut packs = Vec::new();
    let mut ids = HashSet::new();
    for (entry, content_only) in entries
        .iter()
        .map(|item| (item, false))
        .chain(cards.iter().map(|item| (item, true)))
    {
        let id = entry["id"].as_str().context("packIdMissing")?;
        let manifest_path = entry["manifest"].as_str().context("packManifestMissing")?;
        if id.is_empty()
            || id.len() > 50
            || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || !ids.insert(id.to_ascii_lowercase())
            || !manifest_path.starts_with(if content_only { "cards/" } else { "packs/" })
            || !manifest_path.ends_with(".json")
            || !safe_path(manifest_path)
        {
            bail!("invalidManifestPath");
        }
        let manifest: Manifest =
            serde_json::from_value(read_json(&config.sibling_url(manifest_path)?)?)?;
        if manifest.schema != 3
            || manifest.id != id
            || (content_only && manifest.archive.is_some())
            || (!content_only && !manifest.archive.as_ref().is_some_and(valid_ref))
            || !valid_ref(&manifest.profile)
        {
            bail!("invalidPackRecord|id={id}");
        }
        let profile_path = versioned_path(paths, id, &manifest.profile.sha256);
        let cached = previous.and_then(|catalog| {
            catalog.packs.iter().find(|pack| {
                pack.id == id
                    && pack.content_only == content_only
                    && pack.v3.profile == manifest.profile
                    && profile_path.is_file()
            })
        });
        let mut pack = if let Some(cached) = cached {
            cached.clone()
        } else {
            load_profile(id, &profile_path, manifest.profile, content_only)?
        };
        pack.version = manifest.version;
        pack.instance_id = manifest.instance_id;
        pack.v3.snapshots = manifest.snapshots;
        if let Some(archive) = manifest.archive {
            pack.url = archive.url;
            pack.sha256 = archive.sha256;
            pack.size = Some(archive.size);
        }
        validate(&pack, &pack.v3)?;
        packs.push(pack);
    }
    Ok(Catalog { packs })
}

fn load_profile(
    id: &str,
    profile_path: &std::path::Path,
    reference: FileRef,
    content_only: bool,
) -> Result<Pack> {
    let mut profile_url = url::Url::parse(&reference.url)?;
    if profile_url.host_str() == Some("raw.githubusercontent.com") {
        profile_url
            .query_pairs_mut()
            .append_pair("sha", &reference.sha256);
    }
    crate::transfer::fetch_verified(
        profile_url.as_str(),
        profile_path,
        Some(reference.size),
        &reference.sha256,
        256 * 1024 * 1024,
        |_, _| {},
    )?;
    let mut zip = ZipArchive::new(File::open(&profile_path)?)?;
    if zip.len() > 5000 {
        bail!("invalidPackProfile");
    }
    validate_asset_entries(&mut zip)?;
    let profile: Profile = serde_json::from_str(&zip_text(&mut zip, "profile.json", 512 * 1024)?)?;
    if profile.schema != 1
        || profile.pack_id != id
        || profile.content_only != content_only
        || (!content_only && !matches!(profile.java, 8 | 25))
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
    Ok(Pack {
        id: id.to_owned(),
        content_only,
        instance_id: String::new(),
        name,
        version: String::new(),
        server: profile.server,
        java: (!content_only).then_some(profile.java),
        url: String::new(),
        sha256: String::new(),
        size: None,
        v3: V3Pack {
            name_key: profile.name_key,
            profile: reference,
            snapshots: HashMap::new(),
            update: profile.update,
            accent_color: profile.accent_color,
            appearance: profile.appearance,
            translations,
            default_language: profile.default_language,
        },
    })
}

pub fn snapshot_archive(path: &Path) -> Result<HashMap<String, String>> {
    let mut zip = ZipArchive::new(std::io::BufReader::new(File::open(path)?))?;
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
    fn refreshes_a_news_card_and_preserves_the_previous_assets() -> Result<()> {
        use serde_json::json;
        use sha2::{Digest, Sha256};
        use std::io::{BufRead, BufReader, Cursor};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let dir = tempfile::tempdir()?;
        let paths = Paths {
            root: dir.path().into(),
            data: dir.path().join("data"),
        };
        let server = TcpListener::bind("127.0.0.1:0")?;
        let base = format!("http://{}", server.local_addr()?);
        let mut config: AppConfig = serde_json::from_str(include_str!("../config/launcher.json"))?;
        config.catalog_url = format!("{base}/catalog.v3.json");
        let replies = Arc::new(Mutex::new(HashMap::<String, Vec<u8>>::new()));
        let endpoint = replies.clone();
        let http = std::thread::spawn(move || {
            for request in server.incoming().take(8) {
                let mut request = request.unwrap();
                let mut input = BufReader::new(&mut request);
                let mut first = String::new();
                input.read_line(&mut first).unwrap();
                let path = first
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .split('?')
                    .next()
                    .unwrap();
                loop {
                    let mut line = String::new();
                    if input.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                }
                let body = endpoint.lock().unwrap()[path].clone();
                write!(
                    request,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                request.write_all(&body).unwrap();
            }
        });
        replies.lock().unwrap().insert(
            "/catalog.v3.json".into(),
            serde_json::to_vec(&json!({
                "schema": 3, "packs": [], "cards": [{"id": "news", "manifest": "cards/news.json"}]
            }))?,
        );
        let publish = |title: &str| -> Result<()> {
            let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
            for (name, bytes) in [
                (
                    "profile.json",
                    serde_json::to_vec(&json!({
                        "schema": 1, "packId": "news", "contentOnly": true, "nameKey": "title",
                        "languages": ["en"], "defaultLanguage": "en", "accentColor": "#137824",
                        "appearance": {"scenes": [{"id": "home", "layers": []}]}
                    }))?,
                ),
                (
                    "lang/en.json",
                    serde_json::to_vec(&json!({"title": title}))?,
                ),
            ] {
                zip.start_file(name, zip::write::SimpleFileOptions::default())?;
                zip.write_all(&bytes)?;
            }
            let blob = zip.finish()?.into_inner();
            let manifest = json!({"schema": 3, "id": "news", "profile": {
                "url": format!("{base}/news.laapack"),
                "size": blob.len(), "sha256": format!("{:x}", Sha256::digest(&blob))
            }});
            let mut replies = replies.lock().unwrap();
            replies.insert("/news.laapack".into(), blob);
            replies.insert("/cards/news.json".into(), serde_json::to_vec(&manifest)?);
            Ok(())
        };

        publish("First edition")?;
        let (first, online) = crate::core::load_catalog(&paths, &config)?;
        assert!(online && first.packs[0].content_only);
        assert_eq!(first.packs[0].name, "First edition");
        assert_eq!(
            crate::core::installed_version(&paths, &first.packs[0]),
            None
        );
        assert_eq!(
            crate::core::refresh_catalog(&paths, &config, Some(&first))?,
            first
        );
        publish("Second edition")?;
        let next = crate::core::refresh_catalog(&paths, &config, Some(&first))?;
        assert_eq!(next.packs[0].name, "Second edition");
        assert_ne!(
            asset_path(&paths, &next.packs[0]),
            asset_path(&paths, &first.packs[0])
        );
        assert!(asset_archive(&paths, &first.packs[0]).is_ok());
        http.join().unwrap();
        Ok(())
    }

    #[test]
    fn reads_profile_assets_without_extracting() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("profile.laapack");
        {
            let mut writer = zip::ZipWriter::new(File::create(&path)?);
            writer.start_file(
                "assets/ui/card.svg",
                zip::write::SimpleFileOptions::default(),
            )?;
            writer.write_all(b"<svg></svg>")?;
            writer.finish()?;
        }
        let mut archive = ZipArchive::new(File::open(&path)?)?;
        validate_asset_entries(&mut archive)?;
        assert_eq!(
            asset_bytes(&mut archive, "ui/card.svg", 1024).unwrap(),
            b"<svg></svg>"
        );
        assert!(asset_bytes(&mut archive, "../card.svg", 1024).is_none());
        assert!(asset_bytes(&mut archive, "ui/card.svg", 4).is_none());
        assert!(!temp.path().join("assets").exists());
        Ok(())
    }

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
