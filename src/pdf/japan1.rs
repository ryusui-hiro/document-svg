//! Base characters for an outlined, bare Adobe-Japan1 CIDFontType0C.
//! Never choose a glyph or change text advances using this approximation.

use std::sync::Arc;

use lopdf::{Dictionary, Document, Object};

use super::collection::Collection;

/// More CIDs than Adobe-Japan1 has.
const MAX_CIDS: usize = 24_000;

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
            .take(MAX_CIDS)
            .enumerate()
            .map(|(cid, &gid)| {
                if gid == u16::MAX || usize::from(gid) >= program.char_strings.len() {
                    return char::REPLACEMENT_CHARACTER;
                }
                u32::try_from(cid)
                    .ok()
                    .and_then(|cid| Collection::Japan1.character(cid))
                    .unwrap_or(char::REPLACEMENT_CHARACTER)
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
