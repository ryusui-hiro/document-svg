//! The fonts that a Word document holds itself (`<w:embedRegular>` and its
//! like in `fontTable.xml`): their files are read to measure text with them.

use std::io::{Read, Seek};

use super::super::element::Element;
use super::outlines::HeldFace;
use crate::error::Result;
use crate::ooxml::ZipPackage;
use crate::ooxml::font_metrics::{HeldFonts, is_worth_measuring};

/// More faces than this, or larger ones, are left alone.
const MOST_FACES: usize = 64;
const LARGEST_FACE: u64 = 32 * 1024 * 1024;

const PART: &str = "word/fontTable.xml";

/// Reads the fonts of the document that most computers lack, and with
/// `all` gives those back that it holds, to draw their letters.
pub(super) fn held_fonts<R: Read + Seek>(
    package: &mut ZipPackage<R>,
    max_events: usize,
    all: bool,
) -> Result<(HeldFonts, Vec<HeldFace>)> {
    let mut faces = Vec::new();
    if let Some(xml) = package.read_optional(PART)?
        && let Ok(table) = Element::parse(&xml, max_events)
        && table.has("embedRegular")
            | table.has("embedBold")
            | table.has("embedItalic")
            | table.has("embedBoldItalic")
    {
        let relationships = package.relationships(PART, max_events)?;
        let fonts = table.child("fonts").unwrap_or(&table);
        for font in &fonts.children {
            let Some(name) = font.attribute("name") else {
                continue;
            };
            if !all && !is_worth_measuring(name) {
                continue;
            }
            for face in &font.children {
                let (bold, italic) = match face.name.as_str() {
                    "embedRegular" => (false, false),
                    "embedBold" => (true, false),
                    "embedItalic" => (false, true),
                    "embedBoldItalic" => (true, true),
                    _ => continue,
                };
                let data = face
                    .attribute("id")
                    .and_then(|id| relationships.target(id, PART))
                    .filter(|_| faces.len() < MOST_FACES)
                    // A font that cannot be read is as good as none.
                    .and_then(|part| {
                        package
                            .read_optional_limited(&part, LARGEST_FACE)
                            .ok()
                            .flatten()
                    });
                if let Some(mut data) = data {
                    unlock(&mut data, face.attribute("fontKey").unwrap_or_default());
                    faces.push(HeldFace {
                        name: name.to_owned(),
                        bold,
                        italic,
                        data,
                    });
                }
            }
        }
    }
    let measured = faces
        .iter()
        .filter(|face| is_worth_measuring(&face.name))
        .map(|face| (face.name.as_str(), face.bold, face.italic, &face.data[..]));
    let held = HeldFonts::hold(measured);
    Ok((held, if all { faces } else { Vec::new() }))
}

/// The first 32 bytes of such a file are mixed with its key, a GUID read from
/// its end (ECMA-376 part 4, §9.1.3).
fn unlock(data: &mut [u8], key: &str) {
    let digits = key
        .chars()
        .filter_map(|digit| digit.to_digit(16))
        .collect::<Vec<_>>();
    if digits.len() != 32 {
        return;
    }
    let key = digits
        .chunks_exact(2)
        .rev()
        .map(|pair| u8::try_from(pair[0] * 16 + pair[1]).unwrap_or_default())
        .collect::<Vec<_>>();
    for (byte, key) in data.iter_mut().zip(key.iter().cycle()).take(32) {
        *byte ^= key;
    }
}

#[cfg(test)]
mod tests {
    use super::unlock;

    #[test]
    fn a_key_opens_what_it_locked() {
        let plain = (0..40).collect::<Vec<u8>>();
        let mut data = plain.clone();
        let key = "{00112233-4455-6677-8899-AABBCCDDEEFF}";
        unlock(&mut data, key);
        // The last byte of the key comes first.
        assert_eq!(data[0], 0xff);
        assert_eq!(data[15], 15);
        assert_eq!(data[16], 16 ^ 0xff);
        assert_eq!(data[32..], plain[32..]);
        unlock(&mut data, key);
        assert_eq!(data, plain);
        unlock(&mut data, "no key");
        assert_eq!(data, plain);
    }
}
