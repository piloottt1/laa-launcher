use crate::appearance;
use crate::logo;
use crate::theme;
use crate::{EditorAssetView, EditorLayerView, EditorTranslationView, EditorWindow};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

fn import_media(
    source: &std::path::Path,
    project_root: &std::path::Path,
    folder: &str,
) -> Result<String> {
    let ext = source
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !crate::media::supported(&format!("file.{ext}")) {
        bail!("Unsupported media format");
    }
    if fs::metadata(source)?.len() > crate::media::MAX_MEDIA_BYTES {
        bail!("Media file is too large");
    }
    if !crate::media::valid_video(source) {
        bail!("FFmpeg could not decode this video");
    }
    let folder = if folder.is_empty() { "media" } else { folder };
    if !valid_asset_path(folder) {
        bail!("Invalid media folder");
    }
    let media_dir = project_root.join("assets").join(folder);
    fs::create_dir_all(&media_dir)?;
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    let stem: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let stem = if stem.is_empty() { "clip" } else { &stem };
    let name = unique_file_name(&media_dir, stem, "mp4");
    let final_path = media_dir.join(&name);
    let partial = media_dir.join(format!("{name}.part"));
    let result = (|| -> Result<()> {
        let result = crate::media::ffmpeg_command()
            .args(["-nostdin", "-v", "error", "-y", "-i"])
            .arg(source)
            .args([
                "-map",
                "0:v:0",
                "-map",
                "0:a:0?",
                "-vf",
                "scale=960:540:force_original_aspect_ratio=decrease:force_divisible_by=2",
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                "23",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                "-movflags",
                "+faststart",
                "-f",
                "mp4",
            ])
            .arg(&partial)
            .output()?;
        if !result.status.success() {
            bail!(
                "Video conversion failed: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        fs::rename(&partial, &final_path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result?;
    Ok(format!("{folder}/{name}"))
}

#[cfg(target_os = "windows")]
fn round_editor_window(ui: &EditorWindow) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = ui.window().window_handle();
    let Ok(handle) = handle.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(hwnd: isize, attribute: u32, value: *const u32, size: u32) -> i32;
    }
    let round = 2u32;
    let no_border = 0xffff_fffeu32;
    unsafe {
        DwmSetWindowAttribute(
            handle.hwnd.get(),
            33,
            &round,
            std::mem::size_of_val(&round) as u32,
        );
        DwmSetWindowAttribute(
            handle.hwnd.get(),
            34,
            &no_border,
            std::mem::size_of_val(&no_border) as u32,
        );
    }
}

struct Project {
    root: PathBuf,
    profile: Value,
    ru: Value,
    en: Value,
    active_scene: usize,
    preview_seed: u64,
    base_assets: HashSet<String>,
    created_assets: HashSet<String>,
    imported_assets: HashSet<String>,
    deleted_assets: HashSet<String>,
    selected_assets: HashSet<String>,
    asset_folder: String,
    created_dirs: HashSet<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    profile: Value,
    ru: Value,
    en: Value,
    accent: String,
    java: String,
    server: String,
    card_id: String,
    imported_assets: HashSet<String>,
    deleted_assets: HashSet<String>,
    created_dirs: HashSet<String>,
}

impl Snapshot {
    fn capture(project: &Project, ui: &EditorWindow) -> Self {
        Self {
            profile: project.profile.clone(),
            ru: project.ru.clone(),
            en: project.en.clone(),
            accent: ui.get_accent_input().to_string(),
            java: ui.get_java_input().to_string(),
            server: ui.get_server_input().to_string(),
            card_id: ui.get_card_id().to_string(),
            imported_assets: project.imported_assets.clone(),
            deleted_assets: project.deleted_assets.clone(),
            created_dirs: project.created_dirs.clone(),
        }
    }
    fn dirty(&self, saved: &Self) -> bool {
        self.profile != saved.profile
            || self.ru != saved.ru
            || self.en != saved.en
            || self.accent != saved.accent
            || self.java != saved.java
            || self.server != saved.server
            || self.card_id != saved.card_id
            || self.imported_assets != saved.imported_assets
            || self.deleted_assets != saved.deleted_assets
            || self.created_dirs != saved.created_dirs
    }
    fn restore(&self, project: &mut Project, ui: &EditorWindow, draft: &Rc<RefCell<Vec<String>>>) {
        project.profile = self.profile.clone();
        project.ru = self.ru.clone();
        project.en = self.en.clone();
        project.imported_assets = self.imported_assets.clone();
        project.deleted_assets = self.deleted_assets.clone();
        project.created_dirs = self.created_dirs.clone();
        project.selected_assets.clear();
        ui.set_accent_input(self.accent.clone().into());
        ui.set_preview_accent(parse_color(&self.accent));
        ui.set_java_input(self.java.clone().into());
        ui.set_server_input(self.server.clone().into());
        ui.set_card_id(self.card_id.clone().into());
        ui.set_content_only(project.profile["contentOnly"].as_bool().unwrap_or(false));
        let theme = theme::data_dir()
            .map(|data| theme::load(&data))
            .unwrap_or_default();
        display_theme(ui, &theme);
        refresh(ui, project, ui.get_selected_layer(), draft);
    }
}

struct History {
    current: Snapshot,
    saved: Snapshot,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

impl History {
    fn new(current: Snapshot) -> Self {
        Self {
            saved: current.clone(),
            current,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }
    fn record(&mut self, next: Snapshot) {
        if self.current != next {
            self.undo.push(self.current.clone());
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
            self.current = next;
            self.redo.clear();
        }
    }
    fn undo(&mut self) -> Option<Snapshot> {
        let previous = self.undo.pop()?;
        self.redo
            .push(std::mem::replace(&mut self.current, previous.clone()));
        Some(previous)
    }
    fn redo(&mut self) -> Option<Snapshot> {
        let next = self.redo.pop()?;
        self.undo
            .push(std::mem::replace(&mut self.current, next.clone()));
        Some(next)
    }
}

#[derive(Clone, Copy)]
enum TransformMode {
    Move,
    Resize,
}

#[derive(Clone, Copy)]
struct Transform {
    index: usize,
    start: (f64, f64),
    rect: [f64; 4],
    mode: TransformMode,
}

impl Project {
    fn open(root: PathBuf) -> Result<Self> {
        let mut profile: Value = serde_json::from_slice(&fs::read(root.join("profile.json"))?)?;
        if profile["schema"] != 1 || !profile["appearance"]["scenes"][0]["layers"].is_array() {
            bail!("Invalid profile.json");
        }
        let mut repaired = false;
        for scene in profile["appearance"]["scenes"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            for layer in scene["layers"].as_array_mut().into_iter().flatten() {
                let mislabelled = matches!(layer["type"].as_str(), Some("video" | "gif"))
                    && layer["asset"]
                        .as_str()
                        .is_some_and(|asset| asset.to_ascii_lowercase().ends_with(".svg"));
                if mislabelled {
                    layer["type"] = json!("svg");
                    repaired = true;
                }
            }
        }
        if repaired {
            let source = root.join("profile.json");
            let backup = root.join("profile.before-video-import-fix.json");
            if !backup.exists() {
                fs::copy(&source, &backup)?;
            }
            let pending = root.join("profile.json.tmp");
            fs::write(&pending, serde_json::to_vec_pretty(&profile)?)?;
            fs::rename(pending, source)?;
        }
        let ru = serde_json::from_slice(&fs::read(root.join("lang/ru.json"))?)?;
        let en = serde_json::from_slice(&fs::read(root.join("lang/en.json"))?)?;
        let base_assets = asset_names(&root.join("assets"));
        let active_scene =
            appearance::home_scene_index(profile["appearance"]["scenes"].as_array().unwrap());
        Ok(Self {
            root,
            profile,
            ru,
            en,
            active_scene,
            preview_seed: 1,
            base_assets,
            created_assets: HashSet::new(),
            imported_assets: HashSet::new(),
            deleted_assets: HashSet::new(),
            selected_assets: HashSet::new(),
            asset_folder: String::new(),
            created_dirs: HashSet::new(),
        })
    }
    fn scenes(&self) -> &Vec<Value> {
        self.profile["appearance"]["scenes"].as_array().unwrap()
    }
    fn scenes_mut(&mut self) -> &mut Vec<Value> {
        self.profile["appearance"]["scenes"].as_array_mut().unwrap()
    }
    fn layers(&self) -> &Vec<Value> {
        self.profile["appearance"]["scenes"][self.active_scene]["layers"]
            .as_array()
            .unwrap()
    }
    fn layers_mut(&mut self) -> &mut Vec<Value> {
        self.profile["appearance"]["scenes"][self.active_scene]["layers"]
            .as_array_mut()
            .unwrap()
    }
    fn uses_translation(&self, key: &str) -> bool {
        let token = format!("{{text:{key}}}");
        self.scenes().iter().any(|scene| {
            scene["layers"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|layer| {
                    layer["source"]
                        .as_str()
                        .is_some_and(|source| source.contains(&token))
                        || layer["asset"].as_str().is_some_and(|asset| {
                            asset.ends_with(".svg")
                                && fs::read_to_string(self.root.join("assets").join(asset))
                                    .is_ok_and(|source| source.contains(&token))
                        })
                })
        })
    }
    fn save(&mut self) -> Result<()> {
        for scene in self.scenes_mut() {
            if let Some(scene) = scene.as_object_mut() {
                scene.remove("versions");
            }
        }
        if self
            .deleted_assets
            .iter()
            .any(|asset| self.uses_asset(asset))
        {
            bail!("Asset is still used by a layer or font");
        }
        for scene in self.scenes() {
            for layer in scene["layers"].as_array().into_iter().flatten() {
                if let (Some(asset), Some(source)) =
                    (layer["asset"].as_str(), layer["source"].as_str())
                {
                    if !asset.ends_with(".svg") || !valid_asset_path(asset) {
                        bail!("Invalid SVG asset path");
                    }
                    let path = self.root.join("assets").join(asset);
                    fs::create_dir_all(path.parent().unwrap())?;
                    fs::write(path, source)?;
                }
            }
        }
        for (path, value) in [
            (self.root.join("profile.json"), &self.profile),
            (self.root.join("lang/ru.json"), &self.ru),
            (self.root.join("lang/en.json"), &self.en),
        ] {
            let bytes = serde_json::to_vec_pretty(value)?;
            let temp = path.with_extension("json.tmp");
            fs::write(&temp, bytes)?;
            fs::rename(&temp, &path)?;
        }
        for asset in &self.created_assets {
            if !self.imported_assets.contains(asset) || self.deleted_assets.contains(asset) {
                remove_asset(&self.root, asset)?;
            }
        }
        for asset in &self.deleted_assets {
            remove_asset(&self.root, asset)?;
        }
        self.base_assets = asset_names(&self.root.join("assets"));
        self.created_assets.clear();
        self.imported_assets.clear();
        self.deleted_assets.clear();
        self.selected_assets.clear();
        self.created_dirs.clear();
        Ok(())
    }

    fn export_card(&self, destination: &std::path::Path) -> Result<()> {
        let directory = destination.parent().context("Missing output directory")?;
        let mut temp = tempfile::NamedTempFile::new_in(directory)?;
        let mut zip = zip::ZipWriter::new(&mut temp);
        let options = zip::write::SimpleFileOptions::default();
        let mut total = 0;
        let mut names = HashSet::new();
        let root = self.root.canonicalize()?;
        let mut add = |name: &str| -> Result<()> {
            let path = self.root.join(name);
            if !valid_asset_path(name)
                || !path.canonicalize()?.starts_with(&root)
                || !names.insert(name.to_ascii_lowercase())
                || names.len() > 5000
            {
                bail!("Invalid or duplicate archive entry");
            }
            let mut file = fs::File::open(path)?;
            total += file.metadata()?.len();
            if total > 256 * 1024 * 1024 {
                bail!("Card archive exceeds 256 MiB");
            }
            zip.start_file(name, options)?;
            std::io::copy(&mut file, &mut zip)?;
            Ok(())
        };
        for name in ["profile.json", "lang/ru.json", "lang/en.json"] {
            add(name)?;
        }
        let assets = self.root.join("assets");
        if assets.is_dir() {
            let mut pending = vec![assets];
            while let Some(directory) = pending.pop() {
                if !directory.canonicalize()?.starts_with(&root) {
                    bail!("Card assets must be inside the project");
                }
                for entry in fs::read_dir(directory)? {
                    let entry = entry?;
                    let path = entry.path();
                    let kind = entry.file_type()?;
                    if kind.is_symlink() {
                        bail!("Symbolic links are not supported in card archives");
                    }
                    if kind.is_dir() {
                        pending.push(path);
                    } else if kind.is_file() {
                        let name = path
                            .strip_prefix(&self.root)?
                            .to_string_lossy()
                            .replace('\\', "/");
                        add(&name)?;
                    }
                }
            }
        }
        zip.finish()?;
        if temp.as_file().metadata()?.len() > 256 * 1024 * 1024 {
            bail!("Card archive exceeds 256 MiB");
        }
        temp.persist(destination)?;
        Ok(())
    }

    fn discard_assets(&mut self) {
        for asset in &self.created_assets {
            let _ = remove_asset(&self.root, asset);
        }
        self.created_assets.clear();
        self.imported_assets.clear();
        self.deleted_assets.clear();
        for dir in &self.created_dirs {
            let _ = fs::remove_dir(self.root.join("assets").join(dir));
        }
        self.created_dirs.clear();
    }

    fn uses_asset(&self, asset: &str) -> bool {
        self.scenes().iter().any(|scene| {
            scene["layers"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|layer| layer["asset"] == asset)
        }) || self.profile["appearance"]["fonts"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|font| font["asset"] == asset)
    }
    fn rename_asset(&mut self, from: &str, name: &str) -> Result<String> {
        if !valid_asset_path(from) || !valid_asset_path(name) || name.contains('/') {
            bail!("Invalid asset name");
        }
        if std::path::Path::new(from).extension() != std::path::Path::new(name).extension() {
            bail!("Keep the original file extension");
        }
        let parent = from
            .rsplit_once('/')
            .map(|(folder, _)| folder)
            .unwrap_or("");
        let to = if parent.is_empty() {
            name.to_owned()
        } else {
            format!("{parent}/{name}")
        };
        self.transfer_assets(&[(from.to_owned(), to.clone())], true)?;
        Ok(to)
    }

    fn transfer_assets(&mut self, transfers: &[(String, String)], moving: bool) -> Result<()> {
        let base = self.root.join("assets");
        let mut targets = HashSet::new();
        let mut staged = Vec::<&str>::new();
        for (from, to) in transfers {
            if from == to && moving {
                continue;
            }
            if !valid_asset_path(from)
                || !valid_asset_path(to)
                || self.deleted_assets.contains(from)
                || self.deleted_assets.contains(to)
                || base.join(to).exists()
                || !targets.insert(to.to_lowercase())
            {
                bail!("{}", crate::i18n::message("asset_transfer_conflict"));
            }
            let source = base.join(from);
            let destination = base.join(to);
            if !fs::symlink_metadata(&source)?.file_type().is_file()
                || !source.canonicalize()?.starts_with(base.canonicalize()?)
                || !destination
                    .parent()
                    .unwrap()
                    .canonicalize()?
                    .starts_with(base.canonicalize()?)
            {
                bail!("Invalid asset path");
            }
        }
        for (from, to) in transfers {
            if from == to && moving {
                continue;
            }
            let result = (|| -> Result<()> {
                let destination = base.join(to);
                let mut temporary = tempfile::NamedTempFile::new_in(destination.parent().unwrap())?;
                std::io::copy(&mut fs::File::open(base.join(from))?, &mut temporary)?;
                temporary.persist_noclobber(destination)?;
                Ok(())
            })();
            if let Err(error) = result {
                for path in staged {
                    let _ = fs::remove_file(base.join(path));
                }
                return Err(error);
            }
            staged.push(to);
        }
        self.selected_assets.clear();
        for (from, to) in transfers {
            self.selected_assets.insert(to.clone());
            if from == to && moving {
                continue;
            }
            self.created_assets.insert(to.clone());
            self.imported_assets.insert(to.clone());
            if moving {
                self.deleted_assets.insert(from.clone());
                self.replace_asset_references(from, to);
            }
        }
        Ok(())
    }

    fn replace_asset_references(&mut self, from: &str, to: &str) {
        let base = self.root.join("assets");
        let old_token = format!("{{asset:{from}}}");
        let new_token = format!("{{asset:{to}}}");
        for scene in self.scenes_mut() {
            for layer in scene["layers"].as_array_mut().into_iter().flatten() {
                if layer["asset"] == from {
                    layer["asset"] = json!(to);
                }
                let svg = layer["source"].as_str().map(str::to_owned).or_else(|| {
                    let asset = layer["asset"].as_str()?;
                    if layer["type"] != "svg" || !valid_asset_path(asset) {
                        return None;
                    }
                    fs::read_to_string(base.join(asset)).ok()
                });
                if let Some(source) = svg.filter(|source| source.contains(&old_token)) {
                    layer["source"] = json!(source.replace(&old_token, &new_token));
                }
            }
        }
        for font in self.profile["appearance"]["fonts"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            if font["asset"] == from {
                font["asset"] = json!(to);
            }
        }
    }
}

fn valid_asset_path(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\\', ':'])
        && name
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != ".." && !part.ends_with('.'))
}

fn unique_file_name(dir: &std::path::Path, stem: &str, ext: &str) -> String {
    for index in 1.. {
        let name = if index == 1 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}-{index}.{ext}")
        };
        if !dir.join(&name).exists() {
            return name;
        }
    }
    unreachable!()
}

fn asset_names(root: &std::path::Path) -> HashSet<String> {
    let mut names = HashSet::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if path.is_file() {
                    if let Ok(relative) = path.strip_prefix(root) {
                        names.insert(relative.to_string_lossy().replace('\\', "/"));
                    }
                }
            }
        }
    }
    names
}

