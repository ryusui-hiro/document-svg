//! Page content streams before interpretation: decoding leniently within the
//! page budget, cutting a long stream into chunks at operator boundaries, and
//! finding PDF tokens outside strings and comments.

use lopdf::content::Operation;
use lopdf::{Document, Object, ObjectId, Stream};

use super::codec::{InlineImageSpec, skip_inline_separator, trim_inline_data_end};
pub(super) use super::filters::decoded_content;
use crate::error::{Error, Result};
use crate::ir::Page;

/// The data of a content stream. A stream whose filter nobody knows is read
/// as it stands -- still within `remaining` -- rather than failing the page:
/// some real files declare a filter like `JBIG2Decode` on what is, in
/// effect, throwaway content.
fn decode_stream_leniently(
    stream: &Stream,
    remaining: usize,
    content_limit: usize,
) -> Result<Vec<u8>> {
    let too_long = || {
        Error::LimitExceeded(format!(
            "PDF page content stream exceeds {content_limit} bytes"
        ))
    };
    match decoded_content(stream, remaining) {
        Ok(data) => Ok(data),
        Err(Error::LimitExceeded(_)) => Err(too_long()),
        Err(_) if stream.content.len() > remaining => Err(too_long()),
        Err(_) => Ok(stream.content.clone()),
    }
}

/// The content of a page: its streams one after the other, as if they were
/// one (ISO 32000-1 7.8.2).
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
        content.extend_from_slice(&decode_stream_leniently(stream, remaining, content_limit)?);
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
            let (operations, too_deep) = super::syntax::operations(chunk);
            if too_deep {
                page.warn(format!(
                    "PDF content nests lists more than {} deep; the deeper ones could not be read",
                    super::syntax::MAX_DEPTH
                ));
            }
            return Some(Ok(operations));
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
