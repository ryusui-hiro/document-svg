//! Image data on its way to a picture: inline images (`BI` ... `ID` ... `EI`)
//! and their abbreviated dictionaries, CCITT fax data and the repair of
//! damaged Group 3 rows, JBIG2, JPEG content, colour-key masks and soft
//! masks with their transfer functions.

use crate::pdf::content::decoded_content;
use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, Stream};

use super::color::pdf_color_component_count;
use super::function::evaluate_pdf_function;
use super::image::{cmyk_samples_to_rgb, decode_predicted_content};
#[cfg(not(target_arch = "wasm32"))]
use super::jpx::decode_jpx;
use super::{decode_ascii_hex, is_pdf_delimiter, numbers};
use crate::error::{Error, Result};
use crate::ir::Matrix;

pub(super) fn skip_inline_separator(data: &[u8], mut position: usize) -> usize {
    if data.get(position..position + 2) == Some(b"\r\n") {
        return position + 2;
    }
    if data
        .get(position)
        .is_some_and(|byte| byte.is_ascii_whitespace())
    {
        position += 1;
    }
    position
}

pub(super) fn trim_inline_data_end(data: &[u8], start: usize, mut end: usize) -> usize {
    if end > start && data[end - 1] == b'\n' {
        end -= 1;
        if end > start && data[end - 1] == b'\r' {
            end -= 1;
        }
    } else if end > start && data[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    end
}

#[derive(Default)]
pub(super) struct InlineImageSpec {
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) bits: usize,
    pub(super) color_space: String,
    pub(super) filter: Option<String>,
    pub(super) k: i64,
    pub(super) columns: usize,
    pub(super) rows: usize,
    pub(super) end_of_block: bool,
    pub(super) end_of_line: bool,
    pub(super) byte_aligned: bool,
    pub(super) black_is_one: bool,
    pub(super) damaged_rows_before_error: usize,
    pub(super) interpolate: bool,
    pub(super) image_mask: bool,
    /// Every filter in application order, abbreviations expanded.
    pub(super) filters: Vec<String>,
    /// The inline dictionary itself with long key and value names, for
    /// what the fields above do not carry: `/Decode`, `/DecodeParms` and a
    /// colour space given as an array or a resource name.
    pub(super) dictionary: Dictionary,
}

/// Parses the key/value pairs between `BI` and `ID` with lopdf's own object
/// parser, so arrays (`/F [/AHx /Fl]`, `/D [1 0]`, `/CS [/I /RGB 1 <...>]`)
/// and nested dictionaries (`/DP << ... >>`) come out whole.
fn parse_inline_image_dictionary(data: &[u8]) -> Dictionary {
    let mut wrapped = Vec::with_capacity(data.len() + 32);
    wrapped.extend_from_slice(b"<< ");
    wrapped.extend_from_slice(data);
    wrapped.extend_from_slice(b" >> DocsvgInlineImage");
    Content::decode(&wrapped)
        .ok()
        .and_then(|content| content.operations.into_iter().next())
        .and_then(|operation| operation.operands.into_iter().next())
        .and_then(|operand| operand.as_dict().ok().cloned())
        .map(expand_inline_image_dictionary)
        .unwrap_or_default()
}

/// PDF32000 Table 91 and 92: the abbreviated keys, colour-space and filter
/// names an inline image may use, written out in full.
fn expand_inline_image_dictionary(mut dictionary: Dictionary) -> Dictionary {
    let keys: [(&[u8], &[u8]); 10] = [
        (b"W", b"Width"),
        (b"H", b"Height"),
        (b"BPC", b"BitsPerComponent"),
        (b"CS", b"ColorSpace"),
        (b"D", b"Decode"),
        (b"DP", b"DecodeParms"),
        (b"F", b"Filter"),
        (b"I", b"Interpolate"),
        (b"IM", b"ImageMask"),
        (b"L", b"Length"),
    ];
    for (short, long) in keys {
        if let Some(value) = dictionary.remove(short)
            && !dictionary.has(long)
        {
            dictionary.set(long, value);
        }
    }
    let expand_color_space = |name: &[u8]| -> Vec<u8> {
        match name {
            b"G" => b"DeviceGray".to_vec(),
            b"RGB" => b"DeviceRGB".to_vec(),
            b"CMYK" => b"DeviceCMYK".to_vec(),
            b"I" => b"Indexed".to_vec(),
            _ => name.to_vec(),
        }
    };
    match dictionary.get_mut(b"ColorSpace") {
        Ok(Object::Name(name)) => *name = expand_color_space(name),
        Ok(Object::Array(values)) => {
            for value in values.iter_mut().take(2) {
                if let Object::Name(name) = value {
                    *name = expand_color_space(name);
                }
            }
        }
        _ => {}
    }
    let expand_filter = |name: &[u8]| -> Vec<u8> {
        match name {
            b"AHx" => b"ASCIIHexDecode".to_vec(),
            b"A85" => b"ASCII85Decode".to_vec(),
            b"LZW" => b"LZWDecode".to_vec(),
            b"Fl" => b"FlateDecode".to_vec(),
            b"RL" => b"RunLengthDecode".to_vec(),
            b"CCF" => b"CCITTFaxDecode".to_vec(),
            b"DCT" => b"DCTDecode".to_vec(),
            _ => name.to_vec(),
        }
    };
    match dictionary.get_mut(b"Filter") {
        Ok(Object::Name(name)) => *name = expand_filter(name),
        Ok(Object::Array(values)) => {
            for value in values.iter_mut() {
                if let Object::Name(name) = value {
                    *name = expand_filter(name);
                }
            }
        }
        _ => {}
    }
    dictionary
}