fn remove_asset(root: &std::path::Path, name: &str) -> Result<()> {
    if name.is_empty()
        || name
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        || name.contains('\\')
        || name.contains(':')
    {
        bail!("Invalid asset path");
    }
    let base = root.join("assets");
    let path = base.join(name);
    if path.is_file() {
        fs::remove_file(&path)?;
    }
    let mut parent = path.parent();
    while let Some(dir) = parent {
        if dir == base {
            break;
        }
        if fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none()) {
            fs::remove_dir(dir)?;
        } else {
            break;
        }
        parent = dir.parent();
    }
    Ok(())
}

pub(crate) fn parse_color(s: &str) -> slint::Color {
    if s.len() == 7 && s.starts_with('#') {
        if let Some(bytes) = (1..7)
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
            .collect::<Option<Vec<_>>>()
        {
            return slint::Color::from_rgb_u8(bytes[0], bytes[1], bytes[2]);
        }
    }
    slint::Color::from_rgb_u8(255, 255, 255)
}
fn color_hsv(color: slint::Color) -> (f32, f32, f32) {
    let (r, g, b) = (
        color.red() as f32 / 255.0,
        color.green() as f32 / 255.0,
        color.blue() as f32 / 255.0,
    );
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    (h, if max == 0.0 { 0.0 } else { d / max }, max)
}
fn color_from_hsv(h: f32, s: f32, v: f32) -> slint::Color {
    let h = h.clamp(0.0, 1.0) * 6.0;
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h % 2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    slint::Color::from_rgb_u8(
        ((r + m) * 255.0).round() as u8,
        ((g + m) * 255.0).round() as u8,
        ((b + m) * 255.0).round() as u8,
    )
}
fn set_picker(ui: &EditorWindow, color: slint::Color) {
    let (h, s, v) = color_hsv(color);
    ui.set_picker_hue(h);
    ui.set_picker_saturation(s);
    ui.set_picker_value(v);
    ui.set_picker_base(color_from_hsv(h, 1.0, 1.0));
    ui.set_color_preview(color);
    ui.set_color_draft(
        format!(
            "#{:02X}{:02X}{:02X}",
            color.red(),
            color.green(),
            color.blue()
        )
        .into(),
    );
}

fn display_theme(ui: &EditorWindow, selected: &theme::Theme) {
    let color = if selected.ignore_pack_color {
        parse_color(&selected.accent_color)
    } else {
        let pack_color = parse_color(&ui.get_accent_input());
        if pack_color == slint::Color::from_rgb_u8(0, 191, 19) {
            slint::Color::from_rgb_u8(11, 114, 41)
        } else {
            pack_color
        }
    };
    ui.set_theme_accent(color);
    ui.set_themed_icon(logo::icon(
        color,
        color == slint::Color::from_rgb_u8(11, 114, 41),
    ));
}

