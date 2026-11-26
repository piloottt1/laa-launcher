use crate::core::{Pack, Paths};
use anyhow::{bail, Result};
use slint::Color;
use std::collections::HashMap;
use std::fs;

fn file(paths: &Paths) -> std::path::PathBuf {
    paths.data.join("launcher-accents.json")
}

fn choices(paths: &Paths) -> HashMap<String, String> {
    fs::read(file(paths))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn choice(paths: &Paths, pack: &Pack) -> String {
    choices(paths).get(&pack.id).cloned().unwrap_or_default()
}

pub fn parse(hex: &str) -> Option<Color> {
    let value = hex.strip_prefix('#')?;
    if value.len() != 6 || !value.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |start| u8::from_str_radix(&value[start..start + 2], 16).ok();
    Some(Color::from_rgb_u8(channel(0)?, channel(2)?, channel(4)?))
}

pub fn color(pack: &Pack, choice: &str) -> Color {
    if let Some(color) = parse(choice) {
        return color;
    }
    let hex = pack
        .v3
        .as_ref()
        .map(|info| info.accent_color.as_str())
        .unwrap_or("#0b7229");
    let color = parse(hex).unwrap_or_else(|| Color::from_rgb_u8(11, 114, 41));
    let max = color.red().max(color.green()).max(color.blue());
    let scale = if max > 168 { 168.0 / max as f32 } else { 1.0 };
    Color::from_rgb_u8(
        (color.red() as f32 * scale) as u8,
        (color.green() as f32 * scale) as u8,
        (color.blue() as f32 * scale) as u8,
    )
}

pub fn soft_color(color: Color, default_green: bool) -> Color {
    if default_green {
        return Color::from_rgb_u8(184, 237, 133);
    }
    let blend = |value: u8| (value as f32 * 0.3 + 255.0 * 0.7) as u8;
    Color::from_rgb_u8(
        blend(color.red()),
        blend(color.green()),
        blend(color.blue()),
    )
}

pub fn save(paths: &Paths, pack: &Pack, choice: &str) -> Result<()> {
    if !choice.is_empty() && parse(choice).is_none() {
        bail!("accentInvalid");
    }
    let mut choices = choices(paths);
    if choice.is_empty() {
        choices.remove(&pack.id);
    } else {
        choices.insert(pack.id.clone(), choice.to_owned());
    }
    fs::create_dir_all(&paths.data)?;
    let target = file(paths);
    let temp = target.with_extension("json.tmp");
    fs::write(&temp, serde_json::to_vec_pretty(&choices)?)?;
    if target.exists() {
        fs::remove_file(&target)?;
    }
    fs::rename(temp, target)?;
    Ok(())
}