impl InlineImageSpec {
    pub(super) fn parse(data: &[u8]) -> Self {
        let tokens = inline_dictionary_tokens(data);
        let value = |names: &[&str]| {
            tokens.iter().enumerate().find_map(|(index, token)| {
                names
                    .contains(&token.as_str())
                    .then(|| tokens.get(index + 1).cloned())
                    .flatten()
            })
        };
        let integer = |names: &[&str], default: i64| {
            value(names)
                .and_then(|value| value.parse().ok())
                .unwrap_or(default)
        };
        let boolean =
            |names: &[&str], default: bool| value(names).map_or(default, |value| value == "true");
        let width = integer(&["/W", "/Width"], 0).max(0) as usize;
        let height = integer(&["/H", "/Height"], 0).max(0) as usize;
        let dictionary = parse_inline_image_dictionary(data);
        let filters = match dictionary.get(b"Filter") {
            Ok(Object::Name(name)) => vec![String::from_utf8_lossy(name).into_owned()],
            Ok(Object::Array(values)) => values
                .iter()
                .filter_map(|value| value.as_name().ok())
                .map(|name| String::from_utf8_lossy(name).into_owned())
                .collect(),
            _ => Vec::new(),
        };
        let image_mask = boolean(&["/IM", "/ImageMask"], false);
        Self {
            width,
            height,
            // PDF32000 Table 89: an image mask is always one bit per sample,
            // and /BPC is optional for one. Assuming 8 made the exact-length
            // check miss its EI and swallow the next inline image whole.
            bits: if image_mask {
                1
            } else {
                integer(&["/BPC", "/BitsPerComponent"], 8).max(1) as usize
            },
            color_space: value(&["/CS", "/ColorSpace"]).unwrap_or_else(|| "/G".into()),
            filter: (!filters.is_empty()).then(|| format!("/{}", filters.join(" /"))),
            k: integer(&["/K"], 0),
            columns: integer(&["/Columns"], width as i64).max(0) as usize,
            rows: integer(&["/Rows"], height as i64).max(0) as usize,
            end_of_block: boolean(&["/EndOfBlock"], true),
            end_of_line: boolean(&["/EndOfLine"], false),
            byte_aligned: boolean(&["/EncodedByteAlign"], false),
            black_is_one: boolean(&["/BlackIs1"], false),
            damaged_rows_before_error: integer(&["/DamagedRowsBeforeError"], 0).max(0) as usize,
            interpolate: boolean(&["/I", "/Interpolate"], false),
            image_mask,
            filters,
            dictionary,
        }
    }

    fn components(&self) -> usize {
        if self.image_mask {
            return 1;
        }
        match self.color_space.as_str() {
            "/RGB" | "/DeviceRGB" => 3,
            "/CMYK" | "/DeviceCMYK" => 4,
            _ => 1,
        }
    }

    /// Whether [`Self::components`] is known from the dictionary alone: a
    /// colour space named in the page resources could have any number.
    fn components_known(&self) -> bool {
        self.image_mask
            || matches!(
                self.color_space.as_str(),
                "/G" | "/DeviceGray" | "/RGB" | "/DeviceRGB" | "/CMYK" | "/DeviceCMYK" | "["
            )
    }

    /// The exact byte length of an *unfiltered* inline image's own raw data,
    /// row-padded like any other raster image, or `None` if the width or
    /// height is not yet known. Filtered data has no such fixed length here
    /// (its compressed size does not follow from the pixel dimensions).
    pub(super) fn unfiltered_byte_length(&self) -> Option<usize> {
        if self.width == 0 || self.height == 0 || !self.components_known() {
            return None;
        }
        let row_bytes = self
            .width
            .saturating_mul(self.components())
            .saturating_mul(self.bits)
            .div_ceil(8);
        Some(row_bytes.saturating_mul(self.height))
    }

