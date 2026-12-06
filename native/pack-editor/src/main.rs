#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

#[path = "../../shared/appearance.rs"]
mod appearance;
mod editor;
mod i18n;
#[path = "../../shared/logo.rs"]
mod logo;
#[path = "../../shared/media.rs"]
mod media;
#[path = "../../shared/template.rs"]
mod template;
#[path = "../../shared/theme.rs"]
mod theme;

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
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

fn editor_data() -> Result<PathBuf> {
    theme::data_dir().context("Editor data directory is unavailable")
}

fn recent_file(data: &Path) -> PathBuf {
    data.join("editor-last-project.txt")
}

fn save_recent(data: &Path, project: &Path) -> Result<()> {
    fs::create_dir_all(data)?;
    fs::write(recent_file(data), project.to_string_lossy().as_bytes())?;
    Ok(())
}

fn create_project(project: &Path) -> Result<()> {
    if project.join("profile.json").exists() {
        bail!("В этой папке уже есть profile.json");
    }
    fs::create_dir_all(project.join("lang"))?;
    fs::create_dir_all(project.join("assets"))?;
    let name = project
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("New Pack");
    let id = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_owned();
    let id = if id.is_empty() {
        "custom-pack".to_owned()
    } else {
        id
    };
    let profile = serde_json::json!({
        "schema": 1, "packId": id, "languages": ["ru", "en"], "defaultLanguage": "ru", "nameKey": "pack.name",
        "java": 25, "server": "", "accentColor": "#0b7229",
        "update": { "userWins": true, "keep": [], "packWins": ["mmc-pack.json", "instance.cfg"], "conflicts": "report" },
        "appearance": { "fonts": [], "scenes": [{ "id": "home", "layers": [] }] }
    });
    fs::write(
        project.join("profile.json"),
        serde_json::to_vec_pretty(&profile)?,
    )?;
    let language = serde_json::json!({ "pack.name": name });
    for code in ["ru", "en"] {
        fs::write(
            project.join("lang").join(format!("{code}.json")),
            serde_json::to_vec_pretty(&language)?,
        )?;
    }
    Ok(())
}

fn imported_project(data: &Path, archive: &Path) -> Result<PathBuf> {
    if !archive
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("laapack"))
    {
        bail!("Выбери файл .laapack");
    }
    let mut file = File::open(archive)?;
    if file.metadata()?.len() > 256 * 1024 * 1024 {
        bail!("Архив слишком большой");
    }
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
    let project = data
        .join("editor-projects")
        .join("imports")
        .join(&digest[..16]);
    import_project(&project, archive)?;
    Ok(project)
}

