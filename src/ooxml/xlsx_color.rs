//! SpreadsheetML colours: `rgb`, `theme` with a `tint`, and `indexed`.

use std::collections::HashMap;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::error::{Error, Result};
use crate::ooxml::{attribute, local_name};

/// SpreadsheetML numbers the theme colours with the light and dark pairs
/// swapped relative to the theme part.
const THEME_NAMES: [&str; 12] = [
    "lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6",
    "hlink", "folHlink",
];

/// Excel's default 56-colour palette, which number formats name `[Color1]` to
/// `[Color56]`. `indexed="8"` is its first colour; 0 to 7 repeat the first
/// eight.
pub(super) const DEFAULT_PALETTE: [&str; 56] = [
    "#000000", "#FFFFFF", "#FF0000", "#00FF00", "#0000FF", "#FFFF00", "#FF00FF", "#00FFFF",
    "#800000", "#008000", "#000080", "#808000", "#800080", "#008080", "#C0C0C0", "#808080",
    "#9999FF", "#993366", "#FFFFCC", "#CCFFFF", "#660066", "#FF8080", "#0066CC", "#CCCCFF",
    "#000080", "#FF00FF", "#FFFF00", "#00FFFF", "#800080", "#800000", "#008080", "#0000FF",
    "#00CCFF", "#CCFFFF", "#CCFFCC", "#FFFF99", "#99CCFF", "#FF99CC", "#CC99FF", "#FFCC99",
    "#3366FF", "#33CCCC", "#99CC00", "#FFCC00", "#FF9900", "#FF6600", "#666699", "#969696",
    "#003366", "#339966", "#003300", "#333300", "#993300", "#993366", "#333399", "#333333",
];

/// What a workbook's colour elements refer to: its theme, and the palette of
/// `<indexedColors>` when it has one of its own.
#[derive(Clone, Debug, Default)]
pub(super) struct Palette {
    theme: HashMap<String, String>,
    indexed: Vec<String>,
}

impl Palette {
    pub(super) fn new(
        theme: HashMap<String, String>,
        styles_xml: Option<&[u8]>,
        max_events: usize,
    ) -> Result<Self> {
        let indexed = match styles_xml {
            Some(xml) => parse_indexed_colors(xml, max_events)?,
            None => Vec::new(),
        };
        Ok(Self { theme, indexed })
    }

    pub(super) fn theme(&self) -> &HashMap<String, String> {
        &self.theme
    }

    /// A colour element (`<color rgb="FF376092"/>`, `<fgColor theme="4"
    /// tint="0.6"/>`, `<bgColor indexed="13"/>`) as `#RRGGBB`. `None` when it
    /// names no colour (`auto="1"`), so the caller keeps its default.
    pub(super) fn color(&self, start: &BytesStart<'_>) -> Option<String> {
        let base = if let Some(rgb) = attribute(start, b"rgb") {
            let hex = rgb.trim().trim_start_matches('#');
            let hex = if hex.len() == 8 { hex.get(2..)? } else { hex };
            (hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
                .then(|| format!("#{}", hex.to_ascii_uppercase()))?
        } else if let Some(index) = attribute(start, b"theme") {
            let name = THEME_NAMES.get(index.trim().parse::<usize>().ok()?)?;
            self.theme.get(*name)?.clone()
        } else {
            self.indexed_color(attribute(start, b"indexed")?.trim().parse().ok()?)?
        };
        let tint = attribute(start, b"tint")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|tint| tint.is_finite())
            .unwrap_or(0.0);
        Some(if tint == 0.0 {
            base
        } else {
            apply_tint(&base, tint)
        })
    }

    /// A colour of the theme by its number, as `theme` and `tint` give it.
    pub(super) fn theme_color(&self, index: usize, tint: f64) -> Option<String> {
        let base = self.theme.get(*THEME_NAMES.get(index)?)?;
        Some(if tint == 0.0 {
            base.clone()
        } else {
            apply_tint(base, tint)
        })
    }

