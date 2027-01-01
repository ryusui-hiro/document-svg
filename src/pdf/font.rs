//! Fonts (ISO 32000-1, 9.5 to 9.10): building a decoder for each font a
//! page uses, from its encoding, widths, CMaps and embedded program, and
//! turning the glyphs of TrueType, OpenType, CFF, Type 1 and Type 3 fonts
//! into SVG outlines.

use crate::pdf::content::decoded_content;
use std::collections::HashMap;
use std::sync::Arc;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::DrawSettings;
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider, Tag};

use super::cmap::{
    CidCMap, bytes_to_u32, embedded_cid_unicode_map, parse_cid_cmap_stream, parse_to_unicode_cmap,
};
use super::collection::{Collection, PredefinedCMap};
use super::glyph_name::{glyph_name_text, symbol_font_encoding};
use super::glyph_order::GlyphOrder;
use super::japan1;
use super::truetype::has_empty_outline;
use super::{
    cjk_font_stack, clean_font_name, fmt, integer, is_browser_font_family, matrix_operands, number,
    numbers, page_resource_dicts,
};
use crate::error::Result;
use crate::ir::{Matrix, Page, compose};
use crate::pdf_base14::standard_metrics;

/// A Type 1 font program parsed once per decoder.
///
/// `parse_type1` decrypts the eexec section and scans the whole program, so
/// running it for every text-showing operator dominated conversion of
/// Type 1-heavy PDFs. Cloning a decoder starts an empty cache rather than
/// duplicating the parse: clones are made per pattern or soft mask, not per
/// glyph.
#[derive(Default)]
pub(super) struct Type1Cache(std::cell::OnceCell<Option<Box<stet_fonts::type1_parser::Type1Font>>>);

impl Clone for Type1Cache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for Type1Cache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Type1Cache")
            .field("parsed", &self.0.get().is_some())
            .finish()
    }
}

/// The text of an embedded CID font's glyphs, read from its cmap the first
/// time a code turns up that `/ToUnicode` leaves out.
#[derive(Clone, Default)]
pub(super) struct EmbeddedText(std::cell::OnceCell<HashMap<Vec<u8>, String>>);

impl std::fmt::Debug for EmbeddedText {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EmbeddedText")
            .field("read", &self.0.get().is_some())
            .finish()
    }
}

#[derive(Clone, Debug)]
pub(super) struct FontDecoder {
    pub(super) family: String,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) requires_outline: bool,
    pub(super) font_data: Option<Arc<[u8]>>,
    pub(super) glyph_names: HashMap<u8, String>,
    pub(super) unicode_map: HashMap<Vec<u8>, String>,
    pub(super) code_lengths: Vec<usize>,
    pub(super) fallback_kind: FontFallback,
    pub(super) widths: HashMap<u32, f64>,
    pub(super) default_width: f64,
    pub(super) type3: Option<Arc<Type3Font>>,
    /// Vertical metrics of a Type0 font whose CMap writes top to bottom
    /// (`Identity-V` and other `-V` CMaps), or `None` for horizontal text.
    pub(super) vertical: Option<Arc<VerticalMetrics>>,
    pub(super) type1: Type1Cache,
    /// `true` for a Type0 font using Identity-H/V encoding, where the raw
    /// character code already *is* the CID (per PDF32000 9.7.5.2) rather
    /// than a value that must go through the font's own cmap to find a
    /// Unicode character first.
    pub(super) identity_cid: bool,
    /// A CIDFontType2's own `/CIDToGIDMap` stream when present: CID `n`'s
    /// glyph ID is the big-endian `u16` at byte offset `2 * n`. `None`
    /// means the map is `/Identity` (the default, and by far the most
    /// common case): CID and GID are the same value.
    pub(super) cid_to_gid_map: Option<Arc<[u8]>>,
    /// The embedded CMap of a Type0 font whose /Encoding is a stream rather
    /// than Identity-H/V: it splits the shown bytes into codes and maps
    /// each to its CID. Text is translated to two-byte CIDs before it is
    /// drawn, so the rest of the decoder reads it as Identity.
    pub(super) cid_cmap: Option<Arc<CidCMap>>,
    /// Approximate alternative text for successfully drawn outlines only.
    pub(super) japan1_labels: Option<japan1::Labels>,
    /// The predefined CMap of a Type0 font, such as `90ms-RKSJ-H`. Shown
    /// strings are translated to CIDs as for `cid_cmap`.
    pub(super) predefined_cmap: Option<PredefinedCMap>,
    /// The character collection whose CIDs the font's codes are, where that
    /// can be relied on for the text of a code `unicode_map` leaves out.
    pub(super) collection: Option<Collection>,
    /// The text of the embedded program's glyphs, for the same purpose.
    pub(super) embedded_text: EmbeddedText,
    /// The CID that word spacing applies to in a Type0 font: the one its
    /// CMap gives the single byte 32. A simple font's is always code 32.
    pub(super) word_space_cid: Option<u32>,
    /// The kind of font to end a CSS font list with, for a font that is not
    /// in the file and that the reader may not have either.
    pub(super) generic_family: Option<&'static str>,
    /// The codes are glyph numbers of a font that is not in the file and
    /// whose numbers are not known.
    pub(super) unknown_glyph_numbers: bool,
}

/// PDF32000 9.7.4.3: a vertical CIDFont's `/W2` and `/DW2`, in thousandths
/// of text space. `w1` is the vertical displacement (negative: downwards)
/// and `(vx, vy)` the position vector from the horizontal glyph origin to
/// the vertical one.
#[derive(Debug, Default)]
pub(super) struct VerticalMetrics {
    pub(super) default_w1: f64,
    pub(super) default_vy: f64,
    pub(super) metrics: HashMap<u32, (f64, f64, f64)>,
}

/// Bound on the CIDs one `/W2` array may describe.
const MAX_VERTICAL_METRIC_CIDS: usize = 65_536;

fn vertical_metrics(document: &Document, descendant: &Dictionary) -> VerticalMetrics {
    let default = descendant
        .get_deref(b"DW2", document)
        .ok()
        .and_then(|object| object.as_array().ok())
        .map(|array| numbers(array, 2))
        .filter(|values| values.len() == 2 && values.iter().all(|value| value.is_finite()))
        .unwrap_or_else(|| vec![880.0, -1000.0]);
    let mut metrics = HashMap::new();
    if let Some(entries) = descendant
        .get_deref(b"W2", document)
        .ok()
        .and_then(|object| object.as_array().ok())
    {
        let mut index = 0;
        while index < entries.len() && metrics.len() < MAX_VERTICAL_METRIC_CIDS {
            let Some(first) = integer(entries.get(index)).filter(|value| *value >= 0) else {
                break;
            };
            let next = entries
                .get(index + 1)
                .and_then(|object| document.dereference(object).ok())
                .map(|(_, object)| object);
            if let Some(Object::Array(values)) = next {
                let values = numbers(values, MAX_VERTICAL_METRIC_CIDS * 3);
                for (offset, triple) in values.chunks_exact(3).enumerate() {
                    metrics.insert(
                        first as u32 + offset as u32,
                        (triple[0], triple[1], triple[2]),
                    );
                }
                index += 2;
            } else {
                let Some(last) = integer(entries.get(index + 1)) else {
                    break;
                };
                let values = numbers(&entries[(index + 2).min(entries.len())..], 3);
                if values.len() < 3 || last < first {
                    break;
                }
                let last = last.min(first + MAX_VERTICAL_METRIC_CIDS as i64);
                for cid in first..=last {
                    metrics.insert(cid as u32, (values[0], values[1], values[2]));
                }
                index += 5;
            }
        }
    }
    VerticalMetrics {
        default_w1: default[1],
        default_vy: default[0],
        metrics,
    }
}

