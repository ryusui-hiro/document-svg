//! Page content streams before interpretation: peeling `ASCIIHexDecode`,
//! decoding leniently within the page budget, cutting a long stream into
//! chunks at operator boundaries, stripping comments, and finding PDF
//! tokens outside strings and comments.

use lopdf::content::{Content, Operation};
use lopdf::{Document, Object, ObjectId, Stream};

use super::codec::{InlineImageSpec, skip_inline_separator, trim_inline_data_end};
use crate::error::{Error, Result};
use crate::ir::Page;

/// Decodes an `ASCIIHexDecode`-filtered byte stream (PDF32000 §7.4.2): pairs
/// of ASCII hex digits, with any other whitespace/formatting bytes ignored,
/// terminated by an `>` (a missing terminator just means "read to the end");
/// a trailing unpaired digit is padded with an implicit trailing zero.
pub(super) fn decode_ascii_hex(input: &[u8]) -> Vec<u8> {
    let mut nibbles = Vec::with_capacity(input.len());
    for &byte in input {
        if byte == b'>' {
            break;
        }
        if let Some(value) = (byte as char).to_digit(16) {
            nibbles.push(value as u8);
        }
    }
    if nibbles.len() % 2 == 1 {
        nibbles.push(0);
    }
    nibbles
        .chunks_exact(2)
        .map(|pair| (pair[0] << 4) | pair[1])
        .collect()
}

/// Decodes `RunLengthDecode` (PDF32000 §7.4.5): a length byte under 128 is
/// followed by that many bytes and one more to copy, one over 128 by a byte to
/// repeat 257 minus it times, and 128 ends the data. `None` is more than
/// `limit` bytes.
fn decode_run_lengths(input: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut output = Vec::new();
    let mut position = 0;
    while let Some(&length) = input.get(position) {
        let length = usize::from(length);
        position += 1;
        if length < 128 {
            let end = (position + length + 1).min(input.len());
            output.extend_from_slice(&input[position..end]);
            position = end;
        } else if length > 128 {
            let Some(&byte) = input.get(position) else {
                break;
            };
            output.resize(output.len() + 257 - length, byte);
            position += 1;
        } else {
            break;
        }
        if output.len() > limit {
            return None;
        }
    }
    Some(output)
}

/// The data of a stream with its filters undone. lopdf has no decoder for
/// `ASCIIHexDecode` and `RunLengthDecode`, which are undone here, between
/// the filters it has one for.
pub(super) fn decoded_content(stream: &Stream, limit: usize) -> lopdf::Result<Vec<u8>> {
    let is_own = |filter: &[u8]| matches!(filter, b"ASCIIHexDecode" | b"RunLengthDecode");
    let filters = stream.filters().unwrap_or_default();
    if !filters.iter().any(|filter| is_own(filter)) {
        return stream.decompressed_content_with_limit(limit);
    }
    let parameters = [b"DecodeParms".as_slice(), b"DP"]
        .into_iter()
        .find_map(|key| stream.dict.get(key).ok());
    let mut content = stream.content.clone();
    let mut from = 0;
    while from < filters.len() {
        if is_own(filters[from]) {
            let decoded = if filters[from] == b"ASCIIHexDecode" {
                Some(decode_ascii_hex(&content)).filter(|content| content.len() <= limit)
            } else {
                decode_run_lengths(&content, limit)
            };
            content = decoded.ok_or(lopdf::DecompressError::MemoryLimitExceeded { limit })?;
            from += 1;
            continue;
        }
        let to = filters[from..]
            .iter()
            .position(|filter| is_own(filter))
            .map_or(filters.len(), |length| from + length);
        let mut part = Stream::new(lopdf::Dictionary::new(), content);
        part.dict.set(
            "Filter",
            filters[from..to]
                .iter()
                .map(|filter| Object::Name(filter.to_vec()))
                .collect::<Vec<_>>(),
        );
        match parameters {
            Some(Object::Array(values)) => {
                let values = values.get(from..to.min(values.len())).unwrap_or_default();
                part.dict.set("DecodeParms", values.to_vec());
            }
            Some(value) => part.dict.set("DecodeParms", value.clone()),
            None => {}
        }
        content = part.decompressed_content_with_limit(limit)?;
        from = to;
    }
    Ok(content)
}

