use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub catalog_url: String,
    pub updates_manifest: String,
    pub ely_client_id: String,
    pub discord_url: String,
    pub java_api_url: String,
    #[serde(default)]
    pub accent_presets: Vec<String>,
    pub translations: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub editor_translations: std::collections::HashMap<String, String>,
    pub ui_scale: Option<f32>,
}
impl AppConfig {
    pub fn load(paths: &Paths) -> Result<Self> {
        let file = paths.config_dir().join("launcher.json");
        let value: Self =
            serde_json::from_slice(&fs::read(file).context("missingLauncherConfig")?)?;
        value.validate()?;
        Ok(value)
    }
    fn validate(&self) -> Result<()> {
        let value = self;
        if !value.catalog_url.starts_with("https://")
            || value.ely_client_id.is_empty()
            || !value.discord_url.starts_with("https://")
            || !value.java_api_url.starts_with("https://")
            || !value.java_api_url.contains("{major}")
            || !value.ui_scale.unwrap_or(1.0).is_finite()
            || !(0.8..=2.5).contains(&value.ui_scale.unwrap_or(1.0))
            || value.accent_presets.is_empty()
            || value.accent_presets.len() > 8
            || value.accent_presets.iter().any(|color| {
                color.len() != 7
                    || !color.starts_with('#')
                    || !color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            || value.editor_translations.iter().any(|(lang, path)| {
                !matches!(lang.as_str(), "ru" | "en") || safe_repo_path(path).is_err()
            })
        {
            bail!("invalidLauncherConfig");
        }
        Ok(())
    }
    pub fn refresh(paths: &Paths, current: &Self) -> Result<()> {
        let url = current.sibling_url("config/launcher.json")?;
        let bytes = ureq::get(&url)
            .timeout(std::time::Duration::from_secs(8))
            .call()?
            .into_reader()
            .take(64 * 1024 + 1)
            .bytes()
            .collect::<std::io::Result<Vec<_>>>()?;
        if bytes.len() > 64 * 1024 {
            bail!("invalidLauncherConfig");
        }
        let downloaded: Self = serde_json::from_slice(&bytes)?;
        downloaded.validate()?;
        atomic_json(
            &paths.config_dir().join("launcher.json"),
            &serde_json::from_slice(&bytes)?,
        )
    }
    pub fn sibling_url(&self, relative: &str) -> Result<String> {
        safe_repo_path(relative)?;
        let base = self
            .catalog_url
            .rsplit_once('/')
            .context("invalidCatalogUrl")?
            .0;
        Ok(format!("{base}/{relative}"))
    }
}
pub fn local_translations(paths: &Paths, lang: &str) -> Value {
    let bundled = if lang == "en" {
        include_str!("../config/i18n/en.json")
    } else {
        include_str!("../config/i18n/ru.json")
    };
    let mut defaults: Value =
        serde_json::from_str(bundled).unwrap_or_else(|_| Value::Object(serde_json::Map::new()));
    let path = paths.config_dir().join(format!("i18n/{lang}.json"));
    let local: Value = fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    if let (Some(defaults), Some(local)) = (defaults.as_object_mut(), local.as_object()) {
        defaults.extend(local.clone());
    }
    defaults
}
pub fn refresh_translations(paths: &Paths, config: &AppConfig, lang: &str) -> Result<Value> {
    let relative = config.translations.get(lang).context("languageMissing")?;
    let url = config.sibling_url(relative)?;
    let response = ureq::get(&url)
        .timeout(std::time::Duration::from_secs(20))
        .call()?;
    let bytes = response
        .into_reader()
        .take(128 * 1024 + 1)
        .bytes()
        .collect::<std::io::Result<Vec<_>>>()?;
    if bytes.len() > 128 * 1024 {
        bail!("translationTooLarge");
    }
    let value: Value = serde_json::from_slice(&bytes)?;
    if !value.is_object() {
        bail!("invalidTranslation");
    }
    let file = paths.config_dir().join(format!("i18n/{lang}.json"));
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(file, bytes)?;
    Ok(value)
}
pub fn tr(paths: &Paths, lang: &str, key: &str, args: &[(&str, &str)]) -> String {
    let value = local_translations(paths, lang);
    let mut output = value[key].as_str().unwrap_or(key).to_owned();
    for (name, replacement) in args {
        output = output.replace(&format!("{{{name}}}"), replacement);
    }
    output
}
pub fn error_message(paths: &Paths, lang: &str, error: &anyhow::Error) -> String {
    let raw = error.to_string();
    let mut pieces = raw.split('|');
    let key = pieces.next().unwrap_or("unknownError");
    let args = pieces
        .filter_map(|part| part.split_once('='))
        .collect::<Vec<_>>();
    if local_translations(paths, lang)[key].is_string() {
        tr(paths, lang, key, &args)
    } else {
        tr(paths, lang, "unknownError", &[("detail", &raw)])
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Catalog {
    pub schema: u32,
    pub launcher: Artifact,
    pub packs: Vec<Pack>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Artifact {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub size: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pack {
    pub id: String,
    pub instance_id: String,
    pub name: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub description: String,
    pub version: String,
    pub server: String,
    pub java: Option<u8>,
    pub url: String,
    pub sha256: String,
    pub size: Option<u64>,
    #[serde(default)]
    pub splashes: Vec<String>,
    #[serde(default)]
    pub splashes_en: Vec<String>,
    pub preserve: Option<PreservePolicy>,
    #[serde(default)]
    pub v3: Option<crate::format_v3::V3Pack>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreservePolicy {
    pub paths: Vec<String>,
    pub modified_configs: bool,
    pub added_mods: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default)]
    pub nick: String,
    #[serde(default = "default_memory")]
    pub memory_mb: u32,
    #[serde(default)]
    pub auth_mode: String,
    #[serde(default)]
    pub language: String,
}
fn default_memory() -> u32 {
    6144
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            nick: String::new(),
            memory_mb: default_memory(),
            auth_mode: "offline".into(),
            language: "ru".into(),
        }
    }
}

#[derive(Clone)]
pub struct Paths {
    pub root: PathBuf,
    pub data: PathBuf,
}
impl Paths {
    pub fn mc(&self) -> PathBuf {
        self.data.join("mc")
    }
    pub fn config_dir(&self) -> PathBuf {
        let bundled = self.root.join("config");
        if bundled.is_dir() {
            bundled
        } else {
            self.root.join("native/config")
        }
    }
    pub fn discover() -> Result<Self> {
        let exe = std::env::current_exe()?;
        let mut root = exe.parent().context("missingLauncherPath")?.to_path_buf();
        if let Ok(test_root) = std::env::var("LAA_TEST_ROOT") {
            root = PathBuf::from(test_root);
        } else {
            if root.ends_with("debug") || root.ends_with("release") {
                if root.parent().is_some_and(|p| p.ends_with("target")) {
                    root = root.parent().unwrap().parent().unwrap().to_path_buf();
                    if root.ends_with("native") {
                        root = root.parent().unwrap().to_path_buf();
                    }
                }
            }
        }
        Ok(Self {
            data: root.join("data"),
            root,
        })
    }
    pub fn instance(&self, pack: &Pack) -> PathBuf {
        self.mc().join("instances").join(&pack.instance_id)
    }
}

pub fn migrate_pinecone_data(paths: &Paths) -> Result<()> {
    let mc = paths.mc();
    fs::create_dir_all(&mc)?;
    for name in [
        "accounts.json",
        "elyprismlauncher.cfg",
        "prismlauncher_update.cfg",
        "MultiMC_nomigrate.txt",
        "PolyMC_nomigrate.txt",
        "Prism Launcher_nomigrate.txt",
        "assets",
        "cache",
        "catpacks",
        "icons",
        "iconthemes",
        "instances",
        "libraries",
        "logs",
        "meta",
        "patches",
        "themes",
        "translations",
    ] {
        let source = paths.data.join(name);
        let Ok(metadata) = fs::symlink_metadata(&source) else {
            continue;
        };
        if metadata.file_type().is_symlink() || mc.join(name).exists() {
            bail!("pineconeDataConflict|path={name}");
        }
        fs::rename(source, mc.join(name))?;
    }
    Ok(())
}

pub fn settings(paths: &Paths) -> Settings {
    let mut value: Settings = fs::read(paths.data.join("launcher-settings.json"))
        .ok()
        .and_then(|v| serde_json::from_slice(&v).ok())
        .unwrap_or_default();
    value.memory_mb = (value.memory_mb.clamp(2048, 16384) / 1024) * 1024;
    value
}
pub fn save_settings(paths: &Paths, value: &Settings) -> Result<()> {
    fs::create_dir_all(&paths.data)?;
    let old = crate::theme::load(&paths.data);
    let _lock = crate::theme::SETTINGS_LOCK.lock().unwrap();
    let dest = paths.data.join("launcher-settings.json");
    let mut stored = fs::read(&dest)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    for (key, value) in serde_json::to_value(value)?.as_object().unwrap() {
        stored[key] = value.clone();
    }
    if stored.get("accentColor").is_none() {
        stored["accentColor"] = json!(old.accent_color);
        stored["ignorePackColor"] = json!(old.ignore_pack_color);
    }
    atomic_json(&dest, &stored)?;
    let old = paths.data.join("launcher-theme.json");
    if old.is_file() {
        let _ = fs::remove_file(old);
    }
    Ok(())
}

pub fn pack_state(paths: &Paths) -> Value {
    fs::read(paths.data.join("pack-state.json"))
        .ok()
        .and_then(|v| serde_json::from_slice(&v).ok())
        .unwrap_or_else(|| json!({}))
}
pub fn save_pack_state(paths: &Paths, state: &Value) -> Result<()> {
    atomic_json(&paths.data.join("pack-state.json"), state)
}
pub fn installed_version(paths: &Paths, pack: &Pack) -> Option<String> {
    if !paths.instance(pack).join("instance.cfg").exists() {
        return None;
    }
    pack_state(paths)
        .get(&pack.id)
        .and_then(|v| v.get("version"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| Some("legacy".into()))
}

pub fn load_catalog(paths: &Paths, config: &AppConfig) -> Result<(Catalog, bool)> {
    let cache = paths.data.join("catalog-cache.json");
    let online = (|| -> Result<Catalog> {
        let url = format!(
            "{}?t={}",
            config.catalog_url,
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs()
        );
        let response = ureq::get(&url)
            .timeout(std::time::Duration::from_secs(20))
            .call()?;
        let bytes = response
            .into_reader()
            .take(1024 * 1024 + 1)
            .bytes()
            .collect::<std::io::Result<Vec<_>>>()?;
        if bytes.len() > 1024 * 1024 {
            bail!("catalogTooLarge");
        }
        let raw: Value = serde_json::from_slice(&bytes)?;
        let catalog: Catalog = if raw["schema"] == 3 {
            crate::format_v3::load(&raw, paths, config)?
        } else if raw["schema"] == 2 {
            load_v2(&raw, config)?
        } else {
            serde_json::from_slice(&bytes)?
        };
        validate_catalog(&catalog)?;
        fs::create_dir_all(&paths.data)?;
        fs::write(&cache, serde_json::to_vec_pretty(&catalog)?)?;
        Ok(catalog)
    })();
    if let Ok(catalog) = online {
        return Ok((catalog, true));
    }
    for file in [
        cache,
        paths.root.join("config/catalog.default.json"),
        paths.root.join("catalog.default.json"),
    ] {
        if let Ok(bytes) = fs::read(file) {
            if let Ok(catalog) = serde_json::from_slice::<Catalog>(&bytes) {
                if validate_catalog(&catalog).is_ok() {
                    return Ok((catalog, false));
                }
            }
        }
    }
    bail!("catalogUnavailable")
}

fn load_v2(index: &Value, config: &AppConfig) -> Result<Catalog> {
    let entries = index["packs"].as_array().context("catalogMissingPacks")?;
    let launcher: Artifact = serde_json::from_reader(
        ureq::get(&config.sibling_url("launcher.json")?)
            .call()?
            .into_reader(),
    )?;
    let mut packs = Vec::new();
    for entry in entries {
        let id = entry["id"].as_str().context("packIdMissing")?;
        let manifest = entry["manifest"].as_str().context("packManifestMissing")?;
        if !valid_id(id, 50, "-")
            || !manifest.starts_with("packs/")
            || !manifest.ends_with(".json")
            || safe_repo_path(manifest).is_err()
        {
            bail!("invalidManifestPath");
        }
        let url = config.sibling_url(manifest)?;
        let pack: Pack = serde_json::from_reader(ureq::get(&url).call()?.into_reader())?;
        if pack.id != id {
            bail!("manifestIdMismatch");
        }
        packs.push(pack);
    }
    Ok(Catalog {
        schema: 1,
        launcher,
        packs,
    })
}
fn safe_repo_path(path: &str) -> Result<()> {
    if path.split('/').any(|part| {
        part.is_empty()
            || part == "."
            || part == ".."
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    }) {
        bail!("unsafePath");
    }
    Ok(())
}

fn valid_id(s: &str, max: usize, extra: &str) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || extra.as_bytes().contains(&b))
}
fn valid_artifact(url: &str, hash: &str) -> bool {
    url.starts_with("https://") && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}
fn valid_preserve_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\\')
        && !path.contains(':')
        && !path.split('/').any(str::is_empty)
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}
pub fn validate_catalog(catalog: &Catalog) -> Result<()> {
    if catalog.schema != 1
        || !valid_id(&catalog.launcher.version, 80, "._-")
        || !valid_artifact(&catalog.launcher.url, &catalog.launcher.sha256)
    {
        bail!("invalidCatalog");
    }
    let mut ids = std::collections::HashSet::new();
    for p in &catalog.packs {
        if !valid_id(&p.id, 50, "-")
            || !valid_id(&p.instance_id, 80, "._-")
            || !valid_id(&p.version, 80, "._-")
            || p.name.is_empty()
            || !ids.insert(&p.id)
            || !valid_artifact(&p.url, &p.sha256)
            || !matches!(p.java, None | Some(8) | Some(25))
        {
            bail!("invalidPackRecord|id={}", p.id);
        }
        if let Some(v3) = &p.v3 {
            crate::format_v3::validate(p, v3)?;
        } else {
            let policy = p.preserve.as_ref().context("invalidPackRecord")?;
            let mut paths = std::collections::HashSet::new();
            for path in &policy.paths {
                if !valid_preserve_path(path) || !paths.insert(path.to_ascii_lowercase()) {
                    bail!("invalidPackRecord|id={}", p.id);
                }
            }
        }
    }
    Ok(())
}

pub fn find_file(root: &Path, names: &[&str], depth: usize) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    let paths = fs::read_dir(root)
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect::<Vec<_>>();
    for path in paths {
        if path.is_file()
            && path.file_name().is_some_and(|v| {
                names
                    .iter()
                    .any(|n| v.to_string_lossy().eq_ignore_ascii_case(n))
            })
        {
            return Some(path);
        }
        if path.is_dir() {
            if let Some(found) = find_file(&path, names, depth - 1) {
                return Some(found);
            }
        }
    }
    None
}

