//! What VML says about pictures and colours. Word writes it for older shapes
//! and watermarks, Excel for form controls, embedded objects and the pictures
//! of headers and footers.

use std::fmt::Write as _;

use crate::ir::ImageColorEffect;
use crate::xml_escape::attr;

/// What `<v:imagedata>` cuts from a picture and does to its colours.
#[derive(Clone, Debug, Default)]
pub(super) struct PictureLook {
    /// From the left, the top, the right and the bottom, as shares.
    crop: [f64; 4],
    pub(super) effects: Vec<ImageColorEffect>,
}

impl PictureLook {
    /// From the attributes of the element, by name.
    pub(super) fn read(attribute: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            crop: ["cropleft", "croptop", "cropright", "cropbottom"].map(|side| {
                attribute(side)
                    .and_then(|share| fraction(&share))
                    .unwrap_or(0.0)
            }),
            effects: picture_effects(attribute),
        }
    }

    /// What is cut off, if anything.
    pub(super) fn crop(&self) -> Option<[f64; 4]> {
        let [left, top, right, bottom] = self.crop;
        let cuts = self.crop.iter().any(|share| share.abs() > 1e-9);
        (cuts && left + right < 0.999 && top + bottom < 0.999).then_some(self.crop)
    }

    /// The picture of a relationship as DrawingML has it in a `blipFill`.
    pub(super) fn fill(&self, relationship: &str) -> String {
        let share = |value: f64| (value * 100_000.0).round();
        let mut xml = format!(r#"<a:blip r:embed="{}">"#, attr(relationship));
        for effect in &self.effects {
            let _ = match effect {
                ImageColorEffect::Threshold { level } => {
                    write!(xml, r#"<a:biLevel thresh="{}"/>"#, share(*level))
                }
                ImageColorEffect::Grayscale => write!(xml, "<a:grayscl/>"),
                ImageColorEffect::Luminance {
                    brightness,
                    contrast,
                } => write!(
                    xml,
                    r#"<a:lum bright="{}" contrast="{}"/>"#,
                    share(*brightness),
                    share(*contrast)
                ),
                _ => Ok(()),
            };
        }
        let [left, top, right, bottom] = self.crop.map(share);
        let _ = write!(
            xml,
            r#"</a:blip><a:srcRect l="{left}" t="{top}" r="{right}" b="{bottom}"/>"#
        );
        xml
    }
}

/// `.2`, `20%` or `13107f`, 65,536ths.
pub(super) fn fraction(value: &str) -> Option<f64> {
    let value = value.trim();
    let share = if let Some(value) = value.strip_suffix('f') {
        value.parse::<f64>().ok()? / 65_536.0
    } else if let Some(value) = value.strip_suffix('%') {
        value.parse::<f64>().ok()? / 100.0
    } else {
        value.parse::<f64>().ok()?
    };
    share.is_finite().then(|| share.clamp(-1.0, 1.0))
}

/// What `<v:imagedata>` does to the colours of its picture.
/// Word writes a washed-out picture as `gain="19661f" blacklevel="22938f"`.
fn picture_effects(attribute: impl Fn(&str) -> Option<String>) -> Vec<ImageColorEffect> {
    let number = |name: &str| {
        let value = attribute(name)?;
        let value = value.trim();
        let (value, unit) = match value.strip_suffix('f') {
            Some(value) => (value, 65_536.0),
            None => (value, 1.0),
        };
        value
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map(|value| value / unit)
    };
    let gain = number("gain").unwrap_or(1.0).max(0.0);
    let contrast = if gain > 1.0 {
        1.0 - 1.0 / gain
    } else {
        gain - 1.0
    };
    let brightness = (number("blacklevel").unwrap_or(0.0) * 2.0).clamp(-1.0, 1.0);
    let mut effects = Vec::new();
    if attribute("bilevel").is_some_and(|value| is_true(&value)) {
        effects.push(ImageColorEffect::Threshold { level: 0.5 });
    } else if attribute("grayscale").is_some_and(|value| is_true(&value)) {
        effects.push(ImageColorEffect::Grayscale);
    }
    if contrast != 0.0 || brightness != 0.0 {
        effects.push(ImageColorEffect::Luminance {
            brightness,
            contrast,
        });
    }
    effects
}

/// `#rrggbb`, `#rgb` or a name, with the palette index that Office writes after it.
pub(super) fn color_value(value: &str) -> Option<String> {
    let value = value.split_whitespace().next()?;
    if let Some(hex) = value.strip_prefix('#') {
        return match hex.len() {
            6 if hex.is_ascii() => Some(hex.to_ascii_uppercase()),
            3 if hex.is_ascii() => Some(
                hex.chars()
                    .flat_map(|digit| [digit, digit])
                    .collect::<String>()
                    .to_ascii_uppercase(),
            ),
            _ => None,
        };
    }
    Some(
        match value.to_ascii_lowercase().as_str() {
            "black" | "windowtext" => "000000",
            "white" | "window" => "FFFFFF",
            "red" => "FF0000",
            "lime" => "00FF00",
            "green" => "008000",
            "blue" => "0000FF",
            "navy" => "000080",
            "yellow" => "FFFF00",
            "olive" => "808000",
            "aqua" | "cyan" => "00FFFF",
            "teal" => "008080",
            "fuchsia" | "magenta" => "FF00FF",
            "purple" => "800080",
            "maroon" => "800000",
            "silver" => "C0C0C0",
            "gray" | "grey" => "808080",
            "orange" => "FFA500",
            _ => return None,
        }
        .into(),
    )
}

/// Whether an attribute such as `filled` or `stroked` says yes.
pub(super) fn is_true(value: &str) -> bool {
    !matches!(value, "f" | "false" | "0" | "no")
}