#[derive(Clone, Debug)]
pub(super) struct Type3Font {
    pub(super) font_matrix: Matrix,
    pub(super) resources: Option<Dictionary>,
    pub(super) glyphs: HashMap<u8, Stream>,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum FontFallback {
    OneByte,
    Utf16Be,
}

/// Strips PFB (Printer Font Binary) segment framing from a Type1 font
/// program, when present. PDF32000 9.9's own `/FontFile` format is a plain
/// concatenation of the font's cleartext header, its encrypted binary
/// portion, and a zero-padding trailer -- no segment framing at all -- but
/// some producers instead embed the raw PFB container format verbatim. Its
/// interleaved 6-byte `0x80 <type> <u32 length>` segment headers land
/// squarely inside the encrypted portion, corrupting eexec decryption's
/// running cipher state (which carries across the whole ciphertext) from
/// that point on, and every glyph after it decrypts to garbage.
fn strip_pfb_segments(data: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if data.first() != Some(&0x80) {
        return std::borrow::Cow::Borrowed(data);
    }
    let mut out = Vec::with_capacity(data.len());
    let mut offset = 0;
    while data.get(offset) == Some(&0x80) {
        match data.get(offset + 1) {
            Some(1 | 2) => {
                let Some(length_bytes) = data.get(offset + 2..offset + 6) else {
                    break;
                };
                let length = u32::from_le_bytes(length_bytes.try_into().unwrap()) as usize;
                let start = offset + 6;
                let end = start.saturating_add(length).min(data.len());
                out.extend_from_slice(&data[start..end]);
                offset = end;
            }
            _ => break,
        }
    }
    std::borrow::Cow::Owned(out)
}

impl FontDecoder {
    pub(super) fn decode(&self, bytes: &[u8]) -> (String, bool) {
        if !self.unicode_map.is_empty() || self.collection.is_some() {
            // A code without text is skipped whole. Reading on from its
            // second byte put a replacement character for each byte and
            // could take the rest of the string for other codes.
            let missing_length = if matches!(self.fallback_kind, FontFallback::Utf16Be) {
                self.code_lengths.first().copied().unwrap_or(2).max(1)
            } else {
                1
            };
            let mut result = String::new();
            let mut position = 0usize;
            let mut replacement = false;
            while position < bytes.len() {
                let mapped = self.code_lengths.iter().find_map(|length| {
                    let code = bytes.get(position..position + length)?;
                    Some((*length, self.unicode_map.get(code)?))
                });
                if let Some((length, value)) = mapped {
                    result.push_str(value);
                    position += length;
                    continue;
                }
                let end = (position + missing_length).min(bytes.len());
                match self.text_without_unicode_map(&bytes[position..end]) {
                    Some(text) => result.push_str(&text),
                    None => {
                        result.push('\u{fffd}');
                        replacement = true;
                    }
                }
                position = end;
            }
            return (result, replacement);
        }
        if self.unknown_glyph_numbers {
            let codes = self.code_count(bytes);
            return ("\u{fffd}".repeat(codes), codes > 0);
        }
        match self.fallback_kind {
            FontFallback::OneByte => (bytes.iter().map(|byte| char::from(*byte)).collect(), false),
            FontFallback::Utf16Be => {
                let units = bytes
                    .chunks_exact(2)
                    .map(|pair| u16::from_be_bytes([pair[0], pair[1]]));
                let mut replacement = !bytes.len().is_multiple_of(2);
                let result = char::decode_utf16(units)
                    .map(|item| match item {
                        Ok(character) => character,
                        Err(_) => {
                            replacement = true;
                            '\u{fffd}'
                        }
                    })
                    .collect();
                (result, replacement)
            }
        }
    }

    /// The text of a CID that `/ToUnicode` has nothing on: from the embedded
    /// program, or from the character collection.
    fn text_without_unicode_map(&self, code: &[u8]) -> Option<String> {
        if !self.identity_cid || code.len() != 2 {
            return None;
        }
        let embedded = self.font_data.as_deref().and_then(|data| {
            self.embedded_text
                .0
                .get_or_init(|| embedded_cid_unicode_map(data, self.cid_to_gid_map.as_deref()))
                .get(code)
                .cloned()
        });
        embedded.or_else(|| {
            self.collection?
                .character(bytes_to_u32(code))
                .map(String::from)
        })
    }

    /// Whether vertical text may mean the vertical form of a character by
    /// this CID: a collection says which CIDs are, any other font does not.
    pub(super) fn may_be_vertical_form(&self, cid: u32) -> bool {
        self.collection
            .is_none_or(|collection| collection.is_vertical_form(cid))
    }

    /// Whether word spacing (`Tw`) applies to a code: to the single-byte
    /// code 32 only, never to a longer one (ISO 32000-1, 9.3.3).
    pub(super) fn is_word_space(&self, code: &[u8]) -> bool {
        match self.fallback_kind {
            FontFallback::OneByte => code == b" ",
            FontFallback::Utf16Be => self.word_space_cid == Some(bytes_to_u32(code)),
        }
    }

    /// How many codes of a shown string word spacing applies to.
    pub(super) fn word_space_count(&self, bytes: &[u8]) -> usize {
        bytes
            .chunks(self.code_length())
            .filter(|code| self.is_word_space(code))
            .count()
    }

    pub(super) fn width(&self, bytes: &[u8]) -> f64 {
        let code_length = if matches!(self.fallback_kind, FontFallback::Utf16Be) {
            self.code_lengths.first().copied().unwrap_or(2).max(1)
        } else {
            1
        };
        bytes
            .chunks(code_length)
            .map(|code| {
                self.widths
                    .get(&bytes_to_u32(code))
                    .copied()
                    .unwrap_or(self.default_width)
            })
            .sum::<f64>()
            / 1_000.0
    }

    /// Bytes per character code for splitting a shown string.
    pub(super) fn code_length(&self) -> usize {
        if matches!(self.fallback_kind, FontFallback::Utf16Be) {
            self.code_lengths.first().copied().unwrap_or(2).max(1)
        } else {
            1
        }
    }

    pub(super) fn code_count(&self, bytes: &[u8]) -> usize {
        let code_length = if matches!(self.fallback_kind, FontFallback::Utf16Be) {
            self.code_lengths.first().copied().unwrap_or(2).max(1)
        } else {
            1
        };
        bytes.len().div_ceil(code_length)
    }

    /// Where each character of the text of `bytes` starts, or `None` where
    /// that is not known. A code that shows nothing has no character; one
    /// that stands for several, such as `ffi`, shares its width among them.
    pub(super) fn glyph_x_offsets(
        &self,
        bytes: &[u8],
        font_size: f64,
        character_spacing: f64,
        word_spacing: f64,
        horizontal_scale: f64,
    ) -> Option<Vec<f64>> {
        let code_length = self.code_length();
        let inverse_horizontal_scale = 1.0 / horizontal_scale.abs().max(1e-12);
        let mut offsets = Vec::with_capacity(bytes.len().div_ceil(code_length));
        let mut x = 0.0;
        for code in bytes.chunks(code_length) {
            let (decoded, replacement) = self.decode(code);
            if replacement {
                return None;
            }
            let width = self
                .widths
                .get(&bytes_to_u32(code))
                .copied()
                .unwrap_or(self.default_width)
                / 1_000.0
                * font_size;
            let characters = decoded.chars().count();
            let share = width / characters.max(1) as f64;
            offsets.extend((0..characters).map(|index| x + share * index as f64));
            let spacing = character_spacing
                + if self.is_word_space(code) {
                    word_spacing
                } else {
                    0.0
                };
            x += width + spacing * inverse_horizontal_scale;
        }
        Some(offsets)
    }

    pub(super) fn outline_path(
        &self,
        bytes: &[u8],
        character_spacing_em: f64,
        word_spacing_em: f64,
    ) -> std::result::Result<String, &'static str> {
        let data = self
            .font_data
            .as_ref()
            .ok_or("embedded font program is unavailable")?;
        let Some(face) = embedded_face(data, &self.family) else {
            return self.outline_type1(data, bytes, character_spacing_em, word_spacing_em);
        };
        let units_per_em = f64::from(
            face.head()
                .map_err(|_| "embedded font has no valid head table")?
                .units_per_em(),
        )
        .max(1.0);
        let outlines = face.outline_glyphs();
        let glyphs = TrueTypeGlyphs::new(&face);
        let code_length = self.code_length();
        // A CIDFontType0 (CFF-keyed CID font) can legally be embedded as a
        // full OpenType wrapper (`/FontFile3 /Subtype /OpenType`) rather
        // than a bare CIDFontType0C table -- and unlike CIDFontType2
        // (TrueType-based), its CID is never the same as its internal glyph
        // index: a CID-keyed CFF's own `charset` table is what actually maps
        // GID -> CID, and that mapping is font-specific, not identity, for
        // real-world CJK subsets. Treating the CID as a GID directly (as is
        // correct for CIDFontType2's raw code) resolves to an unrelated --
        // often out-of-range -- glyph. Detect this by the presence of the
        // sfnt's own `CFF ` table and resolve through the same CFF-charset
        // reverse map (`cid_to_gid`) the bare-CFF path below already uses.
        let cff_cid_to_gid = self
            .identity_cid
            .then(|| {
                face.data_for_tag(Tag::new(b"CFF "))
                    .and_then(|table| stet_fonts::cff_parser::parse_cff(table.as_bytes()).ok())
                    .and_then(|fonts| fonts.into_iter().next())
                    // A name-keyed CFF has no CIDs of its own: under
                    // Identity-H its CIDs are glyph indices, as poppler
                    // reads them, the same as a bare name-keyed CFF below.
                    // Its empty reverse map turned every glyph into .notdef.
                    .filter(|font| font.is_cid)
                    .map(|font| font.cid_to_gid)
            })
            .flatten();
        let mut builder = SvgGlyphOutline::new(units_per_em);
        let mut x_offset = 0.0;
        // Codes with a glyph in the font, and the first reason why one with a
        // character has none.
        let mut drawn = 0usize;
        let mut missing = None;
        for code in bytes.chunks(code_length) {
            let (decoded, replacement) = self.decode(code);
            builder.x_offset = x_offset;
            let visible =
                !replacement && decoded.chars().any(|character| !character.is_whitespace());
            let glyph_id = if self.identity_cid {
                // Identity-H/V means the raw code already is the CID
                // (PDF32000 9.7.5.2), and CIDFontType2's own /CIDToGIDMap
                // (or its Identity default, when absent) is what names the
                // glyph -- not the embedded font's cmap, which a subsetted
                // CID font commonly ships without, or with one that has no
                // usable Unicode coverage at all. A ToUnicode gap
                // (`replacement`) is irrelevant here: it affects only
                // text extraction, never this lookup.
                let cid = bytes_to_u32(code);
                let gid = if let Some(cid_to_gid) = cff_cid_to_gid.as_ref() {
                    cid_to_gid
                        .get(cid as usize)
                        .copied()
                        .map(u32::from)
                        .unwrap_or(0)
                } else {
                    self.cid_to_gid_map.as_ref().map_or(cid, |map| {
                        let offset = (cid as usize) * 2;
                        map.get(offset..offset + 2)
                            .map(|pair| u32::from(u16::from_be_bytes([pair[0], pair[1]])))
                            .unwrap_or(0)
                    })
                };
                Some(skrifa::GlyphId::new(gid))
            } else {
                glyphs.simple(self, code[0], &decoded)
            };
            // A viewer draws nothing for a glyph that the font does not have,
            // and goes on with the rest of the string.
            match glyph_id.and_then(|glyph_id| outlines.get(glyph_id)) {
                Some(glyph) if has_empty_outline(&face, glyph.glyph_id()) => drawn += 1,
                Some(glyph) => {
                    let start = builder.path.len();
                    match glyph.draw(
                        DrawSettings::unhinted(Size::unscaled(), LocationRef::default()),
                        &mut builder,
                    ) {
                        Ok(_) => drawn += 1,
                        Err(_) => {
                            builder.path.truncate(start);
                            missing
                                .get_or_insert("embedded font glyph outline could not be decoded");
                        }
                    }
                }
                None if visible => {
                    missing.get_or_insert(if glyph_id.is_some() {
                        "embedded font glyph outline is unavailable"
                    } else {
                        "Unicode character has no glyph in the embedded font"
                    });
                }
                None => {}
            }
            let word_spacing = if self.is_word_space(code) {
                word_spacing_em
            } else {
                0.0
            };
            x_offset += self
                .widths
                .get(&bytes_to_u32(code))
                .copied()
                .unwrap_or(self.default_width)
                / 1_000.0
                + character_spacing_em
                + word_spacing;
        }
        // Only a string of which nothing at all can be drawn is better off as
        // text in another font. One whose glyphs are there and empty shows
        // nothing, as its author saw it.
        match missing {
            Some(reason) if drawn == 0 => Err(reason),
            _ => Ok(builder.path),
        }
    }

