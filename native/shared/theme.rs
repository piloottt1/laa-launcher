use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Theme {
    pub accent_color: String,
    #[serde(default = "default_ignore_pack_color")]
    pub ignore_pack_color: bool,
}

fn default_ignore_pack_color() -> bool {
    true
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
    std::fs::read(data.join("launcher-theme.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Theme>(&bytes).ok())
        .filter(|theme| valid_color(&theme.accent_color))
        .unwrap_or_default()
}

pub fn save(data: &Path, theme: &Theme) -> Result<()> {
    std::fs::create_dir_all(data)?;
    let target = data.join("launcher-theme.json");
    let temporary = target.with_extension("json.tmp");
    std::fs::write(&temporary, serde_json::to_vec_pretty(theme)?)?;
    std::fs::rename(&temporary, &target).or_else(|_| {
        std::fs::remove_file(&target)?;
        std::fs::rename(&temporary, &target)
    })?;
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
        Ok(())
    }
}
