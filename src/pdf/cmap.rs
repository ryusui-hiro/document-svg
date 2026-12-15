//! CMaps (ISO 32000-1, 9.7.5 and 9.10.3): ToUnicode maps from character
//! codes to text, and embedded CID CMaps from character codes to CIDs,
//! with the `usecmap` chain followed to a fixed depth and a cap on entries.

use std::collections::HashMap;

use lopdf::{Document, Stream};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider, Tag};

pub(super) fn parse_to_unicode_cmap(bytes: &[u8]) -> HashMap<Vec<u8>, String> {
    let text = String::from_utf8_lossy(bytes);
    let mut result = HashMap::new();
    let mut mode = "";
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.ends_with("beginbfchar") {
            mode = "bfchar";
            continue;
        }
        if trimmed.ends_with("endbfchar") {
            mode = "";
            continue;
        }
        if trimmed.ends_with("beginbfrange") {
            mode = "bfrange";
            continue;
        }
        if trimmed.ends_with("endbfrange") {
            mode = "";
            continue;
        }
        let tokens = hex_tokens(trimmed);
        if mode == "bfchar" && tokens.len() >= 2 {
            if let (Some(source), Some(target)) =
                (hex_bytes(&tokens[0]), unicode_from_hex(&tokens[1]))
            {
                result.insert(source, target);
            }
        } else if mode == "bfrange" && tokens.len() >= 3 {
            let (Some(start), Some(end)) = (hex_bytes(&tokens[0]), hex_bytes(&tokens[1])) else {
                continue;
            };
            if start.len() != end.len() || start.len() > 4 {
                continue;
            }
            let start_value = bytes_to_u32(&start);
            let end_value = bytes_to_u32(&end);
            if end_value < start_value || end_value - start_value > 65_536 {
                continue;
            }
            if tokens.len() == 3 {
                if let Some(target_bytes) = hex_bytes(&tokens[2]) {
                    let target_value = bytes_to_u32(&target_bytes);
                    for offset in 0..=end_value - start_value {
                        let source = u32_to_bytes(start_value + offset, start.len());
                        let target = u32_to_bytes(target_value + offset, target_bytes.len());
                        if let Some(unicode) = unicode_from_bytes(&target) {
                            result.insert(source, unicode);
                        }
                    }
                }
            } else {
                for (offset, token) in tokens.iter().skip(2).enumerate() {
                    if start_value + offset as u32 > end_value {
                        break;
                    }
                    if let Some(unicode) = unicode_from_hex(token) {
                        result.insert(
                            u32_to_bytes(start_value + offset as u32, start.len()),
                            unicode,
                        );
                    }
                }
            }
        }
    }
    result
}

fn hex_tokens(line: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut start = None;
    for (index, character) in line.char_indices() {
        if character == '<' {
            start = Some(index + 1);
        } else if character == '>'
            && let Some(begin) = start.take()
        {
            result.push(line[begin..index].to_owned());
        }
    }
    result
}

fn hex_bytes(value: &str) -> Option<Vec<u8>> {
    if !value.len().is_multiple_of(2) || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&value[index..index + 2], 16).ok())
        .collect()
}

fn unicode_from_hex(value: &str) -> Option<String> {
    unicode_from_bytes(&hex_bytes(value)?)
}

fn unicode_from_bytes(bytes: &[u8]) -> Option<String> {
    if !bytes.len().is_multiple_of(2) {
        return String::from_utf8(bytes.to_vec()).ok();
    }
    let units = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]));
    Some(
        char::decode_utf16(units)
            .map(|item| item.unwrap_or('\u{fffd}'))
            .collect(),
    )
}