    fn outline_type1(
        &self,
        data: &[u8],
        bytes: &[u8],
        character_spacing_em: f64,
        word_spacing_em: f64,
    ) -> std::result::Result<String, &'static str> {
        let Some(font) = self
            .type1
            .0
            .get_or_init(|| {
                stet_fonts::type1_parser::parse_type1(&strip_pfb_segments(data))
                    .ok()
                    .map(Box::new)
            })
            .as_deref()
        else {
            return self.outline_cff(data, bytes, character_spacing_em, word_spacing_em);
        };
        let lookup = |name: &str| font.charstrings.get(name).cloned();
        let mut path = String::new();
        let mut x_offset = 0.0;
        let mut drawn = 0usize;
        let mut missing = None;
        // A CIDFontType0 descendant is only ever supposed to carry a bare
        // CFF (CIDFontType0C) or OpenType program, never a plain Type1
        // `/FontFile` -- but real-world producers sometimes embed one
        // anyway. Identity-H/V still means the raw code is two bytes per
        // PDF32000 9.7.5.2 regardless of what program type backs it, so
        // this must chunk the same way `outline_cff` already does for the
        // analogous bare-CFF case, or every high zero byte of a CID under
        // 256 shows up as its own spurious one-byte lookup.
        let code_length = if self.identity_cid { 2 } else { 1 };
        for code in bytes.chunks(code_length) {
            // A ToUnicode CMap that has no entry for this code (`replacement`)
            // only means text extraction can't recover its Unicode value --
            // it says nothing about whether the glyph itself exists. Many
            // Type1 fonts (TeX math fonts, ligature glyphs) have codes with
            // a real, drawable glyph but no sensible Unicode equivalent, so
            // glyph selection is attempted via the font's own encoding
            // below regardless, and only reported as unresolvable if that
            // also fails.
            let (decoded, replacement) = self.decode(code);
            let visible =
                !replacement && decoded.chars().any(|character| !character.is_whitespace());
            let glyph_name = self.type1_glyph_name(font, code, &decoded);
            if let Some(charstring) = glyph_name.and_then(|name| font.charstrings.get(name)) {
                match stet_fonts::charstring::execute_charstring_ex(
                    charstring,
                    &font.subrs,
                    font.len_iv,
                    false,
                    Some(&lookup),
                ) {
                    Ok(outline) => {
                        append_stet_path(&mut path, &outline.path, font.font_matrix, x_offset);
                        drawn += 1;
                    }
                    Err(_) => {
                        missing.get_or_insert("Type1 glyph outline could not be decoded");
                    }
                }
            } else if visible {
                missing.get_or_insert("Type1 glyph name is absent from CharStrings");
            }
            let word_spacing = if self.is_word_space(code) {
                word_spacing_em
            } else {
                0.0
            };
            x_offset += self
                .widths
                .get(&bytes_to_u32(code))
                .copied()
                .unwrap_or(self.default_width)
                / 1_000.0
                + character_spacing_em
                + word_spacing;
        }
        match missing {
            Some(reason) if drawn == 0 => Err(reason),
            _ => Ok(path),
        }
    }

    /// The glyph name a code of a Type1 program stands for.
    fn type1_glyph_name<'a>(
        &'a self,
        font: &'a stet_fonts::type1_parser::Type1Font,
        code: &[u8],
        decoded: &'a str,
    ) -> Option<&'a str> {
        if self.identity_cid {
            // No CID-keyed charset exists in a Type1 program at all; the
            // only workable interpretation of a Type1 font pressed into
            // service this way is that its own built-in Encoding was built
            // to name each CID's glyph directly by that same numeric code,
            // mirroring the non-CID lookup just below.
            font.encoding
                .get(bytes_to_u32(code) as usize)
                .map(String::as_str)
        } else {
            self.glyph_names
                .get(&code[0])
                .map(String::as_str)
                .or_else(|| font.encoding.get(usize::from(code[0])).map(String::as_str))
        }
        .filter(|name| !name.is_empty() && *name != ".notdef")
        .or_else(|| (!decoded.is_empty()).then_some(decoded))
    }

    /// The index of the glyph a code of a CFF program stands for.
    fn cff_glyph(
        &self,
        font: &stet_fonts::cff_parser::CffFont,
        code: &[u8],
        decoded: &str,
    ) -> Option<usize> {
        if self.identity_cid {
            // Identity-H/V: the code already is the CID (PDF32000 9.7.5.2).
            // A CID-keyed CFF's own charset maps GID -> CID, not GID ->
            // name, so the name-/Unicode-based lookup below has nothing to
            // match against; font.cid_to_gid is the parser's own reverse of
            // that map, using 0xFFFF (not 0) as its own sentinel for "this
            // CID has no entry" -- GID 0 is conventionally .notdef, but
            // nothing stops a real subsetter from storing an actually-used
            // glyph's outline there while leaving the charset's own
            // placeholder name for it as ".notdef" regardless; treating a
            // resolved GID of exactly 0 as "not found" then discarded that
            // glyph outright even though its charstring draws real content.
            //
            // A CIDFontType0 may also embed a name-keyed CFF, which has no
            // CID charset at all; the CID is then the glyph index (poppler
            // reads it the same way).
            let cid = bytes_to_u32(code) as usize;
            return if font.is_cid {
                font.cid_to_gid
                    .get(cid)
                    .copied()
                    .map(usize::from)
                    .filter(|glyph_id| *glyph_id != 0xFFFF)
            } else {
                Some(cid).filter(|glyph_id| *glyph_id < font.char_strings.len())
            };
        }
        let built_in = || {
            font.encoding
                .get(usize::from(code[0]))
                .copied()
                .map(usize::from)
                .filter(|glyph_id| *glyph_id != 0)
        };
        let name = self.glyph_names.get(&code[0]);
        name.and_then(|name| font.charset.iter().position(|candidate| candidate == name))
            .or_else(|| name.is_none().then(built_in).flatten())
            .or_else(|| {
                let mut characters = decoded.chars();
                let character = characters.next()?;
                if characters.next().is_some() || u32::from(character) > u32::from(u16::MAX) {
                    return None;
                }
                font.charset.iter().position(|name| {
                    stet_fonts::agl::glyph_name_to_unicode(name) == Some(character as u16)
                })
            })
            .or_else(built_in)
    }

    /// Gives the codes of a simple font that /Widths leaves out the advance
    /// of their glyph in the embedded program, as other viewers do.
    fn take_missing_widths_from_program(&mut self) {
        let Some(data) = self.font_data.clone() else {
            return;
        };
        let codes = (0u8..=u8::MAX)
            .filter(|code| !self.widths.contains_key(&u32::from(*code)))
            .map(|code| (code, self.decode(&[code]).0))
            .collect::<Vec<_>>();
        let mut found = Vec::new();
        if let Some(face) = embedded_face(&data, &self.family) {
            let units = face.head().map_or(1_000, |head| head.units_per_em()).max(1);
            let metrics = face.glyph_metrics(Size::unscaled(), LocationRef::default());
            let glyphs = TrueTypeGlyphs::new(&face);
            for (code, text) in &codes {
                let glyph = glyphs.simple(self, *code, text);
                if let Some(advance) =
                    metrics.advance_width(glyph.unwrap_or(skrifa::GlyphId::NOTDEF))
                {
                    found.push((*code, f64::from(advance) * 1_000.0 / f64::from(units)));
                }
            }
        } else if let Ok(font) = stet_fonts::type1_parser::parse_type1(&strip_pfb_segments(&data)) {
            let lookup = |name: &str| font.charstrings.get(name).cloned();
            for (code, text) in &codes {
                if let Some(charstring) = self
                    .type1_glyph_name(&font, &[*code], text)
                    .and_then(|name| font.charstrings.get(name))
                    .or_else(|| font.charstrings.get(".notdef"))
                    && let Ok(outline) = stet_fonts::charstring::execute_charstring_ex(
                        charstring,
                        &font.subrs,
                        font.len_iv,
                        false,
                        Some(&lookup),
                    )
                {
                    found.push((*code, outline.width_x * font.font_matrix[0] * 1_000.0));
                }
            }
        } else if let Ok(fonts) = stet_fonts::cff_parser::parse_cff(&data)
            && let Some(font) = fonts.first().filter(|font| !font.is_cid)
        {
            for (code, text) in &codes {
                let glyph = self.cff_glyph(font, &[*code], text);
                if let Some(charstring) = font.char_strings.get(glyph.unwrap_or(0))
                    && let Ok(outline) = stet_fonts::type2_charstring::execute_type2_charstring(
                        charstring,
                        &font.local_subrs,
                        &font.global_subrs,
                        font.default_width_x,
                        font.nominal_width_x,
                        false,
                    )
                {
                    found.push((*code, outline.width_x * font.font_matrix[0] * 1_000.0));
                }
            }
        }
        for (code, width) in found {
            if width.is_finite() && (0.0..=10_000.0).contains(&width) {
                self.widths.insert(u32::from(code), width);
            }
        }
    }

    pub(super) fn outline_cff(
        &self,
        data: &[u8],
        bytes: &[u8],
        character_spacing_em: f64,
        word_spacing_em: f64,
    ) -> std::result::Result<String, &'static str> {
        let fonts = stet_fonts::cff_parser::parse_cff(data)
            .map_err(|_| "embedded font program is neither OpenType, Type1, nor CFF")?;
        let font = fonts.first().ok_or("CFF font set is empty")?;
        let mut path = String::new();
        let mut x_offset = 0.0;
        let mut drawn = 0usize;
        let mut missing = None;
        let code_length = if self.identity_cid { 2 } else { 1 };
        for code in bytes.chunks(code_length) {
            // A ToUnicode CMap gap (`replacement`) means text extraction
            // can't recover this code's Unicode value, not that the glyph
            // is missing: math and symbol CFF fonts routinely carry glyphs
            // with no sensible Unicode equivalent. Glyph selection below
            // uses the font's own charset/encoding first regardless, and
            // this is only reported as unresolvable if that also fails.
            let (decoded, replacement) = self.decode(code);
            let visible =
                !replacement && decoded.chars().any(|character| !character.is_whitespace());
            let glyph_id = self.cff_glyph(font, code, &decoded);
            if let Some(glyph_id) = glyph_id {
                match append_cff_glyph(&mut path, font, glyph_id, x_offset) {
                    Ok(()) => drawn += 1,
                    Err(reason) => {
                        missing.get_or_insert(reason);
                    }
                }
            } else if visible {
                missing.get_or_insert("CFF character code has no glyph");
            }
            let word_spacing = if self.is_word_space(code) {
                word_spacing_em
            } else {
                0.0
            };
            x_offset += self
                .widths
                .get(&bytes_to_u32(code))
                .copied()
                .unwrap_or(self.default_width)
                / 1_000.0
                + character_spacing_em
                + word_spacing;
        }
        match missing {
            Some(reason) if drawn == 0 => Err(reason),
            _ => Ok(path),
        }
    }
}