fn refresh_preview(ui: &EditorWindow, project: &Project) {
    let views = project
        .layers()
        .iter()
        .map(|layer| {
            let rect = layer["rect"].as_array();
            let num = |i| {
                rect.and_then(|r| r.get(i))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32
            };
            let kind = layer["type"].as_str().unwrap_or("svg");
            let values = std::collections::HashMap::from([
                ("version", "…".to_owned()),
                (
                    "server",
                    project.profile["server"].as_str().unwrap_or("").to_owned(),
                ),
                ("java", project.profile["java"].to_string()),
                ("javaPath", "C:/Java/bin/java.exe".to_owned()),
                ("memoryGb", "6".to_owned()),
            ]);
            let translations = (if ui.get_preview_language() == "en" {
                &project.en
            } else {
                &project.ru
            })
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .filter_map(|(key, value)| {
                        value.as_str().map(|value| (key.clone(), value.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default();
            let image_asset = layer["asset"].as_str();
            let video_key = image_asset
                .map(|p| format!("{}:{p}", project.root.display()))
                .unwrap_or_default();
            let player = kind == "video" && layer["player"].as_bool().unwrap_or(false);
            let image = if kind == "svg" {
                let source = layer["source"].as_str().map(str::to_owned).or_else(|| {
                    image_asset
                        .filter(|p| !p.contains("..") && !p.contains('\\') && !p.starts_with('/'))
                        .and_then(|p| fs::read_to_string(project.root.join("assets").join(p)).ok())
                });
                source.and_then(|source| {
                    appearance::load_svg(
                        &source,
                        &project.root.join("assets"),
                        ui.get_preview_accent(),
                        appearance::soft_color(ui.get_preview_accent()),
                        &translations,
                        &values,
                        &project.profile["appearance"]["splashWeights"],
                        project.preview_seed,
                    )
                })
            } else if matches!(kind, "gif" | "video") {
                image_asset
                    .filter(|p| {
                        crate::media::supported(p)
                            && !p.contains("..")
                            && !p.contains('\\')
                            && !p.starts_with('/')
                    })
                    .and_then(|p| {
                        crate::media::frame(
                            &video_key,
                            || {
                                Some(crate::media::MediaSource::File(
                                    project.root.join("assets").join(p),
                                ))
                            },
                            !player,
                            player,
                        )
                    })
            } else {
                image_asset
                    .filter(|p| !p.contains("..") && !p.contains('\\') && !p.starts_with('/'))
                    .and_then(|p| {
                        slint::Image::load_from_path(&project.root.join("assets").join(p)).ok()
                    })
            }
            .unwrap_or_default();
            EditorLayerView {
                id: layer["id"].as_str().unwrap_or("").into(),
                kind: kind.into(),
                picture: image,
                x: num(0),
                y: num(1),
                w: num(2),
                h: num(3),
                opacity: layer["opacity"].as_f64().unwrap_or(1.0) as f32,
                video_key: video_key.clone().into(),
                player,
                paused: crate::media::state(&video_key).0,
                muted: crate::media::state(&video_key).1,
                position: crate::media::timeline(&video_key).0,
                duration: crate::media::timeline(&video_key).1,
            }
        })
        .collect::<Vec<_>>();
    ui.set_layers(ModelRc::new(VecModel::from(views)));
}

fn refresh_video_frames(ui: &EditorWindow, project: &Project) {
    let model = ui.get_layers();
    for (index, layer) in project.layers().iter().enumerate() {
        if !matches!(layer["type"].as_str(), Some("video" | "gif")) {
            continue;
        }
        let Some(asset) = layer["asset"]
            .as_str()
            .filter(|p| crate::media::supported(p))
        else {
            continue;
        };
        let key = format!("{}:{asset}", project.root.display());
        let player = layer["type"] == "video" && layer["player"].as_bool().unwrap_or(false);
        let Some(image) = crate::media::frame(
            &key,
            || {
                Some(crate::media::MediaSource::File(
                    project.root.join("assets").join(asset),
                ))
            },
            !player,
            player,
        ) else {
            continue;
        };
        let Some(mut view) = model.row_data(index) else {
            continue;
        };
        view.picture = image;
        view.player = player;
        view.video_key = key.clone().into();
        (view.paused, view.muted) = crate::media::state(&key);
        (view.position, view.duration) = crate::media::timeline(&key);
        model.set_row_data(index, view);
    }
}

// Only format the visible field. Keep full precision in the draft and saved SVG layout.
fn display_number(value: &str) -> String {
    value
        .parse::<f64>()
        .map(|n| format!("{n:.4}"))
        .unwrap_or_default()
}

#[test]
fn aligned_properties() {
    assert_eq!(display_number("0.42710745429992675"), "0.4271");
    assert_eq!(display_number("0.1"), "0.1000");
    assert_eq!(display_number("1"), "1.0000");
}

fn refresh_layer_fields(
    ui: &EditorWindow,
    project: &Project,
    selected: i32,
    draft: &Rc<RefCell<Vec<String>>>,
) {
    let selected = selected.clamp(-1, project.layers().len() as i32 - 1);
    ui.set_selected_layer(selected);
    let fields = if let Some(layer) = project.layers().get(selected as usize) {
        let rect = layer["rect"].as_array();
        let coordinate = |i| {
            rect.and_then(|v| v.get(i))
                .map(Value::to_string)
                .unwrap_or_default()
        };
        let source = layer["source"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| {
                layer["asset"]
                    .as_str()
                    .filter(|p| p.ends_with(".svg"))
                    .and_then(|p| fs::read_to_string(project.root.join("assets").join(p)).ok())
            })
            .unwrap_or_default();
        vec![
            layer["id"].as_str().unwrap_or("").to_owned(),
            layer["type"].as_str().unwrap_or("").to_owned(),
            layer["asset"].as_str().unwrap_or("").to_owned(),
            coordinate(0),
            coordinate(1),
            coordinate(2),
            coordinate(3),
            layer["opacity"].as_f64().unwrap_or(1.0).to_string(),
            source,
        ]
    } else {
        vec![String::new(); 9]
    };
    ui.set_field_id(fields[0].clone().into());
    ui.set_field_type(fields[1].clone().into());
    ui.set_field_asset(fields[2].clone().into());
    ui.set_field_x(display_number(&fields[3]).into());
    ui.set_field_y(display_number(&fields[4]).into());
    ui.set_field_w(display_number(&fields[5]).into());
    ui.set_field_h(display_number(&fields[6]).into());
    ui.set_field_opacity(display_number(&fields[7]).into());
    ui.set_field_svg_source(fields[8].clone().into());
    ui.set_field_player(
        project
            .layers()
            .get(selected as usize)
            .and_then(|layer| layer["player"].as_bool())
            .unwrap_or(false),
    );
    *draft.borrow_mut() = fields;
}

fn refresh(ui: &EditorWindow, project: &Project, selected: i32, draft: &Rc<RefCell<Vec<String>>>) {
    refresh_assets(ui, project);
    refresh_translations(ui, project, ui.get_selected_translation());
    refresh_preview(ui, project);
    refresh_layer_fields(ui, project, selected, draft);
}

fn translation_keys(project: &Project) -> Vec<String> {
    let mut keys = project
        .ru
        .as_object()
        .map(|m| m.keys().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    keys.sort();
    keys
}

fn set_splash_fields(ui: &EditorWindow, project: &Project, key: &str) {
    ui.set_splash_selected(key.starts_with("splash") && key.len() > "splash".len());
    ui.set_splash_weight(
        crate::template::splash_weight(&project.profile["appearance"]["splashWeights"], key)
            .to_string()
            .into(),
    );
    ui.set_splash_weight_invalid(false);
}

fn refresh_translations(ui: &EditorWindow, project: &Project, selected: i32) {
    let keys = translation_keys(project);
    let entries = keys
        .iter()
        .map(|key| EditorTranslationView {
            key: key.as_str().into(),
            ru: project.ru[key].as_str().unwrap_or("").into(),
            en: project.en[key].as_str().unwrap_or("").into(),
        })
        .collect::<Vec<_>>();
    ui.set_translations(ModelRc::new(VecModel::from(entries)));
    let selected = selected.clamp(-1, keys.len() as i32 - 1);
    ui.set_selected_translation(selected);
    if let Some(key) = keys.get(selected as usize) {
        ui.set_translation_key(key.as_str().into());
        set_splash_fields(ui, project, key);
        ui.set_translation_ru(project.ru[key].as_str().unwrap_or("").into());
        ui.set_translation_en(project.en[key].as_str().unwrap_or("").into());
    } else {
        ui.set_translation_key("".into());
        ui.set_splash_selected(false);
        ui.set_translation_ru("".into());
        ui.set_translation_en("".into());
    }
}

fn refresh_assets(ui: &EditorWindow, project: &Project) {
    let root = project.root.join("assets");
    let mut views = Vec::new();
    let dir = root.join(&project.asset_folder);
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Ok(meta) = entry.metadata() {
                let label = path
                    .strip_prefix(&root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                if !meta.is_dir()
                    && (project.deleted_assets.contains(&label)
                        || (!project.base_assets.contains(&label)
                            && !project.imported_assets.contains(&label)
                            && !project.uses_asset(&label)))
                {
                    continue;
                }
                views.push(EditorAssetView {
                    path: label.clone().into(),
                    folder: meta.is_dir(),
                    size: if meta.is_dir() {
                        String::new()
                    } else {
                        format!(
                            "{} {}",
                            (meta.len() + 1023) / 1024,
                            crate::i18n::message("kilobytes")
                        )
                    }
                    .into(),
                    subtitle: "".into(),
                    selected: project.selected_assets.contains(&label),
                });
            }
        }
    }
    views.sort_by(|a, b| b.folder.cmp(&a.folder).then(a.path.cmp(&b.path)));
    if project.asset_folder.is_empty() {
        for name in ["Unbounded", "Manrope"] {
            views.insert(
                0,
                EditorAssetView {
                    path: name.into(),
                    folder: false,
                    size: "".into(),
                    subtitle: crate::i18n::message("built_in").into(),
                    selected: false,
                },
            );
        }
    }
    ui.set_assets(ModelRc::new(VecModel::from(views)));
    ui.set_selected_assets_count(project.selected_assets.len() as i32);
    ui.set_current_asset_folder(if project.asset_folder.is_empty() {
        "assets/".into()
    } else {
        format!("assets/{}/", project.asset_folder).into()
    });
}

fn apply(project: &mut Project, selected: usize, fields: &[String]) -> Result<()> {
    if fields.len() != 9 {
        bail!("Missing fields");
    }
    let id = fields[0].trim();
    let kind = fields[1].trim();
    if id.is_empty()
        || id.contains("..")
        || id.contains(['/', '\\', ':'])
        || project
            .layers()
            .iter()
            .enumerate()
            .any(|(i, l)| i != selected && l["id"] == id)
    {
        bail!("Layer ID must be unique");
    }
    if !matches!(kind, "svg" | "gif" | "video") {
        bail!("Unknown layer type");
    }
    let mut rect = Vec::new();
    for field in &fields[3..7] {
        let n = field.parse::<f64>()?;
        if !n.is_finite() || !(0.0..=1.0).contains(&n) {
            bail!("Coordinates must be between 0 and 1");
        }
        rect.push(n);
    }
    let opacity = fields[7].parse::<f64>()?;
    if !(0.0..=1.0).contains(&opacity) {
        bail!("Opacity out of range");
    }
    if !fields[2].is_empty()
        && (fields[2].contains("..") || fields[2].contains('\\') || fields[2].starts_with('/'))
    {
        bail!("Invalid asset path");
    }
    if kind == "svg" && !fields[2].is_empty() && !fields[2].to_ascii_lowercase().ends_with(".svg") {
        bail!("SVG layer needs an .svg asset");
    }
    if kind == "svg" && fields[8].len() > 256 * 1024 {
        bail!("SVG source is too large");
    }
    let previous_id = project
        .layers()
        .get(selected)
        .and_then(|layer| layer["id"].as_str())
        .unwrap_or("")
        .to_owned();
    let previous_asset = project
        .layers()
        .get(selected)
        .and_then(|layer| layer["asset"].as_str())
        .unwrap_or("")
        .to_owned();
    let generated_asset =
        if kind == "svg" && fields[2] == format!("{previous_id}.svg") && id != previous_id {
            Some(unique_asset_name(project, id, Some(selected)))
        } else {
            None
        };
    if let Some(asset) = &generated_asset {
        let from = project.root.join("assets").join(&previous_asset);
        if from.is_file() {
            fs::rename(from, project.root.join("assets").join(asset))?;
        }
    }
    let layer = project
        .layers_mut()
        .get_mut(selected)
        .context("No layer selected")?;
    layer["id"] = json!(id);
    layer["type"] = json!(kind);
    layer["rect"] = json!(rect);
    layer["opacity"] = json!(opacity);
    if let Some(asset) = generated_asset {
        layer["asset"] = json!(asset);
    } else if !fields[2].is_empty() {
        layer["asset"] = json!(fields[2]);
    } else if !previous_asset.is_empty() {
        layer.as_object_mut().unwrap().remove("asset");
    }
    if kind == "svg" && !fields[8].is_empty() {
        layer["source"] = json!(fields[8]);
    } else if kind == "svg" {
        layer.as_object_mut().unwrap().remove("source");
    }
    Ok(())
}

fn unique_asset_name(project: &Project, stem: &str, except: Option<usize>) -> String {
    for index in 1.. {
        let name = if index == 1 {
            format!("{stem}.svg")
        } else {
            format!("{stem}-{index}.svg")
        };
        if !project.root.join("assets").join(&name).exists()
            && !project
                .layers()
                .iter()
                .enumerate()
                .any(|(i, layer)| Some(i) != except && layer["asset"] == name)
        {
            return name;
        }
    }
    unreachable!()
}

pub fn run(root: PathBuf) -> Result<()> {
    let project = Rc::new(RefCell::new(Project::open(root)?));
    let draft = Rc::new(RefCell::new(Vec::new()));
    let invalid_draft = Rc::new(Cell::new(false));
    let transform: Rc<RefCell<Option<Transform>>> = Rc::new(RefCell::new(None));
    let media_rx: Rc<RefCell<Option<mpsc::Receiver<Result<String>>>>> = Rc::new(RefCell::new(None));
    let pending_imports = Rc::new(RefCell::new(VecDeque::<PathBuf>::new()));
    let ui = EditorWindow::new()?;
    ui.on_preview_video_seek(|key, fraction| crate::media::seek(key.as_str(), fraction));
    if let Some(data) = theme::data_dir() {
        crate::i18n::refresh_async(&data);
        ui.global::<crate::I18n>()
            .on_translate(crate::i18n::translator(&data));
    }
    ui.set_status(
        crate::i18n::message("project_status")
            .replace("{path}", &project.borrow().root.display().to_string())
            .into(),
    );
    {
        let weak = ui.as_weak();
        ui.on_copy_value(move |value| {
            if let Some(ui) = weak.upgrade() {
                match arboard::Clipboard::new()
                    .and_then(|mut clipboard| clipboard.set_text(value.to_string()))
                {
                    Ok(()) => ui.set_status(crate::i18n::message("copied").into()),
                    Err(error) => ui.set_status(
                        crate::i18n::message("copy_failed")
                            .replace("{error}", &error.to_string())
                            .into(),
                    ),
                }
            }
        });
    }
    for font in project.borrow().profile["appearance"]["fonts"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if let Some(asset) = font["asset"]
            .as_str()
            .filter(|p| !p.contains("..") && !p.contains('\\') && !p.starts_with('/'))
        {
            if let Ok(bytes) = fs::read(project.borrow().root.join("assets").join(asset)) {
                let mut collection = slint::fontique_012::shared_collection();
                collection.register_fonts(
                    slint::fontique_012::fontique::Blob::new(std::sync::Arc::new(bytes)),
                    None,
                );
            }
        }
    }
    ui.set_project_name(
        project.borrow().profile["packId"]
            .as_str()
            .unwrap_or("pack")
            .into(),
    );
    ui.set_accent_input(
        project.borrow().profile["accentColor"]
            .as_str()
            .unwrap_or("#00bf13")
            .into(),
    );
    ui.set_preview_accent(parse_color(
        project.borrow().profile["accentColor"]
            .as_str()
            .unwrap_or("#00bf13"),
    ));
    ui.set_preview_language(
        if theme::data_dir().is_some_and(|data| crate::i18n::language(&data) == "en") {
            "en".into()
        } else {
            "ru".into()
        },
    );
    let launcher_theme = theme::data_dir()
        .map(|data| theme::load(&data))
        .unwrap_or_default();
    display_theme(&ui, &launcher_theme);
    ui.set_java_input(project.borrow().profile["java"].to_string().into());
    ui.set_card_id(
        project.borrow().profile["packId"]
            .as_str()
            .unwrap_or("")
            .into(),
    );
    ui.set_content_only(
        project.borrow().profile["contentOnly"]
            .as_bool()
            .unwrap_or(false),
    );
    ui.set_server_input(
        project.borrow().profile["server"]
            .as_str()
            .unwrap_or("")
            .into(),
    );
    refresh(&ui, &project.borrow(), 0, &draft);
    {
        let project = project.clone();
        let weak = ui.as_weak();
        ui.on_preview_changed(move || {
            if let Some(ui) = weak.upgrade() {
                refresh_preview(&ui, &project.borrow());
            }
        });
    }
    {
        let project = project.clone();
        let weak = ui.as_weak();
        ui.on_preview_video_control(move |key, action| {
            let key = key.as_str();
            match action {
                0 => crate::media::pause(key, !crate::media::state(key).0),
                1 => crate::media::muted(key, !crate::media::state(key).1),
                2 => crate::media::restart(key),
                _ => return,
            }
            if let Some(ui) = weak.upgrade() {
                refresh_video_frames(&ui, &project.borrow());
            }
        });
    }
    {
        let project = project.clone();
        let weak = ui.as_weak();
        ui.on_refresh_preview(move || {
            if let Some(ui) = weak.upgrade() {
                let mut project = project.borrow_mut();
                project.preview_seed = project.preview_seed.wrapping_add(1);
                refresh_preview(&ui, &project);
            }
        });
    }
    {
        let project = project.clone();
        let draft = draft.clone();
        let weak = ui.as_weak();
        ui.on_choose_asset(move |index| {
            let Some(ui) = weak.upgrade() else { return };
            let Some(asset) = ui.get_assets().row_data(index as usize) else {
                return;
            };
            if asset.folder {
                let mut project = project.borrow_mut();
                project.asset_folder = asset.path.to_string();
                project.selected_assets.clear();
                refresh_assets(&ui, &project);
                return;
            }
            let lower = asset.path.to_ascii_lowercase();
            if !lower.ends_with(".svg") && !crate::media::supported(&lower) {
                ui.set_status(crate::i18n::message("choose_svg_asset").into());
                return;
            }
            if asset.subtitle.as_str() != "" {
                return;
            }
            let selected = ui.get_selected_layer();
            if selected < 0 {
                return;
            }
            if let Some(slot) = draft.borrow_mut().get_mut(2) {
                *slot = asset.path.to_string();
            }
            let kind = if lower.ends_with(".svg") {
                "svg"
            } else {
                "video"
            };
            if let Some(slot) = draft.borrow_mut().get_mut(1) {
                *slot = kind.into();
            }
            ui.set_field_type(kind.into());
            if kind == "svg" {
                if let Some(slot) = draft.borrow_mut().get_mut(8) {
                    slot.clear();
                }
                ui.set_field_svg_source("".into());
            }
            ui.set_field_asset(asset.path);
            if apply(
                &mut project.borrow_mut(),
                selected as usize,
                &draft.borrow(),
            )
            .is_ok()
            {
                refresh_preview(&ui, &project.borrow());
            }
        });
    }
    {
        let project = project.clone();
        let weak = ui.as_weak();
        ui.on_toggle_asset_selection(move |index| {
            let Some(ui) = weak.upgrade() else { return };
            let Some(asset) = ui.get_assets().row_data(index as usize) else {
                return;
            };
            if !asset.subtitle.is_empty() {
                return;
            }
            if asset.folder {
                let mut project = project.borrow_mut();
                project.asset_folder = asset.path.to_string();
                project.selected_assets.clear();
                refresh_assets(&ui, &project);
                return;
            }
            let name = asset.path.to_string();
            let mut project = project.borrow_mut();
            if !project.selected_assets.insert(name.clone()) {
                project.selected_assets.remove(&name);
            }
            refresh_assets(&ui, &project);
        });
    }
    {
        let project = project.clone();
        let weak = ui.as_weak();
        ui.on_select_asset_folder(move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut project = project.borrow_mut();
            project.asset_folder = project
                .asset_folder
                .rsplit_once('/')
                .map(|(parent, _)| parent.to_owned())
                .unwrap_or_default();
            project.selected_assets.clear();
            refresh_assets(&ui, &project);
        });
    }
    {
        let project = project.clone();
        let weak = ui.as_weak();
        ui.on_create_asset_folder(move |name| {
            let Some(ui) = weak.upgrade() else { return };
            let name = name.trim();
            if !valid_asset_path(name) || name.contains('/') {
                ui.set_status(crate::i18n::message("invalid_asset_name").into());
                return;
            }
            let mut project = project.borrow_mut();
            let relative = if project.asset_folder.is_empty() {
                name.to_owned()
            } else {
                format!("{}/{name}", project.asset_folder)
            };
            let path = project.root.join("assets").join(&relative);
            match fs::create_dir(&path) {
                Ok(()) => {
                    project.created_dirs.insert(relative);
                    refresh_assets(&ui, &project);
                    ui.set_asset_folder_open(false);
                }
                Err(error) => ui.set_status(error.to_string().into()),
            }
        });
    }
    {
        let project = project.clone();
        let weak = ui.as_weak();
        ui.on_start_rename_asset(move || {
            let Some(ui) = weak.upgrade() else { return };
            let project = project.borrow();
            if project.selected_assets.len() != 1 {
                return;
            }
            let name = project.selected_assets.iter().next().unwrap();
            ui.set_asset_name_draft(name.rsplit('/').next().unwrap_or(name).into());
            ui.set_asset_rename_open(true);
        });
    }
    {
        let project = project.clone();
        let draft = draft.clone();
        let weak = ui.as_weak();
        ui.on_rename_asset(move |name| {
            let Some(ui) = weak.upgrade() else { return };
            let mut project = project.borrow_mut();
            let Some(from) = project
                .selected_assets
                .iter()
                .next()
                .cloned()
                .filter(|_| project.selected_assets.len() == 1)
            else {
                return;
            };
            match project.rename_asset(&from, name.trim()) {
                Ok(_) => {
                    refresh(&ui, &project, ui.get_selected_layer(), &draft);
                    ui.set_asset_rename_open(false);
                }
                Err(error) => ui.set_status(error.to_string().into()),
            }
        });
    }
    {
        let project = project.clone();
        let weak = ui.as_weak();
        ui.on_confirm_delete_asset(move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut project = project.borrow_mut();
            if project
                .selected_assets
                .iter()
                .any(|name| project.uses_asset(name))
            {
                ui.set_status(crate::i18n::message("asset_in_use").into());
                return;
            }
            for name in std::mem::take(&mut project.selected_assets) {
                if project.base_assets.contains(&name) || project.imported_assets.contains(&name) {
                    project.deleted_assets.insert(name);
                }
            }
            refresh_assets(&ui, &project);
            ui.set_status(crate::i18n::message("asset_delete_pending").into());
        });
    }
    {
        let clipboard = Rc::new(RefCell::new((Vec::<String>::new(), false)));
        let project_for_clipboard = project.clone();
        let weak = ui.as_weak();
        let selected = clipboard.clone();
        ui.on_copy_assets(move |moving| {
            let Some(ui) = weak.upgrade() else { return };
            let files = &project_for_clipboard.borrow().selected_assets;
            if files.is_empty() {
                return;
            }
            *selected.borrow_mut() = (files.iter().cloned().collect(), moving);
            ui.set_asset_clipboard_ready(true);
            ui.set_status(crate::i18n::message("asset_choose_destination").into());
        });
        let project = project.clone();
        let draft = draft.clone();
        let weak = ui.as_weak();
        ui.on_paste_assets(move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut project = project.borrow_mut();
            let mut clipboard = clipboard.borrow_mut();
            let (files, moving) = &*clipboard;
            let transfers = files
                .iter()
                .map(|from| {
                    let name = from.rsplit('/').next().unwrap_or(from);
                    let to = if project.asset_folder.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{}/{name}", project.asset_folder)
                    };
                    (from.clone(), to)
                })
                .collect::<Vec<_>>();
            match project.transfer_assets(&transfers, *moving) {
                Ok(()) => {
                    if *moving {
                        clipboard.0.clear();
                        ui.set_asset_clipboard_ready(false);
                    }
                    refresh(&ui, &project, ui.get_selected_layer(), &draft);
                    ui.set_status(crate::i18n::message("asset_transfer_done").into());
                }
                Err(error) => ui.set_status(error.to_string().into()),
            }
        });
    }
    let history = Rc::new(RefCell::new(History::new(Snapshot::capture(
        &project.borrow(),
        &ui,
    ))));
    {
        let project = project.clone();
        let weak = ui.as_weak();
        ui.on_apply_splash_weight(move |value| {
            let Some(ui) = weak.upgrade() else { return };
            let mut project = project.borrow_mut();
            let keys = translation_keys(&project);
            let Some(key) = keys.get(ui.get_selected_translation() as usize) else {
                return;
            };
            let Some(weight) = value
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|weight| (1..=crate::template::MAX_SPLASH_WEIGHT).contains(weight))
            else {
                ui.set_splash_weight_invalid(true);
                return;
            };
            let weights = &mut project.profile["appearance"]["splashWeights"];
            if !weights.is_object() {
                *weights = json!({});
            }
            weights[key] = json!(weight);
            set_splash_fields(&ui, &project, key);
            refresh_preview(&ui, &project);
        });
    }
    {
        let project = project.clone();
        let weak = ui.as_weak();
        ui.on_select_translation(move |index| {
            if let Some(ui) = weak.upgrade() {
                refresh_translations(&ui, &project.borrow(), index);
            }
        });
    }
    {
        let project = project.clone();
        let weak = ui.as_weak();
        ui.on_add_translation(move |splash| {
            if let Some(ui) = weak.upgrade() {
                let mut project = project.borrow_mut();
                let prefix = if splash { "splash" } else { "key" };
                let mut index = 1;
                while project.ru.get(format!("{prefix}{index}")).is_some() {
                    index += 1;
                }
                let key = format!("{prefix}{index}");
                project.ru[&key] = json!("");
                project.en[&key] = json!("");
                let selected = translation_keys(&project)
                    .iter()
                    .position(|k| k == &key)
                    .unwrap_or(0);
                refresh_translations(&ui, &project, selected as i32);
                ui.set_status(crate::i18n::message("key_added").into());
            }
        });
    }
    {
        let project = project.clone();
        let weak = ui.as_weak();
        ui.on_delete_translation(move || {
            if let Some(ui) = weak.upgrade() {
                let mut project = project.borrow_mut();
                if let Some(key) =
                    translation_keys(&project).get(ui.get_selected_translation() as usize)
                {
                    if project.uses_translation(key) || project.profile["nameKey"] == key.as_str() {
                        ui.set_status(crate::i18n::message("key_in_use").into());
                        return;
                    }
                    project.ru.as_object_mut().unwrap().remove(key);
                    project.en.as_object_mut().unwrap().remove(key);
                    if let Some(weights) =
                        project.profile["appearance"]["splashWeights"].as_object_mut()
                    {
                        weights.remove(key);
                    }
                    refresh_translations(&ui, &project, -1);
                }
            }
        });
    }
    {
        let project = project.clone();
        let weak = ui.as_weak();
        ui.on_translation_edited(move |field, value| {
            if let Some(ui) = weak.upgrade() {
                let mut project = project.borrow_mut();
                let Some(old) = translation_keys(&project)
                    .get(ui.get_selected_translation() as usize)
                    .cloned()
                else {
                    return;
                };
                if field == 1 || field == 2 {
                    if field == 1 {
                        project.ru[&old] = json!(value.as_str());
                    } else {
                        project.en[&old] = json!(value.as_str());
                    }
                    refresh_preview(&ui, &project);
                    return;
                }
                let key = value.trim();
                if key.is_empty()
                    || key.contains('{')
                    || key.contains('}')
                    || key.chars().any(char::is_whitespace)
                {
                    ui.set_status(crate::i18n::message("invalid_key").into());
                    return;
                }
                if key != old && project.ru.get(key).is_some() {
                    ui.set_status(crate::i18n::message("key_exists").into());
                    return;
                }
                if key == old {
                    return;
                }
                if project.uses_translation(&old) {
                    ui.set_status(crate::i18n::message("key_in_use").into());
                    return;
                }
                let ru = project
                    .ru
                    .as_object_mut()
                    .unwrap()
                    .remove(&old)
                    .unwrap_or(json!(""));
                let en = project
                    .en
                    .as_object_mut()
                    .unwrap()
                    .remove(&old)
                    .unwrap_or(json!(""));
                project.ru[key] = ru;
                project.en[key] = en;
                if let Some(weights) =
                    project.profile["appearance"]["splashWeights"].as_object_mut()
                {
                    if let Some(weight) = weights.remove(&old) {
                        weights.insert(key.to_owned(), weight);
                    }
                }
                set_splash_fields(&ui, &project, key);
                if project.profile["nameKey"] == old {
                    project.profile["nameKey"] = json!(key);
                }
                let selected = translation_keys(&project)
                    .iter()
                    .position(|k| k == key)
                    .unwrap_or(0);
                let entries = translation_keys(&project)
                    .iter()
                    .map(|key| EditorTranslationView {
                        key: key.as_str().into(),
                        ru: project.ru[key].as_str().unwrap_or("").into(),
                        en: project.en[key].as_str().unwrap_or("").into(),
                    })
                    .collect::<Vec<_>>();
                ui.set_translations(ModelRc::new(VecModel::from(entries)));
                ui.set_selected_translation(selected as i32);
                refresh_preview(&ui, &project);
            }
        });
    }
    {
        let project = project.clone();
        let weak = ui.as_weak();
        ui.on_accent_edited(move |value| {
            if value.len() == 7
                && value.starts_with('#')
                && value[1..].bytes().all(|c| c.is_ascii_hexdigit())
            {
                if let Some(ui) = weak.upgrade() {
                    ui.set_preview_accent(parse_color(&value));
                    let selected = theme::data_dir()
                        .map(|data| theme::load(&data))
                        .unwrap_or_default();
                    display_theme(&ui, &selected);
                    refresh_preview(&ui, &project.borrow());
                }
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_open_color_picker(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_picker_target_preview(false);
                set_picker(&ui, parse_color(&ui.get_accent_input()));
                ui.set_color_picker_open(true);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_open_preview_color_picker(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_picker_target_preview(true);
                set_picker(&ui, ui.get_preview_accent());
                ui.set_color_picker_open(true);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_picker_hue_changed(move |h| {
            if let Some(ui) = weak.upgrade() {
                let color = color_from_hsv(h, ui.get_picker_saturation(), ui.get_picker_value());
                set_picker(&ui, color);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_picker_sv_changed(move |s, inverse_v| {
            if let Some(ui) = weak.upgrade() {
                let color = color_from_hsv(ui.get_picker_hue(), s, 1.0 - inverse_v);
                set_picker(&ui, color);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_picker_text_changed(move |value| {
            if value.len() == 7
                && value.starts_with('#')
                && value[1..].bytes().all(|b| b.is_ascii_hexdigit())
            {
                if let Some(ui) = weak.upgrade() {
                    let color = parse_color(&value);
                    let (h, s, v) = color_hsv(color);
                    ui.set_picker_hue(h);
                    ui.set_picker_saturation(s);
                    ui.set_picker_value(v);
                    ui.set_picker_base(color_from_hsv(h, 1.0, 1.0));
                    ui.set_color_preview(color);
                }
            }
        });
    }
    {
        let project = project.clone();
        let draft = draft.clone();
        let invalid_draft = invalid_draft.clone();
        let weak = ui.as_weak();
        ui.on_select_layer(move |index| {
            if let Some(ui) = weak.upgrade() {
                refresh_layer_fields(&ui, &project.borrow(), index, &draft);
                invalid_draft.set(false);
            }
        });
    }
    {
        let draft = draft.clone();
        let project = project.clone();
        let invalid_draft = invalid_draft.clone();
        let weak = ui.as_weak();
        ui.on_field_edited(move |index, value| {
            if let Some(slot) = draft.borrow_mut().get_mut(index as usize) {
                *slot = value.to_string();
            }
            if let Some(ui) = weak.upgrade() {
                let selected = ui.get_selected_layer();
                if selected >= 0 {
                    match apply(
                        &mut project.borrow_mut(),
                        selected as usize,
                        &draft.borrow(),
                    ) {
                        Ok(()) => {
                            invalid_draft.set(false);
                            let actual = project.borrow().layers()[selected as usize]["asset"]
                                .as_str()
                                .unwrap_or("")
                                .to_owned();
                            if actual != draft.borrow()[2] {
                                draft.borrow_mut()[2] = actual.clone();
                                ui.set_field_asset(actual.into());
                            }
                            refresh_preview(&ui, &project.borrow());
                        }
                        Err(_) => invalid_draft.set(true),
                    }
                }
            }
        });
    }
    {
        let project = project.clone();
        let weak = ui.as_weak();
        ui.on_player_changed(move |enabled| {
            let Some(ui) = weak.upgrade() else { return };
            let selected = ui.get_selected_layer();
            if selected < 0 {
                return;
            }
            let mut project = project.borrow_mut();
            let root = project.root.clone();
            if let Some(layer) = project.layers_mut().get_mut(selected as usize) {
                if layer["type"] == "video" {
                    if let Some(asset) = layer["asset"].as_str() {
                        crate::media::restart(&format!("{}:{asset}", root.display()));
                    }
                    layer["player"] = json!(enabled);
                }
            }
            refresh_preview(&ui, &project);
        });
    }
    {
        let project = project.clone();
        let transform = transform.clone();
        let weak = ui.as_weak();
        ui.on_begin_transform(move |x, y| {
            let Some(ui) = weak.upgrade() else { return };
            let project = project.borrow();
            let point = (x as f64, y as f64);
            let selected = ui.get_selected_layer();
            let hit = project
                .layers()
                .iter()
                .enumerate()
                .rev()
                .find_map(|(index, layer)| {
                    let rect = &layer["rect"];
                    let r = [0, 1, 2, 3].map(|i| rect[i].as_f64().unwrap_or(0.0));
                    let inside = point.0 >= r[0]
                        && point.0 <= r[0] + r[2]
                        && point.1 >= r[1]
                        && point.1 <= r[1] + r[3];
                    let corner = selected == index as i32
                        && (point.0 - (r[0] + r[2])).abs() <= 0.025
                        && (point.1 - (r[1] + r[3])).abs() <= 0.025;
                    (inside || corner).then_some((index, r, corner))
                });
            drop(project);
            if let Some((index, rect, corner)) = hit {
                ui.invoke_select_layer(index as i32);
                *transform.borrow_mut() = Some(Transform {
                    index,
                    start: point,
                    rect,
                    mode: if corner {
                        TransformMode::Resize
                    } else {
                        TransformMode::Move
                    },
                });
            } else {
                *transform.borrow_mut() = None;
            }
        });
    }
    {
        let project = project.clone();
        let draft = draft.clone();
        let transform = transform.clone();
        let weak = ui.as_weak();
        ui.on_update_transform(move |x, y, snap| {
            let Some(ui) = weak.upgrade() else { return };
            let Some(t) = *transform.borrow() else { return };
            let delta = (x as f64 - t.start.0, y as f64 - t.start.1);
            let mut rect = t.rect;
            match t.mode {
                TransformMode::Move => {
                    rect[0] = (t.rect[0] + delta.0).clamp(0.0, (1.0 - t.rect[2]).max(0.0));
                    rect[1] = (t.rect[1] + delta.1).clamp(0.0, (1.0 - t.rect[3]).max(0.0));
                }
                TransformMode::Resize => {
                    rect[2] = (t.rect[2] + delta.0).clamp(0.02, 1.0 - t.rect[0]);
                    rect[3] = (t.rect[3] + delta.1).clamp(0.02, 1.0 - t.rect[1]);
                }
            }
            if snap {
                let quantize = |v: f64| (v * 40.0).round() / 40.0;
                match t.mode {
                    TransformMode::Move => {
                        rect[0] = quantize(rect[0]).clamp(0.0, (1.0 - rect[2]).max(0.0));
                        rect[1] = quantize(rect[1]).clamp(0.0, (1.0 - rect[3]).max(0.0));
                    }
                    TransformMode::Resize => {
                        rect[2] = quantize(rect[2]).clamp(0.025, 1.0 - rect[0]);
                        rect[3] = quantize(rect[3]).clamp(0.025, 1.0 - rect[1]);
                    }
                }
            }
            if let Some(layer) = project.borrow_mut().layers_mut().get_mut(t.index) {
                layer["rect"] = json!(rect);
            }
            let model = ui.get_layers();
            if let Some(mut view) = model.row_data(t.index) {
                view.x = rect[0] as f32;
                view.y = rect[1] as f32;
                view.w = rect[2] as f32;
                view.h = rect[3] as f32;
                model.set_row_data(t.index, view);
            }
            let values = rect.map(|v| v.to_string());
            ui.set_field_x(display_number(&values[0]).into());
            ui.set_field_y(display_number(&values[1]).into());
            ui.set_field_w(display_number(&values[2]).into());
            ui.set_field_h(display_number(&values[3]).into());
            for (i, value) in values.into_iter().enumerate() {
                if let Some(slot) = draft.borrow_mut().get_mut(i + 3) {
                    *slot = value;
                }
            }
        });
    }
    {
        let transform = transform.clone();
        ui.on_end_transform(move || {
            *transform.borrow_mut() = None;
        });
    }
    {
        let clipboard = Rc::new(RefCell::new(None::<Value>));
        let copied = clipboard.clone();
        let source = project.clone();
        let weak = ui.as_weak();
        ui.on_copy_layer(move || {
            let Some(ui) = weak.upgrade() else { return };
            let project = source.borrow();
            let Some(mut layer) = project
                .layers()
                .get(ui.get_selected_layer() as usize)
                .cloned()
            else {
                return;
            };
            if layer["type"] == "svg" && !layer["source"].is_string() {
                let Some(path) = layer["asset"].as_str() else {
                    return;
                };
                if path.contains("..")
                    || path.contains(':')
                    || path.contains(char::from(92))
                    || path.starts_with('/')
                {
                    return;
                }
                let Ok(svg) = fs::read_to_string(project.root.join("assets").join(path)) else {
                    return;
                };
                layer["source"] = json!(svg);
            }
            *copied.borrow_mut() = Some(layer);
        });
        let project = project.clone();
        let draft = draft.clone();
        let weak = ui.as_weak();
        ui.on_paste_layer(move || {
            let Some(ui) = weak.upgrade() else { return };
            let Some(mut layer) = clipboard.borrow().clone() else {
                return;
            };
            let mut project = project.borrow_mut();
            let mut number = project.layers().len() + 1;
            while project
                .layers()
                .iter()
                .any(|item| item["id"] == format!("layer-{number}"))
            {
                number += 1;
            }
            let id = format!("layer-{number}");
            if layer["type"] == "svg" {
                let name = unique_asset_name(&project, &id, None);
                let Some(svg) = layer["source"].as_str() else {
                    return;
                };
                if let Err(error) = fs::write(project.root.join("assets").join(&name), svg) {
                    ui.set_status(error.to_string().into());
                    return;
                }
                layer["asset"] = json!(name);
            }
            layer["id"] = json!(id);
            layer["z"] = json!(project.layers().len());
            project.layers_mut().push(layer);
            refresh(&ui, &project, project.layers().len() as i32 - 1, &draft);
        });
    }
    {
        let project = project.clone();
        let draft = draft.clone();
        let weak = ui.as_weak();
        ui.on_add_layer(move |kind| {
            if let Some(ui) = weak.upgrade() {
                let mut project = project.borrow_mut();
                let mut number = project.layers().len() + 1;
                while project.layers().iter().any(|layer| layer["id"] == format!("layer-{number}")) { number += 1; }
                let id = format!("layer-{number}");
                let mut layer = json!({"id":id,"type":kind.as_str(),"rect":[0.1,0.3,0.8,0.3],"z":project.layers().len(),"opacity":1.0});
                if kind == "svg" {
                    layer["asset"] = json!(unique_asset_name(&project, &id, None));
                    layer["source"] = json!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"800\" height=\"300\" viewBox=\"0 0 800 300\"><rect width=\"800\" height=\"300\" rx=\"24\" fill=\"{accentDark}\"/></svg>");
                    if let (Some(asset), Some(source)) = (layer["asset"].as_str(), layer["source"].as_str()) {
                        if let Err(error) = fs::write(project.root.join("assets").join(asset), source) {
                            ui.set_status(error.to_string().into());
                            return;
                        }
                    }
                }
                project.layers_mut().push(layer);
                let index = project.layers().len() as i32 - 1;
                refresh(&ui, &project, index, &draft);
                ui.set_status(crate::i18n::message("layer_added").into());
            }
        });
    }
    {
        let project = project.clone();
        let draft = draft.clone();
        let weak = ui.as_weak();
        ui.on_delete_layer(move || {
            if let Some(ui) = weak.upgrade() {
                let index = ui.get_selected_layer();
                if index < 0 {
                    return;
                }
                let mut project = project.borrow_mut();
                if (index as usize) < project.layers().len() {
                    project.layers_mut().remove(index as usize);
                }
                refresh(
                    &ui,
                    &project,
                    index.min(project.layers().len() as i32 - 1),
                    &draft,
                );
                ui.set_status(crate::i18n::message("layer_deleted").into());
            }
        });
    }
    {
        let project = project.clone();
        let draft = draft.clone();
        let weak = ui.as_weak();
        ui.on_reorder_layer(move |direction| {
            if let Some(ui) = weak.upgrade() {
                let index = ui.get_selected_layer();
                let next = index + direction;
                let mut project = project.borrow_mut();
                if index < 0 || next < 0 || next as usize >= project.layers().len() {
                    return;
                }
                project.layers_mut().swap(index as usize, next as usize);
                for (z, layer) in project.layers_mut().iter_mut().enumerate() {
                    layer["z"] = json!(z);
                }
                refresh(&ui, &project, next, &draft);
            }
        });
    }
    {
        let project = project.clone();
        let history = history.clone();
        let invalid_draft = invalid_draft.clone();
        let weak = ui.as_weak();
        ui.on_save_project(move || {
            if let Some(ui) = weak.upgrade() {
                let accent = ui.get_accent_input().to_string();
                let java = ui.get_java_input().parse::<u8>();
                let server = ui.get_server_input().to_string();
                let result = (|| -> Result<()> {
                    if invalid_draft.get() {
                        bail!(crate::i18n::message("invalid_layer_fields"));
                    }
                    if accent.len() != 7
                        || !accent.starts_with('#')
                        || !accent[1..].bytes().all(|c| c.is_ascii_hexdigit())
                    {
                        bail!("Accent must be #RRGGBB");
                    }
                    let mut project = project.borrow_mut();
                    project.profile["accentColor"] = json!(accent);
                    if ui.get_content_only() {
                        let id = ui.get_card_id();
                        if id.is_empty()
                            || id.len() > 50
                            || !id
                                .bytes()
                                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                        {
                            bail!(crate::i18n::message("invalid_card_id"));
                        }
                        project.profile["packId"] = json!(id.as_str());
                    } else {
                        let java = java?;
                        if !matches!(java, 8 | 25) {
                            bail!("Java must be 8 or 25");
                        }
                        project.profile["java"] = json!(java);
                        project.profile["server"] = json!(server);
                    }
                    project.save()
                })();
                let saved = result.is_ok();
                let message = match result {
                    Ok(()) => {
                        let snapshot = Snapshot::capture(&project.borrow(), &ui);
                        let mut history = history.borrow_mut();
                        *history = History::new(snapshot);
                        crate::i18n::message("saved_project")
                            .replace("{path}", &project.borrow().root.display().to_string())
                    }
                    Err(e) => e.to_string(),
                };
                ui.set_status(message.into());
                return saved;
            }
            false
        });
    }
    {
        let weak = ui.as_weak();
        let project = project.clone();
        ui.on_set_content_only(move |content_only| {
            if let Some(ui) = weak.upgrade() {
                project.borrow_mut().profile["contentOnly"] = json!(content_only);
                ui.set_content_only(content_only);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let project = project.clone();
        ui.on_export_card(move || {
            let Some(ui) = weak.upgrade() else { return };
            if !ui.get_content_only() || !ui.invoke_save_project() {
                return;
            }
            let id = project.borrow().profile["packId"]
                .as_str()
                .unwrap_or("card")
                .to_owned();
            if let Some(destination) = rfd::FileDialog::new()
                .add_filter("LAA Card", &["laapack"])
                .set_file_name(format!("{id}.laapack"))
                .save_file()
            {
                let message = match project
                    .borrow()
                    .export_card(&destination.with_extension("laapack"))
                {
                    Ok(()) => crate::i18n::message("card_exported"),
                    Err(error) => error.to_string(),
                };
                ui.set_status(message.into());
            }
        });
    }
    {
        let pending_imports = pending_imports.clone();
        ui.on_choose_import_files(move || {
            if let Some(files) = rfd::FileDialog::new().pick_files() {
                pending_imports.borrow_mut().extend(files);
            }
        });
    }
    let import_timer = slint::Timer::default();
    {
        let pending_imports = pending_imports.clone();
        let media_rx = media_rx.clone();
        let weak = ui.as_weak();
        import_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(40),
            move || {
                if media_rx.borrow().is_some() {
                    return;
                }
                if let (Some(path), Some(ui)) =
                    (pending_imports.borrow_mut().pop_front(), weak.upgrade())
                {
                    ui.set_import_path(path.to_string_lossy().into_owned().into());
                    ui.invoke_import_asset();
                }
            },
        );
    }
    {
        let project = project.clone();
        let draft = draft.clone();
        let media_rx = media_rx.clone();
        let weak = ui.as_weak();
        ui.on_import_asset(move || {
            if let Some(ui) = weak.upgrade() {
                let source = PathBuf::from(ui.get_import_path().as_str());
                let Some(name) = source.file_name() else {
                    ui.set_status(crate::i18n::message("missing_file_path").into());
                    return;
                };
                let ext = source
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(ext.as_str(), "gif" | "mp4" | "webm" | "mov" | "mkv") {
                    if !source.is_file() {
                        ui.set_status(crate::i18n::message("missing_file_path").into());
                        return;
                    }
                    if media_rx.borrow().is_some() {
                        ui.set_status(crate::i18n::message("import_running").into());
                        return;
                    }
                    let project_root = project.borrow().root.clone();
                    let folder = project.borrow().asset_folder.clone();
                    let (tx, rx) = mpsc::channel();
                    *media_rx.borrow_mut() = Some(rx);
                    ui.set_status(crate::i18n::message("checking_video").into());
                    std::thread::spawn(move || {
                        let _ = tx.send(import_media(&source, &project_root, &folder));
                    });
                    return;
                }
                let destination = project
                    .borrow()
                    .root
                    .join("assets")
                    .join(&project.borrow().asset_folder)
                    .join(name);
                let result = (|| -> Result<()> {
                    if !source.is_file() || destination.exists() {
                        bail!("File missing or asset name already exists");
                    }
                    fs::create_dir_all(destination.parent().unwrap())?;
                    fs::copy(&source, &destination)?;
                    let mut project = project.borrow_mut();
                    let asset = if project.asset_folder.is_empty() {
                        name.to_string_lossy().to_string()
                    } else {
                        format!("{}/{}", project.asset_folder, name.to_string_lossy())
                    };
                    project.created_assets.insert(asset.clone());
                    project.imported_assets.insert(asset.clone());
                    if matches!(ext.as_str(), "ttf" | "otf") {
                        let family = source
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .context("Invalid font filename")?
                            .to_owned();
                        project.profile["appearance"]["fonts"]
                            .as_array_mut()
                            .context("Missing fonts list")?
                            .push(json!({"id":family,"asset":asset}));
                        if let Ok(bytes) = fs::read(&destination) {
                            let mut collection = slint::fontique_012::shared_collection();
                            collection.register_fonts(
                                slint::fontique_012::fontique::Blob::new(std::sync::Arc::new(
                                    bytes,
                                )),
                                None,
                            );
                        }
                    }
                    Ok(())
                })();
                let message = match result {
                    Ok(()) => {
                        refresh(&ui, &project.borrow(), ui.get_selected_layer(), &draft);
                        crate::i18n::message("file_imported")
                    }
                    Err(e) => e.to_string(),
                };
                ui.set_status(message.into());
            }
        });
    }
    let media_timer = slint::Timer::default();
    {
        let project = project.clone();
        let media_rx = media_rx.clone();
        let weak = ui.as_weak();
        media_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(100),
            move || {
                let result = media_rx.borrow().as_ref().and_then(|rx| rx.try_recv().ok());
                let Some(result) = result else {
                    return;
                };
                *media_rx.borrow_mut() = None;
                if let Some(ui) = weak.upgrade() {
                    match result {
                        Ok(asset) => {
                            {
                                let mut current = project.borrow_mut();
                                current.created_assets.insert(asset.clone());
                                current.imported_assets.insert(asset.clone());
                            }
                            refresh_assets(&ui, &project.borrow());
                            ui.set_status(
                                format!("{}: {asset}", crate::i18n::message("file_imported"))
                                    .into(),
                            );
                        }
                        Err(error) => ui.set_status(error.to_string().into()),
                    }
                }
            },
        );
    }
    let preview_timer = slint::Timer::default();
    {
        let project = project.clone();
        let weak = ui.as_weak();
        preview_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(100),
            move || {
                let Some(ui) = weak.upgrade() else { return };
                if ui.get_editor_tab() != 0 {
                    return;
                }
                let project = project.borrow();
                if project
                    .layers()
                    .iter()
                    .any(|layer| matches!(layer["type"].as_str(), Some("video" | "gif")))
                {
                    refresh_video_frames(&ui, &project);
                }
            },
        );
    }
    let theme_timer = slint::Timer::default();
    if let Some(data) = theme::data_dir() {
        let current = Rc::new(RefCell::new(launcher_theme));
        let current_language = Rc::new(Cell::new(crate::i18n::language(&data)));
        let current_revision = Rc::new(Cell::new(crate::i18n::revision()));
        let project = project.clone();
        let draft = draft.clone();
        let weak = ui.as_weak();
        theme_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(300),
            move || {
                let language = crate::i18n::language(&data);
                let revision = crate::i18n::revision();
                if current_language.get() != language || current_revision.get() != revision {
                    current_language.set(language);
                    current_revision.set(revision);
                    if let Some(ui) = weak.upgrade() {
                        ui.global::<crate::I18n>()
                            .on_translate(crate::i18n::translator(&data));
                        refresh(&ui, &project.borrow(), ui.get_selected_layer(), &draft);
                    }
                }
                let selected = theme::load(&data);
                if *current.borrow() != selected {
                    *current.borrow_mut() = selected.clone();
                    if let Some(ui) = weak.upgrade() {
                        display_theme(&ui, &selected);
                        refresh_preview(&ui, &project.borrow());
                    }
                }
            },
        );
    }
    let history_timer = slint::Timer::default();
    {
        let weak = ui.as_weak();
        let project = project.clone();
        let history = history.clone();
        let transform = transform.clone();
        history_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(220),
            move || {
                if transform.borrow().is_some() {
                    return;
                }
                if let Some(ui) = weak.upgrade() {
                    history
                        .borrow_mut()
                        .record(Snapshot::capture(&project.borrow(), &ui));
                }
            },
        );
    }
    {
        let weak = ui.as_weak();
        let project = project.clone();
        let history = history.clone();
        let draft = draft.clone();
        ui.on_undo_change(move || {
            if let Some(ui) = weak.upgrade() {
                let mut history = history.borrow_mut();
                history.record(Snapshot::capture(&project.borrow(), &ui));
                if let Some(previous) = history.undo() {
                    previous.restore(&mut project.borrow_mut(), &ui, &draft);
                }
            }
        });
    }
    {
        let weak = ui.as_weak();
        let project = project.clone();
        let history = history.clone();
        let draft = draft.clone();
        ui.on_redo_change(move || {
            if let Some(ui) = weak.upgrade() {
                history
                    .borrow_mut()
                    .record(Snapshot::capture(&project.borrow(), &ui));
                if let Some(next) = history.borrow_mut().redo() {
                    next.restore(&mut project.borrow_mut(), &ui, &draft);
                }
            }
        });
    }
    {
        let weak = ui.as_weak();
        let project = project.clone();
        let history = history.clone();
        let invalid_draft = invalid_draft.clone();
        let media_rx = media_rx.clone();
        ui.on_request_close(move || {
            if let Some(ui) = weak.upgrade() {
                if media_rx.borrow().is_some() {
                    ui.set_status(crate::i18n::message("import_running").into());
                    return;
                }
                let snapshot = Snapshot::capture(&project.borrow(), &ui);
                if invalid_draft.get() || snapshot.dirty(&history.borrow().saved) {
                    ui.set_close_prompt(true);
                } else {
                    let _ = ui.window().hide();
                }
            }
        });
    }
    {
        let weak = ui.as_weak();
        let project = project.clone();
        let history = history.clone();
        let invalid_draft = invalid_draft.clone();
        let media_rx = media_rx.clone();
        ui.on_close_choice(move |choice| {
            if let Some(ui) = weak.upgrade() {
                if media_rx.borrow().is_some() {
                    ui.set_status(crate::i18n::message("import_running").into());
                    return;
                }
                match choice {
                    0 => ui.set_close_prompt(false),
                    1 => {
                        ui.invoke_save_project();
                        let snapshot = Snapshot::capture(&project.borrow(), &ui);
                        if !invalid_draft.get() && !snapshot.dirty(&history.borrow().saved) {
                            let _ = ui.window().hide();
                        }
                    }
                    2 => {
                        project.borrow_mut().discard_assets();
                        let _ = ui.window().hide();
                    }
                    _ => {}
                }
            }
        });
    }
    {
        let weak = ui.as_weak();
        let project = project.clone();
        let history = history.clone();
        let invalid_draft = invalid_draft.clone();
        let media_rx = media_rx.clone();
        ui.window().on_close_requested(move || {
            if let Some(ui) = weak.upgrade() {
                if media_rx.borrow().is_some() {
                    ui.set_status(crate::i18n::message("import_running").into());
                    return slint::CloseRequestResponse::KeepWindowShown;
                }
                let snapshot = Snapshot::capture(&project.borrow(), &ui);
                if invalid_draft.get() || snapshot.dirty(&history.borrow().saved) {
                    ui.set_close_prompt(true);
                    return slint::CloseRequestResponse::KeepWindowShown;
                }
            }
            slint::CloseRequestResponse::HideWindow
        });
    }
    ui.show()?;
    #[cfg(target_os = "windows")]
    {
        let weak = ui.as_weak();
        slint::Timer::single_shot(Duration::from_millis(16), move || {
            if let Some(ui) = weak.upgrade() {
                round_editor_window(&ui);
            }
        });
    }
    ui.run()?;
    project.borrow_mut().discard_assets();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_project(root: &std::path::Path) -> Result<Project> {
        fs::create_dir_all(root.join("assets"))?;
        fs::create_dir_all(root.join("lang"))?;
        fs::write(
            root.join("profile.json"),
            r#"{"schema":1,"appearance":{"scenes":[{"layers":[]}]}}"#,
        )?;
        fs::write(root.join("lang/ru.json"), "{}")?;
        fs::write(root.join("lang/en.json"), "{}")?;
        Project::open(root.to_path_buf())
    }

    #[test]
    fn preview_player_captures_clicks_before_layer_transform() -> Result<()> {
        use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
        use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};

        struct TestPlatform;
        impl Platform for TestPlatform {
            fn create_window_adapter(
                &self,
            ) -> std::result::Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
                Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
            }
        }
        slint::platform::set_platform(Box::new(TestPlatform)).unwrap();
        let ui = EditorWindow::new()?;
        ui.window().set_size(slint::LogicalSize::new(1320., 780.));
        ui.set_layers(ModelRc::new(VecModel::from(vec![EditorLayerView {
            x: 0.1,
            y: 0.1,
            w: 0.8,
            h: 0.8,
            player: true,
            duration: 10.,
            video_key: "test".into(),
            ..Default::default()
        }])));
        let action = Rc::new(Cell::new(-1));
        let pressed = action.clone();
        ui.on_preview_video_control(move |_, id| pressed.set(id));
        let started = Rc::new(Cell::new(0));
        let dragging = started.clone();
        ui.on_begin_transform(move |_, _| dragging.set(dragging.get() + 1));
        let seek = Rc::new(Cell::new(-1.));
        let seeked = seek.clone();
        ui.on_preview_video_seek(move |_, fraction| seeked.set(fraction));
        ui.show()?;
        let click = |x, y| {
            let position = slint::LogicalPosition::new(x, y);
            ui.window()
                .dispatch_event(WindowEvent::PointerMoved { position });
            ui.window().dispatch_event(WindowEvent::PointerPressed {
                position,
                button: PointerEventButton::Left,
            });
            ui.window().dispatch_event(WindowEvent::PointerReleased {
                position,
                button: PointerEventButton::Left,
            });
        };
        // The player spans x=340.2..560.2 and starts at y=396.2 at this window size.
        click(356., 425.);
        assert_eq!(action.get(), 0);
        click(450., 406.);
        assert!((seek.get() - 0.5f32).abs() < 0.04);
        assert_eq!(started.get(), 0);
        click(370., 290.);
        assert_eq!(started.get(), 1);
        Ok(())
    }

    #[test]
    fn asset_transfer_copies_files_and_only_moves_references_on_move() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut project = empty_project(temp.path())?;
        let assets = temp.path().join("assets");
        fs::create_dir(assets.join("folder"))?;
        fs::write(assets.join("graphic.png"), "image")?;
        fs::write(assets.join("card.svg"), "<svg>{asset:graphic.png}</svg>")?;
        project
            .layers_mut()
            .push(json!({"type":"svg","asset":"card.svg"}));
        project.transfer_assets(&[("graphic.png".into(), "folder/copy.png".into())], false)?;
        assert!(project.layers()[0]["source"].is_null());
        project.transfer_assets(&[("graphic.png".into(), "folder/graphic.png".into())], true)?;
        assert_eq!(
            project.layers()[0]["source"],
            "<svg>{asset:folder/graphic.png}</svg>"
        );
        project.save()?;
        assert!(!assets.join("graphic.png").exists());
        assert!(assets.join("folder/copy.png").is_file());
        assert!(assets.join("folder/graphic.png").is_file());
        Ok(())
    }

    #[test]
    fn discarding_import_removes_only_new_assets() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut project = empty_project(temp.path())?;
        fs::write(temp.path().join("assets/old.svg"), "old")?;
        fs::create_dir_all(temp.path().join("assets/media"))?;
        fs::write(temp.path().join("assets/media/new.mp4"), "new")?;
        project.created_assets.insert("media/new.mp4".into());
        project.imported_assets.insert("media/new.mp4".into());
        project.discard_assets();
        assert!(!temp.path().join("assets/media/new.mp4").exists());
        assert_eq!(
            fs::read_to_string(temp.path().join("assets/old.svg"))?,
            "old"
        );
        Ok(())
    }

    #[test]
    fn renaming_asset_updates_references_and_can_be_discarded() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut project = empty_project(temp.path())?;
        fs::create_dir_all(temp.path().join("assets/media"))?;
        fs::write(temp.path().join("assets/media/old.mp4"), "video")?;
        project.base_assets.insert("media/old.mp4".into());
        project
            .layers_mut()
            .push(json!({"id":"clip","type":"video","asset":"media/old.mp4"}));
        let renamed = project.rename_asset("media/old.mp4", "new.mp4")?;
        assert_eq!(renamed, "media/new.mp4");
        assert_eq!(project.layers()[0]["asset"], "media/new.mp4");
        assert!(temp.path().join("assets/media/old.mp4").exists());
        project.discard_assets();
        assert!(!temp.path().join("assets/media/new.mp4").exists());
        assert!(temp.path().join("assets/media/old.mp4").exists());
        Ok(())
    }

    #[test]
    fn video_import_uses_readable_unique_names() -> Result<()> {
        let temp = tempfile::tempdir()?;
        fs::write(temp.path().join("clip.mp4"), "first")?;
        assert_eq!(unique_file_name(temp.path(), "clip", "mp4"), "clip-2.mp4");
        assert_eq!(unique_file_name(temp.path(), "other", "mp4"), "other.mp4");
        Ok(())
    }

    #[test]
    fn deleting_asset_waits_for_save_and_rejects_references() -> Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir_all(temp.path().join("assets"))?;
        fs::write(temp.path().join("assets/old.svg"), "old")?;
        let mut project = empty_project(temp.path())?;
        project.deleted_assets.insert("old.svg".into());
        assert!(temp.path().join("assets/old.svg").exists());
        project
            .layers_mut()
            .push(json!({"type":"svg","asset":"old.svg"}));
        assert!(project.save().is_err());
        assert!(temp.path().join("assets/old.svg").exists());
        project.layers_mut().clear();
        project.save()?;
        assert!(!temp.path().join("assets/old.svg").exists());
        Ok(())
    }

    #[test]
    fn repairs_svg_layers_mislabelled_by_old_video_import() -> Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir_all(temp.path().join("lang"))?;
        fs::write(temp.path().join("lang/ru.json"), "{}")?;
        fs::write(temp.path().join("lang/en.json"), "{}")?;
        let original = r#"{"schema":1,"appearance":{"scenes":[{"layers":[{"id":"headline","type":"video","asset":"ui/headline.svg"},{"id":"actual","type":"video","asset":"media/clip.mp4"}]}]}}"#;
        fs::write(temp.path().join("profile.json"), original)?;
        let project = Project::open(temp.path().to_path_buf())?;
        assert_eq!(project.layers()[0]["type"], "svg");
        assert_eq!(project.layers()[1]["type"], "video");
        assert_eq!(
            fs::read_to_string(temp.path().join("profile.before-video-import-fix.json"))?,
            original
        );
        assert_eq!(
            Project::open(temp.path().to_path_buf())?.layers()[0]["type"],
            "svg"
        );
        Ok(())
    }

    #[test]
    fn video_import_creates_one_asset_without_changing_layers() -> Result<()> {
        if crate::media::ffmpeg_command()
            .arg("-version")
            .output()
            .is_err()
        {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("sample.mp4");
        let output = crate::media::ffmpeg_command()
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x64:rate=10",
                "-t",
                "13",
                "-c:v",
                "libx264",
            ])
            .arg(&source)
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let asset = import_media(&source, temp.path(), "")?;
        assert!(asset.ends_with(".mp4"));
        let media_path = temp.path().join("assets").join(asset);
        assert_ne!(fs::read(&media_path)?, fs::read(&source)?);
        assert!(crate::media::valid_video(&media_path));
        assert_eq!(fs::read_dir(media_path.parent().unwrap())?.count(), 1);
        Ok(())
    }

    #[test]
    fn svg_name_follows_layer_until_asset_is_edited() -> Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir_all(temp.path().join("lang"))?;
        fs::create_dir_all(temp.path().join("assets"))?;
        fs::write(
            temp.path().join("profile.json"),
            r#"{"schema":1,"appearance":{"scenes":[{"layers":[{"id":"layer-1","type":"svg","asset":"layer-1.svg","source":"<svg/>","rect":[0.1,0.1,0.5,0.5],"opacity":1},{"id":"taken","type":"svg","asset":"renamed.svg","rect":[0.1,0.1,0.5,0.5],"opacity":1}]}]}}"#,
        )?;
        fs::write(temp.path().join("lang/ru.json"), "{}")?;
        fs::write(temp.path().join("lang/en.json"), "{}")?;
        let mut project = Project::open(temp.path().to_path_buf())?;
        apply(
            &mut project,
            0,
            &[
                "renamed".into(),
                "svg".into(),
                "layer-1.svg".into(),
                "0.1".into(),
                "0.1".into(),
                "0.5".into(),
                "0.5".into(),
                "1".into(),
                "<svg/>".into(),
            ],
        )?;
        assert_eq!(project.layers()[0]["asset"], "renamed-2.svg");
        project.save()?;
        assert!(temp.path().join("assets/renamed-2.svg").exists());
        apply(
            &mut project,
            0,
            &[
                "again".into(),
                "svg".into(),
                "my-own.svg".into(),
                "0.1".into(),
                "0.1".into(),
                "0.5".into(),
                "0.5".into(),
                "1".into(),
                "<svg/>".into(),
            ],
        )?;
        assert_eq!(project.layers()[0]["asset"], "my-own.svg");
        Ok(())
    }

    #[test]
    fn saves_project_over_existing_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir_all(temp.path().join("lang"))?;
        fs::write(
            temp.path().join("profile.json"),
            r#"{"schema":1,"appearance":{"scenes":[{"layers":[]}]}}"#,
        )?;
        fs::write(temp.path().join("lang/ru.json"), "{}")?;
        fs::write(temp.path().join("lang/en.json"), "{}")?;
        let mut project = Project::open(temp.path().to_path_buf())?;
        project.profile["accentColor"] = json!("#123456");
        project.save()?;
        assert_eq!(
            Project::open(temp.path().to_path_buf())?.profile["accentColor"],
            "#123456"
        );
        Ok(())
    }

    #[test]
    fn undo_redo_tracks_unsaved_changes_across_languages() {
        let initial = Snapshot {
            profile: json!({"appearance":{"scenes":[]}}),
            ru: json!({"title":"Начало"}),
            en: json!({"title":"Start"}),
            accent: "#0b7229".into(),
            java: "25".into(),
            server: String::new(),
            card_id: "news".into(),
            imported_assets: HashSet::new(),
            deleted_assets: HashSet::new(),
            created_dirs: HashSet::new(),
        };
        let mut history = History::new(initial.clone());
        let mut edited = initial.clone();
        edited.ru["title"] = json!("Новый текст");
        edited.en["title"] = json!("New text");
        history.record(edited.clone());
        assert!(history.current.dirty(&history.saved));
        assert_eq!(history.undo(), Some(initial.clone()));
        assert!(!history.current.dirty(&history.saved));
        assert_eq!(history.redo(), Some(edited));
    }

    #[test]
    fn exports_standalone_card_with_its_assets_and_translations() -> Result<()> {
        use std::io::Read;

        let workbook = tempfile::tempdir()?;
        let project_dir = workbook.path().join("news");
        crate::create_project(&project_dir)?;
        let asset = project_dir.join("assets/card.svg");
        fs::write(&asset, b"<svg/>")?;
        let mut project = Project::open(project_dir)?;
        project.profile["contentOnly"] = json!(true);
        project.save()?;
        let output = workbook.path().join("news.laapack");
        project.export_card(&output)?;
        let mut zip = zip::ZipArchive::new(fs::File::open(output)?)?;
        let profile: Value = serde_json::from_reader(zip.by_name("profile.json")?)?;
        assert_eq!(profile["contentOnly"], true);
        assert!(zip.by_name("lang/ru.json").is_ok());
        assert!(zip.by_name("lang/en.json").is_ok());
        let mut svg = String::new();
        zip.by_name("assets/card.svg")?.read_to_string(&mut svg)?;
        assert_eq!(svg, "<svg/>");
        assert!(zip.by_name("mmc-pack.json").is_err());
        Ok(())
    }
}