    pub(super) fn decode(&self, raw: &[u8], content_limit: usize) -> Option<Stream> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        // Apply the filters in order. CCITT and DCT data must come last:
        // CCITT is decoded here, and DCT is left for the image decoder.
        let mut pixels = raw.to_vec();
        let mut ccitt = false;
        let mut dct = false;
        let parameters = self.dictionary.get(b"DecodeParms").ok();
        for (index, filter) in self.filters.iter().enumerate() {
            let last = index + 1 == self.filters.len();
            let filter_parameters = match parameters {
                Some(Object::Array(values)) => values.get(index).cloned(),
                Some(value) if self.filters.len() == 1 => Some(value.clone()),
                _ => None,
            };
            match filter.as_str() {
                "CCITTFaxDecode" if last => {
                    pixels = self.decode_ccitt(&pixels)?;
                    ccitt = true;
                }
                "DCTDecode" if last => dct = true,
                "ASCIIHexDecode" => pixels = decode_ascii_hex(&pixels),
                "LZWDecode" | "FlateDecode" | "RunLengthDecode" | "ASCII85Decode" => {
                    let mut dictionary = Dictionary::new();
                    dictionary.set("Filter", Object::Name(filter.as_bytes().to_vec()));
                    if let Some(Object::Dictionary(filter_parameters)) = filter_parameters {
                        dictionary.set("DecodeParms", Object::Dictionary(filter_parameters));
                    }
                    pixels = Stream::new(dictionary, pixels)
                        .decompressed_content_with_limit(content_limit)
                        .ok()?;
                }
                _ => return None,
            }
            if pixels.len() > content_limit {
                return None;
            }
        }
        let components = self.components();
        let expected = self
            .width
            .saturating_mul(self.height)
            .saturating_mul(components)
            .saturating_mul(self.bits)
            .div_ceil(8);
        if !dct && self.components_known() && pixels.len() < expected {
            return None;
        }
        let mut dictionary = Dictionary::new();
        dictionary.set("Subtype", Object::Name(b"Image".to_vec()));
        dictionary.set("Width", self.width as i64);
        dictionary.set("Height", self.height as i64);
        dictionary.set("BitsPerComponent", if ccitt { 8 } else { self.bits as i64 });
        if !self.image_mask {
            dictionary.set(
                "ColorSpace",
                self.dictionary
                    .get(b"ColorSpace")
                    .ok()
                    .cloned()
                    .unwrap_or_else(|| Object::Name(b"DeviceGray".to_vec())),
            );
        }
        if let Ok(decode) = self.dictionary.get(b"Decode") {
            dictionary.set("Decode", decode.clone());
        }
        if dct {
            dictionary.set("Filter", Object::Name(b"DCTDecode".to_vec()));
        }
        dictionary.set("Interpolate", self.interpolate);
        if self.image_mask {
            dictionary.set("ImageMask", true);
        }
        Some(Stream::new(dictionary, pixels))
    }

    pub(super) fn decode_ccitt(&self, raw: &[u8]) -> Option<Vec<u8>> {
        let mode = if self.k < 0 {
            hayro_ccitt::EncodingMode::Group4
        } else if self.k == 0 {
            hayro_ccitt::EncodingMode::Group3_1D
        } else {
            hayro_ccitt::EncodingMode::Group3_2D { k: self.k as u32 }
        };
        let settings = hayro_ccitt::DecodeSettings {
            columns: self.columns.max(self.width) as u32,
            rows: self.rows.max(self.height) as u32,
            end_of_block: self.end_of_block,
            end_of_line: self.end_of_line,
            rows_are_byte_aligned: self.byte_aligned,
            encoding: mode,
            invert_black: self.black_is_one,
        };
        let mut decoder = GrayCcittDecoder::default();
        let mut context = hayro_ccitt::DecoderContext::new(settings);
        let required = self.width.saturating_mul(self.height);
        if hayro_ccitt::decode(raw, &mut decoder, &mut context).is_ok()
            && decoder.pixels.len() >= required
        {
            decoder.pixels.truncate(required);
            return Some(decoder.pixels);
        }
        if self.damaged_rows_before_error == 0
            || !self.end_of_line
            || self.k <= 0
            || self.byte_aligned
        {
            return None;
        }
        let reference_row = decoder
            .rows
            .checked_sub(1)
            .and_then(|row| {
                let start = row.checked_mul(self.width)?;
                decoder.pixels.get(start..start.checked_add(self.width)?)
            })
            .map(<[u8]>::to_vec);
        repair_group3_2d_damaged_row(
            raw,
            settings,
            required,
            decoder.rows,
            reference_row.as_deref(),
        )
    }
}

