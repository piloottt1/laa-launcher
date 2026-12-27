#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]
mod accent;
#[path = "../shared/appearance.rs"]
mod appearance;
mod core;
mod format_v3;
mod game_process;
mod java_runtime;
#[path = "../shared/logo.rs"]
mod logo;
#[path = "../shared/media.rs"]
mod media;
mod self_update;
#[path = "../shared/template.rs"]
mod template;
#[path = "../shared/theme.rs"]
mod theme;
mod transfer;
mod update;

use crate::core::{AppConfig, Catalog, Pack, Paths, Settings};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use sysinfo::System;

slint::include_modules!();

#[cfg(target_os = "windows")]
fn round_window(ui: &AppWindow) {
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
    let preference = 2u32; // DWMWCP_ROUND
    let no_border = 0xffff_fffeu32; // DWMWA_COLOR_NONE
    unsafe {
        DwmSetWindowAttribute(
            handle.hwnd.get(),
            33,
            &preference,
            std::mem::size_of_val(&preference) as u32,
        );
        DwmSetWindowAttribute(
            handle.hwnd.get(),
            34,
            &no_border,
            std::mem::size_of_val(&no_border) as u32,
        );
    }
}

fn apply_texts(ui: &AppWindow, paths: &Paths) {
    let lang = if ui.get_english() { "en" } else { "ru" };
    let texts = core::local_translations(paths, lang);
    let t = |key: &str| SharedString::from(texts[key].as_str().unwrap_or(key));
    ui.set_tr(Texts {
        packs: t("packs"),
        cards: t("cards"),
        content_card: t("contentCard"),
        settings: t("settings"),
        parameters: t("parameters"),
        play: t("play"),
        install_and_play: t("installAndPlay"),
        setup_ely: t("setupEly"),
        pack_version: t("packVersion"),
        wait: t("wait"),
        not_installed: t("notInstalled"),
        nickname: t("nickname"),
        nickname_placeholder: t("nicknamePlaceholder"),
        nickname_hint: t("nicknameHint"),
        memory: t("memory"),
        account: t("account"),
        offline: t("offline"),
        ely_login: t("elyLogin"),
        ely_switch: t("switchEly"),
        ely_connected: t("elyConnectedShort"),
        freesm_settings: t("freesmSettings"),
        accent_color_label: t("accentColor"),
        accent_hint: t("accentHint"),
        accent_invalid: t("accentInvalid"),
        accent_override: t("accentOverride"),
        apply_color: t("applyColor"),
        cancel: t("cancel"),
        pack_editor: t("packEditor"),
        no_ely_account: t("noElyAccount"),
        language: t("language"),
        ready: t("ready"),
        checking: t("checking"),
        preparing: t("preparing"),
        launching: t("launching"),
        started: t("started"),
        stop_game: t("stopGame"),
        stopping_game: t("stoppingGame"),
        nickname_error: t("nicknameError"),
        catalog_error: t("catalogError"),
        update_error: t("updateError"),
        ely_opened: t("freesmElyOpened"),
        close: t("close"),
        data_preserved: t("dataPreserved"),
        login_title: t("loginTitle"),
        login_instruction: t("loginInstruction"),
        login_open_browser: t("loginOpenBrowser"),
        login_copy_code: t("loginCopyCode"),
        login_code_copied: t("loginCodeCopied"),
        login_cancel: t("loginCancel"),
    });
}
fn language(english: &AtomicBool) -> &'static str {
    if english.load(Ordering::Relaxed) {
        "en"
    } else {
        "ru"
    }
}

fn ely_code_url(raw_url: &str, code: &str) -> String {
    let Ok(mut url) = url::Url::parse(raw_url) else {
        return raw_url.to_owned();
    };
    if url.scheme() != "https" || url.host_str() != Some("account.ely.by") || url.path() != "/code"
    {
        return raw_url.to_owned();
    }
    url.query_pairs_mut().append_pair("user_code", code);
    url.to_string()
}
fn auth_status(ui: &AppWindow, paths: &Paths) -> String {
    let lang = if ui.get_english() { "en" } else { "ru" };
    if ui.get_ely_mode() {
        let account = ui.get_ely_account().to_string();
        if account.is_empty() {
            core::tr(paths, lang, "noElyAccount", &[])
        } else {
            core::tr(paths, lang, "elyConnected", &[("name", &account)])
        }
    } else {
        core::tr(paths, lang, "ready", &[])
    }
}
fn update_status(
    weak: &slint::Weak<AppWindow>,
    paths: &Paths,
    english: &AtomicBool,
    event: update::UpdateEvent,
) {
    let progress = event.progress;
    let pairs = event
        .args
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect::<Vec<_>>();
    let message = core::tr(paths, language(english), event.key, &pairs);
    let weak = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_status(message.clone().into());
            ui.set_activity_message(message.into());
            ui.set_activity_has_progress(progress.is_some());
            if let Some((done, total)) = progress {
                ui.set_activity_progress((done as f64 / total as f64).clamp(0.0, 1.0) as f32);
            }
        }
    });
}
fn java_status(
    weak: &slint::Weak<AppWindow>,
    paths: &Paths,
    english: &AtomicBool,
    key: &str,
    major: u8,
    progress: Option<(u64, u64)>,
) {
    let lang = language(english);
    let title = core::tr(
        paths,
        lang,
        "preparingJava",
        &[("major", &major.to_string())],
    );
    let mb = progress
        .map(|(done, _)| (done / 1_048_576).to_string())
        .unwrap_or_default();
    let total_mb = progress
        .map(|(_, total)| total.div_ceil(1_048_576).to_string())
        .unwrap_or_default();
    let message = core::tr(
        paths,
        lang,
        key,
        &[
            ("major", &major.to_string()),
            ("mb", &mb),
            ("totalMb", &total_mb),
        ],
    );
    let weak = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_activity_title(title.into());
            ui.set_activity_message(message.clone().into());
            ui.set_status(message.into());
            ui.set_activity_error(false);
            ui.set_activity_has_progress(progress.is_some());
            if let Some((done, total)) = progress {
                ui.set_activity_progress((done as f64 / total as f64).clamp(0.0, 1.0) as f32);
            }
            ui.set_activity_open(true);
            ui.set_busy(true);
        }
    });
}
fn memory_from_ratio(ratio: f32) -> i32 {
    2048 + (ratio.clamp(0.0, 1.0) * 14.0).round() as i32 * 1024
}