/// Draws one glyph of a CFF font into `path`.
fn append_cff_glyph(
    path: &mut String,
    font: &stet_fonts::cff_parser::CffFont,
    glyph_id: usize,
    x_offset: f64,
) -> std::result::Result<(), &'static str> {
    let charstring = font
        .char_strings
        .get(glyph_id)
        .ok_or("CFF glyph index is outside CharStrings")?;
    let (local_subrs, default_width, nominal_width, font_matrix) = if font.is_cid {
        let fd_index = font
            .fd_select
            .get(glyph_id)
            .copied()
            .map(usize::from)
            .unwrap_or(0);
        let fd = font
            .fd_array
            .get(fd_index)
            .ok_or("CFF CID glyph has no font dictionary")?;
        (
            fd.local_subrs.as_slice(),
            fd.default_width_x,
            fd.nominal_width_x,
            cid_font_matrix(font.font_matrix, fd.font_matrix),
        )
    } else {
        (
            font.local_subrs.as_slice(),
            font.default_width_x,
            font.nominal_width_x,
            font.font_matrix,
        )
    };
    let outline = stet_fonts::type2_charstring::execute_type2_charstring(
        charstring,
        local_subrs,
        &font.global_subrs,
        default_width,
        nominal_width,
        false,
    )
    .map_err(|_| "CFF Type2 glyph outline could not be decoded")?;
    if let Some((adx, ady, base_code, accent_code)) = outline.seac {
        // Deprecated Type 1/2 "seac" composition (Adobe TN#5177
        // Appendix C): this glyph's own charstring is nothing
        // but `adx ady bchar achar endchar`, composing it from
        // two other glyphs of this same font -- named by
        // StandardEncoding code, never by this PDF's own
        // /Differences encoding -- placed at the glyph origin
        // and at (adx, ady) respectively. Common in older
        // CFF/Type 1 fonts for accented Latin letters (an
        // accent mark glyph composed onto a base letter), and
        // without this, such a glyph has no outline at all.
        for (code, dx, dy) in [(base_code, 0.0, 0.0), (accent_code, adx, ady)] {
            let Some(name) = stet_fonts::encoding::standard_encoding_name(code) else {
                continue;
            };
            let Some(component_id) = font
                .charset
                .iter()
                .position(|candidate| candidate.as_str() == name)
            else {
                continue;
            };
            let Some(component_charstring) = font.char_strings.get(component_id) else {
                continue;
            };
            let Ok(component) = stet_fonts::type2_charstring::execute_type2_charstring(
                component_charstring,
                local_subrs,
                &font.global_subrs,
                default_width,
                nominal_width,
                false,
            ) else {
                continue;
            };
            let component_matrix = compose(font_matrix, [1.0, 0.0, 0.0, 1.0, dx, dy]);
            append_stet_path(path, &component.path, component_matrix, x_offset);
        }
    } else {
        append_stet_path(path, &outline.path, font_matrix, x_offset);
    }
    Ok(())
}

/// The name that a Type1 program gives itself. It may be another than the PDF
/// gives it: a font called Courier that holds no Courier.
fn type1_program_name(data: &[u8]) -> Option<&[u8]> {
    const HEADER: usize = 4096;
    let header = &data[..data.len().min(HEADER)];
    if !header.starts_with(b"%!") {
        return None;
    }
    let key = b"/FontName";
    let start = header.windows(key.len()).position(|part| part == key)? + key.len();
    let name = header[start..].trim_ascii_start().strip_prefix(b"/")?;
    let end = name.iter().position(|byte| !byte.is_ascii_graphic())?;
    (end > 0).then_some(&name[..end])
}

/// Units to text space for a glyph of a CID-keyed CFF: its font dictionary's
/// matrix, applied within the font's own where both are given. Fonts write
/// the scale of a thousandth in either one, and the identity in the other.
fn cid_font_matrix(font: [f64; 6], dictionary: Option<[f64; 6]>) -> [f64; 6] {
    match dictionary {
        Some(matrix) if matrix[0].abs().max(matrix[1].abs()) > 0.1 => compose(font, matrix),
        Some(matrix) => matrix,
        None => font,
    }
}

/// The font to draw with from an embedded program. A collection holds
/// several, such as Cambria and Cambria Math; the PDF names the one it means.
fn embedded_face<'a>(data: &'a [u8], family: &str) -> Option<FontRef<'a>> {
    if !data.starts_with(b"ttcf") {
        return FontRef::from_index(data, 0).ok();
    }
    let plain = |name: &str| {
        name.chars()
            .filter(char::is_ascii_alphanumeric)
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    let wanted = plain(family);
    const MAX_COLLECTION_FONTS: u32 = 64;
    (0..MAX_COLLECTION_FONTS)
        .map_while(|index| FontRef::from_index(data, index).ok())
        .find(|face| {
            [
                skrifa::string::StringId::POSTSCRIPT_NAME,
                skrifa::string::StringId::FULL_NAME,
            ]
            .into_iter()
            .flat_map(|id| face.localized_strings(id))
            .any(|name| plain(&name.to_string()) == wanted)
        })
        .or_else(|| FontRef::from_index(data, 0).ok())
}

/// How the codes of a simple font reach the glyphs of an embedded TrueType
/// program (ISO 32000-1, 9.6.6.4).
struct TrueTypeGlyphs<'a> {
    charmap: skrifa::charmap::Charmap<'a>,
    cmap: Option<skrifa::raw::tables::cmap::Cmap<'a>>,
    names: HashMap<String, skrifa::GlyphId>,
}