/// Decodes a stream the same way `Document::get_page_content_with_limit`
/// does: on any decode error other than exceeding `remaining`, fall back to
/// the stream's raw (still-encoded) bytes -- still bounded by `remaining` --
/// rather than propagating the error. lopdf itself relies on this leniency
/// for content streams using a filter it has no decoder for at all (some
/// real-world files declare a filter like `JBIG2Decode` on what is, in
/// effect, throwaway/junk page content); losing that leniency here would
/// turn an already-tolerated oddity into a hard conversion failure.
fn decode_stream_leniently(
    stream: &Stream,
    remaining: usize,
    content_limit: usize,
) -> Result<Vec<u8>> {
    match decoded_content(stream, remaining) {
        Ok(data) => Ok(data),
        Err(lopdf::Error::Decompress(lopdf::DecompressError::MemoryLimitExceeded { .. })) => {
            Err(Error::LimitExceeded(format!(
                "PDF page content stream exceeds {content_limit} bytes"
            )))
        }
        Err(_) => {
            if stream.content.len() > remaining {
                return Err(Error::LimitExceeded(format!(
                    "PDF page content stream exceeds {content_limit} bytes"
                )));
            }
            Ok(stream.content.clone())
        }
    }
}

/// Like `Document::get_page_content_with_limit`, but also decodes content
/// streams filtered with `ASCIIHexDecode` or `RunLengthDecode`, which lopdf
/// would hand on still encoded, to be read as garbage operators.
pub(super) fn page_content_with_limit(
    document: &Document,
    page_id: ObjectId,
    content_limit: usize,
) -> Result<Vec<u8>> {
    let mut content = Vec::new();
    for object_id in document.get_page_contents(page_id) {
        let Ok(stream) = document.get_object(object_id).and_then(Object::as_stream) else {
            continue;
        };
        let remaining = content_limit.saturating_sub(content.len());
        let data = decode_stream_leniently(stream, remaining, content_limit)?;
        content.extend_from_slice(&data);
        content.push(b'\n');
    }
    Ok(content)
}

/// Content streams are parsed and drawn in pieces of about this many bytes,
/// so memory follows the piece rather than the whole stream: lopdf keeps
/// each parsed operator in roughly fifty times the bytes it took to write.
const CONTENT_CHUNK_BYTES: usize = 1 << 20;

/// Reads a content stream as a series of operator lists. Each list ends at a
/// top-level operator, and an inline image is always its own list, so no
/// operator, array, dictionary, string or image data is split.
pub(super) struct ContentChunks<'d> {
    pub(super) data: &'d [u8],
    position: usize,
    /// Start of the next inline image at or after `position`, once found.
    next_inline: Option<Option<usize>>,
    /// Where the list most recently returned began.
    pub(super) chunk_start: usize,
}

impl<'d> ContentChunks<'d> {
    pub(super) fn new(data: &'d [u8]) -> Self {
        Self {
            data,
            position: 0,
            next_inline: None,
            chunk_start: 0,
        }
    }

