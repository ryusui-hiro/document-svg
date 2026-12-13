//! Base characters for an outlined, bare Adobe-Japan1 CIDFontType0C.
//! Never choose a glyph or change text advances using this approximation.

use std::sync::Arc;

use lopdf::{Dictionary, Document, Object};

#[derive(Clone, Debug)]
pub(super) struct Labels(Arc<[char]>);

impl Labels {
    /// Called only for Identity-H/V with embedded data and no Unicode map.
    /// Require agreement between the PDF and the CFF, not a family name.
    pub(super) fn from_font(doc: &Document, font: &Dictionary, data: &[u8]) -> Option<Self> {
        if font.has(b"ToUnicode") {
            return None;
        }
        let [descendant] = font
            .get_deref(b"DescendantFonts", doc)
            .ok()?
            .as_array()
            .ok()?
            .as_slice()
        else {
            return None;
        };
        let descendant = doc.dereference(descendant).ok()?.1.as_dict().ok()?;
        if descendant.get(b"Subtype").and_then(Object::as_name).ok()? != b"CIDFontType0"
            || descendant.has(b"CIDToGIDMap")
        {
            return None;
        }
        let info = descendant
            .get_deref(b"CIDSystemInfo", doc)
            .ok()?
            .as_dict()
            .ok()?;
        let supplement = info.get_deref(b"Supplement", doc).ok()?.as_i64().ok()?;
        if !(0..=7).contains(&supplement)
            || info.get_deref(b"Registry", doc).ok()?.as_str().ok()? != b"Adobe"
            || info.get_deref(b"Ordering", doc).ok()?.as_str().ok()? != b"Japan1"
        {
            return None;
        }
        let descriptor = descendant
            .get_deref(b"FontDescriptor", doc)
            .ok()?
            .as_dict()
            .ok()?;
        if descriptor.has(b"FontFile") || descriptor.has(b"FontFile2") {
            return None;
        }
        let file = descriptor
            .get_deref(b"FontFile3", doc)
            .ok()?
            .as_stream()
            .ok()?;
        if file.dict.get(b"Subtype").and_then(Object::as_name).ok()? != b"CIDFontType0C" {
            return None;
        }
        let programs = stet_fonts::cff_parser::parse_cff(data).ok()?;
        let [program] = programs.as_slice() else {
            return None;
        };
        let (registry, ordering, version) = program.ros.as_ref()?;
        if !program.is_cid
            || registry != "Adobe"
            || ordering != "Japan1"
            || i64::from(*version) != supplement
        {
            return None;
        }
        let labels: Vec<_> = program
            .cid_to_gid
            .iter()
            .take(7478)
            .enumerate()
            .map(|(cid, &gid)| {
                if gid == u16::MAX || usize::from(gid) >= program.char_strings.len() {
                    return char::REPLACEMENT_CHARACTER;
                }
                base_character(cid).unwrap_or(char::REPLACEMENT_CHARACTER)
            })
            .collect();
        Some(Self(labels.into()))
    }

    pub(super) fn decode(&self, bytes: &[u8]) -> String {
        bytes
            .chunks(2)
            .map(|pair| {
                let [hi, lo] = pair else {
                    return char::REPLACEMENT_CHARACTER;
                };
                self.0
                    .get(usize::from(u16::from_be_bytes([*hi, *lo])))
                    .copied()
                    .unwrap_or(char::REPLACEMENT_CHARACTER)
            })
            .collect()
    }
}

// Adobe-Japan1 Supplement 0, regular JIS X 0208 rows of the H CMap:
// https://github.com/adobe-type-tools/Adobe-Japan1
// https://github.com/adobe-type-tools/cmap-resources/blob/master/Adobe-Japan1-7/CMap/H
// Reverse only contiguous ranges. Row 47 stops after 51 characters;
// level 2 restarts at row 48. JIS supplies base characters, NOT IVSes.
fn base_character(cid: usize) -> Option<char> {
    let (row, offset) = match cid {
        780..=789 => (3, cid - 780 + 15),
        790..=815 => (3, cid - 790 + 32),
        816..=841 => (3, cid - 816 + 64),
        842..=924 => (4, cid - 842),
        925..=1010 => (5, cid - 925),
        1125..=4089 => (16, cid - 1125),
        4090..=7477 => (48, cid - 4090),
        _ => return None,
    };
    let bytes = [0xa0 + row + (offset / 94) as u8, 0xa1 + (offset % 94) as u8];
    let value = encoding_rs::EUC_JP.decode_without_bom_handling_and_without_replacement(&bytes)?;
    let mut chars = value.chars();
    let first = chars.next()?;
    chars.next().is_none().then_some(first)
}
