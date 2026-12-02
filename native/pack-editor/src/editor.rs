use crate::logo;
use crate::template;
use crate::theme;
use crate::{
    EditorAssetView, EditorLayerView, EditorSceneView, EditorTranslationView, EditorWindow,
};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::{Cell, RefCell};
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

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
}

#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    profile: Value,
    ru: Value,
    en: Value,
    active_scene: usize,
    accent: String,
    java: String,
    server: String,
}

impl Snapshot {
    fn capture(project: &Project, ui: &EditorWindow) -> Self {
        Self {
            profile: project.profile.clone(),
            ru: project.ru.clone(),
            en: project.en.clone(),
            active_scene: project.active_scene,
            accent: ui.get_accent_input().to_string(),
            java: ui.get_java_input().to_string(),
            server: ui.get_server_input().to_string(),
        }
    }
    fn dirty(&self, saved: &Self) -> bool {
        self.profile != saved.profile
            || self.ru != saved.ru
            || self.en != saved.en
            || self.accent != saved.accent
            || self.java != saved.java
            || self.server != saved.server
    }
    fn restore(&self, project: &mut Project, ui: &EditorWindow, draft: &Rc<RefCell<Vec<String>>>) {
        project.profile = self.profile.clone();
        project.ru = self.ru.clone();
        project.en = self.en.clone();
        project.active_scene = self
            .active_scene
            .min(project.scenes().len().saturating_sub(1));
        ui.set_accent_input(self.accent.clone().into());
        ui.set_preview_accent(parse_color(&self.accent));
        ui.set_java_input(self.java.clone().into());
        ui.set_server_input(self.server.clone().into());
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
        let profile: Value = serde_json::from_slice(&fs::read(root.join("profile.json"))?)?;
        if profile["schema"] != 1 || !profile["appearance"]["scenes"][0]["layers"].is_array() {
            bail!("Invalid profile.json");
        }
        let ru = serde_json::from_slice(&fs::read(root.join("lang/ru.json"))?)?;
        let en = serde_json::from_slice(&fs::read(root.join("lang/en.json"))?)?;
        Ok(Self {
            root,
            profile,
            ru,
            en,
            active_scene: 0,
            preview_seed: 1,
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
    fn text_key(&self, layer: &Value) -> String {
        layer["textKey"].as_str().unwrap_or("").to_owned()
    }
    fn save(&self) -> Result<()> {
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
        Ok(())
    }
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

fn display_theme(ui: &EditorWindow, selected: &theme::Theme) {
    let color = if selected.ignore_pack_color {
        parse_color(&selected.accent_color)
    } else {
        let pack_color = ui.get_preview_accent();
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
            let kind = layer["type"].as_str().unwrap_or("text");
            let text_key = project.text_key(layer);
            let values = std::collections::HashMap::from([
                (
                    "version",
                    project.scenes()[project.active_scene]["versions"][0]
                        .as_str()
                        .unwrap_or("2.9.1")
                        .to_owned(),
                ),
                (
                    "server",
                    project.profile["server"].as_str().unwrap_or("").to_owned(),
                ),
                ("java", project.profile["java"].to_string()),
                ("javaPath", "C:/Java/bin/java.exe".to_owned()),
                ("memoryGb", "6".to_owned()),
            ]);
            let translations = project
                .ru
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
            let source = if text_key.starts_with('{') {
                text_key.as_str()
            } else {
                project.ru[&text_key].as_str().unwrap_or("")
            };
            let text = template::render(source, &translations, &values, project.preview_seed);
            let image_asset = if matches!(kind, "gif" | "video") {
                layer["frames"][0].as_str()
            } else {
                layer["asset"].as_str()
            };
            let image = image_asset
                .filter(|p| !p.contains("..") && !p.contains('\\') && !p.starts_with('/'))
                .and_then(|p| {
                    slint::Image::load_from_path(&project.root.join("assets").join(p)).ok()
                })
                .unwrap_or_default();
            EditorLayerView {
                id: layer["id"].as_str().unwrap_or("").into(),
                kind: kind.into(),
                text: text.into(),
                picture: image,
                x: num(0),
                y: num(1),
                w: num(2),
                h: num(3),
                size: layer["size"].as_f64().unwrap_or(42.0) as f32,
                color: parse_color(layer["color"].as_str().unwrap_or("#ffffff")),
                font: layer["font"].as_str().unwrap_or("Unbounded").into(),
                opacity: layer["opacity"].as_f64().unwrap_or(1.0) as f32,
            }
        })
        .collect::<Vec<_>>();
    ui.set_layers(ModelRc::new(VecModel::from(views)));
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
        let key = project.text_key(layer);
        vec![
            layer["id"].as_str().unwrap_or("").to_owned(),
            layer["type"].as_str().unwrap_or("").to_owned(),
            key.clone(),
            layer["asset"].as_str().unwrap_or("").to_owned(),
            coordinate(0),
            coordinate(1),
            coordinate(2),
            coordinate(3),
            layer["size"].as_f64().unwrap_or(42.0).to_string(),
            layer["font"].as_str().unwrap_or("Unbounded").to_owned(),
            layer["color"].as_str().unwrap_or("#ffffff").to_owned(),
            layer["opacity"].as_f64().unwrap_or(1.0).to_string(),
        ]
    } else {
        vec![String::new(); 12]
    };
    ui.set_field_id(fields[0].clone().into());
    ui.set_field_type(fields[1].clone().into());
    ui.set_field_key(fields[2].clone().into());
    ui.set_field_asset(fields[3].clone().into());
    ui.set_field_x(fields[4].clone().into());
    ui.set_field_y(fields[5].clone().into());
    ui.set_field_w(fields[6].clone().into());
    ui.set_field_h(fields[7].clone().into());
    ui.set_field_size(fields[8].clone().into());
    ui.set_field_font(fields[9].clone().into());
    ui.set_field_color(fields[10].clone().into());
    ui.set_field_color_preview(parse_color(&fields[10]));
    ui.set_field_opacity(fields[11].clone().into());
    *draft.borrow_mut() = fields;
}

fn refresh(ui: &EditorWindow, project: &Project, selected: i32, draft: &Rc<RefCell<Vec<String>>>) {
    let scene_views = project
        .scenes()
        .iter()
        .map(|scene| EditorSceneView {
            id: scene["id"].as_str().unwrap_or("").into(),
            versions: scene["versions"]
                .as_array()
                .map(|v| {
                    v.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_else(|| crate::i18n::message("all_versions"))
                .into(),
        })
        .collect::<Vec<_>>();
    ui.set_scenes(ModelRc::new(VecModel::from(scene_views)));
    ui.set_selected_scene(project.active_scene as i32);
    ui.set_scene_versions(
        project.scenes()[project.active_scene]["versions"]
            .as_array()
            .map(|v| {
                v.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
            .into(),
    );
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
        ui.set_translation_ru(project.ru[key].as_str().unwrap_or("").into());
        ui.set_translation_en(project.en[key].as_str().unwrap_or("").into());
    } else {
        ui.set_translation_key("".into());
        ui.set_translation_ru("".into());
        ui.set_translation_en("".into());
    }
}

fn refresh_assets(ui: &EditorWindow, project: &Project) {
    let root = project.root.join("assets");
    let mut pending = vec![root.clone()];
    let mut views = Vec::new();
    while let Some(dir) = pending.pop() {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if let Ok(meta) = entry.metadata() {
                    let label = path
                        .strip_prefix(&root)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    views.push(EditorAssetView {
                        path: label.into(),
                        size: format!(
                            "{} {}",
                            (meta.len() + 1023) / 1024,
                            crate::i18n::message("kilobytes")
                        )
                        .into(),
                        subtitle: "".into(),
                    });
                }
            }
        }
    }
    views.sort_by(|a, b| a.path.cmp(&b.path));
    for name in ["Unbounded", "Manrope"] {
        views.insert(
            0,
            EditorAssetView {
                path: name.into(),
                size: "".into(),
                subtitle: crate::i18n::message("built_in").into(),
            },
        );
    }
    ui.set_assets(ModelRc::new(VecModel::from(views)));
}

fn apply(project: &mut Project, selected: usize, fields: &[String]) -> Result<()> {
    if fields.len() != 12 {
        bail!("Missing fields");
    }
    let id = fields[0].trim();
    let kind = fields[1].trim();
    let key = fields[2].trim();
    if id.is_empty()
        || project
            .layers()
            .iter()
            .enumerate()
            .any(|(i, l)| i != selected && l["id"] == id)
    {
        bail!("Layer ID must be unique");
    }
    if !matches!(kind, "image" | "text" | "gif" | "video") {
        bail!("Unknown layer type");
    }
    if kind == "text" && key.is_empty() {
        bail!("Text key is required");
    }
    let mut rect = Vec::new();
    for field in &fields[4..8] {
        let n = field.parse::<f64>()?;
        if !n.is_finite() || !(0.0..=1.0).contains(&n) {
            bail!("Coordinates must be between 0 and 1");
        }
        rect.push(n);
    }
    let size = fields[8].parse::<f64>()?;
    let opacity = fields[11].parse::<f64>()?;
    if !(8.0..=120.0).contains(&size) || !(0.0..=1.0).contains(&opacity) {
        bail!("Size/opacity out of range");
    }
    if fields[10].len() != 7
        || !fields[10].starts_with('#')
        || !fields[10][1..].bytes().all(|c| c.is_ascii_hexdigit())
    {
        bail!("Color must be #RRGGBB");
    }
    if !fields[3].is_empty()
        && (fields[3].contains("..") || fields[3].contains('\\') || fields[3].starts_with('/'))
    {
        bail!("Invalid asset path");
    }
    let layer = project
        .layers_mut()
        .get_mut(selected)
        .context("No layer selected")?;
    layer["id"] = json!(id);
    layer["type"] = json!(kind);
    layer["rect"] = json!(rect);
    layer["size"] = json!(size);
    layer["font"] = json!(fields[9]);
    layer["color"] = json!(fields[10]);
    layer["opacity"] = json!(opacity);
    if !fields[3].is_empty() {
        layer["asset"] = json!(fields[3]);
    }
    if kind == "text" {
        layer["textKey"] = json!(key);
    }
    Ok(())
}

pub fn run(root: PathBuf) -> Result<()> {
    let project = Rc::new(RefCell::new(Project::open(root)?));
    let draft = Rc::new(RefCell::new(Vec::new()));
    let invalid_draft = Rc::new(Cell::new(false));
    let transform: Rc<RefCell<Option<Transform>>> = Rc::new(RefCell::new(None));
    let media_rx: Rc<RefCell<Option<mpsc::Receiver<Result<(usize, String, Vec<String>)>>>>> =
        Rc::new(RefCell::new(None));
    let ui = EditorWindow::new()?;
    if let Some(data) = theme::data_dir() {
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
    let launcher_theme = theme::data_dir()
        .map(|data| theme::load(&data))
        .unwrap_or_default();
    display_theme(&ui, &launcher_theme);
    ui.set_java_input(project.borrow().profile["java"].to_string().into());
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
            if asset.subtitle.as_str() != "" {
                return;
            }
            let selected = ui.get_selected_layer();
            if selected < 0 {
                return;
            }
            if let Some(slot) = draft.borrow_mut().get_mut(3) {
                *slot = asset.path.to_string();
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
        let draft = draft.clone();
        let weak = ui.as_weak();
        ui.on_apply_layer_color(move |color| {
            let Some(ui) = weak.upgrade() else {
                return false;
            };
            let selected = ui.get_selected_layer();
            if selected < 0 {
                return false;
            }
            if color.len() != 7
                || !color.as_str().starts_with('#')
                || !color.as_str()[1..].bytes().all(|c| c.is_ascii_hexdigit())
            {
                ui.set_status(crate::i18n::message("invalid_color").into());
                ui.set_layer_color_invalid(true);
                return false;
            }
            if let Some(slot) = draft.borrow_mut().get_mut(10) {
                *slot = color.to_string();
            }
            ui.set_field_color(color);
            ui.set_field_color_preview(parse_color(ui.get_field_color().as_str()));
            if apply(
                &mut project.borrow_mut(),
                selected as usize,
                &draft.borrow(),
            )
            .is_ok()
            {
                refresh_preview(&ui, &project.borrow());
                true
            } else {
                false
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_preview_layer_color(move |color| {
            if color.len() == 7
                && color.as_str().starts_with('#')
                && color.as_str()[1..].bytes().all(|c| c.is_ascii_hexdigit())
            {
                if let Some(ui) = weak.upgrade() {
                    ui.set_layer_color_preview(parse_color(color.as_str()));
                }
            }
        });
    }
    let history = Rc::new(RefCell::new(History::new(Snapshot::capture(
        &project.borrow(),
        &ui,
    ))));
    {
        let project = project.clone();
        let draft = draft.clone();
        let weak = ui.as_weak();
        ui.on_select_scene(move |index| {
            if let Some(ui) = weak.upgrade() {
                let mut project = project.borrow_mut();
                if index >= 0 && (index as usize) < project.scenes().len() {
                    project.active_scene = index as usize;
                    refresh(&ui, &project, 0, &draft);
                }
            }
        });
    }
    {
        let project = project.clone();
        let draft = draft.clone();
        let weak = ui.as_weak();
        ui.on_add_scene(move || {
            if let Some(ui) = weak.upgrade() {
                let mut project = project.borrow_mut();
                let id = format!("card-{}", project.scenes().len() + 1);
                project
                    .scenes_mut()
                    .push(json!({"id":id,"versions":[],"layers":[]}));
                project.active_scene = project.scenes().len() - 1;
                refresh(&ui, &project, -1, &draft);
                ui.set_status(crate::i18n::message("card_added").into());
            }
        });
    }
    {
        let project = project.clone();
        let draft = draft.clone();
        let weak = ui.as_weak();
        ui.on_apply_scene_versions(move || {
            if let Some(ui) = weak.upgrade() {
                let mut project = project.borrow_mut();
                let versions = ui
                    .get_scene_versions()
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                let index = project.active_scene;
                project.scenes_mut()[index]["versions"] = json!(versions);
                refresh(&ui, &project, ui.get_selected_layer(), &draft);
                ui.set_status(crate::i18n::message("versions_updated").into());
            }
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
        ui.on_add_translation(move || {
            if let Some(ui) = weak.upgrade() {
                let mut project = project.borrow_mut();
                let mut index = 1;
                while project.ru.get(format!("key{index}")).is_some() {
                    index += 1;
                }
                let key = format!("key{index}");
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
                    let used = project.scenes().iter().any(|scene| {
                        scene["layers"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|layer| layer["textKey"] == key.as_str())
                    }) || project.profile["nameKey"] == key.as_str();
                    if used {
                        ui.set_status(crate::i18n::message("key_in_use").into());
                        return;
                    }
                    project.ru.as_object_mut().unwrap().remove(key);
                    project.en.as_object_mut().unwrap().remove(key);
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
                for scene in project.scenes_mut() {
                    for layer in scene["layers"].as_array_mut().into_iter().flatten() {
                        if layer["textKey"] == old {
                            layer["textKey"] = json!(key);
                        }
                    }
                }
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
                if index == 10 && value.as_str().starts_with('#') && value.len() == 7 {
                    ui.set_field_color_preview(parse_color(value.as_str()));
                }
                let selected = ui.get_selected_layer();
                if selected >= 0 {
                    match apply(
                        &mut project.borrow_mut(),
                        selected as usize,
                        &draft.borrow(),
                    ) {
                        Ok(()) => {
                            invalid_draft.set(false);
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
            ui.set_field_x(values[0].clone().into());
            ui.set_field_y(values[1].clone().into());
            ui.set_field_w(values[2].clone().into());
            ui.set_field_h(values[3].clone().into());
            for (i, value) in values.into_iter().enumerate() {
                if let Some(slot) = draft.borrow_mut().get_mut(i + 4) {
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
        let project = project.clone();
        let draft = draft.clone();
        let weak = ui.as_weak();
        ui.on_add_layer(move |kind| {
            if let Some(ui) = weak.upgrade() {
                let mut project = project.borrow_mut();
                let id = format!("layer-{}", project.layers().len()+1);
                let mut layer = json!({"id":id,"type":kind.as_str(),"rect":[0.1,0.3,0.8,0.3],"z":project.layers().len(),"opacity":1.0,"font":"Unbounded","size":42,"color":"#ffffff"});
                if kind == "image" { layer["asset"] = json!(""); }
                else {
                    layer["textKey"] = json!(id);
                    project.ru[&id] = json!(""); project.en[&id] = json!("");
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
                    let java = java?;
                    if !matches!(java, 8 | 25) {
                        bail!("Java must be 8 or 25");
                    }
                    let mut project = project.borrow_mut();
                    project.profile["accentColor"] = json!(accent);
                    project.profile["java"] = json!(java);
                    project.profile["server"] = json!(server);
                    project.save()
                })();
                let message = match result {
                    Ok(()) => {
                        let snapshot = Snapshot::capture(&project.borrow(), &ui);
                        let mut history = history.borrow_mut();
                        history.record(snapshot.clone());
                        history.saved = snapshot;
                        crate::i18n::message("saved_project")
                            .replace("{path}", &project.borrow().root.display().to_string())
                    }
                    Err(e) => e.to_string(),
                };
                ui.set_status(message.into());
            }
        });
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
                let selected = ui.get_selected_layer() as usize;
                if matches!(ext.as_str(), "gif" | "mp4" | "webm" | "mov" | "mkv") {
                    if !source.is_file() || selected >= project.borrow().layers().len() {
                        ui.set_status(crate::i18n::message("select_media_layer").into());
                        return;
                    }
                    if media_rx.borrow().is_some() {
                        ui.set_status(crate::i18n::message("import_running").into());
                        return;
                    }
                    let media_id = format!(
                        "clip-{}",
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis()
                    );
                    let output_dir = project.borrow().root.join("assets/media").join(&media_id);
                    let (tx, rx) = mpsc::channel();
                    *media_rx.borrow_mut() = Some(rx);
                    ui.set_status(crate::i18n::message("preparing_frames").into());
                    std::thread::spawn(move || {
                        let result = (|| -> Result<(usize, String, Vec<String>)> {
                            fs::create_dir_all(&output_dir)?;
                            let is_gif = ext == "gif";
                            let suffix = if is_gif { "png" } else { "jpg" };
                            let pattern = output_dir.join(format!("frame-%04d.{suffix}"));
                            let process = std::process::Command::new("ffmpeg")
                                .args(["-nostdin", "-loglevel", "error", "-i"])
                                .arg(&source)
                                .args([
                                    "-t",
                                    "12",
                                    "-vf",
                                    "fps=10,scale=1024:-2:force_original_aspect_ratio=decrease",
                                    "-frames:v",
                                    "120",
                                ])
                                .arg(&pattern)
                                .output()
                                .context("FFmpeg is required for GIF/video import")?;
                            if !process.status.success() {
                                bail!("FFmpeg: {}", String::from_utf8_lossy(&process.stderr));
                            }
                            let mut files = fs::read_dir(&output_dir)?
                                .filter_map(|e| e.ok().map(|e| e.path()))
                                .collect::<Vec<_>>();
                            files.sort();
                            if files.is_empty() {
                                bail!("No frames generated");
                            }
                            let total = files.iter().try_fold(0u64, |sum, p| {
                                Ok::<u64, std::io::Error>(sum + fs::metadata(p)?.len())
                            })?;
                            if total > 256 * 1024 * 1024 {
                                bail!("Media exceeds 256 MB");
                            }
                            let frames = files
                                .iter()
                                .map(|p| {
                                    format!(
                                        "media/{media_id}/{}",
                                        p.file_name().unwrap().to_string_lossy()
                                    )
                                })
                                .collect();
                            Ok((
                                selected,
                                if is_gif { "gif" } else { "video" }.to_owned(),
                                frames,
                            ))
                        })();
                        let _ = tx.send(result);
                    });
                    return;
                }
                let destination = project.borrow().root.join("assets").join(name);
                let result = (|| -> Result<()> {
                    if !source.is_file() || destination.exists() {
                        bail!("File missing or asset name already exists");
                    }
                    fs::create_dir_all(destination.parent().unwrap())?;
                    fs::copy(&source, &destination)?;
                    let mut project = project.borrow_mut();
                    if matches!(ext.as_str(), "ttf" | "otf") {
                        let family = source
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .context("Invalid font filename")?
                            .to_owned();
                        project.profile["appearance"]["fonts"]
                            .as_array_mut()
                            .context("Missing fonts list")?
                            .push(json!({"id":family,"asset":name.to_string_lossy()}));
                        if let Ok(bytes) = fs::read(&destination) {
                            let mut collection = slint::fontique_012::shared_collection();
                            collection.register_fonts(
                                slint::fontique_012::fontique::Blob::new(std::sync::Arc::new(
                                    bytes,
                                )),
                                None,
                            );
                        }
                        if let Some(layer) = project.layers_mut().get_mut(selected) {
                            layer["font"] = json!(family);
                        }
                    } else if let Some(layer) = project.layers_mut().get_mut(selected) {
                        layer["asset"] = json!(name.to_string_lossy());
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
        let draft = draft.clone();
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
                        Ok((selected, kind, frames)) => {
                            if let Some(layer) = project.borrow_mut().layers_mut().get_mut(selected)
                            {
                                layer["type"] = json!(kind);
                                layer["fps"] = json!(10);
                                layer["frames"] = json!(frames);
                            }
                            refresh(&ui, &project.borrow(), selected as i32, &draft);
                            ui.set_status(crate::i18n::message("frames_imported").into());
                        }
                        Err(error) => ui.set_status(error.to_string().into()),
                    }
                }
            },
        );
    }
    let theme_timer = slint::Timer::default();
    if let Some(data) = theme::data_dir() {
        let current = Rc::new(RefCell::new(launcher_theme));
        let current_language = Rc::new(Cell::new(crate::i18n::language(&data)));
        let project = project.clone();
        let draft = draft.clone();
        let weak = ui.as_weak();
        theme_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(300),
            move || {
                let language = crate::i18n::language(&data);
                if current_language.get() != language {
                    current_language.set(language);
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
        ui.on_request_close(move || {
            if let Some(ui) = weak.upgrade() {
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
        ui.on_close_choice(move |choice| {
            if let Some(ui) = weak.upgrade() {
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
        ui.window().on_close_requested(move || {
            if let Some(ui) = weak.upgrade() {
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
            active_scene: 0,
            accent: "#0b7229".into(),
            java: "25".into(),
            server: String::new(),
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
}
