//! Theme presets and the colour and size values elements fall back on.

use std::collections::BTreeMap;

use super::model::{Theme, ThemePreset, Units};

pub(crate) const DEFAULT_FONT_FAMILY: &str =
    "Arial, 'Hiragino Sans', 'Yu Gothic', 'Noto Sans CJK JP', sans-serif";

/// The colour names every theme defines.
pub const COLOR_NAMES: [&str; 10] = [
    "background",
    "surface",
    "group",
    "primary",
    "on_primary",
    "accent",
    "text",
    "muted",
    "border",
    "connector",
];

fn preset_colors(preset: ThemePreset) -> [&'static str; 10] {
    match preset {
        ThemePreset::Light => [
            "#FFFFFF", "#F3F6FB", "#F8FAFC", "#2F5FD0", "#FFFFFF", "#D9731A", "#1F2933", "#5B6672",
            "#8492A6", "#3E4C59",
        ],
        ThemePreset::Dark => [
            "#111827", "#1F2937", "#172033", "#60A5FA", "#0B1220", "#F59E0B", "#F3F4F6", "#9CA3AF",
            "#4B5563", "#CBD5E1",
        ],
        ThemePreset::Print => [
            "#FFFFFF", "#FFFFFF", "#FFFFFF", "#000000", "#FFFFFF", "#000000", "#000000", "#333333",
            "#000000", "#000000",
        ],
    }
}

/// A theme with every value decided, lengths in points.
#[derive(Clone, Debug)]
pub(crate) struct ResolvedTheme {
    pub colors: BTreeMap<String, String>,
    pub font_family: String,
    pub font_size: f64,
    pub line_height: f64,
    pub corner_radius: f64,
    pub stroke_width: f64,
    pub padding: f64,
}

impl ResolvedTheme {
    pub(crate) fn new(theme: &Theme, units: Units) -> Self {
        let preset = theme.preset.unwrap_or_default();
        let mut colors = COLOR_NAMES
            .iter()
            .zip(preset_colors(preset))
            .map(|(name, color)| ((*name).to_owned(), color.to_owned()))
            .collect::<BTreeMap<_, _>>();
        for (name, value) in &theme.colors {
            if let Some(color) = hex_color(value) {
                colors.insert(name.clone(), color);
            }
        }
        let unit = units.points();
        let length = |value: Option<f64>, default: f64| {
            value
                .filter(|value| value.is_finite() && *value >= 0.0)
                .map_or(default, |value| value * unit)
        };
        Self {
            colors,
            font_family: theme
                .font_family
                .clone()
                .filter(|family| !family.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_FONT_FAMILY.to_owned()),
            font_size: length(theme.font_size, 10.5).max(1.0),
            line_height: theme
                .line_height
                .filter(|value| value.is_finite() && *value >= 0.8 && *value <= 4.0)
                .unwrap_or(1.3),
            corner_radius: length(theme.corner_radius, 6.0),
            stroke_width: length(theme.stroke_width, 1.2),
            padding: length(theme.padding, 6.0),
        }
    }

    /// `value` as `#RRGGBB`, `None` for `none`, or the theme colour it names.
    /// An unknown name falls back on `fallback`; the validator reports it.
    pub(crate) fn color(&self, value: Option<&str>, fallback: &str) -> Option<String> {
        let value = value.unwrap_or(fallback);
        if value.eq_ignore_ascii_case("none") {
            return None;
        }
        if let Some(color) = hex_color(value) {
            return Some(color);
        }
        self.colors
            .get(value)
            .or_else(|| self.colors.get(fallback))
            .cloned()
    }

    pub(crate) fn knows(&self, value: &str) -> bool {
        value.eq_ignore_ascii_case("none")
            || hex_color(value).is_some()
            || self.colors.contains_key(value)
    }
}

/// `#RGB` or `#RRGGBB` as upper-case `#RRGGBB`, read with the crate's shared
/// colour reader. Only these two forms are colours here: any other value is
/// looked up as a theme colour name.
pub(crate) fn hex_color(value: &str) -> Option<String> {
    let digits = value.strip_prefix('#')?;
    if !matches!(digits.len(), 3 | 6) || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    crate::svg::color::parse_paint_color(value).map(crate::svg::color::hex_rgb)
}

#[cfg(test)]
mod color_tests {
    use super::hex_color;

    #[test]
    fn only_hash_and_three_or_six_hex_digits_are_a_colour() {
        assert_eq!(hex_color("#2f5fd0").as_deref(), Some("#2F5FD0"));
        assert_eq!(hex_color("#2F5FD0").as_deref(), Some("#2F5FD0"));
        assert_eq!(hex_color("#a1c").as_deref(), Some("#AA11CC"));
        // Everything else is left to the theme's colour names.
        for value in [
            "",
            "#",
            "2f5fd0",
            "#2f5fd",
            "#2f5fd0ff",
            "#a1c8",
            "#ggg",
            "#+12",
            " #a1c",
            "#a1c ",
            "red",
            "primary",
            "none",
            "transparent",
            "rgb(1,2,3)",
            "#ａｂｃ",
        ] {
            assert_eq!(hex_color(value), None, "{value}");
        }
    }
}
