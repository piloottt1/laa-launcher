use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub static SETTINGS_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Theme {
    #[serde(default = "default_accent_color")]
    pub accent_color: String,
    #[serde(default = "default_ignore_pack_color")]
    pub ignore_pack_color: bool,
}

fn default_ignore_pack_color() -> bool {
    true
}
fn default_accent_color() -> String {
    "#0b7229".into()
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            accent_color: "#0b7229".into(),
            ignore_pack_color: true,
        }
    }
}

pub fn data_dir() -> Option<PathBuf> {
    if let Ok(root) = std::env::var("LAA_TEST_ROOT") {
        return Some(PathBuf::from(root).join("data"));
    }
    let executable = std::env::current_exe().ok()?;
    let parent = executable.parent()?;
    let root = if parent.ends_with("bin") {
        parent.parent()?
    } else if parent.ends_with("debug") || parent.ends_with("release") {
        let target = parent.parent()?;
        if target.ends_with("target") {
            target.parent()?.parent()?
        } else {
            parent
        }
    } else {
        parent
    };
    Some(root.join("data"))
}

pub fn load(data: &Path) -> Theme {
    let current = std::fs::read(data.join("launcher-settings.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .filter(|value| value.get("accentColor").is_some())
        .and_then(|value| serde_json::from_value::<Theme>(value).ok())
        .filter(|theme| valid_color(&theme.accent_color));
    if let Some(theme) = current {
        return theme;
    }
    let legacy = std::fs::read(data.join("launcher-theme.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Theme>(&bytes).ok())
        .filter(|theme| valid_color(&theme.accent_color));
    if let Some(theme) = legacy {
        let _ = save(data, &theme);
        return theme;
    }
    Theme::default()
}

pub fn save(data: &Path, theme: &Theme) -> Result<()> {
    let _lock = SETTINGS_LOCK.lock().unwrap();
    std::fs::create_dir_all(data)?;
    let target = data.join("launcher-settings.json");
    let temporary = target.with_extension("json.tmp");
    let mut settings = std::fs::read(&target)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    settings["accentColor"] = serde_json::json!(theme.accent_color);
    settings["ignorePackColor"] = serde_json::json!(theme.ignore_pack_color);
    std::fs::write(&temporary, serde_json::to_vec_pretty(&settings)?)?;
    std::fs::rename(&temporary, &target).or_else(|_| {
        std::fs::remove_file(&target)?;
        std::fs::rename(&temporary, &target)
    })?;
    let old = data.join("launcher-theme.json");
    if old.is_file() {
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

pub fn valid_color(color: &str) -> bool {
    color.len() == 7
        && color.starts_with('#')
        && color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_one_theme_for_both_programs() -> Result<()> {
        let root = tempfile::tempdir()?;
        let selected = Theme {
            accent_color: "#95435E".into(),
            ignore_pack_color: false,
        };
        save(root.path(), &selected)?;
        let restored = load(root.path());
        assert_eq!(restored.accent_color, "#95435E");
        assert!(!restored.ignore_pack_color);
        assert!(!root.path().join("launcher-theme.json").exists());
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.path().join("launcher-settings.json"))?)?;
        assert_eq!(saved["accentColor"], "#95435E");
        Ok(())
    }
    #[test]
    fn migrates_theme_without_losing_account_settings() -> Result<()> {
        let root = tempfile::tempdir()?;
        std::fs::write(
            root.path().join("launcher-settings.json"),
            br#"{"nick":"Player_1","memoryMb":6144}"#,
        )?;
        std::fs::write(
            root.path().join("launcher-theme.json"),
            br##"{"accentColor":"#694A90","ignorePackColor":false}"##,
        )?;
        assert_eq!(load(root.path()).accent_color, "#694A90");
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.path().join("launcher-settings.json"))?)?;
        assert_eq!(saved["nick"], "Player_1");
        assert_eq!(saved["accentColor"], "#694A90");
        assert!(!root.path().join("launcher-theme.json").exists());
        Ok(())
    }
}