impl<'a> TrueTypeGlyphs<'a> {
    fn new(face: &FontRef<'a>) -> Self {
        // A font with no cmap table -- legal, and not even unusual for a
        // subset used only through a PDF encoding -- still names its glyphs
        // in `post`, which the standard gives as the last resort.
        let names = face
            .post()
            .ok()
            .map(|post| {
                (0..post.num_names() as u16)
                    .filter_map(|gid| {
                        post.glyph_name(skrifa::raw::types::GlyphId16::new(gid))
                            .map(|name| (name.to_string(), skrifa::GlyphId::from(gid)))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            charmap: face.charmap(),
            cmap: face.cmap().ok(),
            names,
        }
    }

    /// The glyph for a code in the subtable for a platform and encoding.
    fn in_subtable(&self, platform: u16, encoding: u16, code: u32) -> Option<skrifa::GlyphId> {
        let cmap = self.cmap.as_ref()?;
        cmap.encoding_records()
            .iter()
            .filter(|record| {
                record.platform_id() as u16 == platform && record.encoding_id() == encoding
            })
            .filter_map(|record| record.subtable(cmap.offset_data()).ok())
            .filter_map(|subtable| subtable.map_codepoint(code))
            .find(|glyph| *glyph != skrifa::GlyphId::NOTDEF)
    }

    fn by_character(&self, character: char) -> Option<skrifa::GlyphId> {
        self.charmap
            .map(character)
            .filter(|glyph| *glyph != skrifa::GlyphId::NOTDEF)
            .or_else(|| map_embedded_cmap(self.cmap.as_ref()?, u32::from(character)))
    }

    /// By the name the PDF's encoding gives the code.
    fn by_name(&self, name: &str) -> Option<skrifa::GlyphId> {
        let character = glyph_name_text(name).and_then(|text| {
            let mut characters = text.chars();
            characters.next().filter(|_| characters.next().is_none())
        });
        character
            .and_then(|character| self.by_character(character))
            .or_else(|| {
                let code = stet_fonts::encoding::MACROMAN_ENCODING
                    .iter()
                    .position(|candidate| *candidate == name)?;
                self.in_subtable(1, 0, code as u32)
            })
            .or_else(|| self.names.get(name).copied())
    }

    /// By the code itself, as a symbolic font has it. A `(3, 0)` subtable
    /// adds the high byte of a private range to the code.
    fn by_code(&self, code: u8) -> Option<skrifa::GlyphId> {
        let code = u32::from(code);
        [0xF000, 0, 0xF100, 0xF200]
            .into_iter()
            .find_map(|high| self.in_subtable(3, 0, high + code))
            .or_else(|| self.in_subtable(1, 0, code))
            .or_else(|| map_embedded_cmap(self.cmap.as_ref()?, code))
    }

    fn simple(&self, decoder: &FontDecoder, code: u8, text: &str) -> Option<skrifa::GlyphId> {
        // What /ToUnicode says a code means may differ from what the font
        // shows for it (small capitals read as small letters), so it only
        // helps where the encoding and the font do not say.
        let by_name = || {
            decoder
                .glyph_names
                .get(&code)
                .and_then(|name| self.by_name(name))
        };
        let by_text = || {
            text.chars()
                .next()
                .and_then(|character| self.by_character(character))
        };
        let glyph = if decoder.glyph_names.is_empty() {
            self.by_code(code).or_else(by_text)
        } else {
            by_name().or_else(by_text).or_else(|| self.by_code(code))
        };
        // With no cmap table and no usable glyph name, read the code as the
        // glyph index, as pdf.js does. (poppler draws .notdef instead, which
        // shows nothing useful.)
        glyph.or_else(|| {
            self.cmap
                .is_none()
                .then(|| skrifa::GlyphId::new(u32::from(code)))
        })
    }
}

fn map_embedded_cmap(
    cmap: &skrifa::raw::tables::cmap::Cmap<'_>,
    codepoint: u32,
) -> Option<skrifa::GlyphId> {
    // Raw cmap lookups may return .notdef; keep searching before falling
    // back to the PDF character code, matching the previous parser contract.
    cmap.encoding_records()
        .iter()
        .filter_map(|record| record.subtable(cmap.offset_data()).ok())
        .filter_map(|subtable| subtable.map_codepoint(codepoint))
        .find(|glyph| *glyph != skrifa::GlyphId::NOTDEF)
}

struct SvgGlyphOutline {
    path: String,
    units_per_em: f64,
    x_offset: f64,
}

impl SvgGlyphOutline {
    fn new(units_per_em: f64) -> Self {
        Self {
            path: String::new(),
            units_per_em,
            x_offset: 0.0,
        }
    }

    fn point(&self, x: f32, y: f32) -> (f64, f64) {
        (
            self.x_offset + f64::from(x) / self.units_per_em,
            f64::from(y) / self.units_per_em,
        )
    }

    fn command(&mut self, operator: &str, points: &[(f64, f64)]) {
        if !self.path.is_empty() {
            self.path.push(' ');
        }
        self.path.push_str(operator);
        // The spelling of `fmt`, written straight into the path.
        for (x, y) in points {
            self.path.push(' ');
            crate::svg::compact::push_number(&mut self.path, *x, 5, false);
            self.path.push(' ');
            crate::svg::compact::push_number(&mut self.path, *y, 5, false);
        }
    }
}

impl skrifa::outline::OutlinePen for SvgGlyphOutline {
    fn move_to(&mut self, x: f32, y: f32) {
        let point = self.point(x, y);
        self.command("M", &[point]);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let point = self.point(x, y);
        self.command("L", &[point]);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let control = self.point(x1, y1);
        let point = self.point(x, y);
        self.command("Q", &[control, point]);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let first = self.point(x1, y1);
        let second = self.point(x2, y2);
        let point = self.point(x, y);
        self.command("C", &[first, second, point]);
    }

    fn close(&mut self) {
        self.command("Z", &[]);
    }
}

fn append_stet_path(
    output: &mut String,
    path: &stet_fonts::PsPath,
    matrix: [f64; 6],
    x_offset: f64,
) {
    let transform = |x: f64, y: f64| {
        (
            x_offset + matrix[0] * x + matrix[2] * y + matrix[4],
            matrix[1] * x + matrix[3] * y + matrix[5],
        )
    };
    for segment in &path.segments {
        if !output.is_empty() {
            output.push(' ');
        }
        match *segment {
            stet_fonts::PathSegment::MoveTo(x, y) => {
                let point = transform(x, y);
                output.push_str(&format!("M {} {}", fmt(point.0), fmt(point.1)));
            }
            stet_fonts::PathSegment::LineTo(x, y) => {
                let point = transform(x, y);
                output.push_str(&format!("L {} {}", fmt(point.0), fmt(point.1)));
            }
            stet_fonts::PathSegment::CurveTo {
                x1,
                y1,
                x2,
                y2,
                x3,
                y3,
            } => {
                let first = transform(x1, y1);
                let second = transform(x2, y2);
                let third = transform(x3, y3);
                output.push_str(&format!(
                    "C {} {} {} {} {} {}",
                    fmt(first.0),
                    fmt(first.1),
                    fmt(second.0),
                    fmt(second.1),
                    fmt(third.0),
                    fmt(third.1)
                ));
            }
            stet_fonts::PathSegment::ClosePath => output.push('Z'),
        }
    }
}

pub(super) fn build_font_decoders(
    document: &Document,
    page_id: ObjectId,
    content_limit: usize,
    page: &mut Page,
) -> Result<HashMap<Vec<u8>, FontDecoder>> {
    // Walk the inherited resources ourselves rather than through lopdf's
    // `get_page_fonts`, which fails the whole document on a /Parent cycle.
    // The nearest definition of a font name wins.
    let mut result = HashMap::new();
    let mut seen: Vec<*const Dictionary> = Vec::new();
    for resources in page_resource_dicts(document, page_id) {
        if seen.contains(&std::ptr::from_ref(resources)) {
            continue;
        }
        seen.push(std::ptr::from_ref(resources));
        for (name, decoder) in
            build_resource_font_decoders(document, Some(resources), content_limit, page)
        {
            result.entry(name).or_insert(decoder);
        }
    }
    Ok(result)
}

pub(super) fn build_resource_font_decoders(
    document: &Document,
    resources: Option<&Dictionary>,
    content_limit: usize,
    page: &mut Page,
) -> HashMap<Vec<u8>, FontDecoder> {
    let Some(fonts) = resources.and_then(|resources| {
        resources
            .get_deref(b"Font", document)
            .and_then(Object::as_dict)
            .ok()
    }) else {
        return HashMap::new();
    };
    fonts
        .iter()
        .filter_map(|(name, object)| {
            document
                .dereference(object)
                .ok()
                .and_then(|(_, object)| object.as_dict().ok())
                .map(|dictionary| {
                    (
                        name.clone(),
                        build_font_decoder(document, name, dictionary, content_limit, page),
                    )
                })
        })
        .collect()
}

pub(super) fn build_font_decoder(
    document: &Document,
    name: &[u8],
    dictionary: &Dictionary,
    content_limit: usize,
    page: &mut Page,
) -> FontDecoder {
    let base_font = dictionary
        .get(b"BaseFont")
        .and_then(Object::as_name)
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .unwrap_or_default();
    let encoding_name = dictionary
        .get_deref(b"Encoding", document)
        .and_then(Object::as_name)
        .unwrap_or_default();
    let mut family = dictionary
        .get(b"BaseFont")
        .and_then(Object::as_name)
        .map(|name| {
            // A composite font's name ends in its CMap's:
            // `Ryumin-Light-90ms-RKSJ-H`.
            clean_font_name(
                name.strip_suffix(encoding_name)
                    .and_then(|name| name.strip_suffix(b"-"))
                    .filter(|name| !encoding_name.is_empty() && !name.is_empty())
                    .unwrap_or(name),
            )
        })
        .unwrap_or_else(|_| "Arial, 'Hiragino Sans', 'Yu Gothic', sans-serif".into());
    // From the name in the file: the cleaned family above has lost the
    // `-BoldMT` or `,Bold` that says so.
    let lowercase_base = base_font.to_ascii_lowercase();
    let subtype = dictionary
        .get(b"Subtype")
        .and_then(Object::as_name)
        .unwrap_or_default();
    let descriptor = pdf_font_descriptor(document, dictionary, subtype);
    let style = FontStyle::of(document, descriptor, &lowercase_base);
    let font_data = descriptor.and_then(|descriptor| {
        [
            b"FontFile".as_slice(),
            b"FontFile2".as_slice(),
            b"FontFile3".as_slice(),
        ]
        .into_iter()
        .find_map(|key| {
            descriptor
                .get_deref(key, document)
                .and_then(Object::as_stream)
                .ok()
                .and_then(|stream| decoded_content(stream, content_limit).ok())
                .filter(|data| !data.is_empty())
        })
        .map(|data| match super::truetype::repaired(&data) {
            std::borrow::Cow::Owned(data) => Arc::from(data),
            std::borrow::Cow::Borrowed(_) => Arc::<[u8]>::from(data),
        })
    });
    let embedded = font_data.is_some();
    // A font whose /BaseFont is missing or not a name (some generators write
    // a string there) has no family to match: the Arial stack above is only
    // a stand-in, so its embedded program is the one to draw with.
    let mut requires_outline = embedded
        && (base_font.is_empty()
            // A name with characters lost on the way names no known font.
            || base_font.contains(['?', '\u{fffd}'])
            || !is_browser_font_family(&family)
            || font_data
                .as_deref()
                .and_then(type1_program_name)
                .is_some_and(|name| !is_browser_font_family(&clean_font_name(name))));
    let built_in_encoding = (!embedded && subtype != b"Type3" && subtype != b"Type0")
        .then(|| symbol_font_encoding(&base_font))
        .flatten();
    let glyph_names = pdf_encoding_glyph_names(document, dictionary, built_in_encoding);
    let fallback_kind = if subtype == b"Type0" {
        FontFallback::Utf16Be
    } else {
        FontFallback::OneByte
    };
    let mut unicode_map = dictionary
        .get_deref(b"ToUnicode", document)
        .and_then(Object::as_stream)
        .ok()
        .and_then(|stream| decoded_content(stream, content_limit).ok())
        .map(|bytes| parse_to_unicode_cmap(&bytes))
        .unwrap_or_default();
    // `/ToUnicode /Identity-H`: the codes are the characters themselves.
    if dictionary
        .get_deref(b"ToUnicode", document)
        .and_then(Object::as_name)
        .is_ok_and(|name| name.starts_with(b"Identity"))
        && subtype == b"Type0"
    {
        unicode_map = (1..=u16::MAX)
            .filter_map(|code| {
                let character = char::from_u32(u32::from(code))?;
                Some((code.to_be_bytes().to_vec(), character.to_string()))
            })
            .collect();
    }
    if subtype != b"Type0" {
        let encoded = encoding_text(
            document,
            dictionary,
            content_limit,
            &glyph_names,
            embedded,
            built_in_encoding.is_none()
                && descriptor
                    .and_then(|descriptor| descriptor.get(b"Flags").and_then(Object::as_i64).ok())
                    .is_some_and(|flags| flags & 4 != 0),
        );
        if unicode_map.is_empty() {
            unicode_map = encoded;
        } else if !embedded {
            // The font that stands in shows what the encoding says; the map
            // is for copying text and may say otherwise. It serves where the
            // encoding has no character to give.
            let named = dictionary.get(b"Encoding").is_ok();
            for (code, text) in encoded {
                let readable = !text.is_empty() && text != "\u{fffd}";
                if named && readable {
                    unicode_map.insert(code, text);
                } else {
                    unicode_map.entry(code).or_insert(text);
                }
            }
        }
    }
    let mut code_lengths = unicode_map.keys().map(Vec::len).collect::<Vec<_>>();
    code_lengths.sort_unstable_by(|left, right| right.cmp(left));
    code_lengths.dedup();
    let (mut widths, mut default_width) =
        font_widths(document, dictionary, subtype, &glyph_names, &base_font);
    let type3 = (subtype == b"Type3")
        .then(|| build_type3_font(document, dictionary, &glyph_names))
        .flatten()
        .map(Arc::new);
    // Type3 /Widths are in glyph space, which /FontMatrix maps to text
    // space (PDF32000 9.6.5); every other font's are in thousandths of
    // text space. Rescale them so advances read the same way for both:
    // a FontMatrix other than the common 0.001 otherwise stacked every
    // glyph of a string on top of the first.
    if let Some(type3) = &type3 {
        let scale = type3.font_matrix[0] * 1_000.0;
        if scale.is_finite() && (scale - 1.0).abs() > 1e-9 {
            for width in widths.values_mut() {
                *width *= scale;
            }
            default_width *= scale;
        }
    }
    if subtype == b"Type0"
        && let Ok(encoding_obj) = dictionary.get_deref(b"Encoding", document)
    {
        let encoding_name = match encoding_obj {
            Object::Name(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
            Object::String(bytes, _) => Some(String::from_utf8_lossy(bytes).into_owned()),
            _ => None,
        };
        if let Some(encoding_name) = encoding_name
            && encoding_name != "Identity-H"
            && encoding_name != "Identity-V"
            && PredefinedCMap::named(encoding_name.as_bytes()).is_none()
        {
            page.warn(format!(
                "Type0 font {} uses non-Identity encoding {encoding_name}; text positioning may be compromised",
                String::from_utf8_lossy(name)
            ));
        }
    }
    let identity_cid = subtype == b"Type0"
        && dictionary
            .get_deref(b"Encoding", document)
            .ok()
            .and_then(|encoding| Object::as_name(encoding).ok())
            .is_some_and(|encoding_name| {
                encoding_name == b"Identity-H" || encoding_name == b"Identity-V"
            });
    // CIDFontType2's own /CIDToGIDMap, when it is an embedded stream rather
    // than the default /Identity, is what actually names a CID's glyph.
    let cid_to_gid_map = (subtype == b"Type0")
        .then(|| {
            dictionary
                .get_deref(b"DescendantFonts", document)
                .and_then(Object::as_array)
                .ok()
                .and_then(|array| array.first())
                .and_then(|object| document.dereference(object).ok().map(|(_, value)| value))
                .and_then(|object| object.as_dict().ok())
                .and_then(|descendant| descendant.get_deref(b"CIDToGIDMap", document).ok())
                .and_then(|object| Object::as_stream(object).ok())
                .and_then(|stream| decoded_content(stream, content_limit).ok())
                .map(Arc::<[u8]>::from)
        })
        .flatten();
    // An embedded CMap stream (ISO 32000-1 9.7.5.3): read its codespaces
    // and CID mappings so codes of mixed lengths reach the right glyphs.
    // docsvg used to read every two bytes as a CID, as for Identity-H.
    let cid_cmap = (subtype == b"Type0")
        .then(|| match dictionary.get_deref(b"Encoding", document).ok()? {
            Object::Stream(stream) => parse_cid_cmap_stream(document, stream, content_limit, 0),
            _ => None,
        })
        .flatten()
        .map(Arc::new);
    let predefined_cmap = (subtype == b"Type0")
        .then(|| {
            dictionary
                .get_deref(b"Encoding", document)
                .ok()?
                .as_name()
                .ok()
        })
        .flatten()
        .and_then(PredefinedCMap::named);
    if cid_cmap.is_some() || predefined_cmap.is_some() {
        // ToUnicode is keyed by the original codes; the text is drawn from
        // CIDs, so key it by the CID each code maps to.
        unicode_map = unicode_map
            .into_iter()
            .filter_map(|(code, text)| {
                let cids = match (&cid_cmap, &predefined_cmap) {
                    (Some(cmap), _) => cmap.translate(&code),
                    (None, Some(cmap)) => cmap.translate(&code),
                    (None, None) => return None,
                };
                (cids.len() == 2 && cids != [0, 0]).then_some((cids, text))
            })
            .collect();
        code_lengths = vec![2];
    }
    if font_data.is_none()
        && let Some(cmap) = &predefined_cmap
    {
        cmap.fill_half_widths(&mut widths, default_width);
    }
    // A CID is a character of the collection the font names, unless the CID
    // of an embedded TrueType font is in fact a glyph index.
    let collection = match predefined_cmap {
        Some(cmap) => Some(cmap.collection),
        None if subtype == b"Type0" && (font_data.is_none() || cid_to_gid_map.is_some()) => {
            pdf_descendant_font(document, dictionary)
                .and_then(|descendant| Collection::of_descendant(document, descendant))
        }
        None => None,
    };
    // Which kind of font stands in where the named one is not installed.
    if font_data.is_none()
        && let Some(collection) = collection
    {
        let serif = descriptor
            .and_then(|descriptor| descriptor.get(b"Flags").and_then(Object::as_i64).ok())
            .is_some_and(|flags| flags & 2 != 0);
        family = cjk_font_stack(&family, collection, serif);
    }
    // Codes that are glyph numbers of a font that is not in the file.
    let mut unknown_glyph_numbers = false;
    if identity_cid
        && unicode_map.is_empty()
        && !embedded
        && collection.is_none()
        && cid_to_gid_map.is_none()
        && pdf_descendant_font(document, dictionary).is_some_and(|descendant| {
            descendant
                .get(b"Subtype")
                .and_then(Object::as_name)
                .is_ok_and(|subtype| subtype == b"CIDFontType2")
        })
    {
        match GlyphOrder::of_font(&base_font) {
            Some(order) => {
                unicode_map = order
                    .characters()
                    .filter_map(|(glyph, character)| {
                        let glyph = u16::try_from(glyph).ok()?;
                        Some((glyph.to_be_bytes().to_vec(), character.to_string()))
                    })
                    .collect();
                code_lengths = vec![2];
            }
            None => unknown_glyph_numbers = true,
        }
    }
    let mut japan1_labels = None;
    // An embedded CID font shown through Identity-H/V with no usable
    // ToUnicode map: its codes are CIDs, i.e. glyph indices, not UTF-16, so
    // reading them as text in the named family drew unrelated characters
    // ("LINE UP" came out as "/,1( 83"). Draw its own glyphs, and recover the
    // text from the font program's cmap where it has one, as pdf.js does.
    if identity_cid
        && unicode_map.is_empty()
        && cid_cmap.is_none()
        && let Some(data) = font_data.as_deref()
    {
        requires_outline = true;
        unicode_map = embedded_cid_unicode_map(data, cid_to_gid_map.as_deref());
        if unicode_map.is_empty() {
            japan1_labels = japan1::Labels::from_font(document, dictionary, data);
        }
        if !unicode_map.is_empty() {
            code_lengths = vec![2];
        }
    }
    if japan1_labels.is_some() {
        page.warn(format!(
            "Type0 font {} has no ToUnicode map; Adobe-Japan1 outline labels approximate JIS kana, kanji and fullwidth alphanumerics without variation selectors; other CIDs use U+FFFD",
            String::from_utf8_lossy(name)
        ));
    } else if unknown_glyph_numbers {
        page.warn(format!(
            "Type0 font {} shows text by glyph numbers of {base_font}, which is not in the file and has no map to characters; the text cannot be read",
            String::from_utf8_lossy(name)
        ));
    } else if unicode_map.is_empty() && subtype == b"Type0" && collection.is_none() {
        page.warn(format!(
            "Type0 font {} has no usable ToUnicode map; text may require replacement glyphs",
            String::from_utf8_lossy(name)
        ));
    }
    let vertical = (subtype == b"Type0")
        .then(|| {
            let vertical_cmap = match dictionary.get_deref(b"Encoding", document).ok()? {
                Object::Name(name) => name == b"V" || name.ends_with(b"-V"),
                Object::Stream(stream) => {
                    stream
                        .dict
                        .get(b"WMode")
                        .ok()
                        .and_then(|mode| mode.as_i64().ok())
                        == Some(1)
                }
                _ => false,
            };
            if !vertical_cmap {
                return None;
            }
            let descendant = dictionary
                .get_deref(b"DescendantFonts", document)
                .and_then(Object::as_array)
                .ok()
                .and_then(|array| array.first())
                .and_then(|object| document.dereference(object).ok().map(|(_, value)| value))
                .and_then(|object| object.as_dict().ok());
            Some(Arc::new(descendant.map_or_else(
                || vertical_metrics(document, &Dictionary::new()),
                |descendant| vertical_metrics(document, descendant),
            )))
        })
        .flatten();
    let word_space_cid = match (&cid_cmap, &predefined_cmap) {
        (Some(cmap), _) => (cmap.code_length(b" !!!") == 1).then(|| cmap.translate(b" ")),
        (None, Some(cmap)) => cmap.has_single_byte_codes().then(|| cmap.translate(b" ")),
        (None, None) => None,
    }
    .map(|cid| bytes_to_u32(&cid));
    let generic_family = (font_data.is_none()).then_some(style.generic).flatten();
    let own_bold = !requires_outline
        && !style.regular
        && font_data
            .as_deref()
            .and_then(|data| embedded_face(data, &base_font)?.head().ok())
            .is_some_and(|head| {
                head.mac_style()
                    .contains(skrifa::raw::tables::head::MacStyle::BOLD)
            });
    let mut decoder = FontDecoder {
        family,
        bold: style.bold || own_bold,
        italic: style.italic,
        requires_outline,
        font_data,
        glyph_names,
        unicode_map,
        code_lengths,
        fallback_kind,
        widths,
        default_width,
        type3,
        vertical,
        type1: Type1Cache::default(),
        identity_cid: identity_cid || cid_cmap.is_some() || predefined_cmap.is_some(),
        cid_to_gid_map,
        cid_cmap,
        japan1_labels,
        predefined_cmap,
        collection,
        embedded_text: EmbeddedText::default(),
        word_space_cid,
        generic_family,
        unknown_glyph_numbers,
    };
    let says_missing_width =
        descriptor.is_some_and(|descriptor| descriptor.get(b"MissingWidth").is_ok());
    if subtype != b"Type0" && subtype != b"Type3" && !says_missing_width {
        decoder.take_missing_widths_from_program();
    }
    decoder
}

/// Weight, slant and kind of a font, for text drawn in another one.
struct FontStyle {
    bold: bool,
    /// Whether the descriptor gives a weight or stems too thin for a bold
    /// font, whatever a careless subset says of itself.
    regular: bool,
    italic: bool,
    generic: Option<&'static str>,
}

impl FontStyle {
    /// From the font's name and, where the name does not tell, from its
    /// descriptor (ISO 32000-1, 9.8).
    fn of(document: &Document, descriptor: Option<&Dictionary>, lowercase_name: &str) -> Self {
        let entry = |key: &[u8]| {
            descriptor
                .and_then(|descriptor| descriptor.get_deref(key, document).ok())
                .and_then(|value| number(Some(value)))
        };
        let flags = entry(b"Flags").unwrap_or(0.0) as i64;
        let has = |words: &[&str]| words.iter().any(|word| lowercase_name.contains(word));
        let weight = entry(b"FontWeight").filter(|weight| *weight > 0.0);
        let light = weight.is_some_and(|weight| weight < 600.0);
        let bold = has(&["bold", "black", "heavy", "demi"])
            || flags & (1 << 18) != 0 && !light
            || weight.is_some() && !light;
        let regular = light || entry(b"StemV").is_some_and(|stem| stem > 0.0 && stem < 90.0);
        let italic = has(&["italic", "oblique"])
            || flags & (1 << 6) != 0
            || entry(b"ItalicAngle").is_some_and(|angle| angle != 0.0 && angle.abs() < 60.0);
        // Without a descriptor there is nothing to go by but the name.
        let generic = descriptor.map(|_| {
            if flags & 1 != 0 {
                "monospace"
            } else if flags & 2 != 0 {
                "serif"
            } else {
                "sans-serif"
            }
        });
        Self {
            bold,
            regular,
            italic,
            generic,
        }
    }
}

/// What each code of a simple font means by its encoding. A code of a font
/// that is not in the file and that the encoding leaves out shows nothing
/// and maps to no text; for an embedded font it is left out, because the
/// font may still have a glyph for it.
fn encoding_text(
    document: &Document,
    dictionary: &Dictionary,
    content_limit: usize,
    glyph_names: &HashMap<u8, String>,
    embedded: bool,
    symbolic: bool,
) -> HashMap<Vec<u8>, String> {
    let mut map = HashMap::new();
    if let Ok(encoding) = dictionary.get_font_encoding_with_limit(document, content_limit) {
        let mut encoded = HashMap::new();
        for code in 0u8..=u8::MAX {
            if let Ok(value) = encoding.bytes_to_string(&[code])
                && !value.is_empty()
            {
                encoded.insert(vec![code], value);
            }
        }
        // An encoding that decodes no code to a character (lopdf's answer
        // for a font it has no encoding for) says nothing: leave the map
        // empty so the codes read as Latin-1 rather than every one as a
        // replacement character.
        if encoded.values().any(|value| value != "\u{fffd}") {
            map.extend(encoded);
        }
    }
    // lopdf falls back to StandardEncoding for the whole font when one
    // /Differences name is outside its tables (`/g123`, `/uni2192`,
    // `/afii10017`), losing every other name with it. Read the names
    // through the Adobe Glyph List and its uniXXXX/uXXXX conventions
    // instead (ISO 32000-1 9.10.2).
    for (code, glyph_name) in glyph_names {
        if let Some(text) = glyph_name_text(glyph_name) {
            map.insert(vec![*code], text);
        }
    }
    if embedded || map.is_empty() {
        return map;
    }
    // A symbolic font with no /Encoding of its own picks glyphs by the
    // code itself (PDF 32000-1:2008 9.6.6.4), so StandardEncoding has no
    // say in it: Wingdings 0xF0 is an arrow, not a code StandardEncoding
    // leaves undefined. Without a font program the text is shown in the
    // named font, which maps those codes the same way, so the code goes
    // through as it is rather than as a replacement character.
    let by_code = symbolic && dictionary.get(b"Encoding").is_err();
    for code in 0u8..=u8::MAX {
        let text = map.entry(vec![code]).or_insert_with(|| "\u{fffd}".into());
        if text == "\u{fffd}" {
            *text = if by_code && code >= 0x20 {
                char::from(code).to_string()
            } else {
                // A `/Differences` name that says nothing is a character
                // that cannot be read; no name at all is no character.
                match glyph_names.get(&code) {
                    Some(name) if name != ".notdef" => continue,
                    _ => String::new(),
                }
            };
        }
    }
    map
}

fn build_type3_font(
    document: &Document,
    dictionary: &Dictionary,
    glyph_names: &HashMap<u8, String>,
) -> Option<Type3Font> {
    let char_procedures = dictionary
        .get_deref(b"CharProcs", document)
        .and_then(Object::as_dict)
        .ok()?;
    let mut glyphs = HashMap::new();
    for (code, name) in glyph_names {
        if let Ok(object) = char_procedures.get(name.as_bytes())
            && let Ok((_, object)) = document.dereference(object)
            && let Ok(stream) = object.as_stream()
        {
            glyphs.insert(*code, stream.clone());
        }
    }
    if glyphs.is_empty() {
        return None;
    }
    let font_matrix = dictionary
        .get(b"FontMatrix")
        .and_then(Object::as_array)
        .ok()
        .and_then(|values| matrix_operands(values))
        .unwrap_or([0.001, 0.0, 0.0, 0.001, 0.0, 0.0]);
    let resources = dictionary
        .get_deref(b"Resources", document)
        .and_then(Object::as_dict)
        .ok()
        .cloned();
    Some(Type3Font {
        font_matrix,
        resources,
        glyphs,
    })
}

fn font_widths(
    document: &Document,
    dictionary: &Dictionary,
    subtype: &[u8],
    glyph_names: &HashMap<u8, String>,
    base_font: &str,
) -> (HashMap<u32, f64>, f64) {
    if subtype == b"Type0" {
        let descendant = dictionary
            .get_deref(b"DescendantFonts", document)
            .and_then(Object::as_array)
            .ok()
            .and_then(|array| array.first())
            .and_then(|object| document.dereference(object).ok().map(|(_, value)| value))
            .and_then(|object| object.as_dict().ok());
        let Some(descendant) = descendant else {
            return (HashMap::new(), 1_000.0);
        };
        let default_width = descendant
            .get(b"DW")
            .ok()
            .and_then(|value| number(Some(value)))
            .unwrap_or(1_000.0);
        let Some(array) = descendant
            .get_deref(b"W", document)
            .and_then(Object::as_array)
            .ok()
        else {
            return (HashMap::new(), default_width);
        };
        let mut widths = HashMap::new();
        let mut position = 0usize;
        while position < array.len() {
            let Some(first_code) =
                integer(array.get(position)).and_then(|value| u32::try_from(value).ok())
            else {
                break;
            };
            position += 1;
            let Some((_, next)) = array
                .get(position)
                .and_then(|next| document.dereference(next).ok())
            else {
                break;
            };
            if let Ok(values) = next.as_array() {
                for (offset, value) in values.iter().enumerate() {
                    if let Some(width) = number(Some(value)) {
                        widths.insert(first_code.saturating_add(offset as u32), width);
                    }
                }
                position += 1;
            } else {
                let Some(last_code) =
                    integer(Some(next)).and_then(|value| u32::try_from(value).ok())
                else {
                    break;
                };
                let Some(width) = array
                    .get(position + 1)
                    .and_then(|value| number(Some(value)))
                else {
                    break;
                };
                if last_code >= first_code && last_code - first_code <= 65_536 {
                    for code in first_code..=last_code {
                        widths.insert(code, width);
                    }
                }
                position += 2;
            }
        }
        return (widths, default_width);
    }
    let first = dictionary
        .get(b"FirstChar")
        .ok()
        .and_then(|value| integer(Some(value)))
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(0);
    // /Widths covers FirstChar to LastChar; entries past LastChar belong to
    // no code (ISO 32000-1 9.6.2.1), and such codes take MissingWidth.
    let last = dictionary
        .get(b"LastChar")
        .ok()
        .and_then(|value| integer(Some(value)))
        .and_then(|value| u32::try_from(value).ok())
        .filter(|last| *last >= first);
    let widths = dictionary
        .get_deref(b"Widths", document)
        .and_then(Object::as_array)
        .ok()
        .map(|array| {
            array
                .iter()
                .take(last.map_or(usize::MAX, |last| (last - first) as usize + 1))
                .enumerate()
                .filter_map(|(offset, value)| {
                    number(Some(value)).map(|width| (first.saturating_add(offset as u32), width))
                })
                .collect::<HashMap<_, _>>()
        })
        .unwrap_or_default();
    let default_width = dictionary
        .get_deref(b"FontDescriptor", document)
        .and_then(Object::as_dict)
        .and_then(|descriptor| descriptor.get(b"MissingWidth"))
        .ok()
        .and_then(|value| number(Some(value)))
        // A Type3 font has only its /Widths: a code outside them advances by
        // nothing, as in poppler (MissingWidth defaults to 0).
        .unwrap_or(if subtype == b"Type3" { 0.0 } else { 500.0 });
    if !widths.is_empty() {
        return (widths, default_width);
    }
    // A standard font may omit /Widths, because every reader is expected to
    // know its metrics already. Supply them rather than advancing every glyph
    // by the same amount.
    let Some(metrics) = standard_metrics(base_font) else {
        return (widths, default_width);
    };
    let mut widths = standard_encoding_glyph_names(glyph_names)
        .filter_map(|(code, glyph)| metrics.width(glyph).map(|width| (u32::from(code), width)))
        .collect::<HashMap<_, _>>();
    // The glyph for "no such character" is as wide as a space.
    if let Some(space) = metrics.width("space") {
        for (code, name) in glyph_names {
            if name == ".notdef" {
                widths.insert(u32::from(*code), space);
            }
        }
    }
    (widths, default_width)
}

/// The glyph name each code maps to, falling back to StandardEncoding for a
/// font that names no encoding of its own.
fn standard_encoding_glyph_names(
    glyph_names: &HashMap<u8, String>,
) -> impl Iterator<Item = (u8, &str)> {
    let standard = pdf_named_encoding(b"StandardEncoding");
    (0u8..=u8::MAX).filter_map(move |code| {
        let glyph = match glyph_names.get(&code) {
            Some(name) => name.as_str(),
            None => standard.get(usize::from(code)).copied()?,
        };
        (glyph != ".notdef").then_some((code, glyph))
    })
}

/// The CIDFont of a Type0 font.
fn pdf_descendant_font<'a>(
    document: &'a Document,
    dictionary: &'a Dictionary,
) -> Option<&'a Dictionary> {
    let descendants = dictionary
        .get_deref(b"DescendantFonts", document)
        .and_then(Object::as_array)
        .ok()?;
    let (_, descendant) = document.dereference(descendants.first()?).ok()?;
    descendant.as_dict().ok()
}

fn pdf_font_descriptor<'a>(
    document: &'a Document,
    dictionary: &'a Dictionary,
    subtype: &[u8],
) -> Option<&'a Dictionary> {
    if subtype == b"Type0" {
        return dictionary
            .get_deref(b"DescendantFonts", document)
            .and_then(Object::as_array)
            .ok()
            .and_then(|array| array.first())
            .and_then(|object| document.dereference(object).ok().map(|(_, value)| value))
            .and_then(|object| object.as_dict().ok())
            .and_then(|descendant| {
                descendant
                    .get_deref(b"FontDescriptor", document)
                    .and_then(Object::as_dict)
                    .ok()
            });
    }
    dictionary
        .get_deref(b"FontDescriptor", document)
        .and_then(Object::as_dict)
        .ok()
}

