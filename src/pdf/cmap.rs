//! CMaps (ISO 32000-1, 9.7.5 and 9.10.3): ToUnicode maps from character
//! codes to text, and embedded CID CMaps from character codes to CIDs,
//! with the `usecmap` chain followed to a fixed depth and a cap on entries.

use crate::pdf::content::decoded_content;
use std::collections::HashMap;

use lopdf::{Document, Stream};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider, Tag};

/// Bound on the entries of one ToUnicode map.
const MAX_TO_UNICODE_ENTRIES: usize = 200_000;
/// The most text a code stands for (ISO 32000-1, 9.10.3).
const MAX_UNICODE_TARGET_BYTES: usize = 512;

pub(super) fn parse_to_unicode_cmap(bytes: &[u8]) -> HashMap<Vec<u8>, String> {
    let text = String::from_utf8_lossy(bytes);
    let mut result = HashMap::new();
    let mut expanded = 0;
    // By token, not by line: some generators write the whole map, or
    // several entries of it, on one line.
    let mut entries = Vec::<BfToken>::new();
    for token in bf_tokens(&text) {
        match token {
            BfToken::Word("beginbfchar" | "beginbfrange") => entries.clear(),
            BfToken::Word("endbfchar") => {
                for pair in entries.chunks_exact(2) {
                    if let [BfToken::Hex(source), BfToken::Hex(target)] = pair
                        && let Some(source) = hex_bytes(source)
                    {
                        insert_text(&mut result, source, unicode_from_hex(target));
                    }
                }
                entries.clear();
            }
            BfToken::Word("endbfrange") => {
                insert_ranges(&mut result, &entries, &mut expanded);
                entries.clear();
            }
            BfToken::Word(_) => {}
            token => entries.push(token),
        }
        if result.len().max(expanded) > MAX_TO_UNICODE_ENTRIES {
            break;
        }
    }
    result
}

/// Adds an entry unless its text says that there is none: some generators
/// map a character they know nothing about to U+0000 or U+FFFD.
fn insert_text(result: &mut HashMap<Vec<u8>, String>, source: Vec<u8>, text: Option<String>) {
    if let Some(text) = text
        && text
            .chars()
            .any(|character| character != '\0' && character != '\u{fffd}')
    {
        result.insert(source, text);
    }
}

/// `expanded` counts the entries of all ranges, those that replace earlier
/// ones too: a short line can stand for 65,536 of them.
fn insert_ranges(
    result: &mut HashMap<Vec<u8>, String>,
    entries: &[BfToken<'_>],
    expanded: &mut usize,
) {
    let mut entries = entries.iter();
    while let (Some(BfToken::Hex(start)), Some(BfToken::Hex(end)), Some(target)) =
        (entries.next(), entries.next(), entries.next())
    {
        // Without its brackets an array would shift every entry after it.
        let mut texts = Vec::new();
        if matches!(target, BfToken::Open) {
            for entry in entries.by_ref() {
                match entry {
                    BfToken::Hex(text) => texts.push(*text),
                    _ => break,
                }
            }
        }
        let (Some(start), Some(end)) = (hex_bytes(start), hex_bytes(end)) else {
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
        if let BfToken::Hex(target) = target {
            let Some(target) = hex_bytes(target) else {
                continue;
            };
            if target.len() > MAX_UNICODE_TARGET_BYTES {
                continue;
            }
            // Only the last UTF-16 unit counts up; those before it, as in a
            // ligature, stay.
            let (fixed, last) = target.split_at(target.len().saturating_sub(4));
            let last_value = bytes_to_u32(last);
            for offset in 0..=end_value - start_value {
                let source = u32_to_bytes(start_value + offset, start.len());
                let mut text = fixed.to_vec();
                text.extend(u32_to_bytes(last_value.wrapping_add(offset), last.len()));
                insert_text(result, source, unicode_from_bytes(&text));
                *expanded += 1;
                if *expanded > MAX_TO_UNICODE_ENTRIES {
                    return;
                }
            }
        } else {
            for (source, text) in (start_value..=end_value).zip(texts) {
                let source = u32_to_bytes(source, start.len());
                insert_text(result, source, unicode_from_hex(text));
            }
        }
    }
}

#[derive(Clone, Copy)]
enum BfToken<'a> {
    Word(&'a str),
    Hex(&'a str),
    Open,
    Close,
}

fn bf_tokens(text: &str) -> impl Iterator<Item = BfToken<'_>> {
    let mut rest = text;
    std::iter::from_fn(move || {
        loop {
            rest = rest.trim_start_matches(|character: char| {
                character.is_whitespace() || matches!(character, '\0' | '>')
            });
            let first = rest.chars().next()?;
            match first {
                '%' => {
                    let length = rest.find(['\r', '\n']).unwrap_or(rest.len());
                    rest = rest.split_at(length).1;
                }
                '[' | ']' => {
                    rest = rest.split_at(1).1;
                    return Some(if first == '[' {
                        BfToken::Open
                    } else {
                        BfToken::Close
                    });
                }
                '<' if !rest.starts_with("<<") => {
                    let length = rest.find('>').unwrap_or(rest.len());
                    let (hex, after) = rest.split_at(length);
                    rest = after;
                    return Some(BfToken::Hex(&hex[1..]));
                }
                _ => {
                    let skip = first.len_utf8();
                    let length = rest[skip..]
                        .find(|character: char| {
                            character.is_whitespace() || "[]<>%".contains(character)
                        })
                        .map_or(rest.len(), |length| skip + length);
                    let (word, after) = rest.split_at(length);
                    rest = after;
                    return Some(BfToken::Word(word));
                }
            }
        }
    })
}

fn hex_bytes(value: &str) -> Option<Vec<u8>> {
    if value.contains(char::is_whitespace) {
        return hex_bytes(&value.split_whitespace().collect::<String>());
    }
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
    let data = decoded_content(stream, content_limit).ok()?;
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
    fn ranges_that_repeat_or_name_long_text_are_bounded() {
        // Each range is as large as they come and replaces the one before.
        let ranges = "<0000> <FFFF> <0041>\n".repeat(20_000);
        let mut entries = Vec::new();
        for token in bf_tokens(&ranges) {
            entries.push(token);
        }
        let (mut map, mut expanded) = (HashMap::new(), 0);
        insert_ranges(&mut map, &entries, &mut expanded);
        assert_eq!(expanded, MAX_TO_UNICODE_ENTRIES + 1);

        let long = "0041".repeat(1_000);
        let map = parse_to_unicode_cmap(
            format!("beginbfrange <0000> <FFFF> <{long}> <0001> <0001> <0042> endbfrange")
                .as_bytes(),
        );
        assert_eq!(map.len(), 1);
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
