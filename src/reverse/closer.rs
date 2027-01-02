//! Japanese text in a font that sets its characters closer, drawn with one
//! that gives each a full em.
//!
//! ＭＳ Ｐゴシック, ＭＳ Ｐ明朝 and the HGP fonts give kana and brackets less
//! room than an em. An SVG page says where each character starts and asks for
//! the proportional shapes of whatever font is there
//! (`font-feature-settings:'palt'`), which browsers know. usvg does not: a
//! bracket stood half an em too far to the right, under the next character.

use std::borrow::Cow;
use std::fmt::Write as _;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use resvg::usvg::fontdb::{Database, Family, Query};
use skrifa::MetadataProvider;
use skrifa::instance::{LocationRef, Size};

use crate::ooxml::{attribute, local_name};

/// What a page asks for the proportional shapes with.
pub(crate) const CLOSER: &str = "font-feature-settings:'palt'";

/// What a page says beside the weight of the font that is to stand in for a
/// missing one, which is not the weight of the text.
pub(crate) const AS_IS: &str = "font-synthesis:none";

/// Moves the characters of such runs where a proportional shape would have
/// its ink, when the font of the run is not among `fonts`.
pub(super) fn closer<'a>(svg: &'a [u8], fonts: &Database) -> Cow<'a, [u8]> {
    let asks = CLOSER.as_bytes();
    if !svg.windows(asks.len()).any(|bytes| bytes == asks) {
        return Cow::Borrowed(svg);
    }
    changes(svg, fonts).map_or(Cow::Borrowed(svg), |changes| {
        let mut moved = Vec::with_capacity(svg.len());
        let mut from = 0;
        for (start, end, places) in changes {
            moved.extend_from_slice(&svg[from..start]);
            moved.extend_from_slice(places.as_bytes());
            from = end;
        }
        moved.extend_from_slice(&svg[from..]);
        Cow::Owned(moved)
    })
}

/// A run with a place for each character: where in the file these stand, and
/// how large the text is.
struct Run {
    span: (usize, usize),
    places: Vec<f64>,
    size: f64,
}

/// The lists of places to write anew, in the order of the file.
fn changes(svg: &[u8], fonts: &Database) -> Option<Vec<(usize, usize, String)>> {
    let mut reader = Reader::from_reader(svg);
    let mut changes = Vec::new();
    // The font list and size that hold at each level.
    let mut levels: Vec<(String, f64)> = vec![(String::new(), 16.0)];
    let mut run = None;
    let mut text = String::new();
    let mut known: Option<(String, bool)> = None;
    loop {
        let before = usize::try_from(reader.buffer_position()).ok()?;
        match reader.read_event().ok()? {
            Event::Start(start) => {
                let (family, size) = levels.last()?;
                let family = attribute(&start, b"font-family").unwrap_or_else(|| family.clone());
                let size = attribute(&start, b"font-size")
                    .and_then(|size| size.trim_end_matches("px").parse().ok())
                    .unwrap_or(*size);
                run = None;
                text.clear();
                let asks = matches!(local_name(start.name().as_ref()), b"text" | b"tspan")
                    && attribute(&start, b"style").is_some_and(|style| style.contains(CLOSER));
                if asks && let Some((span, places)) = places(&start, before) {
                    if known.as_ref().is_none_or(|(name, _)| *name != family) {
                        known = Some((family.clone(), is_wide(&family, fonts)));
                    }
                    if known.as_ref().is_some_and(|(_, wide)| *wide) {
                        run = Some(Run { span, places, size });
                    }
                }
                levels.push((family, size));
            }
            Event::Text(more) => {
                if run.is_some() {
                    text.push_str(&more.decode().ok()?);
                }
            }
            // `&amp;` and its like stand for one character, which stays.
            Event::GeneralRef(_) => text.push('&'),
            Event::End(_) => {
                if let Some(run) = run.take()
                    && let Some(places) = run.moved(&text)
                {
                    changes.push((run.span.0, run.span.1, places));
                }
                levels.pop();
            }
            Event::Eof => return Some(changes),
            _ => {}
        }
    }
}