/// Text for the CIDs of an embedded Identity-H/V font with no ToUnicode,
/// read backwards from the font program's own cmap: each glyph's lowest
/// non-private-use code point, keyed by the two-byte CID that names it.
pub(super) fn embedded_cid_unicode_map(
    data: &[u8],
    cid_to_gid_map: Option<&[u8]>,
) -> HashMap<Vec<u8>, String> {
    let Ok(face) = FontRef::from_index(data, 0) else {
        return HashMap::new();
    };
    // A CID-keyed CFF names glyphs by its charset, not by CID; leave it.
    if face.data_for_tag(Tag::new(b"CFF ")).is_some() {
        return HashMap::new();
    }
    let mut by_glyph: HashMap<u32, char> = HashMap::new();
    for (code_point, glyph) in face.charmap().mappings() {
        let Some(character) = char::from_u32(code_point) else {
            continue;
        };
        if glyph == skrifa::GlyphId::NOTDEF
            || character.is_control()
            || ('\u{e000}'..='\u{f8ff}').contains(&character)
        {
            continue;
        }
        by_glyph
            .entry(glyph.to_u32())
            .and_modify(|existing| *existing = (*existing).min(character))
            .or_insert(character);
    }
    let mut map = HashMap::new();
    match cid_to_gid_map {
        Some(cid_to_gid) => {
            for (cid, pair) in cid_to_gid.chunks_exact(2).enumerate().take(0x1_0000) {
                let glyph = u32::from(u16::from_be_bytes([pair[0], pair[1]]));
                if let (Some(character), Ok(cid)) = (by_glyph.get(&glyph), u16::try_from(cid)) {
                    map.insert(cid.to_be_bytes().to_vec(), character.to_string());
                }
            }
        }
        None => {
            for (glyph, character) in &by_glyph {
                if let Ok(cid) = u16::try_from(*glyph) {
                    map.insert(cid.to_be_bytes().to_vec(), character.to_string());
                }
            }
        }
    }
    map
}

pub(super) fn bytes_to_u32(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0u32, |value, byte| {
        value.saturating_mul(256).saturating_add(u32::from(*byte))
    })
}

fn u32_to_bytes(value: u32, length: usize) -> Vec<u8> {
    value.to_be_bytes()[4usize.saturating_sub(length)..].to_vec()
}

/// Bounds on one embedded CMap and its /UseCMap chain.
const MAX_CID_CMAP_ENTRIES: usize = 100_000;
const MAX_CID_CMAP_DEPTH: usize = 4;

/// A CID-keyed CMap: how shown bytes split into codes, and each code's CID.
#[derive(Debug, Default)]
pub(super) struct CidCMap {
    /// Codespace ranges as (low, high) byte strings of the same length.
    codespaces: Vec<(Vec<u8>, Vec<u8>)>,
    /// `cidrange` and `cidchar` entries: code length, first and last code,
    /// first CID. Later entries win, so a CMap overrides its /UseCMap.
    mappings: Vec<(usize, u32, u32, u32)>,
}

impl CidCMap {
    /// Length of the code that starts `bytes`: the codespace it falls in,
    /// else the shortest codespace length (ISO 32000-1 9.7.6.3).
    pub(super) fn code_length(&self, bytes: &[u8]) -> usize {
        let matched = self.codespaces.iter().find(|(low, high)| {
            low.len() <= bytes.len()
                && low
                    .iter()
                    .zip(high)
                    .zip(bytes)
                    .all(|((low, high), byte)| (low..=high).contains(&byte))
        });
        matched
            .map(|(low, _)| low.len())
            .or_else(|| self.codespaces.iter().map(|(low, _)| low.len()).min())
            .unwrap_or(2)
            .clamp(1, 4)
            .min(bytes.len())
    }

    fn cid(&self, code: &[u8]) -> u32 {
        let value = bytes_to_u32(code);
        self.mappings
            .iter()
            .rev()
            .find(|(length, first, last, _)| {
                *length == code.len() && (*first..=*last).contains(&value)
            })
            .map_or(0, |(_, first, _, cid)| cid.saturating_add(value - first))
    }

    /// The shown bytes as two-byte CIDs, as Identity-H would have them.
    pub(super) fn translate(&self, bytes: &[u8]) -> Vec<u8> {
        let mut output = Vec::with_capacity(bytes.len() * 2);
        let mut position = 0;
        while position < bytes.len() {
            let length = self.code_length(&bytes[position..]).max(1);
            let cid = self.cid(&bytes[position..position + length]);
            output.extend_from_slice(&(cid.min(0xFFFF) as u16).to_be_bytes());
            position += length;
        }
        output
    }
}

/// Reads an embedded CMap stream and the stream its /UseCMap names.
pub(super) fn parse_cid_cmap_stream(
    document: &Document,
    stream: &Stream,
    content_limit: usize,
    depth: usize,
) -> Option<CidCMap> {
    if depth > MAX_CID_CMAP_DEPTH {
        return None;
    }
    let mut cmap = stream
        .dict
        .get_deref(b"UseCMap", document)
        .ok()
        .and_then(|object| object.as_stream().ok())
        .and_then(|base| parse_cid_cmap_stream(document, base, content_limit, depth + 1))
        .unwrap_or_default();
    let data = stream.decompressed_content_with_limit(content_limit).ok()?;
    parse_cid_cmap(&data, &mut cmap);
    (!cmap.codespaces.is_empty() || !cmap.mappings.is_empty()).then_some(cmap)
}

