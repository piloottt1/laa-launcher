use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Once;

static STARTED: Once = Once::new();
static REVISION: AtomicU64 = AtomicU64::new(0);

pub fn language(data: &Path) -> &'static str {
    let selected = std::fs::read(data.join("launcher-settings.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| value.get("language")?.as_str().map(str::to_owned));
    if selected.as_deref() == Some("en") {
        "en"
    } else {
        "ru"
    }
}

fn config_dir(data: &Path) -> Option<PathBuf> {
    let root = data.parent()?;
    let packaged = root.join("config");
    if packaged.is_dir() {
        Some(packaged)
    } else {
        Some(root.join("native/config"))
    }
}

fn strings(data: &Path, lang: &str) -> Value {
    let embedded = if lang == "en" {
        include_str!("../i18n/en.json")
    } else {
        include_str!("../i18n/ru.json")
    };
    let mut defaults: Value = serde_json::from_str(embedded).expect("embedded editor translations");
    let remote = config_dir(data)
        .and_then(|dir| std::fs::read(dir.join(format!("i18n/editor/{lang}.json"))).ok())
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    if let (Some(defaults), Some(remote)) = (
        defaults.as_object_mut(),
        remote.as_ref().and_then(Value::as_object),
    ) {
        for (key, value) in remote {
            if value.is_string() {
                defaults.insert(key.clone(), value.clone());
            }
        }
    }
    defaults
}

pub fn translator(data: &Path) -> impl Fn(slint::SharedString) -> slint::SharedString + use<> {
    let values = strings(data, language(data));
    move |key| {
        values
            .get(key.as_str())
            .and_then(Value::as_str)
            .unwrap_or(key.as_str())
            .into()
    }
}

pub fn message(key: &str) -> String {
    crate::theme::data_dir()
        .map(|data| strings(&data, language(&data)))
        .and_then(|values| values.get(key)?.as_str().map(str::to_owned))
        .unwrap_or_else(|| key.to_owned())
}

pub fn revision() -> u64 {
    REVISION.load(Ordering::Acquire)
}

pub fn refresh_async(data: &Path) {
    let Some(config_dir) = config_dir(data) else {
        return;
    };
    STARTED.call_once(|| {
        std::thread::spawn(move || {
            let Ok(config) = std::fs::read(config_dir.join("launcher.json")) else {
                return;
            };
            let Ok(config) = serde_json::from_slice::<Value>(&config) else {
                return;
            };
            let Some(catalog) = config["catalogUrl"].as_str() else {
                return;
            };
            let Some(base) = catalog.strip_prefix("https://").and_then(|url| {
                url.rsplit_once('/')
                    .map(|(base, _)| format!("https://{base}"))
            }) else {
                return;
            };
            for lang in ["ru", "en"] {
                let Some(path) = config["editorTranslations"][lang].as_str() else {
                    continue;
                };
                if !path.starts_with("i18n/editor/")
                    || !path.ends_with(".json")
                    || path.contains('\\')
                    || path
                        .split('/')
                        .any(|part| part.is_empty() || part == "." || part == "..")
                {
                    continue;
                }
                let url = format!("{base}/{path}");
                let Ok(response) = ureq::get(&url)
                    .timeout(std::time::Duration::from_secs(8))
                    .call()
                else {
                    continue;
                };
                let Ok(bytes) = response
                    .into_reader()
                    .take(128 * 1024 + 1)
                    .bytes()
                    .collect::<std::io::Result<Vec<_>>>()
                else {
                    continue;
                };
                if bytes.len() > 128 * 1024 {
                    continue;
                }
                let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
                    continue;
                };
                if !value
                    .as_object()
                    .is_some_and(|map| map.values().all(Value::is_string))
                {
                    continue;
                }
                let dest = config_dir.join(path);
                if let Some(parent) = dest.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if std::fs::write(dest, bytes).is_ok() {
                    REVISION.fetch_add(1, Ordering::Release);
                }
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloaded_editor_strings_override_embedded_fallback() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let translations = root.path().join("config/i18n/editor");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&translations).unwrap();
        std::fs::write(
            translations.join("ru.json"),
            r#"{"save":"Сохранить с GitHub"}"#,
        )
        .unwrap();
        let values = strings(&data, "ru");
        assert_eq!(values["save"], "Сохранить с GitHub");
        assert!(values["welcome_title"].is_string());
    }
}
