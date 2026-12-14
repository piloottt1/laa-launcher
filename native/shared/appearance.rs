use base64::Engine;
use slint::{Color, Image};
use std::collections::HashMap;
use std::path::Path;

pub fn hex(color: Color) -> String {
    format!(
        "#{:02X}{:02X}{:02X}",
        color.red(),
        color.green(),
        color.blue()
    )
}

pub fn soft_color(color: Color) -> Color {
    if color == Color::from_rgb_u8(11, 114, 41) {
        return Color::from_rgb_u8(184, 237, 133);
    }
    let blend = |channel: u8| (channel as f32 * 0.3 + 255.0 * 0.7) as u8;
    Color::from_rgb_u8(
        blend(color.red()),
        blend(color.green()),
        blend(color.blue()),
    )
}

pub fn home_scene_index(scenes: &[serde_json::Value]) -> usize {
    scenes
        .iter()
        .position(|scene| scene["id"] == "home")
        .unwrap_or(0)
}

pub fn home_scene(appearance: &serde_json::Value) -> Option<&serde_json::Value> {
    let scenes = appearance["scenes"].as_array()?;
    scenes.get(home_scene_index(scenes))
}

pub fn load_svg(
    source: &str,
    assets: &Path,
    accent: Color,
    soft: Color,
    translations: &HashMap<String, String>,
    values: &HashMap<&str, String>,
    weights: &serde_json::Value,
    seed: u64,
) -> Option<Image> {
    load_svg_with_reader(
        source,
        accent,
        soft,
        translations,
        values,
        weights,
        seed,
        |asset| std::fs::read(assets.join(asset)).ok(),
    )
}

pub fn load_svg_with_reader(
    source: &str,
    accent: Color,
    soft: Color,
    translations: &HashMap<String, String>,
    values: &HashMap<&str, String>,
    weights: &serde_json::Value,
    seed: u64,
    mut read_asset: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Option<Image> {
    if source.len() > 256 * 1024 {
        return None;
    }
    let mut expanded = String::new();
    let mut rest = source;
    while let Some(open) = rest.find('{') {
        expanded.push_str(&rest[..open]);
        let token_start = &rest[open + 1..];
        let Some(close) = token_start.find('}') else {
            expanded.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let token = &token_start[..close];
        let replacement = if let Some(key) = token.strip_prefix("text:") {
            let content = translations.get(key)?;
            let rendered = crate::template::render(content, translations, values, weights, seed);
            Some(
                rendered
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
                    .replace('"', "&quot;")
                    .replace('\n', "</tspan><tspan x=\"0\" dy=\"1.15em\">"),
            )
        } else if let Some(asset) = token.strip_prefix("asset:") {
            if asset.is_empty()
                || asset.contains('\\')
                || asset.contains(':')
                || asset
                    .split('/')
                    .any(|part| part.is_empty() || part == "." || part == "..")
            {
                return None;
            }
            let mime = match Path::new(asset)
                .extension()?
                .to_str()?
                .to_ascii_lowercase()
                .as_str()
            {
                "png" => "image/png",
                "jpg" | "jpeg" => "image/jpeg",
                "webp" => "image/webp",
                _ => return None,
            };
            let bytes = read_asset(asset)?;
            if bytes.len() > 4 * 1024 * 1024 {
                return None;
            }
            Some(format!(
                "data:{mime};base64,{}",
                base64::engine::general_purpose::STANDARD.encode(bytes)
            ))
        } else {
            None
        };
        if let Some(replacement) = replacement {
            expanded.push_str(&replacement);
        } else {
            expanded.push_str(&rest[open..open + close + 2]);
        }
        rest = &token_start[close + 1..];
    }
    expanded.push_str(rest);
    let scale = |factor: f32| {
        Color::from_rgb_u8(
            (accent.red() as f32 * factor).min(255.0) as u8,
            (accent.green() as f32 * factor).min(255.0) as u8,
            (accent.blue() as f32 * factor).min(255.0) as u8,
        )
    };
    let rendered = expanded
        .replace("{accentDark}", &hex(scale(0.65)))
        .replace("{accentBright}", &hex(scale(1.2)))
        .replace("{accentSoft}", &hex(soft))
        .replace("{accent}", &hex(accent));
    (rendered.len() <= 8 * 1024 * 1024)
        .then(|| Image::load_from_svg_data(rendered.as_bytes()).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn themed_svg_uses_selected_accent() {
        let directory = tempfile::tempdir().unwrap();
        let source = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><defs><linearGradient id="g"><stop offset="0" stop-color="{accentDark}"/><stop offset="1" stop-color="{accentBright}"/></linearGradient></defs><rect width="100" height="50" fill="url(#g)"/><text><tspan x="0">{text:headline}</tspan></text></svg>"#;
        let accent = Color::from_rgb_u8(35, 106, 154);
        let translations = HashMap::from([("headline".into(), "Hello & world\nagain".into())]);
        assert!(load_svg(
            source,
            directory.path(),
            accent,
            soft_color(accent),
            &translations,
            &HashMap::new(),
            &serde_json::Value::Null,
            0
        )
        .is_some());
    }
}