/// Adds the codespaces and CID mappings of one CMap program to `cmap`.
fn parse_cid_cmap(data: &[u8], cmap: &mut CidCMap) {
    enum Token {
        Hex(Vec<u8>),
        Number(u32),
        Word(String),
    }
    let text = String::from_utf8_lossy(data);
    let mut tokens = Vec::new();
    let mut characters = text.char_indices().peekable();
    while let Some((start, character)) = characters.next() {
        if character == '%' {
            for (_, next) in characters.by_ref() {
                if next == '\n' || next == '\r' {
                    break;
                }
            }
        } else if character == '<' {
            let mut hex = String::new();
            for (_, next) in characters.by_ref() {
                if next == '>' {
                    break;
                }
                if !next.is_whitespace() {
                    hex.push(next);
                }
            }
            tokens.push(hex_bytes(&hex).map_or(Token::Word(String::new()), Token::Hex));
        } else if character == '(' {
            for (_, next) in characters.by_ref() {
                if next == ')' {
                    break;
                }
            }
            tokens.push(Token::Word(String::new()));
        } else if !character.is_whitespace() && !"[]{}/".contains(character) {
            let mut end = start + character.len_utf8();
            while let Some((index, next)) = characters.peek().copied() {
                if next.is_whitespace() || "<([]{}/%".contains(next) {
                    break;
                }
                end = index + next.len_utf8();
                characters.next();
            }
            let word = &text[start..end];
            tokens.push(
                word.parse::<u32>()
                    .map_or_else(|_| Token::Word(word.to_owned()), Token::Number),
            );
        }
        if tokens.len() > MAX_CID_CMAP_ENTRIES * 4 {
            break;
        }
    }
    let mut index = 0;
    while index < tokens.len() {
        let Token::Word(word) = &tokens[index] else {
            index += 1;
            continue;
        };
        let section = match word.as_str() {
            "begincodespacerange" => 2,
            "begincidrange" => 3,
            "begincidchar" => 4,
            _ => {
                index += 1;
                continue;
            }
        };
        index += 1;
        while index < tokens.len() {
            if cmap.mappings.len() + cmap.codespaces.len() >= MAX_CID_CMAP_ENTRIES {
                return;
            }
            match (section, &tokens[index..]) {
                (2, [Token::Hex(low), Token::Hex(high), ..]) => {
                    if low.len() == high.len() && (1..=4).contains(&low.len()) {
                        cmap.codespaces.push((low.clone(), high.clone()));
                    }
                    index += 2;
                }
                (3, [Token::Hex(low), Token::Hex(high), Token::Number(cid), ..]) => {
                    if low.len() == high.len() && (1..=4).contains(&low.len()) {
                        let (first, last) = (bytes_to_u32(low), bytes_to_u32(high));
                        if first <= last {
                            cmap.mappings.push((low.len(), first, last, *cid));
                        }
                    }
                    index += 3;
                }
                (4, [Token::Hex(code), Token::Number(cid), ..]) => {
                    if (1..=4).contains(&code.len()) {
                        let value = bytes_to_u32(code);
                        cmap.mappings.push((code.len(), value, value, *cid));
                    }
                    index += 2;
                }
                _ => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_codes_through_an_embedded_cid_cmap() {
        let mut cmap = CidCMap::default();
        parse_cid_cmap(
            b"% comment <99> 7 endcidchar\n2 begincodespacerange <00> <7F> <8140> <9FFC> endcodespacerange\n\
              1 begincidrange <20> <7E> 1 endcidrange\n\
              2 begincidchar <41> 500 <8140> 633 endcidchar",
            &mut cmap,
        );
        // <41> is in the range and then overridden by cidchar; <8140> is a
        // two-byte code; <FF> lies outside every codespace and takes the
        // shortest length, one byte, with CID 0.
        assert_eq!(
            cmap.translate(b"\x20\x41\x81\x40\xff"),
            [0, 1, 0x01, 0xF4, 0x02, 0x79, 0, 0]
        );
    }

    #[test]
    fn parses_simple_to_unicode_map() {
        let map = parse_to_unicode_cmap(
            b"1 beginbfchar\n<01> <0041>\nendbfchar\n1 beginbfrange\n<02> <03> <0042>\nendbfrange",
        );
        assert_eq!(map.get(&vec![1]).map(String::as_str), Some("A"));
        assert_eq!(map.get(&vec![2]).map(String::as_str), Some("B"));
        assert_eq!(map.get(&vec![3]).map(String::as_str), Some("C"));
    }
}