pub(super) fn ccitt_spec_from_stream(
    stream: &Stream,
    width: usize,
    height: usize,
) -> InlineImageSpec {
    let parameters = stream
        .dict
        .get(b"DecodeParms")
        .or_else(|_| stream.dict.get(b"DP"))
        .ok()
        .and_then(|value| match value {
            Object::Dictionary(dictionary) => Some(dictionary),
            Object::Array(values) => values.first().and_then(|value| value.as_dict().ok()),
            _ => None,
        });
    let integer = |name: &[u8], default: i64| {
        parameters
            .and_then(|dictionary| dictionary.get(name).and_then(Object::as_i64).ok())
            .unwrap_or(default)
    };
    let boolean = |name: &[u8], default: bool| {
        parameters
            .and_then(|dictionary| dictionary.get(name).and_then(Object::as_bool).ok())
            .unwrap_or(default)
    };
    InlineImageSpec {
        width,
        height,
        bits: 8,
        color_space: "/G".into(),
        filter: Some("/CCITTFaxDecode".into()),
        k: integer(b"K", 0),
        columns: integer(b"Columns", width as i64).max(1) as usize,
        rows: integer(b"Rows", height as i64).max(1) as usize,
        end_of_block: boolean(b"EndOfBlock", true),
        end_of_line: boolean(b"EndOfLine", false),
        byte_aligned: boolean(b"EncodedByteAlign", false),
        black_is_one: boolean(b"BlackIs1", false),
        damaged_rows_before_error: integer(b"DamagedRowsBeforeError", 0).max(0) as usize,
        interpolate: stream
            .dict
            .get(b"Interpolate")
            .and_then(Object::as_bool)
            .unwrap_or(false),
        image_mask: false,
        filters: vec!["CCITTFaxDecode".into()],
        dictionary: Dictionary::new(),
    }
}

fn repair_group3_2d_damaged_row(
    raw: &[u8],
    settings: hayro_ccitt::DecodeSettings,
    required_pixels: usize,
    failing_row: usize,
    reference_row: Option<&[u8]>,
) -> Option<Vec<u8>> {
    let bit_length = raw.len().checked_mul(8)?;
    let mut eol_positions = Vec::new();
    for position in 0..bit_length.saturating_sub(11) {
        if (0..11).all(|offset| packed_bit(raw, position + offset) == 0)
            && packed_bit(raw, position + 11) == 1
        {
            eol_positions.push(position);
            if eol_positions.len() > settings.rows as usize + 6 {
                break;
            }
        }
    }
    let row_count = settings.rows as usize;
    let mut candidates = vec![failing_row];
    if failing_row > 0 {
        candidates.push(failing_row - 1);
    }
    if failing_row + 1 < row_count {
        candidates.push(failing_row + 1);
    }
    for candidate in candidates {
        let Some(&start) = eol_positions.get(candidate) else {
            continue;
        };
        let Some(&end) = eol_positions.get(candidate + 1) else {
            continue;
        };
        if candidate == failing_row
            && let Some(reference_row) = reference_row
        {
            let mut repaired = Vec::with_capacity(raw.len());
            let mut repaired_bits = 0usize;
            append_packed_bits(raw, 0, start, &mut repaired, &mut repaired_bits);
            for _ in 0..11 {
                push_packed_bit(&mut repaired, &mut repaired_bits, 0);
            }
            push_packed_bit(&mut repaired, &mut repaired_bits, 1);
            push_packed_bit(&mut repaired, &mut repaired_bits, 0);
            let black_runs = reference_row
                .iter()
                .enumerate()
                .filter(|(index, pixel)| {
                    **pixel == 0 && (*index == 0 || reference_row[*index - 1] != 0)
                })
                .count();
            if black_runs == 0 {
                push_packed_bit(&mut repaired, &mut repaired_bits, 1);
            } else {
                for _ in 0..black_runs {
                    for bit in [0, 0, 0, 1] {
                        push_packed_bit(&mut repaired, &mut repaired_bits, bit);
                    }
                }
            }
            append_packed_bits(raw, end, bit_length, &mut repaired, &mut repaired_bits);
            if let Some(pixels) = decode_repaired_ccitt(&repaired, settings, required_pixels) {
                return Some(pixels);
            }
        }
        let mut replacements = Vec::new();
        if candidate > 0 {
            replacements.push((eol_positions[candidate - 1], start));
        }
        if let Some(&next_end) = eol_positions.get(candidate + 2) {
            replacements.push((end, next_end));
        }
        for (replacement_start, replacement_end) in replacements {
            let mut repaired = Vec::with_capacity(raw.len());
            let mut repaired_bits = 0usize;
            append_packed_bits(raw, 0, start, &mut repaired, &mut repaired_bits);
            append_packed_bits(
                raw,
                replacement_start,
                replacement_end,
                &mut repaired,
                &mut repaired_bits,
            );
            append_packed_bits(raw, end, bit_length, &mut repaired, &mut repaired_bits);
            if let Some(pixels) = decode_repaired_ccitt(&repaired, settings, required_pixels) {
                return Some(pixels);
            }
        }
        let mut repaired = Vec::with_capacity(raw.len());
        let mut repaired_bits = 0usize;
        append_packed_bits(raw, 0, start, &mut repaired, &mut repaired_bits);
        for _ in 0..11 {
            push_packed_bit(&mut repaired, &mut repaired_bits, 0);
        }
        push_packed_bit(&mut repaired, &mut repaired_bits, 1);
        push_packed_bit(&mut repaired, &mut repaired_bits, 0);
        push_packed_bit(&mut repaired, &mut repaired_bits, 1);
        append_packed_bits(raw, end, bit_length, &mut repaired, &mut repaired_bits);
        if let Some(pixels) = decode_repaired_ccitt(&repaired, settings, required_pixels) {
            return Some(pixels);
        }
    }
    None
}