#[cfg(target_os = "windows")]
fn round_welcome(ui: &EditorWelcomeWindow) {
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

fn welcome() -> Result<Option<PathBuf>> {
    let data = editor_data()?;
    i18n::refresh_async(&data);
    let ui = EditorWelcomeWindow::new()?;
    ui.global::<I18n>().on_translate(i18n::translator(&data));
    let selected_theme = theme::load(&data);
    let icon_color = if selected_theme.ignore_pack_color {
        editor::parse_color(&selected_theme.accent_color)
    } else {
        slint::Color::from_rgb_u8(11, 114, 41)
    };
    ui.set_theme_accent(icon_color);
    ui.set_themed_icon(logo::icon(
        icon_color,
        icon_color == slint::Color::from_rgb_u8(11, 114, 41),
    ));
    let recent = fs::read_to_string(recent_file(&data))
        .ok()
        .map(PathBuf::from)
        .filter(|path| path.join("profile.json").is_file());
    if let Some(path) = &recent {
        ui.set_recent_path(path.to_string_lossy().to_string().into());
        ui.set_recent_name(
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Проект")
                .into(),
        );
    }
    let selected = Rc::new(RefCell::new(None));
    {
        let weak = ui.as_weak();
        let selected = selected.clone();
        let data = data.clone();
        ui.on_open_project(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let Some(project) = rfd::FileDialog::new().pick_folder() else {
                return;
            };
            if !project.join("profile.json").is_file() {
                ui.set_status(i18n::message("missing_profile").into());
                return;
            }
            let _ = save_recent(&data, &project);
            *selected.borrow_mut() = Some(project);
            let _ = ui.hide();
            let _ = slint::quit_event_loop();
        });
    }
    {
        let weak = ui.as_weak();
        let selected = selected.clone();
        let data = data.clone();
        ui.on_import_profile(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let Some(archive) = rfd::FileDialog::new()
                .add_filter("LAA Pack", &["laapack"])
                .pick_file()
            else {
                return;
            };
            match imported_project(&data, &archive) {
                Ok(project) => {
                    let _ = save_recent(&data, &project);
                    *selected.borrow_mut() = Some(project);
                    let _ = ui.hide();
                    let _ = slint::quit_event_loop();
                }
                Err(error) => ui.set_status(error.to_string().into()),
            }
        });
    }
    {
        let weak = ui.as_weak();
        let selected = selected.clone();
        let data = data.clone();
        ui.on_create_project(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let Some(project) = rfd::FileDialog::new().pick_folder() else {
                return;
            };
            match create_project(&project) {
                Ok(()) => {
                    let _ = save_recent(&data, &project);
                    *selected.borrow_mut() = Some(project);
                    let _ = ui.hide();
                    let _ = slint::quit_event_loop();
                }
                Err(error) => ui.set_status(error.to_string().into()),
            }
        });
    }
    if let Some(recent) = recent {
        let selected = selected.clone();
        let weak = ui.as_weak();
        ui.on_continue_project(move || {
            if let Some(ui) = weak.upgrade() {
                *selected.borrow_mut() = Some(recent.clone());
                let _ = ui.hide();
                let _ = slint::quit_event_loop();
            }
        });
    }
    let theme_timer = slint::Timer::default();
    {
        let current = Rc::new(RefCell::new(selected_theme));
        let current_language = Rc::new(RefCell::new(i18n::language(&data)));
        let current_revision = Rc::new(std::cell::Cell::new(i18n::revision()));
        let weak = ui.as_weak();
        let data = data.clone();
        theme_timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(300),
            move || {
                let language = i18n::language(&data);
                let revision = i18n::revision();
                if *current_language.borrow() != language || current_revision.get() != revision {
                    *current_language.borrow_mut() = language;
                    current_revision.set(revision);
                    if let Some(ui) = weak.upgrade() {
                        ui.global::<I18n>().on_translate(i18n::translator(&data));
                    }
                }
                let selected = theme::load(&data);
                if *current.borrow() == selected {
                    return;
                }
                *current.borrow_mut() = selected.clone();
                if let Some(ui) = weak.upgrade() {
                    let color = if selected.ignore_pack_color {
                        editor::parse_color(&selected.accent_color)
                    } else {
                        slint::Color::from_rgb_u8(11, 114, 41)
                    };
                    ui.set_theme_accent(color);
                    ui.set_themed_icon(logo::icon(
                        color,
                        color == slint::Color::from_rgb_u8(11, 114, 41),
                    ));
                }
            },
        );
    }
    ui.show()?;
    #[cfg(target_os = "windows")]
    {
        let weak = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(16), move || {
            if let Some(ui) = weak.upgrade() {
                round_welcome(&ui);
            }
        });
    }
    ui.run()?;
    let result = selected.borrow().clone();
    Ok(result)
}

fn run() -> Result<()> {
    #[cfg(windows)]
    std::thread::spawn(|| {
        if let Err(error) = media::ensure_ffmpeg() {
            eprintln!("LAA Pack Editor FFmpeg: {error:#}");
        }
    });
    let mut args = std::env::args_os().skip(1);
    let project = if let Some(argument) = args.next() {
        PathBuf::from(argument)
    } else if let Some(project) = welcome()? {
        project
    } else {
        return Ok(());
    };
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
    fn new_project_has_editor_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let project = temp.path().join("Example Pack");
        create_project(&project)?;
        let profile: serde_json::Value =
            serde_json::from_slice(&fs::read(project.join("profile.json"))?)?;
        assert_eq!(profile["packId"], "example-pack");
        assert!(project.join("lang/ru.json").is_file());
        assert!(project.join("lang/en.json").is_file());
        Ok(())
    }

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