/// The glyph name of each code, from the font's `/Encoding`. `built_in` is
/// the encoding that a font which is not in the file has of its own.
fn pdf_encoding_glyph_names(
    document: &Document,
    dictionary: &Dictionary,
    built_in: Option<&'static [&'static str; 256]>,
) -> HashMap<u8, String> {
    let named = |names: &[&str; 256]| {
        names
            .iter()
            .enumerate()
            .filter(|(_, name)| **name != ".notdef")
            .map(|(code, name)| (code as u8, (*name).to_owned()))
            .collect::<HashMap<_, _>>()
    };
    let Some(encoding) = dictionary
        .get(b"Encoding")
        .ok()
        .and_then(|value| document.dereference(value).ok().map(|(_, value)| value))
        .cloned()
    else {
        return built_in.map(named).unwrap_or_default();
    };
    let base_name = match &encoding {
        Object::Name(name) => Some(name.as_slice()),
        Object::Dictionary(dictionary) => dictionary
            .get_deref(b"BaseEncoding", document)
            .and_then(Object::as_name)
            .ok(),
        _ => None,
    };
    // The letters of a base encoding mean nothing in Symbol and ZapfDingbats.
    let mut result = named(
        built_in.unwrap_or_else(|| pdf_named_encoding(base_name.unwrap_or(b"StandardEncoding"))),
    );
    let Some(differences) = encoding.as_dict().ok().and_then(|dictionary| {
        dictionary
            .get_deref(b"Differences", document)
            .and_then(Object::as_array)
            .ok()
    }) else {
        return result;
    };
    let mut code = 0u16;
    for item in differences {
        let item = document.dereference(item).map_or(item, |(_, item)| item);
        match item {
            Object::Integer(value) => {
                code = u16::try_from(*value).unwrap_or(0).min(255);
            }
            Object::Name(name) => {
                result.insert(code as u8, String::from_utf8_lossy(name).into_owned());
                code = code.saturating_add(1).min(255);
            }
            _ => {}
        }
    }
    result
}

fn pdf_named_encoding(name: &[u8]) -> &'static [&'static str; 256] {
    match name {
        b"MacRomanEncoding" => &stet_fonts::encoding::MACROMAN_ENCODING,
        b"WinAnsiEncoding" => &stet_fonts::encoding::WINANSI_ENCODING,
        b"SymbolEncoding" => &stet_fonts::encoding::SYMBOL_ENCODING,
        b"ZapfDingbatsEncoding" => &stet_fonts::encoding::ZAPFDINGBATS_ENCODING,
        _ => &stet_fonts::encoding::STANDARD_ENCODING,
    }
}