fn decode_repaired_ccitt(
    data: &[u8],
    settings: hayro_ccitt::DecodeSettings,
    required_pixels: usize,
) -> Option<Vec<u8>> {
    let mut decoder = GrayCcittDecoder::default();
    let mut context = hayro_ccitt::DecoderContext::new(settings);
    hayro_ccitt::decode(data, &mut decoder, &mut context).ok()?;
    if decoder.pixels.len() < required_pixels {
        return None;
    }
    decoder.pixels.truncate(required_pixels);
    Some(decoder.pixels)
}

fn packed_bit(data: &[u8], position: usize) -> u8 {
    (data[position / 8] >> (7 - position % 8)) & 1
}

fn append_packed_bits(
    source: &[u8],
    start: usize,
    end: usize,
    output: &mut Vec<u8>,
    output_bits: &mut usize,
) {
    for position in start..end {
        push_packed_bit(output, output_bits, packed_bit(source, position));
    }
}

fn push_packed_bit(output: &mut Vec<u8>, bit_length: &mut usize, bit: u8) {
    if bit_length.is_multiple_of(8) {
        output.push(0);
    }
    if bit != 0 {
        let index = output.len() - 1;
        output[index] |= 1 << (7 - *bit_length % 8);
    }
    *bit_length += 1;
}

fn inline_dictionary_tokens(data: &[u8]) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut position = 0usize;
    while position < data.len() {
        while data
            .get(position)
            .is_some_and(|byte| byte.is_ascii_whitespace())
        {
            position += 1;
        }
        if position >= data.len() {
            break;
        }
        let start = position;
        if data[position] == b'/' {
            position += 1;
            while position < data.len() && !is_pdf_delimiter(data[position]) {
                position += 1;
            }
            tokens.push(String::from_utf8_lossy(&data[start..position]).into_owned());
        } else if position + 1 < data.len()
            && matches!(&data[position..position + 2], b"<<" | b">>")
        {
            position += 2;
            tokens.push(String::from_utf8_lossy(&data[start..position]).into_owned());
        } else {
            while position < data.len() && !is_pdf_delimiter(data[position]) {
                position += 1;
            }
            if position == start {
                position += 1;
            }
            tokens.push(String::from_utf8_lossy(&data[start..position]).into_owned());
        }
    }
    tokens
}

#[derive(Default)]
struct GrayCcittDecoder {
    pixels: Vec<u8>,
    rows: usize,
}

impl hayro_ccitt::Decoder for GrayCcittDecoder {
    fn push_pixel(&mut self, white: bool) {
        self.pixels.push(if white { 255 } else { 0 });
    }

    fn push_pixel_chunk(&mut self, white: bool, chunk_count: u32) {
        self.pixels.extend(std::iter::repeat_n(
            if white { 255 } else { 0 },
            chunk_count as usize * 8,
        ));
    }

    fn next_line(&mut self) {
        self.rows += 1;
    }
}

/// Collects a decoded JBIG2 bitmap as 8-bit gray samples. PDF32000 7.4.7:
/// a decoded JBIG2 `1` (black) is the image sample `0`.
#[derive(Default)]
struct GrayJbig2Decoder {
    pixels: Vec<u8>,
}

impl hayro_jbig2::Decoder for GrayJbig2Decoder {
    fn push_pixel(&mut self, black: bool) {
        self.pixels.push(if black { 0 } else { 255 });
    }

    fn push_pixel_chunk(&mut self, black: bool, chunk_count: u32) {
        self.pixels.extend(std::iter::repeat_n(
            if black { 0 } else { 255 },
            chunk_count as usize * 8,
        ));
    }

    fn next_line(&mut self) {}
}

/// The `/DecodeParms` entry that belongs to `filter` in a stream whose
/// `/Filter` may be one name or an array of them.
fn stream_filter_parameters<'a>(
    document: &'a Document,
    stream: &'a Stream,
    filter: &[u8],
) -> Option<&'a Dictionary> {
    let parameters = stream.dict.get_deref(b"DecodeParms", document).ok()?;
    match parameters {
        Object::Dictionary(dictionary) => Some(dictionary),
        Object::Array(entries) => {
            let index = stream
                .filters()
                .ok()?
                .iter()
                .position(|name| *name == filter)?;
            document
                .dereference(entries.get(index)?)
                .ok()?
                .1
                .as_dict()
                .ok()
        }
        _ => None,
    }
}

