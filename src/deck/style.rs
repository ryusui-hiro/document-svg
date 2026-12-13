//! Colours and fonts read out of a company slide converted to SVG, so the
//! values can be sent to a model when the slide itself cannot leave.

use std::collections::BTreeMap;

use quick_xml::Reader;
use quick_xml::events::Event;
use serde::Serialize;

use crate::visual_spec::Theme;

/// A colour and how many times the slide paints with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ColorUse {
    /// `#rrggbb`.
    pub color: String,
    pub uses: usize,
}

/// A font family and how many text elements name it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FontUse {
    pub family: String,
    pub uses: usize,
}

/// What [`extract_style`] read: only values, nothing of the slide's text or
/// pictures.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StyleSample {
    /// Fill and stroke colours, most used first.
    pub colors: Vec<ColorUse>,
    /// Font families, most used first.
    pub fonts: Vec<FontUse>,
    /// A theme to start a deck from: the most used font, and as `primary`
    /// the most used colour that is not white, near-black or a grey (HSV
    /// saturation below 0.3 or value below a quarter). A candidate
    /// for a person to confirm, not a reading of the company's rules.
    pub theme: Theme,
}

fn hex(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    let digits = value.strip_prefix('#')?;
    if !digits
        .chars()
        .all(|character| character.is_ascii_hexdigit())
    {
        return None;
    }
    match digits.len() {
        6 => Some(format!("#{digits}")),
        3 => Some(format!(
            "#{}",
            digits
                .chars()
                .flat_map(|character| [character, character])
                .collect::<String>()
        )),
        _ => None,
    }
}

fn greyish(color: &str) -> bool {
    let channel = |at: usize| i32::from_str_radix(&color[at..at + 2], 16).unwrap_or(0);
    let (red, green, blue) = (channel(1), channel(3), channel(5));
    let high = red.max(green).max(blue);
    let low = red.min(green).min(blue);
    // Saturation below 0.3 or value below a quarter, as HSV has them:
    // white, black, greys, the slightly tinted greys of borders and muted
    // text, and near-black text.
    high < 64 || (high - low) * 10 < high * 3
}

fn sorted<T>(counts: BTreeMap<String, usize>, make: impl Fn(String, usize) -> T) -> Vec<T> {
    let mut list: Vec<(String, usize)> = counts.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list.into_iter()
        .map(|(name, count)| make(name, count))
        .collect()
}

/// Reads the colours (fill and stroke, `#rgb` and `#rrggbb`) and font
/// families an SVG uses, attributes and `style` declarations alike.
#[must_use]
pub fn extract_style(svg: &str) -> StyleSample {
    let mut colors: BTreeMap<String, usize> = BTreeMap::new();
    let mut fonts: BTreeMap<String, usize> = BTreeMap::new();
    let mut reader = Reader::from_str(svg);
    loop {
        let element = match reader.read_event() {
            Ok(Event::Start(element) | Event::Empty(element)) => element,
            Ok(Event::Eof) | Err(_) => break,
            _ => continue,
        };
        let mut declarations: Vec<(String, String)> = Vec::new();
        for attribute in element.attributes().with_checks(false).flatten() {
            let key = String::from_utf8_lossy(attribute.key.as_ref()).to_ascii_lowercase();
            let value = String::from_utf8_lossy(&attribute.value).into_owned();
            if key == "style" {
                for declaration in value.split(';') {
                    if let Some((name, value)) = declaration.split_once(':') {
                        declarations
                            .push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
                    }
                }
            } else {
                declarations.push((key, value));
            }
        }
        for (name, value) in declarations {
            match name.as_str() {
                "fill" | "stroke" | "stop-color" => {
                    if let Some(color) = hex(&value) {
                        *colors.entry(color).or_default() += 1;
                    }
                }
                "font-family" => {
                    if let Some(family) = value
                        .split(',')
                        .map(|family| family.trim().trim_matches(['"', '\'']).trim())
                        .find(|family| !family.is_empty())
                    {
                        *fonts.entry(family.to_owned()).or_default() += 1;
                    }
                }
                _ => {}
            }
        }
    }
    let colors = sorted(colors, |color, uses| ColorUse { color, uses });
    let fonts = sorted(fonts, |family, uses| FontUse { family, uses });
    let mut theme = Theme {
        font_family: fonts.first().map(|font| font.family.clone()),
        ..Theme::default()
    };
    if let Some(primary) = colors.iter().find(|color| !greyish(&color.color)) {
        theme.colors.insert("primary".into(), primary.color.clone());
    }
    StyleSample {
        colors,
        fonts,
        theme,
    }
}

#[cfg(test)]
mod tests {
    use super::extract_style;

    #[test]
    fn colours_and_fonts_are_counted_and_the_theme_is_a_candidate() {
        let sample = extract_style(
            r##"<svg xmlns="http://www.w3.org/2000/svg">
              <rect fill="#0a3d91" stroke="#ccc"/><rect style="fill: #0A3D91; stroke:none"/>
              <rect fill="#ffffff"/><rect fill="url(#g)"/>
              <text font-family="'Noto Sans JP', sans-serif">見出し</text>
              <text style="font-family: Noto Sans JP">本文</text><text font-family="Arial">x</text>
            </svg>"##,
        );
        assert_eq!(sample.colors[0].color, "#0a3d91");
        assert_eq!(sample.colors[0].uses, 2);
        assert!(sample.colors.iter().any(|color| color.color == "#cccccc"));
        assert!(
            !sample
                .colors
                .iter()
                .any(|color| color.color.contains("url"))
        );
        assert_eq!(sample.fonts[0].family, "Noto Sans JP");
        assert_eq!(sample.fonts[0].uses, 2);
        assert_eq!(sample.theme.font_family.as_deref(), Some("Noto Sans JP"));
        assert_eq!(sample.theme.colors["primary"], "#0a3d91");
    }
}