    pub(super) fn next_chunk(
        &mut self,
        content_limit: usize,
        page: &mut Page,
    ) -> Option<Result<Vec<Operation>>> {
        let data = self.data;
        if self.position >= data.len() {
            return None;
        }
        self.chunk_start = self.position;
        let next_inline = match self.next_inline {
            Some(found) if found.is_none_or(|start| start >= self.position) => found,
            _ => {
                let found = find_pdf_syntax_token(data, self.position, b"BI");
                self.next_inline = Some(found);
                found
            }
        };
        let segment_end = next_inline.unwrap_or(data.len());
        if self.position < segment_end {
            let target = self.position.saturating_add(CONTENT_CHUNK_BYTES);
            let end = if target >= segment_end {
                segment_end
            } else {
                content_split_point(data, self.position, target, segment_end)
            };
            let chunk = &data[self.position..end];
            self.position = end;
            return Some(decode_pdf_content(chunk).map(|content| content.operations));
        }
        let inline_start = self.position;
        self.next_inline = None;
        let dictionary_start = inline_start + 2;
        let Some(id_position) = find_pdf_syntax_token(data, dictionary_start, b"ID") else {
            return Some(Err(Error::InvalidInput(
                "PDF inline image has no ID delimiter".into(),
            )));
        };
        let spec = InlineImageSpec::parse(&data[dictionary_start..id_position]);
        let data_start = skip_inline_separator(data, id_position + 2);
        let mut decoded = None::<(Stream, usize)>;
        // An unfiltered inline image's byte length is fully determined by
        // its own dictionary (row-padded, like any other raster image), so
        // this checks that exact position before falling back to a generic
        // scan for "EI". The PDF spec recommends, but does not require, a
        // white-space byte between the last data byte and EI; real-world
        // encoders sometimes omit it, which defeats the scan below whenever
        // that last data byte does not itself happen to be a PDF delimiter
        // (pdf.js's own bug1513120_reduced.pdf and issue10388_reduced.pdf
        // both ship 1-bit image masks built exactly this way).
        if spec.filter.is_none()
            && let Some(length) = spec.unfiltered_byte_length()
        {
            let candidate_end = data_start.saturating_add(length);
            if candidate_end <= data.len() {
                let after_data = skip_inline_separator(data, candidate_end);
                if data.get(after_data..after_data + 2) == Some(b"EI")
                    && data
                        .get(after_data + 2)
                        .is_none_or(|byte| is_pdf_delimiter(*byte))
                {
                    decoded = spec
                        .decode(&data[data_start..candidate_end], content_limit)
                        .map(|stream| (stream, after_data + 2));
                }
            }
        }
        if decoded.is_none() {
            let mut search_position = data_start;
            while let Some(ei_position) = find_pdf_token(data, search_position, b"EI") {
                let raw_end = trim_inline_data_end(data, data_start, ei_position);
                if let Some(stream) = spec.decode(&data[data_start..raw_end], content_limit) {
                    decoded = Some((stream, ei_position + 2));
                    break;
                }
                search_position = ei_position + 2;
            }
        }
        if let Some((stream, next_position)) = decoded {
            self.position = next_position;
            Some(Ok(vec![Operation::new("BI", vec![Object::Stream(stream)])]))
        } else if let Some(ei_position) = find_pdf_token(data, data_start, b"EI") {
            page.warn(format!(
                "PDF inline image filter {} could not be recovered",
                spec.filter.as_deref().unwrap_or("unfiltered")
            ));
            self.position = ei_position + 2;
            Some(Ok(Vec::new()))
        } else {
            Some(Err(Error::InvalidInput(
                "PDF inline image has no EI delimiter".into(),
            )))
        }
    }
}