/// Decodes a `JBIG2Decode` image (embedded organisation, PDF32000 7.4.7)
/// to one 8-bit gray sample per pixel, `width` x `height`. The page
/// bitmap the stream declares is checked against `content_limit` before
/// anything is allocated for it, and it is cropped or padded with white to
/// the image dictionary's own size.
pub(super) fn decode_jbig2_image(
    document: &Document,
    stream: &Stream,
    width: usize,
    height: usize,
    content_limit: usize,
) -> Option<Vec<u8>> {
    let data = image_codec_content(stream, content_limit).ok()?;
    let globals = stream_filter_parameters(document, stream, b"JBIG2Decode")
        .and_then(|parameters| parameters.get_deref(b"JBIG2Globals", document).ok())
        .and_then(|object| object.as_stream().ok())
        .and_then(|globals| decoded_content(globals, content_limit).ok());
    let image = hayro_jbig2::Image::new_embedded(&data, globals.as_deref()).ok()?;
    let (page_width, page_height) = (image.width() as usize, image.height() as usize);
    // hayro-jbig2 keeps the page as a packed bitmap and emits one byte per
    // pixel here; bound both by the conversion's content limit.
    let page_pixels = page_width.checked_mul(page_height)?;
    if page_pixels > content_limit || width.checked_mul(height)? > content_limit {
        return None;
    }
    let mut decoder = GrayJbig2Decoder {
        pixels: Vec::with_capacity(page_pixels),
    };
    image.decode(&mut decoder).ok()?;
    if decoder.pixels.len() < page_pixels {
        return None;
    }
    if page_width == width && page_height == height {
        decoder.pixels.truncate(page_pixels);
        return Some(decoder.pixels);
    }
    let mut pixels = vec![255u8; width * height];
    let copy_width = width.min(page_width);
    for row in 0..height.min(page_height) {
        let source = row * page_width;
        let target = row * width;
        pixels[target..target + copy_width]
            .copy_from_slice(&decoder.pixels[source..source + copy_width]);
    }
    Some(pixels)
}

/// Decodes the generic compression filters preceding a stream's own image
/// codec filter (`DCTDecode`, `JPXDecode`, or `CCITTFaxDecode`), leaving
/// that codec's own bytes untouched for its own decoder to consume.
/// `/Filter [/FlateDecode /DCTDecode]` -- an outer Flate layer wrapped
/// around a JPEG purely for a little extra compression -- is legal and
/// appears in real files (pdf.js's own `comments.pdf`); `stream.content`
/// alone is still that outer layer's compressed bytes, not the image
/// codec's own, whenever more than one filter is present.
pub(super) fn image_codec_content(stream: &Stream, content_limit: usize) -> Result<Vec<u8>> {
    let filters = stream.filters().unwrap_or_default();
    if filters.len() <= 1 {
        return Ok(stream.content.clone());
    }
    let mut leading = stream.clone();
    leading.dict.set(
        "Filter",
        Object::Array(
            filters[..filters.len() - 1]
                .iter()
                .map(|filter| Object::Name(filter.to_vec()))
                .collect(),
        ),
    );
    Ok(decoded_content(&leading, content_limit)?)
}

pub(super) fn decode_pdf_jpeg_content(
    stream: &Stream,
    expected_width: usize,
    expected_height: usize,
    content_limit: usize,
) -> Result<Vec<u8>> {
    let content = image_codec_content(stream, content_limit)?;
    if content.len() > content_limit {
        return Err(Error::LimitExceeded(format!(
            "PDF JPEG stream exceeds {content_limit} bytes"
        )));
    }
    let mut decoder = jpeg_decoder::Decoder::new(std::io::Cursor::new(content.as_slice()));
    decoder
        .read_info()
        .map_err(|error| Error::InvalidInput(format!("cannot read PDF JPEG metadata: {error}")))?;
    let info = decoder
        .info()
        .ok_or_else(|| Error::InvalidInput("PDF JPEG has no image metadata".into()))?;
    let width = usize::from(info.width);
    let height = usize::from(info.height);
    if width != expected_width || height != expected_height {
        return Err(Error::InvalidInput(format!(
            "PDF JPEG is {width}x{height}; expected {expected_width}x{expected_height}"
        )));
    }
    let decoded_bytes = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(info.pixel_format.pixel_bytes()))
        .ok_or_else(|| Error::LimitExceeded("PDF JPEG decoded size overflow".into()))?;
    if decoded_bytes > content_limit {
        return Err(Error::LimitExceeded(format!(
            "PDF JPEG expands to {decoded_bytes} bytes; limit is {content_limit}"
        )));
    }
    let pixels = decoder
        .decode()
        .map_err(|error| Error::InvalidInput(format!("cannot decode PDF JPEG: {error}")))?;
    Ok(match info.pixel_format {
        jpeg_decoder::PixelFormat::L8 | jpeg_decoder::PixelFormat::RGB24 => pixels,
        // jpeg-decoder returns 255 minus each stored CMYK sample, whatever
        // the Adobe marker says. PDF's DCTDecode output is the stored samples
        // themselves, so undo that here. Files that store Adobe's inverted
        // CMYK say so with `/Decode [1 0 1 0 1 0 1 0]`, which is then applied
        // like any other Decode array, as poppler and pdf.js do.
        jpeg_decoder::PixelFormat::CMYK32 => {
            pixels.into_iter().map(|sample| 255 - sample).collect()
        }
        jpeg_decoder::PixelFormat::L16 => pixels.chunks_exact(2).map(|sample| sample[0]).collect(),
    })
}