/// The places of the characters of an element that starts at `before`, and
/// where in the file they stand.
fn places(start: &BytesStart<'_>, before: usize) -> Option<((usize, usize), Vec<f64>)> {
    let list = start
        .attributes()
        .with_checks(false)
        .flatten()
        .find(|item| item.key.as_ref() == b"x")?;
    let Cow::Borrowed(value) = list.value else {
        return None;
    };
    // Past the `<` of the element.
    let from = before + 1 + value.as_ptr() as usize - start.as_ptr() as usize;
    let places = std::str::from_utf8(value)
        .ok()?
        .split_ascii_whitespace()
        .map(|place| place.parse().ok())
        .collect::<Option<Vec<f64>>>()?;
    (places.len() > 1).then_some(((from, from + value.len()), places))
}

impl Run {
    /// The places anew, or `None` where all stay.
    fn moved(&self, text: &str) -> Option<String> {
        if text.chars().count() != self.places.len() {
            return None;
        }
        let mut list = String::new();
        let mut any = false;
        for (index, character) in text.chars().enumerate() {
            let place = self.places[index];
            let over = self
                .places
                .get(index + 1)
                .map_or(0.0, |next| self.size - (next - place));
            let share = blank_before(character);
            let moves = share > 0.0 && over > 0.02 * self.size && over < self.size;
            any |= moves;
            let place = if moves { place - over * share } else { place };
            if index > 0 {
                list.push(' ');
            }
            write!(list, "{}", (place * 1000.0).round() / 1000.0).ok()?;
        }
        any.then_some(list)
    }
}

/// How much of the room that a character of an em does not need stands before
/// it.
fn blank_before(character: char) -> f64 {
    match character {
        '（' | '「' | '『' | '【' | '〔' | '〈' | '《' | '｛' | '［' | '〘' | '〖' | '“' | '‘' => {
            1.0
        }
        '・' | '：' | '；' | '！' | '？' | 'ー' | 'ぁ'..='ゖ' | 'ァ'..='ヺ' => 0.5,
        _ => 0.0,
    }
}

/// Whether text in the fonts of `list` is drawn with one that gives a bracket
/// an em, since the font that it is meant for is missing.
fn is_wide(list: &str, fonts: &Database) -> bool {
    let wanted = crate::ooxml::font_metrics::east_asian_of(list);
    let name = |name: &str| name.trim().trim_matches(['\'', '"']).to_owned();
    let has = |family: Family<'_>| {
        fonts.query(&Query {
            families: &[family],
            ..Query::default()
        })
    };
    if has(Family::Name(&name(wanted))).is_some() {
        return false;
    }
    let found = list
        .split(',')
        .filter_map(|family| match name(family).as_str() {
            "serif" => has(Family::Serif),
            "sans-serif" => has(Family::SansSerif),
            family => has(Family::Name(family)),
        })
        .find_map(|face| {
            fonts.with_face_data(face, |data, index| {
                let font = skrifa::FontRef::from_index(data, index).ok()?;
                let glyph = font.charmap().map('（')?;
                font.glyph_metrics(Size::new(1.0), LocationRef::default())
                    .advance_width(glyph)
            })?
        });
    // The fonts that fill in where none of the list has the character are as
    // wide, but for a few.
    found.is_none_or(|advance| advance > 0.9)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(style: &str) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" font-size="10"><text y="9"><tspan font-family="ＭＳ Ｐゴシック, sans-serif"{style} x="0 10 14 24 31 41">あ「&amp;・漢」</tspan></text></svg>"#
        )
    }

    #[test]
    fn brackets_of_a_closer_font_stay_clear_of_the_next_character() {
        let none = Database::new();
        let asks = page(&format!(r#" style="{CLOSER}""#));
        let moved = closer(asks.as_bytes(), &none);
        let moved = std::str::from_utf8(&moved).unwrap();
        assert!(moved.contains(r#"x="0 4 14 22.5 31 41""#), "{moved}");
        // Only the places change, and only in a run that asks for it.
        assert_eq!(moved.replace("0 4 14 22.5 31", "0 10 14 24 31"), asks);
        let plain = page("");
        assert!(matches!(closer(plain.as_bytes(), &none), Cow::Borrowed(_)));
        // A list that does not fit the text stays as it is.
        let other = asks.replace("漢", "漢字");
        assert_eq!(closer(other.as_bytes(), &none), other.as_bytes());
    }
}