pub fn pinecone(paths: &Paths) -> Result<PathBuf> {
    #[cfg(target_os = "windows")]
    let names = &["pineconemc.exe", "elyprismlauncher.exe"][..];
    #[cfg(not(target_os = "windows"))]
    let names = &["pineconemc", "elyprismlauncher"][..];
    find_file(&paths.root.join("bin/pinecone"), names, 5).context("missingPinecone")
}
pub fn java(
    paths: &Paths,
    config: &AppConfig,
    major: u8,
    status: impl Fn(&str, u8, Option<(u64, u64)>),
) -> Result<PathBuf> {
    crate::java_runtime::ensure(paths, config, major, status)
}

fn set_config(text: &str, key: &str, val: &str) -> String {
    let mut found = false;
    let mut out = String::new();
    for line in text.lines() {
        if line.starts_with(&format!("{key}=")) {
            out.push_str(&format!("{key}={val}\n"));
            found = true;
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !found {
        out.push_str(&format!("{key}={val}\n"));
    }
    out
}
fn write_config(path: &Path, values: &[(&str, String)]) -> Result<()> {
    let mut content = fs::read_to_string(path).unwrap_or_default();
    for (key, value) in values {
        content = set_config(&content, key, value);
    }
    fs::write(path, content)?;
    Ok(())
}
pub fn prepare_pinecone(paths: &Paths, java: &Path, config: &AppConfig) -> Result<()> {
    prepare_auth(paths, config)?;
    write_config(
        &paths.mc().join("elyprismlauncher.cfg"),
        &[("JavaPath", java.to_string_lossy().replace('\\', "/"))],
    )
}
pub fn prepare_auth(paths: &Paths, config: &AppConfig) -> Result<()> {
    fs::create_dir_all(paths.mc())?;
    for name in ["PolyMC", "MultiMC", "Prism Launcher"] {
        let marker = paths.mc().join(format!("{name}_nomigrate.txt"));
        if !marker.exists() {
            File::create(marker)?;
        }
    }
    let cfg = paths.mc().join("elyprismlauncher.cfg");
    if !cfg.exists() {
        fs::write(&cfg, "Language=ru\nIgnoreJavaWizard=true\nUserAskedAboutAutomaticJavaDownload=true\nIconTheme=pe_colored\nApplicationTheme=dark\n")?;
    }
    write_config(
        &cfg,
        &[("ElyClientIDOverride", config.ely_client_id.clone())],
    )?;
    // PineconeMC is only a backend here; LAA checks its own updates.
    fs::write(
        paths.mc().join("prismlauncher_update.cfg"),
        "auto_check=false\nupdate_interval=86400\n",
    )?;
    Ok(())
}
pub fn prepare_instance(paths: &Paths, pack: &Pack, java: &Path, memory: u32) -> Result<()> {
    let cfg = paths.instance(pack).join("instance.cfg");
    if !cfg.exists() {
        bail!("packNotInstalled");
    }
    write_config(
        &cfg,
        &[
            ("OverrideJavaLocation", "true".into()),
            ("JavaPath", java.to_string_lossy().replace('\\', "/")),
            ("OverrideMemory", "true".into()),
            ("MinMemAlloc", "1024".into()),
            ("MaxMemAlloc", memory.to_string()),
            ("LowMemWarning", "false".into()),
        ],
    )
}
pub fn valid_nick(nick: &str) -> bool {
    (3..=16).contains(&nick.len()) && nick.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
pub fn ensure_offline_account(paths: &Paths, nick: &str) -> Result<String> {
    if !valid_nick(nick) {
        bail!("nicknameError");
    }
    let file = paths.mc().join("accounts.json");
    let mut list: Value = if file.exists() {
        serde_json::from_slice(&fs::read(&file)?)?
    } else {
        json!({"formatVersion":3,"accounts":[]})
    };
    if list["formatVersion"] != 3 || !list["accounts"].is_array() {
        bail!("invalidAccounts");
    }
    let accounts = list["accounts"].as_array_mut().unwrap();
    if let Some(index) = accounts
        .iter()
        .position(|a| a["type"] == "Offline" && a["profile"]["name"] == nick)
    {
        let id = accounts[index]["profile"]["id"]
            .as_str()
            .map(str::to_owned)
            .context("invalidAccounts")?;
        if accounts[index]["active"] != true
            || accounts
                .iter()
                .enumerate()
                .any(|(i, account)| i != index && account["active"] == true)
        {
            for account in accounts.iter_mut() {
                account["active"] = json!(false);
            }
            accounts[index]["active"] = json!(true);
            atomic_json(&file, &list)?;
        }
        return Ok(id);
    }
    let mut hash = md5::compute(format!("OfflinePlayer:{nick}")).0;
    hash[6] = (hash[6] & 0x0f) | 0x30;
    hash[8] = (hash[8] & 0x3f) | 0x80;
    let id = hash.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let iat = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    for account in accounts.iter_mut() {
        account["active"] = json!(false);
    }
    accounts.push(json!({"type":"Offline","ygg":{"token":"0","iat":iat,"extra":{"userName":nick,"clientToken":uuid::Uuid::new_v4().simple().to_string()}},"profile":{"id":id,"name":nick,"skin":{"id":"","url":"","variant":""},"capes":[]},"active":true}));
    atomic_json(&file, &list)?;
    Ok(id)
}
fn ely_account_profile(paths: &Paths, config: &AppConfig) -> Result<(String, String)> {
    let list: Value = serde_json::from_slice(
        &fs::read(paths.mc().join("accounts.json")).context("elyLoginRequired")?,
    )?;
    list["accounts"]
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .filter(|a| a["type"] == "Ely" && a["msa-client-id"] == config.ely_client_id)
                .max_by_key(|a| a["active"] == true)
        })
        .and_then(|a| {
            Some((
                a["profile"]["name"].as_str()?.to_owned(),
                a["profile"]["id"].as_str()?.to_owned(),
            ))
        })
        .context("elyAccountMissing")
}
fn activate_ely_account(paths: &Paths, config: &AppConfig) -> Result<String> {
    let id = ely_account_profile(paths, config)?.1;
    let file = paths.mc().join("accounts.json");
    let mut list: Value = serde_json::from_slice(&fs::read(&file)?)?;
    let accounts = list["accounts"].as_array_mut().context("invalidAccounts")?;
    let mut changed = false;
    for account in accounts {
        let active = account["profile"]["id"] == id;
        if account["active"] != active {
            account["active"] = json!(active);
            changed = true;
        }
    }
    if changed {
        atomic_json(&file, &list)?;
    }
    Ok(id)
}
pub fn select_account(paths: &Paths, settings: &Settings, config: &AppConfig) -> Result<String> {
    if settings.auth_mode == "ely" {
        activate_ely_account(paths, config)
    } else {
        ensure_offline_account(paths, &settings.nick)
    }
}
pub fn ely_account(paths: &Paths, config: &AppConfig) -> Result<String> {
    Ok(ely_account_profile(paths, config)?.0)
}
pub fn start_ely_login(paths: &Paths, config: &AppConfig) -> Result<Child> {
    prepare_auth(paths, config)?;
    let binary = pinecone(paths)?;
    Command::new(&binary)
        .args([
            "--dir",
            paths.mc().to_str().context("invalidPath")?,
            "--laa-login",
            "ely",
        ])
        .current_dir(binary.parent().unwrap())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("loginStartFailed")
}
pub fn spawn_pinecone(paths: &Paths, args: &[String]) -> Result<()> {
    let binary = pinecone(paths)?;
    Command::new(&binary)
        .args(args)
        .current_dir(binary.parent().unwrap())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}
pub fn launch(
    paths: &Paths,
    pack: &Pack,
    settings: &Settings,
    config: &AppConfig,
    status: impl Fn(&str, u8, Option<(u64, u64)>),
) -> Result<()> {
    let java = java(paths, config, pack.java.unwrap_or(25), status)?;
    let profile_id = select_account(paths, settings, config)?;
    prepare_instance(paths, pack, &java, settings.memory_mb)?;
    prepare_pinecone(paths, &java, config)?;
    // Profile names can coincide across offline and Ely.by accounts.
    // Our PineconeMC fork resolves the exact account ID in both CLI and IPC launches.
    let mut args = vec![
        "--dir".into(),
        paths.mc().to_string_lossy().into_owned(),
        "--launch".into(),
        pack.instance_id.clone(),
        "--profile-id".into(),
        profile_id,
        "--quiet-launch".into(),
    ];
    if !pack.server.is_empty() {
        args.extend(["--server".into(), pack.server.clone()]);
    }
    spawn_pinecone(paths, &args)
}
pub fn open_pinecone(paths: &Paths, config: &AppConfig) -> Result<()> {
    prepare_auth(paths, config)?;
    let selected = settings(paths);
    if (selected.auth_mode == "offline" && valid_nick(&selected.nick))
        || (selected.auth_mode == "ely" && ely_account(paths, config).is_ok())
    {
        select_account(paths, &selected, config)?;
    }
    spawn_pinecone(
        paths,
        &[
            "--dir".into(),
            paths.mc().to_string_lossy().into_owned(),
            "--show-window".into(),
        ],
    )
}
pub fn atomic_json(path: &Path, value: &Value) -> Result<()> {
    fs::create_dir_all(path.parent().ok_or_else(|| anyhow!("invalidPath"))?)?;
    let tmp = path.with_extension("json.tmp");
    let mut file = File::create(&tmp)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    file.flush()?;
    file.sync_all()?;
    fs::rename(tmp, path)?;
    Ok(())
}
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinecone_migration_keeps_launcher_data_and_downloads() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let paths = Paths {
            root: dir.path().to_path_buf(),
            data: dir.path().join("data"),
        };
        fs::create_dir_all(paths.data.join("instances/GTNH"))?;
        fs::create_dir_all(paths.data.join("downloads"))?;
        fs::write(paths.data.join("instances/GTNH/instance.cfg"), b"game")?;
        fs::write(paths.data.join("accounts.json"), b"account")?;
        fs::write(paths.data.join("downloads/gtnh.zip"), b"download")?;
        fs::write(paths.data.join("launcher-settings.json"), b"settings")?;
        fs::write(paths.data.join("pack-state.json"), b"state")?;
        migrate_pinecone_data(&paths)?;
        migrate_pinecone_data(&paths)?;
        assert_eq!(
            fs::read(paths.mc().join("instances/GTNH/instance.cfg"))?,
            b"game"
        );
        assert_eq!(fs::read(paths.mc().join("accounts.json"))?, b"account");
        assert_eq!(
            fs::read(paths.data.join("downloads/gtnh.zip"))?,
            b"download"
        );
        assert_eq!(
            fs::read(paths.data.join("launcher-settings.json"))?,
            b"settings"
        );
        assert_eq!(fs::read(paths.data.join("pack-state.json"))?, b"state");
        assert!(!paths.data.join("accounts.json").exists());
        Ok(())
    }
    #[test]
    fn bundled_translation_survives_outdated_download() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let paths = Paths {
            root: dir.path().to_path_buf(),
            data: dir.path().join("data"),
        };
        fs::create_dir_all(paths.config_dir().join("i18n"))?;
        fs::write(
            paths.config_dir().join("i18n/ru.json"),
            r#"{"packs":"СБОРКИ"}"#,
        )?;
        assert_eq!(tr(&paths, "ru", "packEditor", &[]), "Редактор сборок ↗");
        Ok(())
    }

    #[test]
    fn preserve_paths_reject_traversal() {
        assert!(valid_preserve_path("saves/world"));
        assert!(valid_preserve_path("Мои карты"));
        for path in ["../outside", "/outside", "C:/outside", "a\\b", "a//b", ""] {
            assert!(!valid_preserve_path(path), "{path}");
        }
    }

    #[test]
    fn selects_account_by_id_when_nicknames_match() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let paths = Paths {
            root: dir.path().to_path_buf(),
            data: dir.path().join("data"),
        };
        fs::create_dir_all(paths.mc())?;
        fs::write(
            paths.mc().join("accounts.json"),
            serde_json::to_vec(&json!({
                "formatVersion": 3,
                "accounts": [
                    {"type":"Offline","profile":{"id":"offline-id","name":"SameNick"}},
                    {"type":"Ely","msa-client-id":"test-client","active":true,"profile":{"id":"ely-id","name":"SameNick"}}
                ]
            }))?,
        )?;
        let config: AppConfig = serde_json::from_value(json!({
            "catalogUrl":"https://example.com/catalog.json",
            "updatesManifest":"launcher-native.json",
            "elyClientId":"test-client",
            "discordUrl":"https://example.com",
            "javaApiUrl":"https://example.com/{major}",
            "translations":{}
        }))?;
        assert_eq!(ensure_offline_account(&paths, "SameNick")?, "offline-id");
        let accounts: Value = serde_json::from_slice(&fs::read(paths.mc().join("accounts.json"))?)?;
        assert_eq!(accounts["accounts"][0]["active"], true);
        assert_eq!(accounts["accounts"][1]["active"], false);
        assert_eq!(
            ely_account_profile(&paths, &config)?,
            ("SameNick".into(), "ely-id".into())
        );
        let selected = Settings {
            nick: "SameNick".into(),
            memory_mb: 6144,
            auth_mode: "ely".into(),
            language: "ru".into(),
        };
        assert_eq!(select_account(&paths, &selected, &config)?, "ely-id");
        let accounts: Value = serde_json::from_slice(&fs::read(paths.mc().join("accounts.json"))?)?;
        assert_eq!(accounts["accounts"][0]["active"], false);
        assert_eq!(accounts["accounts"][1]["active"], true);
        Ok(())
    }
}