/// The end of the first top-level operator at or after `target`, or `end`
/// if there is none. Strings, comments, arrays and dictionaries are skipped
/// whole, so the split never falls inside one.
fn content_split_point(data: &[u8], start: usize, target: usize, end: usize) -> usize {
    let mut position = start;
    let mut literal_depth = 0usize;
    let mut container_depth = 0usize;
    while position < end {
        let byte = data[position];
        if literal_depth > 0 {
            match byte {
                b'\\' => position += 1,
                b'(' => literal_depth += 1,
                b')' => literal_depth -= 1,
                _ => {}
            }
            position += 1;
            continue;
        }
        match byte {
            b'%' => {
                while position < end && !matches!(data[position], b'\r' | b'\n') {
                    position += 1;
                }
            }
            b'(' => {
                literal_depth = 1;
                position += 1;
            }
            b'<' if data.get(position + 1) == Some(&b'<') => {
                container_depth += 1;
                position += 2;
            }
            b'>' if data.get(position + 1) == Some(&b'>') => {
                container_depth = container_depth.saturating_sub(1);
                position += 2;
            }
            b'<' => {
                while position < end && data[position] != b'>' {
                    position += 1;
                }
                position += 1;
            }
            b'[' => {
                container_depth += 1;
                position += 1;
            }
            b']' => {
                container_depth = container_depth.saturating_sub(1);
                position += 1;
            }
            byte if byte.is_ascii_whitespace() || is_pdf_delimiter(byte) => position += 1,
            _ => {
                let token_start = position;
                while position < end && !is_pdf_delimiter(data[position]) {
                    position += 1;
                }
                let token = &data[token_start..position];
                let operator = (token[0].is_ascii_alphabetic() || matches!(token[0], b'\'' | b'"'))
                    && !matches!(token, b"true" | b"false" | b"null");
                if operator && container_depth == 0 && position >= target {
                    return position;
                }
            }
        }
    }
    end
}

fn decode_pdf_content(data: &[u8]) -> Result<Content> {
    let mut content = Content::decode(&strip_pdf_content_comments(data))?;
    for operation in &mut content.operations {
        if operation.operator == TYPE3_D0_PLACEHOLDER {
            operation.operator = "d0".into();
        } else if operation.operator == TYPE3_D1_PLACEHOLDER {
            operation.operator = "d1".into();
        }
    }
    Ok(content)
}

/// Removes `%...` PDF comments (up to but excluding the next CR or LF)
/// from a content stream, leaving literal strings `(...)` and hex strings
/// `<...>` untouched even if a `%` happens to appear inside one -- there
/// it is just a character, not a comment marker. `<<`, a dictionary
/// delimiter rather than a hex string's `<`, is recognized and copied
/// through without entering hex-string state.
fn strip_pdf_content_comments(data: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(data.len());
    let mut position = 0;
    let mut literal_depth = 0usize;
    let mut in_hex_string = false;
    while position < data.len() {
        let byte = data[position];
        if in_hex_string {
            output.push(byte);
            in_hex_string = byte != b'>';
            position += 1;
            continue;
        }
        if literal_depth > 0 {
            if byte == b'\\' && position + 1 < data.len() {
                output.push(byte);
                output.push(data[position + 1]);
                position += 2;
                continue;
            }
            output.push(byte);
            match byte {
                b'(' => literal_depth += 1,
                b')' => literal_depth -= 1,
                _ => {}
            }
            position += 1;
            continue;
        }
        match byte {
            b'(' => {
                literal_depth = 1;
                output.push(byte);
                position += 1;
            }
            b'<' if data.get(position + 1) == Some(&b'<') => {
                output.push(byte);
                output.push(data[position + 1]);
                position += 2;
            }
            b'<' => {
                in_hex_string = true;
                output.push(byte);
                position += 1;
            }
            b'%' => {
                while position < data.len() && !matches!(data[position], b'\r' | b'\n') {
                    position += 1;
                }
            }
            b'd' if matches!(data.get(position + 1), Some(b'0' | b'1'))
                && data
                    .get(position + 2)
                    .is_none_or(|next| is_pdf_delimiter(*next))
                && output
                    .last()
                    .is_none_or(|previous| is_pdf_delimiter(*previous) && *previous != b'/') =>
            {
                output.extend_from_slice(if data[position + 1] == b'0' {
                    TYPE3_D0_PLACEHOLDER.as_bytes()
                } else {
                    TYPE3_D1_PLACEHOLDER.as_bytes()
                });
                position += 2;
            }
            _ => {
                output.push(byte);
                position += 1;
            }
        }
    }
    output
}

