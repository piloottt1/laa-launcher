use serde_json::Value;
use std::path::Path;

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

pub fn translator(data: &Path) -> impl Fn(slint::SharedString) -> slint::SharedString + use<> {
    let source = if language(data) == "en" {
        include_str!("../i18n/en.json")
    } else {
        include_str!("../i18n/ru.json")
    };
    let values: Value = serde_json::from_str(source).expect("embedded editor translations");
    move |key| {
        values
            .get(key.as_str())
            .and_then(Value::as_str)
            .unwrap_or(key.as_str())
            .into()
    }
}

pub fn message(key: &str) -> String {
    let english = crate::theme::data_dir()
        .as_deref()
        .is_some_and(|data| language(data) == "en");
    let source = if english {
        include_str!("../i18n/en.json")
    } else {
        include_str!("../i18n/ru.json")
    };
    serde_json::from_str::<Value>(source)
        .ok()
        .and_then(|values| values.get(key)?.as_str().map(str::to_owned))
        .unwrap_or_else(|| key.to_owned())
}