/// Alpha for colour-key masking (ISO 32000-1 8.9.6.4): a pixel whose every
/// component lies inside the /Mask array's ranges is transparent.
///
/// `samples` are the image's samples already widened to one byte per
/// component (or one index per pixel for Indexed images), so the ranges,
/// which are written in the image's own sample scale, are widened the same
/// way before comparing.
pub(super) fn color_key_alpha(
    document: &Document,
    stream: &Stream,
    samples: &[u8],
    pixel_count: usize,
    color_space: Option<&Object>,
) -> Option<Vec<u8>> {
    let (_, mask) = document.dereference(stream.dict.get(b"Mask").ok()?).ok()?;
    let ranges = numbers(mask.as_array().ok()?, 64);
    let indexed = matches!(
        color_space,
        Some(Object::Array(values))
            if values.first().and_then(|value| value.as_name().ok()) == Some(b"Indexed")
    );
    let components = if indexed {
        1
    } else {
        pdf_color_component_count(document, color_space)
    };
    if components == 0 || ranges.len() < components * 2 {
        return None;
    }
    if samples.len() < pixel_count.checked_mul(components)? {
        return None;
    }
    let bits = stream
        .dict
        .get(b"BitsPerComponent")
        .and_then(Object::as_i64)
        .unwrap_or(8)
        .clamp(1, 16) as u32;
    let scale = if indexed || bits == 8 {
        1.0
    } else {
        255.0 / f64::from((1u32 << bits) - 1)
    };
    let bounds = ranges
        .chunks_exact(2)
        .take(components)
        .map(|range| {
            let low = (range[0].min(range[1]) * scale).round();
            let high = (range[0].max(range[1]) * scale).round();
            (low, high)
        })
        .collect::<Vec<_>>();
    Some(
        samples
            .chunks_exact(components)
            .take(pixel_count)
            .map(|pixel| {
                let keyed = pixel
                    .iter()
                    .zip(&bounds)
                    .all(|(value, (low, high))| (*low..=*high).contains(&f64::from(*value)));
                if keyed { 0 } else { 255 }
            })
            .collect(),
    )
}