/// lopdf's content parser reads an operator as letters only, so the Type3
/// glyph-metric operators `d0` and `d1` came out as the dash operator `d`
/// followed by a stray `0` or `1` operand on the *next* operator: a
/// CharProc's `d1 0 0 450 450 re` drew a rectangle from `1 0 0 450`, and
/// `d0 1 0 0 rg` set the colour to `0 1 0`. Matplotlib writes its Type3
/// fonts exactly this way. [`strip_pdf_content_comments`] writes these
/// letter-only names in their place and [`decode_pdf_content`] restores
/// the real operator names.
const TYPE3_D0_PLACEHOLDER: &str = "DocsvgGlyphWidthZero";

const TYPE3_D1_PLACEHOLDER: &str = "DocsvgGlyphWidthOne";

fn find_pdf_syntax_token(data: &[u8], start: usize, token: &[u8]) -> Option<usize> {
    let mut position = start;
    let mut literal_depth = 0usize;
    let mut escaped = false;
    let mut hex_string = false;
    let mut comment = false;
    while position < data.len() {
        let byte = data[position];
        if comment {
            if matches!(byte, b'\r' | b'\n') {
                comment = false;
            }
            position += 1;
            continue;
        }
        if literal_depth > 0 {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'(' {
                literal_depth += 1;
            } else if byte == b')' {
                literal_depth -= 1;
            }
            position += 1;
            continue;
        }
        if hex_string {
            if byte == b'>' {
                hex_string = false;
            }
            position += 1;
            continue;
        }
        match byte {
            b'%' => {
                comment = true;
                position += 1;
                continue;
            }
            b'(' => {
                literal_depth = 1;
                position += 1;
                continue;
            }
            b'<' if data.get(position + 1) != Some(&b'<') => {
                hex_string = true;
                position += 1;
                continue;
            }
            _ => {}
        }
        if data.get(position..position + token.len()) == Some(token) {
            let before = position
                .checked_sub(1)
                .and_then(|index| data.get(index))
                .is_none_or(|byte| is_pdf_delimiter(*byte));
            let after = data
                .get(position + token.len())
                .is_none_or(|byte| is_pdf_delimiter(*byte));
            if before && after {
                return Some(position);
            }
        }
        position += 1;
    }
    None
}

fn find_pdf_token(data: &[u8], start: usize, token: &[u8]) -> Option<usize> {
    let mut search = start;
    while search + token.len() <= data.len() {
        let offset = data
            .get(search..)?
            .windows(token.len())
            .position(|window| window == token)?;
        let position = search + offset;
        let delimited = {
            let before = position
                .checked_sub(1)
                .and_then(|index| data.get(index))
                .is_none_or(|byte| is_pdf_delimiter(*byte));
            let after = data
                .get(position + token.len())
                .is_none_or(|byte| is_pdf_delimiter(*byte));
            before && after
        };
        if delimited {
            return Some(position);
        }
        search = position + 1;
    }
    None
}

pub(super) fn is_pdf_delimiter(byte: u8) -> bool {
    byte.is_ascii_whitespace() || matches!(byte, b'[' | b']' | b'<' | b'>' | b'(' | b')' | b'/')
}

#[cfg(test)]
mod tests {
    use lopdf::dictionary;

    use super::*;

    #[test]
    fn run_lengths_are_undone_alone_and_among_other_filters() {
        let encoded = [2, b'a', b'b', b'c', 254, b'x', 128, b'?'];
        assert_eq!(decode_run_lengths(&encoded, 100).unwrap(), b"abcxxx");
        // Data that is cut short gives what is there.
        assert_eq!(decode_run_lengths(&[4, b'a', b'b'], 100).unwrap(), b"ab");
        assert!(decode_run_lengths(&[129, b'x'], 100).is_none());

        let hex = encoded.map(|byte| format!("{byte:02x}")).concat();
        let stream = Stream::new(
            dictionary! {
                "Filter" => vec![
                    Object::Name(b"ASCIIHexDecode".to_vec()),
                    Object::Name(b"RunLengthDecode".to_vec()),
                ],
            },
            hex.into_bytes(),
        );
        assert_eq!(decoded_content(&stream, 100).unwrap(), b"abcxxx");
        assert!(decoded_content(&stream, 5).is_err());
    }
}