    fn indexed_color(&self, index: usize) -> Option<String> {
        if let Some(color) = self.indexed.get(index) {
            return Some(color.clone());
        }
        match index {
            0..=7 => DEFAULT_PALETTE.get(index),
            8..=63 => DEFAULT_PALETTE.get(index - 8),
            // The window's text and background.
            64 => Some(&"#000000"),
            65 => Some(&"#FFFFFF"),
            _ => None,
        }
        .map(|color| (*color).to_owned())
    }
}

fn parse_indexed_colors(xml: &[u8], max_events: usize) -> Result<Vec<String>> {
    if !xml
        .windows(b"indexedColors".len())
        .any(|window| window == b"indexedColors")
    {
        return Ok(Vec::new());
    }
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut inside = false;
    let mut colors = Vec::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "styles.xml event limit exceeded".into(),
            ));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) if local_name(start.name().as_ref()) == b"indexedColors" => {
                inside = true;
            }
            Event::Start(start) | Event::Empty(start)
                if inside && local_name(start.name().as_ref()) == b"rgbColor" =>
            {
                if colors.len() < 256 {
                    let color = Palette::default().color(&start);
                    colors.push(color.unwrap_or_else(|| "#000000".into()));
                }
            }
            Event::End(end) if local_name(end.name().as_ref()) == b"indexedColors" => break,
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(colors)
}

/// The even colour a pattern fill gives a cell: `foreground` drawn over
/// `background` in the share of the cell the pattern covers.
pub(super) fn pattern_color(
    pattern: Option<&str>,
    foreground: Option<&str>,
    background: Option<&str>,
) -> Option<String> {
    let share = match pattern {
        None | Some("none") => return None,
        Some("solid") => return foreground.map(str::to_owned),
        Some("darkGray") => 0.75,
        Some("mediumGray") => 0.5,
        Some("lightGray") => 0.25,
        Some("gray125") => 0.125,
        Some("gray0625") => 0.0625,
        Some("darkGrid") => 0.5,
        Some("darkTrellis") => 0.75,
        Some("lightTrellis") => 0.375,
        Some(name) if name.starts_with("dark") => 0.5,
        Some(_) => 0.25,
    };
    Some(mix(
        background.unwrap_or("#FFFFFF"),
        foreground.unwrap_or("#000000"),
        share,
    ))
}

fn channels(hex: &str) -> [f64; 3] {
    [1, 3, 5].map(|at| {
        hex.get(at..at + 2)
            .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            .map_or(0.0, f64::from)
    })
}

pub(super) fn mix(under: &str, over: &str, share: f64) -> String {
    let (under, over) = (channels(under), channels(over));
    let channel =
        |index: usize| (under[index] + (over[index] - under[index]) * share).round() as u8;
    format!("#{:02X}{:02X}{:02X}", channel(0), channel(1), channel(2))
}

/// Excel's tint: towards black for a negative value, towards white for a
/// positive one, in lightness.
fn apply_tint(hex: &str, tint: f64) -> String {
    let channel = |index: usize| {
        u8::from_str_radix(hex.get(1 + index * 2..3 + index * 2).unwrap_or("00"), 16).unwrap_or(0)
            as f64
            / 255.0
    };
    let (r, g, b) = (channel(0), channel(1), channel(2));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let mut lightness = (max + min) / 2.0;
    let delta = max - min;
    let saturation = if delta == 0.0 {
        0.0
    } else {
        delta / (1.0 - (2.0 * lightness - 1.0).abs())
    };
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    lightness = if tint < 0.0 {
        lightness * (1.0 + tint)
    } else {
        lightness * (1.0 - tint) + tint
    }
    .clamp(0.0, 1.0);
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let x = chroma * (1.0 - ((hue / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = lightness - chroma / 2.0;
    let (r, g, b) = match hue as u32 / 60 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let byte = |value: f64| ((value + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    format!("#{:02X}{:02X}{:02X}", byte(r), byte(g), byte(b))
}