fn report(ui: &slint::Weak<AppWindow>, message: impl Into<String>, busy: bool) {
    let weak = ui.clone();
    let message = message.into();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_status(message.clone().into());
            ui.set_busy(busy);
            if ui.get_activity_open() {
                ui.set_activity_message(message.into());
                if !busy {
                    ui.set_activity_open(false);
                }
            }
        }
    });
}
fn show_activity(ui: &slint::Weak<AppWindow>, title: String, message: String, note: bool) {
    let weak = ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_activity_title(title.into());
            ui.set_activity_message(message.into());
            ui.set_activity_error(false);
            ui.set_activity_note(note);
            ui.set_activity_has_progress(false);
            ui.set_activity_progress(0.0);
            ui.set_activity_open(true);
        }
    });
}
fn report_error(ui: &slint::Weak<AppWindow>, paths: &Paths, english: &AtomicBool, message: String) {
    let weak = ui.clone();
    let title = core::tr(paths, language(english), "actionFailed", &[]);
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_status(message.clone().into());
            ui.set_busy(false);
            ui.set_activity_title(title.into());
            ui.set_activity_message(message.into());
            ui.set_activity_error(true);
            ui.set_activity_note(false);
            ui.set_activity_has_progress(false);
            ui.set_activity_open(true);
        }
    });
}
fn random_seed() -> i32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as i32
}
fn apply_accent(ui: &AppWindow, paths: &Paths, pack: &Pack) {
    let theme = theme::load(&paths.data);
    let choice = accent::choice(paths, pack);
    let color = accent::color(pack, &choice);
    let default_green = color == slint::Color::from_rgb_u8(11, 114, 41);
    ui.set_accent_hex(theme.accent_color.into());
    ui.set_ignore_pack_color(theme.ignore_pack_color);
    ui.set_saved_ignore_pack_color(theme.ignore_pack_color);
    ui.set_accent_color(color);
    ui.set_accent_is_default(default_green);
    ui.set_accent_soft_color(appearance::soft_color(color));
    ui.set_themed_icon(logo::icon(color, default_green));
}
fn apply_initial_accent(ui: &AppWindow, paths: &Paths) {
    let theme = theme::load(&paths.data);
    let color = accent::parse(&theme.accent_color)
        .unwrap_or_else(|| slint::Color::from_rgb_u8(11, 114, 41));
    let default_green = color == slint::Color::from_rgb_u8(11, 114, 41);
    ui.set_accent_hex(theme.accent_color.into());
    ui.set_ignore_pack_color(theme.ignore_pack_color);
    ui.set_saved_ignore_pack_color(theme.ignore_pack_color);
    ui.set_accent_color(color);
    ui.set_accent_is_default(default_green);
    ui.set_accent_soft_color(appearance::soft_color(color));
    ui.set_themed_icon(logo::icon(color, default_green));
}
fn template_values(
    paths: &Paths,
    pack: &Pack,
    name: &str,
    memory_mb: i32,
) -> std::collections::HashMap<&'static str, String> {
    let java = pack.java.unwrap_or(25).to_string();
    let java_path = java_runtime::installed_path(paths, pack.java.unwrap_or(25))
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "—".into());
    let memory = (memory_mb / 1024).to_string();
    let server_host = pack
        .server
        .rsplit_once(':')
        .map(|(host, _)| host)
        .unwrap_or(&pack.server)
        .to_owned();
    let server_port = pack
        .server
        .rsplit_once(':')
        .map(|(_, port)| port)
        .unwrap_or("25565")
        .to_owned();
    std::collections::HashMap::from([
        ("version", pack.version.clone()),
        ("server", pack.server.clone()),
        ("serverHost", server_host),
        ("serverPort", server_port),
        ("java", java.clone()),
        ("javaPath", java_path.clone()),
        ("memoryGb", memory.clone()),
        ("memoryMb", memory_mb.to_string()),
        ("name", name.to_owned()),
        ("packId", pack.id.clone()),
        ("instanceId", pack.instance_id.clone()),
        ("config.version", pack.version.clone()),
        ("config.server", pack.server.clone()),
        ("config.java", java),
        ("runtime.javaPath", java_path),
        ("runtime.memoryGb", memory),
    ])
}
fn update_card(ui: &AppWindow, paths: &Paths, pack: &Pack, _frame_tick: u64) {
    let info = &pack.v3;
    let language = if ui.get_english() { "en" } else { "ru" };
    let strings = info
        .translations
        .get(language)
        .or_else(|| info.translations.get(&info.default_language));
    let name = strings
        .and_then(|map| map.get(&info.name_key))
        .map(String::as_str)
        .unwrap_or(&pack.name);
    let values = template_values(paths, pack, name, ui.get_memory_mb());
    let mut archive = format_v3::asset_archive(paths, pack).ok();
    let video_prefix = format!("{}:{}:", pack.id, info.profile.sha256);
    media::retain(&video_prefix);
    static REGISTERED_FONTS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>,
    > = std::sync::OnceLock::new();
    let registered =
        REGISTERED_FONTS.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
    for font in info.appearance["fonts"].as_array().into_iter().flatten() {
        if let Some(asset) = font["asset"]
            .as_str()
            .filter(|p| !p.contains("..") && !p.contains('\\') && !p.starts_with('/'))
        {
            let key = paths
                .data
                .join("profiles")
                .join(&pack.id)
                .join(&info.profile.sha256)
                .join(asset);
            if registered.lock().unwrap().insert(key) {
                if let Some(bytes) = archive
                    .as_mut()
                    .and_then(|zip| format_v3::asset_bytes(zip, asset, 16 * 1024 * 1024))
                {
                    let mut collection = slint::fontique_012::shared_collection();
                    collection.register_fonts(
                        slint::fontique_012::fontique::Blob::new(std::sync::Arc::new(bytes)),
                        None,
                    );
                }
            }
        }
    }
    let mut layers = Vec::new();
    let mut has_media = false;
    let scene = appearance::home_scene(&info.appearance);
    for scene in scene.into_iter() {
        for layer in scene["layers"].as_array().into_iter().flatten() {
            let Some(rect) = layer["rect"].as_array().filter(|r| r.len() == 4) else {
                continue;
            };
            let coords = rect
                .iter()
                .map(|v| v.as_f64().unwrap_or(0.0) as f32)
                .collect::<Vec<_>>();
            if coords
                .iter()
                .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
            {
                continue;
            }
            let kind = layer["type"].as_str().unwrap_or("");
            has_media |= matches!(kind, "gif" | "video");
            let media_asset = layer["asset"].as_str();
            let picture = if kind == "svg" {
                let source = layer["source"].as_str().map(str::to_owned).or_else(|| {
                    layer["asset"]
                        .as_str()
                        .filter(|p| !p.contains("..") && !p.contains('\\') && !p.starts_with('/'))
                        .and_then(|p| {
                            archive
                                .as_mut()
                                .and_then(|zip| format_v3::asset_bytes(zip, p, 256 * 1024))
                        })
                        .and_then(|bytes| String::from_utf8(bytes).ok())
                });
                source.and_then(|source| {
                    appearance::load_svg_with_reader(
                        &source,
                        ui.get_accent_color(),
                        ui.get_accent_soft_color(),
                        strings.unwrap_or(&std::collections::HashMap::new()),
                        &values,
                        &info.appearance["splashWeights"],
                        ui.get_random_seed() as u64,
                        |asset| {
                            archive
                                .as_mut()
                                .and_then(|zip| format_v3::asset_bytes(zip, asset, 4 * 1024 * 1024))
                        },
                    )
                })
            } else if matches!(kind, "gif" | "video") {
                media_asset
                    .filter(|p| !p.contains("..") && !p.contains('\\') && !p.starts_with('/'))
                    .and_then(|p| {
                        let key = format!("{video_prefix}{p}");
                        media::frame(
                            &key,
                            || {
                                Some(media::MediaSource::Archive {
                                    path: format_v3::asset_path(paths, pack),
                                    asset: p.to_owned(),
                                })
                            },
                            !layer["player"].as_bool().unwrap_or(false),
                            layer["player"].as_bool().unwrap_or(false),
                        )
                    })
            } else {
                None
            }
            .unwrap_or_default();
            layers.push((
                layer["z"].as_i64().unwrap_or(0),
                CardLayer {
                    picture,
                    x: coords[0],
                    y: coords[1],
                    w: coords[2],
                    h: coords[3],
                    opacity: layer["opacity"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0) as f32,
                    video_key: media_asset
                        .filter(|_| matches!(kind, "gif" | "video"))
                        .map(|p| format!("{video_prefix}{p}"))
                        .unwrap_or_default()
                        .into(),
                    player: kind == "video" && layer["player"].as_bool().unwrap_or(false),
                    paused: media_asset
                        .map(|p| media::state(&format!("{video_prefix}{p}")).0)
                        .unwrap_or(false),
                    position: media_asset
                        .map_or(0., |p| media::timeline(&format!("{video_prefix}{p}")).0),
                    duration: media_asset
                        .map_or(0., |p| media::timeline(&format!("{video_prefix}{p}")).1),
                    muted: media_asset
                        .map(|p| media::state(&format!("{video_prefix}{p}")).1)
                        .unwrap_or(false),
                },
            ));
        }
    }
    layers.sort_by_key(|entry| entry.0);
    let layers = layers.into_iter().map(|entry| entry.1).collect::<Vec<_>>();
    ui.set_custom_card(!layers.is_empty());
    let prior = ui.get_card_layers();
    if prior.row_count() == layers.len() {
        for (index, layer) in layers.into_iter().enumerate() {
            prior.set_row_data(index, layer);
        }
    } else {
        ui.set_card_layers(ModelRc::new(VecModel::from(layers)));
    }
    ui.set_has_media(has_media);
}
fn pack_views(paths: &Paths, packs: &[Pack], english: bool) -> Vec<PackView> {
    packs
        .iter()
        .map(|p| {
            let installed = crate::core::installed_version(paths, p);
            let name =
                p.v3.translations
                    .get(if english { "en" } else { "ru" })
                    .and_then(|strings| strings.get(&p.v3.name_key))
                    .cloned()
                    .unwrap_or_else(|| p.name.clone());
            PackView {
                id: p.id.clone().into(),
                name: name.into(),
                version: p.version.clone().into(),
                installed_version: installed.clone().unwrap_or_default().into(),
                installed: installed.is_some(),
                content_only: p.content_only,
            }
        })
        .collect()
}
fn present_catalog(ui: &slint::Weak<AppWindow>, paths: &Paths, catalog: &Catalog) {
    let weak = ui.clone();
    let paths = paths.clone();
    let packs = catalog.packs.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            render_catalog(&ui, &paths, &packs, None);
        }
    });
}