pub(super) fn decode_soft_mask_content(
    document: &Document,
    mask: &Stream,
    expected_width: usize,
    expected_height: usize,
    content_limit: usize,
) -> Result<Vec<u8>> {
    let filters = mask.filters().unwrap_or_default();
    if filters.iter().any(|filter| *filter == b"CCITTFaxDecode") {
        return ccitt_spec_from_stream(mask, expected_width, expected_height)
            .decode_ccitt(&image_codec_content(mask, content_limit)?)
            .ok_or_else(|| Error::InvalidInput("cannot decode PDF CCITT mask".into()));
    }
    if filters.iter().any(|filter| *filter == b"JBIG2Decode") {
        return decode_jbig2_image(
            document,
            mask,
            expected_width,
            expected_height,
            content_limit,
        )
        .ok_or_else(|| Error::InvalidInput("cannot decode PDF JBIG2 mask".into()));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if filters.iter().any(|filter| *filter == b"JPXDecode") {
        let image = decode_jpx(
            &image_codec_content(mask, content_limit)?,
            content_limit,
            false,
        )?
        .ok_or_else(|| Error::InvalidInput("cannot decode PDF JPX mask".into()))?;
        let alpha = image.bytes(0);
        if (image.width, image.height) == (expected_width, expected_height) {
            return Ok(alpha);
        }
        // The size that counts is the file's; the caller goes by the
        // dictionary's.
        if expected_width.saturating_mul(expected_height) > content_limit {
            return Err(Error::LimitExceeded(format!(
                "PDF JPX mask exceeds {content_limit} bytes"
            )));
        }
        return Ok((0..expected_height)
            .flat_map(|row| {
                let start = row * image.height / expected_height * image.width;
                let alpha = &alpha[start..start + image.width];
                (0..expected_width).map(|column| alpha[column * alpha.len() / expected_width])
            })
            .collect());
    }
    if !filters.iter().any(|filter| *filter == b"DCTDecode") {
        return decode_predicted_content(document, mask, content_limit);
    }
    let content = image_codec_content(mask, content_limit)?;
    if content.len() > content_limit {
        return Err(Error::LimitExceeded(format!(
            "PDF JPEG soft mask stream exceeds {content_limit} bytes"
        )));
    }
    let mut decoder = jpeg_decoder::Decoder::new(std::io::Cursor::new(content.as_slice()));
    decoder.read_info().map_err(|error| {
        Error::InvalidInput(format!("cannot read PDF JPEG soft mask metadata: {error}"))
    })?;
    let info = decoder
        .info()
        .ok_or_else(|| Error::InvalidInput("PDF JPEG soft mask has no image metadata".into()))?;
    let width = usize::from(info.width);
    let height = usize::from(info.height);
    if width != expected_width || height != expected_height {
        return Err(Error::InvalidInput(format!(
            "PDF JPEG soft mask is {width}x{height}; expected {expected_width}x{expected_height}"
        )));
    }
    let pixel_count = width
        .checked_mul(height)
        .ok_or_else(|| Error::LimitExceeded("PDF JPEG soft mask dimensions overflow".into()))?;
    let decoded_bytes = pixel_count
        .checked_mul(info.pixel_format.pixel_bytes())
        .ok_or_else(|| Error::LimitExceeded("PDF JPEG soft mask size overflow".into()))?;
    if decoded_bytes > content_limit {
        return Err(Error::LimitExceeded(format!(
            "PDF JPEG soft mask expands to {decoded_bytes} bytes; limit is {content_limit}"
        )));
    }
    let pixels = decoder.decode().map_err(|error| {
        Error::InvalidInput(format!("cannot decode PDF JPEG soft mask: {error}"))
    })?;
    let alpha = match info.pixel_format {
        jpeg_decoder::PixelFormat::L8 => pixels,
        jpeg_decoder::PixelFormat::L16 => pixels.chunks_exact(2).map(|sample| sample[0]).collect(),
        jpeg_decoder::PixelFormat::RGB24 => pixels
            .chunks_exact(3)
            .map(|sample| {
                ((u16::from(sample[0]) * 54
                    + u16::from(sample[1]) * 183
                    + u16::from(sample[2]) * 19)
                    >> 8) as u8
            })
            .collect(),
        jpeg_decoder::PixelFormat::CMYK32 => cmyk_samples_to_rgb(&pixels)
            .chunks_exact(3)
            .map(|sample| {
                ((u16::from(sample[0]) * 54
                    + u16::from(sample[1]) * 183
                    + u16::from(sample[2]) * 19)
                    >> 8) as u8
            })
            .collect(),
    };
    if alpha.len() != pixel_count {
        return Err(Error::InvalidInput(format!(
            "PDF JPEG soft mask decoded to {} samples; expected {pixel_count}",
            alpha.len()
        )));
    }
    Ok(alpha)
}

pub(super) fn soft_mask_transfer_values(document: &Document, object: &Object) -> Option<Vec<f64>> {
    let (_, object) = document.dereference(object).ok()?;
    if matches!(object, Object::Name(name) if matches!(name.as_slice(), b"Identity" | b"Default")) {
        return Some(Vec::new());
    }
    // Keep the table compact: librsvg and several Office SVG consumers fall
    // back to identity for very large feComponentTransfer tables.
    (0..=32)
        .map(|index| {
            evaluate_pdf_function(document, object, index as f64 / 32.0, 0)
                .and_then(|values| values.first().copied())
                .filter(|value| value.is_finite())
                .map(|value| value.clamp(0.0, 1.0))
        })
        .collect()
}

/// The PNG predictor `stream` was written with, if any.
///
/// `/DecodeParms` may be a direct dictionary, an indirect reference, or an
/// array running parallel to `/Filter`. lopdf only reads the first form, so the
/// other two silently lose the predictor; `/DP` is the inline-image spelling.
/// How an SVG renderer should resample this image.
///
/// PDF's `/Interpolate false` asks for no smoothing when an image is *enlarged*.
/// CSS `pixelated` is broader than that: it also turns off the area averaging
/// every PDF viewer applies when an image is reduced, which speckles a scan
/// placed at a fraction of its pixel size. So `pixelated` is used only where it
/// means what the PDF meant — an image drawn larger than its own pixel grid.
pub(super) fn image_rendering_hint(
    interpolate: bool,
    width: usize,
    height: usize,
    placement: Matrix,
) -> String {
    if interpolate {
        return "auto".into();
    }
    let drawn_width = placement[0].hypot(placement[1]);
    let drawn_height = placement[2].hypot(placement[3]);
    let magnified = drawn_width > width as f64 || drawn_height > height as f64;
    if magnified {
        "pixelated".into()
    } else {
        "auto".into()
    }
}

pub(super) fn normalize_inline_image(mut stream: Stream) -> Stream {
    let keys: [(&[u8], &[u8]); 9] = [
        (b"W", b"Width"),
        (b"H", b"Height"),
        (b"BPC", b"BitsPerComponent"),
        (b"CS", b"ColorSpace"),
        (b"D", b"Decode"),
        (b"DP", b"DecodeParms"),
        (b"F", b"Filter"),
        (b"I", b"Interpolate"),
        (b"IM", b"ImageMask"),
    ];
    for (short, long) in keys {
        if !stream.dict.has(long)
            && let Ok(value) = stream.dict.get(short).cloned()
        {
            stream.dict.set(long, value);
        }
    }
    if let Ok(Object::Name(name)) = stream.dict.get_mut(b"ColorSpace") {
        *name = match name.as_slice() {
            b"G" => b"DeviceGray".to_vec(),
            b"RGB" => b"DeviceRGB".to_vec(),
            b"CMYK" => b"DeviceCMYK".to_vec(),
            _ => name.clone(),
        };
    }
    stream.dict.set("Subtype", Object::Name(b"Image".to_vec()));
    stream
}
