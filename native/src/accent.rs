use crate::core::{Pack, Paths};
use crate::theme;
use anyhow::{bail, Result};
use slint::Color;

pub fn choice(paths: &Paths, _pack: &Pack) -> String {
    let theme = theme::load(&paths.data);
    if theme.ignore_pack_color {
        theme.accent_color
    } else {
        String::new()
    }
}

pub fn parse(hex: &str) -> Option<Color> {
    let value = hex.strip_prefix('#')?;
    if value.len() != 6 || !value.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |start| u8::from_str_radix(&value[start..start + 2], 16).ok();
    Some(Color::from_rgb_u8(channel(0)?, channel(2)?, channel(4)?))
}

pub fn hsv(color: Color) -> (f32, f32, f32) {
    let (r, g, b) = (
        color.red() as f32 / 255.0,
        color.green() as f32 / 255.0,
        color.blue() as f32 / 255.0,
    );
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / delta).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / delta + 2.0) / 6.0
    } else {
        ((r - g) / delta + 4.0) / 6.0
    };
    (hue, if max == 0.0 { 0.0 } else { delta / max }, max)
}

pub fn from_hsv(hue: f32, saturation: f32, value: f32) -> Color {
    let h = hue.clamp(0.0, 1.0) * 6.0;
    let s = saturation.clamp(0.0, 1.0);
    let v = value.clamp(0.0, 1.0);
    let chroma = v * s;
    let x = chroma * (1.0 - ((h % 2.0) - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let m = v - chroma;
    Color::from_rgb_u8(
        ((r + m) * 255.0).round() as u8,
        ((g + m) * 255.0).round() as u8,
        ((b + m) * 255.0).round() as u8,
    )
}

pub fn hex(color: Color) -> String {
    format!(
        "#{:02X}{:02X}{:02X}",
        color.red(),
        color.green(),
        color.blue()
    )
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
    if hex.eq_ignore_ascii_case("#00bf13") {
        return Color::from_rgb_u8(11, 114, 41);
    }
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

pub fn save(paths: &Paths, choice: &str, ignore_pack_color: bool) -> Result<()> {
    if parse(choice).is_none() {
        bail!("accentInvalid");
    }
    theme::save(
        &paths.data,
        &theme::Theme {
            accent_color: choice.to_owned(),
            ignore_pack_color,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hue_picker_round_trips_custom_color() {
        let color = parse("#95435E").unwrap();
        let (hue, saturation, value) = hsv(color);
        assert_eq!(hex(from_hsv(hue, saturation, value)), "#95435E");
    }
}