fn render_catalog(ui: &AppWindow, paths: &Paths, packs: &[Pack], previous: Option<&Catalog>) {
    let selected = ui.get_packs().row_data(ui.get_selected_index() as usize);
    let index = selected
        .as_ref()
        .and_then(|view| packs.iter().position(|pack| pack.id == view.id.as_str()))
        .unwrap_or(0);
    ui.set_selected_index(index as i32);
    ui.set_packs(ModelRc::new(VecModel::from(pack_views(
        paths,
        packs,
        ui.get_english(),
    ))));
    let Some(pack) = packs.get(index) else {
        ui.set_custom_card(false);
        ui.set_has_media(false);
        ui.set_card_layers(ModelRc::new(VecModel::<CardLayer>::default()));
        media::clear();
        return;
    };
    let old = selected.and_then(|view| {
        previous?
            .packs
            .iter()
            .find(|item| item.id == view.id.as_str())
    });
    if old != Some(pack) {
        ui.set_random_seed(random_seed());
        apply_accent(ui, paths, pack);
        update_card(ui, paths, pack, 0);
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var_os("SLINT_BACKEND").is_none() {
        std::env::set_var("SLINT_BACKEND", "winit");
    }
    let paths = Paths::discover()?;
    std::fs::create_dir_all(paths.mc())?;
    let config = AppConfig::load(&paths)?;
    if std::env::var_os("SLINT_SCALE_FACTOR").is_none() {
        if let Some(scale) = config.ui_scale {
            std::env::set_var("SLINT_SCALE_FACTOR", scale.to_string());
        }
    }
    if std::env::args().any(|arg| arg == "--check-catalog") {
        let (catalog, online) = core::load_catalog(&paths, &config)?;
        println!("online={online} packs={}", catalog.packs.len());
        for pack in catalog.packs {
            println!("{} {} {}", pack.id, pack.version, pack.url);
        }
        return Ok(());
    }
    let saved = core::settings(&paths);
    let ui = AppWindow::new()?;
    apply_initial_accent(&ui, &paths);
    ui.set_accent_presets(ModelRc::new(VecModel::from(
        config
            .accent_presets
            .iter()
            .filter_map(|hex| {
                accent::parse(hex).map(|color| AccentPreset {
                    hex: accent::hex(color).into(),
                    color,
                })
            })
            .collect::<Vec<_>>(),
    )));
    ui.set_nickname(saved.nick.clone().into());
    ui.set_memory_mb(saved.memory_mb as i32);
    ui.set_ely_mode(saved.auth_mode == "ely");
    ui.set_english(saved.language == "en");
    ui.set_settings_open(saved.nick.is_empty());
    if let Ok(account) = core::ely_account(&paths, &config) {
        ui.set_ely_account(account.into());
    }
    apply_texts(&ui, &paths);
    ui.set_activity_title(
        core::tr(
            &paths,
            if saved.language == "en" { "en" } else { "ru" },
            "checkingUpdates",
            &[],
        )
        .into(),
    );
    ui.set_activity_message(
        core::tr(
            &paths,
            if saved.language == "en" { "en" } else { "ru" },
            "checking",
            &[],
        )
        .into(),
    );
    ui.set_activity_open(true);
    let preview_update = cfg!(debug_assertions) && std::env::var_os("LAA_PREVIEW_UPDATE").is_some();
    let preview_progress =
        cfg!(debug_assertions) && std::env::var_os("LAA_PREVIEW_PROGRESS").is_some();
    if preview_update {
        let lang = if saved.language == "en" { "en" } else { "ru" };
        ui.set_activity_title(core::tr(&paths, lang, "launcherUpdating", &[]).into());
        ui.set_activity_message(core::tr(&paths, lang, "preparingLauncherUpdate", &[]).into());
        ui.set_activity_note(true);
    }
    if preview_progress {
        let lang = if saved.language == "en" { "en" } else { "ru" };
        ui.set_activity_title(
            core::tr(&paths, lang, "updatingPack", &[("pack", "GT New Horizons")]).into(),
        );
        ui.set_activity_message(
            core::tr(
                &paths,
                lang,
                "downloadedOf",
                &[("mb", "64"), ("totalMb", "512")],
            )
            .into(),
        );
        ui.set_activity_progress(0.125);
        ui.set_activity_has_progress(true);
    }
    ui.set_status(
        core::tr(
            &paths,
            if saved.language == "en" { "en" } else { "ru" },
            "checking",
            &[],
        )
        .into(),
    );
    let catalog: Arc<Mutex<Option<Catalog>>> = Arc::new(Mutex::new(None));
    let refresh_timer = slint::Timer::default();
    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let config = config.clone();
        let catalog_ref = catalog.clone();
        let refreshing = Arc::new(AtomicBool::new(false));
        refresh_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(30),
            move || {
                if weak.upgrade().is_none_or(|ui| ui.get_busy())
                    || refreshing.swap(true, Ordering::AcqRel)
                {
                    return;
                }
                let weak = weak.clone();
                let paths = paths.clone();
                let config = config.clone();
                let catalog_ref = catalog_ref.clone();
                let refreshing = refreshing.clone();
                thread::spawn(move || {
                    let previous = catalog_ref.lock().unwrap().clone();
                    if let Ok(loaded) = core::refresh_catalog(&paths, &config, previous.as_ref()) {
                        if previous.as_ref() != Some(&loaded) {
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = weak.upgrade() {
                                    render_catalog(&ui, &paths, &loaded.packs, previous.as_ref());
                                    *catalog_ref.lock().unwrap() = Some(loaded);
                                }
                            });
                        }
                    }
                    refreshing.store(false, Ordering::Release);
                });
            },
        );
    }
    let english = Arc::new(AtomicBool::new(saved.language == "en"));
    let launch_busy = Arc::new(AtomicBool::new(false));
    let nickname_revision = Arc::new(AtomicU64::new(0));
    let launch_pending = Arc::new(AtomicBool::new(false));
    let seen_game = Arc::new(AtomicBool::new(false));
    let stop_requested = Arc::new(AtomicBool::new(false));
    let pending_since = Arc::new(Mutex::new(None::<Instant>));
    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let launch_pending = launch_pending.clone();
        let seen_game = seen_game.clone();
        let stop_requested = stop_requested.clone();
        let pending_since = pending_since.clone();
        thread::spawn(move || {
            let Ok(mut system) = System::new() else {
                return;
            };
            loop {
                let pids = game_process::running(&mut system, &paths.mc());
                let mut launch_timed_out = false;
                if !pids.is_empty() {
                    seen_game.store(true, Ordering::SeqCst);
                    if stop_requested.load(Ordering::SeqCst) {
                        game_process::stop(&system, &pids);
                    }
                } else if seen_game.swap(false, Ordering::SeqCst) {
                    launch_pending.store(false, Ordering::SeqCst);
                    stop_requested.store(false, Ordering::SeqCst);
                    *pending_since.lock().unwrap() = None;
                } else if launch_pending.load(Ordering::SeqCst) {
                    let elapsed = pending_since.lock().unwrap().as_ref().map(Instant::elapsed);
                    let timeout = if stop_requested.load(Ordering::SeqCst) {
                        30
                    } else {
                        900
                    };
                    if elapsed.is_some_and(|elapsed| elapsed >= Duration::from_secs(timeout)) {
                        launch_pending.store(false, Ordering::SeqCst);
                        stop_requested.store(false, Ordering::SeqCst);
                        *pending_since.lock().unwrap() = None;
                        launch_timed_out = true;
                    }
                }
                let active = !pids.is_empty() || launch_pending.load(Ordering::SeqCst);
                let game_detected = !pids.is_empty() && launch_pending.load(Ordering::SeqCst);
                let stopping = active && stop_requested.load(Ordering::SeqCst);
                let weak = weak.clone();
                let paths_ui = paths.clone();
                if slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        let was_running = ui.get_game_running();
                        ui.set_game_running(active);
                        ui.set_game_stopping(stopping);
                        if game_detected && ui.get_activity_open() && !ui.get_activity_error() {
                            ui.set_activity_open(false);
                            ui.set_status(
                                core::tr(
                                    &paths_ui,
                                    if ui.get_english() { "en" } else { "ru" },
                                    "gameReady",
                                    &[],
                                )
                                .into(),
                            );
                        }
                        if launch_timed_out {
                            ui.set_activity_title(
                                core::tr(
                                    &paths_ui,
                                    if ui.get_english() { "en" } else { "ru" },
                                    "actionFailed",
                                    &[],
                                )
                                .into(),
                            );
                            ui.set_activity_message(
                                core::tr(
                                    &paths_ui,
                                    if ui.get_english() { "en" } else { "ru" },
                                    "freesmGameStartTimedOut",
                                    &[],
                                )
                                .into(),
                            );
                            ui.set_activity_error(true);
                            ui.set_activity_open(true);
                        }
                        if was_running && !active && !ui.get_busy() {
                            ui.set_status(auth_status(&ui, &paths_ui).into());
                        }
                    }
                })
                .is_err()
                {
                    break;
                }
                thread::sleep(Duration::from_secs(2));
            }
        });
    }
    {
        let stop_requested = stop_requested.clone();
        let pending_since = pending_since.clone();
        let weak = ui.as_weak();
        ui.on_force_stop_game(move || {
            stop_requested.store(true, Ordering::SeqCst);
            *pending_since.lock().unwrap() = Some(Instant::now());
            if let Some(ui) = weak.upgrade() {
                ui.set_game_stopping(true);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_dismiss_activity(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_activity_open(false);
                ui.set_activity_error(false);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_memory_dragged(move |ratio| {
            if let Some(ui) = weak.upgrade() {
                ui.set_memory_mb(memory_from_ratio(ratio));
            }
        });
    }
    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        ui.on_auth_mode_changed(move |_| {
            if let Some(ui) = weak.upgrade() {
                if !ui.get_busy() {
                    ui.set_status(auth_status(&ui, &paths).into());
                }
            }
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let config = config.clone();
        let english = english.clone();
        let catalog_ref = catalog.clone();
        thread::spawn(move || {
            if preview_update || preview_progress {
                return;
            }
            let lang = language(&english);
            report(&weak, core::tr(&paths, lang, "checking", &[]), true);
            let update_error = match self_update::prepare(&paths, &config, |step| {
                let title = core::tr(&paths, lang, "launcherUpdating", &[]);
                let (message, progress) = match step {
                    self_update::UpdateProgress::Downloading(done, total) => {
                        let mb = (done / 1_048_576).to_string();
                        let total_mb = total.div_ceil(1_048_576).to_string();
                        (
                            core::tr(
                                &paths,
                                lang,
                                "downloadedOf",
                                &[("mb", &mb), ("totalMb", &total_mb)],
                            ),
                            Some((done, total)),
                        )
                    }
                    self_update::UpdateProgress::Installing => {
                        (core::tr(&paths, lang, "preparingLauncherUpdate", &[]), None)
                    }
                };
                let weak = weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.set_activity_title(title.into());
                        ui.set_activity_message(message.into());
                        ui.set_activity_note(true);
                        ui.set_activity_has_progress(progress.is_some());
                        if let Some((done, total)) = progress {
                            ui.set_activity_progress(if total == 0 {
                                0.0
                            } else {
                                (done as f64 / total as f64).clamp(0.0, 1.0) as f32
                            });
                        }
                        ui.set_activity_open(true);
                    }
                });
            }) {
                Ok(true) => {
                    report(
                        &weak,
                        core::tr(&paths, lang, "preparingLauncherUpdate", &[]),
                        true,
                    );
                    thread::sleep(Duration::from_millis(600));
                    let closing = weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = closing.upgrade() {
                            let _ = ui.hide();
                        }
                    });
                    return;
                }
                Ok(false) => None,
                Err(error) => Some(core::error_message(&paths, lang, &error)),
            };
            let cleanup_paths = paths.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_secs(3));
                for _ in 0..30 {
                    if self_update::cleanup_artifacts(&cleanup_paths).is_ok() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(500));
                }
            });
            // Optional configuration refresh must not hold up the pack list.
            {
                let paths = paths.clone();
                let config = config.clone();
                let weak = weak.clone();
                thread::spawn(move || {
                    if core::refresh_translations(&paths, &config, lang).is_ok() {
                        let path_text = paths.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                apply_texts(&ui, &path_text);
                            }
                        });
                    }
                    let other = if lang == "ru" { "en" } else { "ru" };
                    let _ = core::refresh_translations(&paths, &config, other);
                    let _ = core::AppConfig::refresh(&paths, &config);
                });
            }
            match core::load_catalog(&paths, &config) {
                Ok((loaded, online)) => {
                    present_catalog(&weak, &paths, &loaded);
                    let installed = loaded
                        .packs
                        .iter()
                        .filter(|p| {
                            core::installed_version(&paths, p).is_some()
                                && core::installed_version(&paths, p).as_deref() != Some(&p.version)
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    *catalog_ref.lock().unwrap() = Some(loaded);
                    if online {
                        for pack in installed {
                            show_activity(
                                &weak,
                                core::tr(
                                    &paths,
                                    language(&english),
                                    "updatingPack",
                                    &[("pack", &pack.name)],
                                ),
                                core::tr(
                                    &paths,
                                    language(&english),
                                    "preparing",
                                    &[("pack", &pack.name)],
                                ),
                                false,
                            );
                            if let Err(error) = update::install(&pack, &paths, |event| {
                                update_status(&weak, &paths, &english, event)
                            }) {
                                let detail =
                                    core::error_message(&paths, language(&english), &error);
                                report_error(
                                    &weak,
                                    &paths,
                                    &english,
                                    core::tr(
                                        &paths,
                                        language(&english),
                                        "updateError",
                                        &[("pack", &pack.name), ("error", &detail)],
                                    ),
                                );
                                return;
                            }
                        }
                    }
                    if let Some(c) = catalog_ref.lock().unwrap().as_ref() {
                        for pack in &c.packs {
                            if core::installed_version(&paths, pack).as_deref()
                                == Some(pack.version.as_str())
                            {
                                if let Err(error) = update::cleanup_installed_downloads(
                                    &paths,
                                    &pack.id,
                                    &pack.version,
                                    None,
                                ) {
                                    eprintln!("LAA pack download cleanup: {error:#}");
                                }
                            }
                        }
                        present_catalog(&weak, &paths, c);
                    }
                    if let Some(detail) = update_error {
                        report_error(
                            &weak,
                            &paths,
                            &english,
                            core::tr(
                                &paths,
                                language(&english),
                                "launcherUpdateCheckError",
                                &[("error", &detail)],
                            ),
                        );
                    } else {
                        report(
                            &weak,
                            core::tr(&paths, language(&english), "ready", &[]),
                            false,
                        );
                    }
                }
                Err(error) => {
                    let detail = core::error_message(&paths, language(&english), &error);
                    report_error(
                        &weak,
                        &paths,
                        &english,
                        core::tr(
                            &paths,
                            language(&english),
                            "catalogError",
                            &[("error", &detail)],
                        ),
                    );
                }
            }
        });
    }
    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let catalog_ref = catalog.clone();
        let english = english.clone();
        ui.on_language_changed(move |enabled| {
            english.store(enabled, Ordering::Relaxed);
            if let Some(ui) = weak.upgrade() {
                let mut settings = core::settings(&paths);
                settings.language = if enabled { "en" } else { "ru" }.into();
                let _ = core::save_settings(&paths, &settings);
                apply_texts(&ui, &paths);
                if !ui.get_busy() {
                    ui.set_status(auth_status(&ui, &paths).into());
                }
                if let Some(pack) = catalog_ref
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(|c| c.packs.get(ui.get_selected_index() as usize))
                {
                    update_card(&ui, &paths, pack, 0);
                }
                if let Some(catalog) = catalog_ref.lock().unwrap().as_ref() {
                    ui.set_packs(ModelRc::new(VecModel::from(pack_views(
                        &paths,
                        &catalog.packs,
                        ui.get_english(),
                    ))));
                }
            }
        });
    }
    {
        let weak = ui.as_weak();
        let catalog_ref = catalog.clone();
        let paths = paths.clone();
        ui.on_selected(move |index| {
            if let Some(c) = catalog_ref.lock().unwrap().as_ref() {
                if let Some(pack) = c.packs.get(index as usize) {
                    if let Some(ui) = weak.upgrade() {
                        apply_accent(&ui, &paths, pack);
                        ui.set_random_seed(random_seed());
                        update_card(&ui, &paths, pack, 0);
                    }
                }
            }
        });
    }
    {
        let weak = ui.as_weak();
        let catalog_ref = catalog.clone();
        let paths = paths.clone();
        let tick = std::cell::Cell::new(0u64);
        ui.on_media_tick(move || {
            tick.set(tick.get().wrapping_add(1));
            if let Some(ui) = weak.upgrade() {
                if let Some(pack) = catalog_ref
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(|c| c.packs.get(ui.get_selected_index() as usize))
                {
                    update_card(&ui, &paths, pack, tick.get());
                }
            }
        });
    }
    {
        let weak = ui.as_weak();
        let catalog_ref = catalog.clone();
        let paths = paths.clone();
        ui.on_video_seek(|key, fraction| media::seek(key.as_str(), fraction));
        ui.on_video_control(move |key, action| {
            let key = key.as_str();
            match action {
                0 => media::pause(key, !media::state(key).0),
                1 => media::muted(key, !media::state(key).1),
                2 => media::restart(key),
                _ => return,
            }
            if let Some(ui) = weak.upgrade() {
                if let Some(pack) = catalog_ref
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(|c| c.packs.get(ui.get_selected_index() as usize))
                {
                    update_card(&ui, &paths, pack, 0);
                }
            }
        });
    }
    {
        let paths = paths.clone();
        let config = config.clone();
        let weak = ui.as_weak();
        let english = english.clone();
        let nickname_revision = nickname_revision.clone();
        ui.on_save_settings(move |nick: SharedString, memory, ely, is_english| {
            nickname_revision.fetch_add(1, Ordering::SeqCst);
            let value = Settings {
                nick: nick.to_string(),
                memory_mb: ((memory / 1024).clamp(2, 16) * 1024) as u32,
                auth_mode: if ely { "ely" } else { "offline" }.into(),
                language: if is_english { "en" } else { "ru" }.into(),
            };
            let has_account = if ely {
                core::ely_account(&paths, &config).is_ok()
            } else {
                core::valid_nick(&value.nick)
            };
            let result = core::save_settings(&paths, &value).and_then(|_| {
                if has_account {
                    core::select_account(&paths, &value, &config)?;
                }
                Ok(())
            });
            if let Err(error) = result {
                report_error(
                    &weak,
                    &paths,
                    &english,
                    core::error_message(&paths, language(&english), &error),
                );
            }
        });
    }
    {
        let paths = paths.clone();
        let config = config.clone();
        let nickname_revision = nickname_revision.clone();
        ui.on_nickname_edited(move |nick, memory, ely, is_english| {
            let revision = nickname_revision.fetch_add(1, Ordering::SeqCst) + 1;
            let paths = paths.clone();
            let config = config.clone();
            let tracker = nickname_revision.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(450));
                if tracker.load(Ordering::SeqCst) != revision || ely || !core::valid_nick(&nick) {
                    return;
                }
                let value = Settings {
                    nick: nick.to_string(),
                    memory_mb: ((memory / 1024).clamp(2, 16) * 1024) as u32,
                    auth_mode: "offline".into(),
                    language: if is_english { "en" } else { "ru" }.into(),
                };
                let _ = core::save_settings(&paths, &value)
                    .and_then(|_| core::select_account(&paths, &value, &config).map(|_| ()));
            });
        });
    }
    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let config = config.clone();
        let english = english.clone();
        let catalog_ref = catalog.clone();
        let launch_busy = launch_busy.clone();
        let launch_pending = launch_pending.clone();
        let pending_since = pending_since.clone();
        ui.on_play(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            if ui.get_busy()
                || ui.get_game_running()
                || launch_busy.load(Ordering::SeqCst)
                || launch_pending.load(Ordering::SeqCst)
            {
                return;
            }
            let index = ui.get_selected_index() as usize;
            let pack = catalog_ref
                .lock()
                .unwrap()
                .as_ref()
                .and_then(|c| c.packs.get(index).cloned());
            let Some(pack) = pack else {
                ui.set_status(core::tr(&paths, language(&english), "packNotLoaded", &[]).into());
                return;
            };
            if pack.content_only {
                return;
            }
            let settings = Settings {
                nick: ui.get_nickname().to_string(),
                memory_mb: ((ui.get_memory_mb() / 1024).clamp(2, 16) * 1024) as u32,
                auth_mode: if ui.get_ely_mode() { "ely" } else { "offline" }.into(),
                language: if ui.get_english() { "en" } else { "ru" }.into(),
            };
            if settings.auth_mode == "offline" && !core::valid_nick(&settings.nick) {
                ui.set_settings_open(true);
                ui.set_nickname_invalid(true);
                return;
            }
            if settings.auth_mode == "ely" && core::ely_account(&paths, &config).is_err() {
                ui.set_settings_open(true);
                ui.set_status(core::tr(&paths, language(&english), "elyLoginRequired", &[]).into());
                return;
            }
            if launch_busy.swap(true, Ordering::SeqCst) {
                return;
            }
            ui.set_busy(true);
            let weak = weak.clone();
            let paths = paths.clone();
            let config = config.clone();
            let english = english.clone();
            let catalog_ref = catalog_ref.clone();
            let launch_busy = launch_busy.clone();
            let launch_pending = launch_pending.clone();
            let pending_since = pending_since.clone();
            thread::spawn(move || {
                let lang = language(&english);
                let args = &[("pack", pack.name.as_str())];
                let installing =
                    core::installed_version(&paths, &pack).as_deref() != Some(&pack.version);
                show_activity(
                    &weak,
                    core::tr(
                        &paths,
                        lang,
                        if installing {
                            "updatingPack"
                        } else {
                            "launching"
                        },
                        args,
                    ),
                    core::tr(&paths, lang, "preparing", args),
                    false,
                );
                if let Ok(mut system) = System::new() {
                    if !game_process::running(&mut system, &paths.mc()).is_empty() {
                        launch_busy.store(false, Ordering::SeqCst);
                        let _ = weak.upgrade_in_event_loop(|ui| {
                            ui.set_game_running(true);
                            ui.set_activity_open(false);
                            ui.set_busy(false);
                        });
                        return;
                    }
                }
                let result = (|| -> anyhow::Result<()> {
                    core::save_settings(&paths, &settings)?;
                    if installing {
                        update::install(&pack, &paths, |event| {
                            update_status(&weak, &paths, &english, event)
                        })?;
                    }
                    core::launch(&paths, &pack, &settings, &config, |key, major, progress| {
                        java_status(&weak, &paths, &english, key, major, progress);
                    })
                })();
                launch_busy.store(false, Ordering::SeqCst);
                match result {
                    Ok(()) => {
                        launch_pending.store(true, Ordering::SeqCst);
                        *pending_since.lock().unwrap() = Some(Instant::now());
                        show_activity(
                            &weak,
                            core::tr(&paths, language(&english), "waitingForGame", &[]),
                            core::tr(&paths, language(&english), "freesmFirstLaunchHint", &[]),
                            false,
                        );
                        let weak_running = weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak_running.upgrade() {
                                ui.set_game_running(true);
                                ui.set_busy(false);
                            }
                        });
                        if let Some(c) = catalog_ref.lock().unwrap().as_ref() {
                            present_catalog(&weak, &paths, c);
                        }
                    }
                    Err(e) => report_error(
                        &weak,
                        &paths,
                        &english,
                        core::error_message(&paths, language(&english), &e),
                    ),
                }
            });
        });
    }
    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let config = config.clone();
        let english = english.clone();
        let child_ref: Arc<Mutex<Option<std::process::Child>>> = Arc::new(Mutex::new(None));
        let login_url = Arc::new(Mutex::new(String::new()));
        let cancelled = Arc::new(AtomicBool::new(false));
        let login_active = Arc::new(AtomicBool::new(false));
        {
            let child_ref = child_ref.clone();
            let cancelled = cancelled.clone();
            let weak = weak.clone();
            ui.on_cancel_login(move || {
                cancelled.store(true, Ordering::SeqCst);
                if let Some(child) = child_ref.lock().unwrap().as_mut() {
                    let _ = child.kill();
                }
                if let Some(ui) = weak.upgrade() {
                    ui.set_login_open(false);
                }
            });
        }
        {
            let login_url = login_url.clone();
            let weak = weak.clone();
            ui.on_open_login_url(move || {
                let raw_url = login_url.lock().unwrap().clone();
                let code = weak
                    .upgrade()
                    .map(|ui| ui.get_login_code().to_string())
                    .unwrap_or_default();
                let url = ely_code_url(&raw_url, &code);
                if url.starts_with("https://") {
                    #[cfg(target_os = "windows")]
                    let _ = std::process::Command::new("rundll32.exe")
                        .args(["url.dll,FileProtocolHandler", &url])
                        .spawn();
                    #[cfg(target_os = "macos")]
                    let _ = std::process::Command::new("open").arg(&url).spawn();
                    #[cfg(target_os = "linux")]
                    let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
                }
            });
        }
        {
            let weak = weak.clone();
            ui.on_copy_login_code(move || {
                if let Some(ui) = weak.upgrade() {
                    let code = ui.get_login_code().to_string();
                    if !code.is_empty()
                        && arboard::Clipboard::new()
                            .and_then(|mut clipboard| clipboard.set_text(code))
                            .is_ok()
                    {
                        ui.set_login_code_copied(true);
                    }
                }
            });
        }
        ui.on_login_ely(move || {
            if login_active.swap(true, Ordering::SeqCst) {
                return;
            }
            cancelled.store(false, Ordering::SeqCst);
            if let Some(ui) = weak.upgrade() {
                ui.set_login_code("".into());
                ui.set_login_code_copied(false);
                ui.set_login_url("".into());
                ui.set_login_status(
                    core::tr(&paths, language(&english), "loginStarting", &[]).into(),
                );
                ui.set_login_open(true);
            }
            let weak = weak.clone();
            let paths = paths.clone();
            let config = config.clone();
            let english = english.clone();
            let child_ref = child_ref.clone();
            let login_url = login_url.clone();
            let cancelled = cancelled.clone();
            let login_active = login_active.clone();
            thread::spawn(move || {
                let result = (|| -> anyhow::Result<String> {
                    let mut child = core::start_ely_login(&paths, &config)?;
                    if cancelled.load(Ordering::SeqCst) {
                        let _ = child.kill();
                        let _ = child.wait();
                        anyhow::bail!("loginCancelled");
                    }
                    let stdout = child
                        .stdout
                        .take()
                        .ok_or_else(|| anyhow::anyhow!("loginStartFailed"))?;
                    *child_ref.lock().unwrap() = Some(child);
                    let mut result = None;
                    for line in BufReader::new(stdout).lines() {
                        let line = line?;
                        let Ok(event) = serde_json::from_str::<serde_json::Value>(&line) else {
                            continue;
                        };
                        match event["kind"].as_str() {
                            Some("code") => {
                                let url = event["url"].as_str().unwrap_or("").to_owned();
                                let code = event["code"].as_str().unwrap_or("").to_owned();
                                *login_url.lock().unwrap() = url.clone();
                                let weak = weak.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(ui) = weak.upgrade() {
                                        ui.set_login_url(url.into());
                                        ui.set_login_code(code.into());
                                    }
                                });
                            }
                            Some("success") => {
                                result = event["name"].as_str().map(str::to_owned);
                            }
                            Some("error") => {
                                let message = event["message"].as_str().unwrap_or("loginFailed");
                                if message == "loginRelayFailed" {
                                    anyhow::bail!("loginRelayFailed");
                                }
                                anyhow::bail!("loginFailed|detail={message}");
                            }
                            _ => {}
                        }
                    }
                    let mut child = child_ref.lock().unwrap().take().unwrap();
                    let status = child.wait()?;
                    if !status.success() {
                        anyhow::bail!("loginFailed|detail=Freesm Launcher exited with {status}");
                    }
                    let name = result
                        .ok_or_else(|| anyhow::anyhow!("loginFailed|detail=No account returned"))?;
                    let mut selected = core::settings(&paths);
                    selected.auth_mode = "ely".into();
                    core::select_account(&paths, &selected, &config)?;
                    Ok(name)
                })();
                // An error path may exit before waiting above; reap the process here.
                if let Some(mut child) = child_ref.lock().unwrap().take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                login_active.store(false, Ordering::SeqCst);
                if cancelled.load(Ordering::SeqCst) {
                    return;
                }
                match result {
                    Ok(name) => {
                        let connected = core::tr(
                            &paths,
                            language(&english),
                            "elyConnected",
                            &[("name", &name)],
                        );
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                ui.set_login_open(false);
                                ui.set_ely_account(name.into());
                                ui.set_status(connected.into());
                            }
                        });
                    }
                    Err(error) => {
                        let detail = core::error_message(&paths, language(&english), &error);
                        let weak_ui = weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak_ui.upgrade() {
                                ui.set_login_open(false);
                            }
                        });
                        report_error(&weak, &paths, &english, detail);
                    }
                }
            });
        });
    }
    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let config = config.clone();
        let english = english.clone();
        ui.on_open_freesm(move || {
            let weak = weak.clone();
            let paths = paths.clone();
            let config = config.clone();
            let english = english.clone();
            thread::spawn(move || match core::open_freesm(&paths, &config) {
                Ok(()) => report(
                    &weak,
                    core::tr(&paths, language(&english), "ready", &[]),
                    false,
                ),
                Err(e) => report_error(
                    &weak,
                    &paths,
                    &english,
                    core::error_message(&paths, language(&english), &e),
                ),
            });
        });
    }
    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let english = english.clone();
        let catalog_ref = catalog.clone();
        ui.on_accent_changed(move |choice| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let pack = catalog_ref
                .lock()
                .unwrap()
                .as_ref()
                .and_then(|catalog| catalog.packs.get(ui.get_selected_index() as usize))
                .cloned();
            let Some(pack) = pack else {
                return;
            };
            match accent::save(&paths, &choice, ui.get_ignore_pack_color()) {
                Ok(()) => {
                    apply_accent(&ui, &paths, &pack);
                    update_card(&ui, &paths, &pack, 0);
                    ui.set_accent_modal_open(false);
                }
                Err(error) => report_error(
                    &weak,
                    &paths,
                    &english,
                    core::error_message(&paths, language(&english), &error),
                ),
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_accent_preview(move |hex| {
            if let Some(ui) = weak.upgrade() {
                let color = accent::parse(&hex);
                ui.set_accent_valid(color.is_some());
                if let Some(color) = color {
                    ui.set_accent_preview_color(color);
                    let (hue, saturation, value) = accent::hsv(color);
                    ui.set_picker_hue(hue);
                    ui.set_picker_saturation(saturation);
                    ui.set_picker_value(value);
                    ui.set_picker_base_color(accent::from_hsv(hue, 1.0, 1.0));
                }
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_accent_pick_hue(move |hue| {
            if let Some(ui) = weak.upgrade() {
                ui.set_ignore_pack_color(true);
                let color =
                    accent::from_hsv(hue, ui.get_picker_saturation(), ui.get_picker_value());
                ui.set_accent_draft(accent::hex(color).into());
                ui.set_accent_preview_color(color);
                ui.set_accent_valid(true);
                ui.set_picker_hue(hue.clamp(0.0, 1.0));
                ui.set_picker_base_color(accent::from_hsv(hue, 1.0, 1.0));
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_accent_pick_sv(move |saturation, darkness| {
            if let Some(ui) = weak.upgrade() {
                ui.set_ignore_pack_color(true);
                let saturation = saturation.clamp(0.0, 1.0);
                let value = (1.0 - darkness).clamp(0.0, 1.0);
                let color = accent::from_hsv(ui.get_picker_hue(), saturation, value);
                ui.set_accent_draft(accent::hex(color).into());
                ui.set_accent_preview_color(color);
                ui.set_accent_valid(true);
                ui.set_picker_saturation(saturation);
                ui.set_picker_value(value);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let english = english.clone();
        ui.on_open_pack_editor(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let filename = if cfg!(target_os = "windows") {
                "laa-pack-editor.exe"
            } else {
                "laa-pack-editor"
            };
            let installed = paths.root.join("bin").join(filename);
            let executable = if installed.is_file() {
                installed
            } else {
                std::env::current_exe()
                    .unwrap_or_default()
                    .with_file_name(filename)
            };
            match std::process::Command::new(&executable).spawn() {
                Ok(_) => ui.set_status(core::tr(&paths, language(&english), "ready", &[]).into()),
                Err(error) => report_error(&weak, &paths, &english, error.to_string()),
            }
        });
    }
    ui.on_open_discord(move || {
        #[cfg(target_os = "windows")]
        let _ = std::process::Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", &config.discord_url])
            .spawn();
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open")
            .arg(&config.discord_url)
            .spawn();
        #[cfg(target_os = "linux")]
        let _ = std::process::Command::new("xdg-open")
            .arg(&config.discord_url)
            .spawn();
    });
    ui.show()?;
    let weak = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(16), move || {
        if let Some(ui) = weak.upgrade() {
            use slint::winit_030::WinitWindowAccessor;
            if let Some(Some(monitor)) = ui
                .window()
                .with_winit_window(|window| window.current_monitor())
            {
                let size = monitor.size();
                let width = ((size.width as f32 * 0.4).round() as u32).clamp(900, 1536);
                let height = (width * 2 / 3).min((size.height as f32 * 0.85) as u32);
                ui.window()
                    .set_size(slint::PhysicalSize::new(width, height));
                let position = monitor.position();
                ui.window().set_position(slint::PhysicalPosition::new(
                    position.x + (size.width as i32 - width as i32) / 2,
                    position.y + (size.height as i32 - height as i32) / 2,
                ));
            }
            #[cfg(target_os = "windows")]
            round_window(&ui);
        }
    });
    ui.run()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ely_code_url, memory_from_ratio};
    #[test]
    fn ely_page_receives_device_code() {
        assert_eq!(
            ely_code_url("https://account.ely.by/code", "ABCD-1234"),
            "https://account.ely.by/code?user_code=ABCD-1234"
        );
        assert_eq!(
            ely_code_url("https://example.com/code", "ABCD-1234"),
            "https://example.com/code"
        );
    }
    #[test]
    fn slider_stays_inside_memory_limits() {
        assert_eq!(memory_from_ratio(-2.0), 2048);
        assert_eq!(memory_from_ratio(0.0), 2048);
        assert_eq!(memory_from_ratio(1.0), 16384);
        assert_eq!(memory_from_ratio(3.0), 16384);
    }
}
