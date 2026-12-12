//! Bounded PNG/JPEG/BMP/TIFF/WebP/Netpbm grayscale raster vectorization,
//! traced as stacked flat-gray layers with smooth sub-pixel outlines.

use std::borrow::Cow;
use std::fs::File;
use std::io::Read;
use std::num::NonZeroU64;
use std::path::Path;

use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::{Error, Result};
use crate::ir::{IDENTITY, Node, Page, Paint, SourceMeta, Stroke};

pub(crate) mod contour;

const MAX_RASTER_PIXELS: usize = 20_000_000;
const MAX_RASTER_DIMENSION: usize = 100_000;
const MAX_VECTOR_SPANS: usize = 500_000;

pub(crate) fn is_webp(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP"
}

pub(crate) fn is_gif(bytes: &[u8]) -> bool {
    bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")
}

pub(crate) fn is_pnm(bytes: &[u8]) -> bool {
    matches!(
        bytes.get(0..2),
        Some(b"P1" | b"P2" | b"P3" | b"P4" | b"P5" | b"P6" | b"P7")
    )
}

pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let mut bytes = Vec::new();
    Read::take(File::open(path)?, options.max_input_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > options.max_input_bytes {
        return Err(Error::LimitExceeded(format!(
            "raster input exceeds maximum bytes ({})",
            options.max_input_bytes
        )));
    }

    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    let mut warnings = Vec::<String>::new();
    let (width, height, grayscale_pixels) = if ext == "png"
        || bytes.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        decode_png(&bytes)?
    } else if matches!(ext.as_str(), "jpg" | "jpeg" | "jpe" | "jfif")
        || bytes.starts_with(b"\xff\xd8\xff")
    {
        let (width, height, pixels, jpeg_warnings) = decode_jpeg(&bytes)?;
        warnings.extend(jpeg_warnings);
        // Cameras and phones store the sensor's pixels as they were read
        // and record how to turn them in EXIF; viewers apply that turn.
        apply_exif_orientation(width, height, pixels, jpeg_exif_orientation(&bytes))
    } else if matches!(ext.as_str(), "bmp" | "dib") || bytes.starts_with(b"BM") {
        decode_bmp(&bytes)?
    } else if ext == "gif" || is_gif(&bytes) {
        let (width, height, pixels, animated, partial_first_frame) = decode_gif(&bytes)?;
        if animated {
            warnings.push("animated GIF was reduced to its first frame for vectorization".into());
        }
        if partial_first_frame {
            warnings
                .push("partial first GIF frame was composited over a transparent canvas".into());
        }
        (width, height, pixels)
    } else if matches!(ext.as_str(), "tif" | "tiff")
        || bytes.starts_with(b"II*\x00")
        || bytes.starts_with(b"MM\x00*")
    {
        decode_tiff(&bytes)?
    } else if ext == "webp" || is_webp(&bytes) {
        let (width, height, pixels, animated) = decode_webp(&bytes)?;
        if animated {
            warnings.push("animated WebP was reduced to its first frame for vectorization".into());
        }
        (width, height, pixels)
    } else if matches!(ext.as_str(), "pbm" | "pgm" | "ppm" | "pnm" | "pam") || is_pnm(&bytes) {
        let (width, height, pixels, pnm_warnings) = decode_pnm(&bytes)?;
        warnings.extend(pnm_warnings);
        (width, height, pixels)
    } else {
        return Err(Error::Unsupported(format!(
            "unsupported raster format: {ext}"
        )));
    };

    let mut page = vectorize_tones_at(
        width,
        height,
        &grayscale_pixels,
        options.raster_tones,
        options.raster_fidelity,
    )?;
    for warning in &warnings {
        page.warn(warning.clone());
    }
    for warning in &page.warnings {
        if !warnings.contains(warning) {
            warnings.push(warning.clone());
        }
    }
    sink.consume(page)?;
    Ok(warnings)
}

fn decode_pnm(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>, Vec<String>)> {
    let mut cursor = PnmCursor { bytes, position: 0 };
    let magic = cursor.token("magic")?;
    if magic == b"P7" {
        return decode_pam(bytes);
    }
    if magic.len() != 2 || !matches!(magic[0], b'P') || !matches!(magic[1], b'1'..=b'6') {
        return Err(Error::InvalidInput(
            "unsupported Netpbm magic number".into(),
        ));
    }
    let format = magic[1];
    let width = cursor.parse_usize("width")?;
    let height = cursor.parse_usize("height")?;
    let pixel_count = validate_dimensions(width, height)?;
    let maxval = if matches!(format, b'1' | b'4') {
        1u32
    } else {
        let value = cursor.parse_u32("maxval")?;
        if value == 0 || value > 65_535 {
            return Err(Error::InvalidInput(
                "Netpbm maxval must be between 1 and 65535".into(),
            ));
        }
        value
    };
    let mut pixels = Vec::with_capacity(pixel_count);
    match format {
        b'1' => {
            for _ in 0..pixel_count {
                let value = cursor.parse_u32("PBM sample")?;
                if value > 1 {
                    return Err(Error::InvalidInput("PBM sample must be 0 or 1".into()));
                }
                pixels.push(if value == 1 { 0 } else { 255 });
            }
        }
        b'2' => {
            for _ in 0..pixel_count {
                pixels.push(scale_pnm(cursor.parse_u32("PGM sample")?, maxval)?);
            }
        }
        b'3' => {
            for _ in 0..pixel_count {
                let red = scale_pnm(cursor.parse_u32("PPM red sample")?, maxval)? as u32;
                let green = scale_pnm(cursor.parse_u32("PPM green sample")?, maxval)? as u32;
                let blue = scale_pnm(cursor.parse_u32("PPM blue sample")?, maxval)? as u32;
                pixels.push(((red * 299 + green * 587 + blue * 114) / 1000) as u8);
            }
        }
        b'4' => {
            cursor.consume_binary_separator()?;
            let row_bytes = width.div_ceil(8);
            let payload_len = row_bytes
                .checked_mul(height)
                .ok_or_else(|| Error::LimitExceeded("PBM payload size overflowed".into()))?;
            let payload = cursor.take_bytes(payload_len, "PBM payload")?;
            for y in 0..height {
                for x in 0..width {
                    let bit = (payload[y * row_bytes + x / 8] >> (7 - (x % 8))) & 1;
                    pixels.push(if bit == 1 { 0 } else { 255 });
                }
            }
        }
        b'5' => {
            cursor.consume_binary_separator()?;
            let bytes_per_sample = if maxval < 256 { 1 } else { 2 };
            let payload_len = pixel_count
                .checked_mul(bytes_per_sample)
                .ok_or_else(|| Error::LimitExceeded("PGM payload size overflowed".into()))?;
            let payload = cursor.take_bytes(payload_len, "PGM payload")?;
            for chunk in payload.chunks_exact(bytes_per_sample) {
                let sample = if bytes_per_sample == 1 {
                    u32::from(chunk[0])
                } else {
                    u32::from(u16::from_be_bytes([chunk[0], chunk[1]]))
                };
                pixels.push(scale_pnm(sample, maxval)?);
            }
        }
        b'6' => {
            cursor.consume_binary_separator()?;
            let bytes_per_sample = if maxval < 256 { 1 } else { 2 };
            let payload_len = pixel_count
                .checked_mul(3)
                .and_then(|value| value.checked_mul(bytes_per_sample))
                .ok_or_else(|| Error::LimitExceeded("PPM payload size overflowed".into()))?;
            let payload = cursor.take_bytes(payload_len, "PPM payload")?;
            let mut offset = 0usize;
            for _ in 0..pixel_count {
                let read = |payload: &[u8], offset: &mut usize| -> u32 {
                    if bytes_per_sample == 1 {
                        let value = u32::from(payload[*offset]);
                        *offset += 1;
                        value
                    } else {
                        let value =
                            u32::from(u16::from_be_bytes([payload[*offset], payload[*offset + 1]]));
                        *offset += 2;
                        value
                    }
                };
                let red = u32::from(scale_pnm(read(payload, &mut offset), maxval)?);
                let green = u32::from(scale_pnm(read(payload, &mut offset), maxval)?);
                let blue = u32::from(scale_pnm(read(payload, &mut offset), maxval)?);
                pixels.push(((red * 299 + green * 587 + blue * 114) / 1000) as u8);
            }
        }
        _ => unreachable!(),
    }
    Ok((width, height, pixels, Vec::new()))
}

fn decode_pam(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>, Vec<String>)> {
    let mut cursor = PnmCursor { bytes, position: 2 };
    cursor.consume_binary_separator()?;
    let mut width = None;
    let mut height = None;
    let mut depth = None;
    let mut maxval = None;
    loop {
        let line = cursor.line("PAM header")?;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.eq_ignore_ascii_case("ENDHDR") {
            break;
        }
        let mut fields = line.split_whitespace();
        let key = fields.next().unwrap_or_default();
        let value = fields
            .next()
            .ok_or_else(|| Error::InvalidInput(format!("PAM {key} header value is missing")))?;
        if fields.next().is_some() {
            return Err(Error::InvalidInput(format!(
                "PAM {key} header contains extra fields"
            )));
        }
        match key.to_ascii_uppercase().as_str() {
            "WIDTH" => {
                width = Some(
                    value
                        .parse::<usize>()
                        .map_err(|_| Error::InvalidInput("PAM WIDTH is invalid".into()))?,
                )
            }
            "HEIGHT" => {
                height = Some(
                    value
                        .parse::<usize>()
                        .map_err(|_| Error::InvalidInput("PAM HEIGHT is invalid".into()))?,
                )
            }
            "DEPTH" => {
                depth = Some(
                    value
                        .parse::<usize>()
                        .map_err(|_| Error::InvalidInput("PAM DEPTH is invalid".into()))?,
                )
            }
            "MAXVAL" => {
                maxval = Some(
                    value
                        .parse::<u32>()
                        .map_err(|_| Error::InvalidInput("PAM MAXVAL is invalid".into()))?,
                )
            }
            "TUPLTYPE" => {}
            _ => {
                return Err(Error::Unsupported(format!(
                    "PAM header keyword {key:?} is unsupported"
                )));
            }
        }
    }
    let width = width.ok_or_else(|| Error::InvalidInput("PAM WIDTH is missing".into()))?;
    let height = height.ok_or_else(|| Error::InvalidInput("PAM HEIGHT is missing".into()))?;
    let depth = depth.ok_or_else(|| Error::InvalidInput("PAM DEPTH is missing".into()))?;
    let maxval = maxval.ok_or_else(|| Error::InvalidInput("PAM MAXVAL is missing".into()))?;
    if maxval == 0 || maxval > 65_535 || !(1..=4).contains(&depth) {
        return Err(Error::Unsupported("PAM depth/maxval is unsupported".into()));
    }
    let pixel_count = validate_dimensions(width, height)?;
    let bytes_per_sample = if maxval < 256 { 1 } else { 2 };
    let payload_len = pixel_count
        .checked_mul(depth)
        .and_then(|value| value.checked_mul(bytes_per_sample))
        .ok_or_else(|| Error::LimitExceeded("PAM payload size overflowed".into()))?;
    let payload = cursor.take_bytes(payload_len, "PAM payload")?;
    let mut pixels = Vec::with_capacity(pixel_count);
    let mut offset = 0usize;
    let read = |payload: &[u8], offset: &mut usize| -> u32 {
        if bytes_per_sample == 1 {
            let value = u32::from(payload[*offset]);
            *offset += 1;
            value
        } else {
            let value = u32::from(u16::from_be_bytes([payload[*offset], payload[*offset + 1]]));
            *offset += 2;
            value
        }
    };
    for _ in 0..pixel_count {
        let first = scale_pnm(read(payload, &mut offset), maxval)?;
        match depth {
            1 => pixels.push(first),
            2 => {
                let alpha = scale_pnm(read(payload, &mut offset), maxval)?;
                pixels.push(if alpha < 128 { 255 } else { first });
            }
            3 => {
                let green = scale_pnm(read(payload, &mut offset), maxval)?;
                let blue = scale_pnm(read(payload, &mut offset), maxval)?;
                pixels.push(
                    ((u32::from(first) * 299 + u32::from(green) * 587 + u32::from(blue) * 114)
                        / 1000) as u8,
                );
            }
            4 => {
                let green = scale_pnm(read(payload, &mut offset), maxval)?;
                let blue = scale_pnm(read(payload, &mut offset), maxval)?;
                let alpha = scale_pnm(read(payload, &mut offset), maxval)?;
                let luminance =
                    ((u32::from(first) * 299 + u32::from(green) * 587 + u32::from(blue) * 114)
                        / 1000) as u8;
                pixels.push(if alpha < 128 { 255 } else { luminance });
            }
            _ => unreachable!(),
        }
    }
    Ok((width, height, pixels, Vec::new()))
}

fn scale_pnm(value: u32, maxval: u32) -> Result<u8> {
    if value > maxval {
        return Err(Error::InvalidInput("Netpbm sample exceeds maxval".into()));
    }
    Ok(((value * 255 + maxval / 2) / maxval) as u8)
}

struct PnmCursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> PnmCursor<'a> {
    fn token(&mut self, context: &str) -> Result<Vec<u8>> {
        self.skip_header_space_and_comments();
        let start = self.position;
        while self.position < self.bytes.len()
            && !self.bytes[self.position].is_ascii_whitespace()
            && self.bytes[self.position] != b'#'
        {
            self.position += 1;
        }
        if start == self.position {
            return Err(Error::InvalidInput(format!("Netpbm {context} is missing")));
        }
        Ok(self.bytes[start..self.position].to_vec())
    }

    fn parse_usize(&mut self, context: &str) -> Result<usize> {
        let token = self.token(context)?;
        token
            .iter()
            .copied()
            .map(char::from)
            .collect::<String>()
            .parse::<usize>()
            .map_err(|_| Error::InvalidInput(format!("Netpbm {context} is invalid")))
    }

    fn parse_u32(&mut self, context: &str) -> Result<u32> {
        let token = self.token(context)?;
        token
            .iter()
            .copied()
            .map(char::from)
            .collect::<String>()
            .parse::<u32>()
            .map_err(|_| Error::InvalidInput(format!("Netpbm {context} is invalid")))
    }

    fn skip_header_space_and_comments(&mut self) {
        loop {
            while self.position < self.bytes.len()
                && self.bytes[self.position].is_ascii_whitespace()
            {
                self.position += 1;
            }
            if self.bytes.get(self.position) != Some(&b'#') {
                break;
            }
            while self.position < self.bytes.len() && self.bytes[self.position] != b'\n' {
                self.position += 1;
            }
        }
    }

    fn consume_binary_separator(&mut self) -> Result<()> {
        match self.bytes.get(self.position) {
            Some(b'\r') if self.bytes.get(self.position + 1) == Some(&b'\n') => self.position += 2,
            Some(byte) if byte.is_ascii_whitespace() => self.position += 1,
            _ => {
                return Err(Error::InvalidInput(
                    "Netpbm binary payload separator is missing".into(),
                ));
            }
        }
        Ok(())
    }

    fn take_bytes(&mut self, count: usize, context: &str) -> Result<&'a [u8]> {
        let end = self
            .position
            .checked_add(count)
            .ok_or_else(|| Error::LimitExceeded(format!("Netpbm {context} size overflowed")))?;
        let payload = self
            .bytes
            .get(self.position..end)
            .ok_or_else(|| Error::InvalidInput(format!("Netpbm {context} is truncated")))?;
        self.position = end;
        Ok(payload)
    }

    fn line(&mut self, context: &str) -> Result<&'a str> {
        let start = self.position;
        if start >= self.bytes.len() {
            return Err(Error::InvalidInput(format!(
                "Netpbm {context} ends before its terminator"
            )));
        }
        let end = self.bytes[start..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|offset| start + offset)
            .unwrap_or(self.bytes.len());
        self.position = if end < self.bytes.len() { end + 1 } else { end };
        std::str::from_utf8(self.bytes.get(start..end).unwrap_or_default())
            .map(|line| line.strip_suffix('\r').unwrap_or(line))
            .map_err(|error| Error::InvalidInput(format!("Netpbm {context} is not UTF-8: {error}")))
    }
}

fn decode_png(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|e| Error::InvalidInput(format!("PNG error: {e}")))?;
    let (width, height) = reader.info().size();
    let pixel_count = validate_dimensions(width as usize, height as usize)?;
    let max_output_bytes = pixel_count
        .checked_mul(4)
        .ok_or_else(|| Error::LimitExceeded("PNG output size overflowed".into()))?;
    let buf_size = reader
        .output_buffer_size()
        .ok_or_else(|| Error::LimitExceeded("PNG output buffer size overflowed".into()))?;
    if buf_size > max_output_bytes {
        return Err(Error::LimitExceeded(
            "PNG output buffer exceeds the supported pixel limit".into(),
        ));
    }
    let mut buf = vec![0; buf_size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| Error::InvalidInput(format!("PNG frame error: {e}")))?;

    let width = info.width as usize;
    let height = info.height as usize;
    let mut gray = Vec::with_capacity(pixel_count);

    match info.color_type {
        png::ColorType::Rgb => {
            let limit = info.buffer_size().min(buf.len());
            for chunk in buf[..limit].chunks_exact(3) {
                let lum = ((chunk[0] as u32 * 299 + chunk[1] as u32 * 587 + chunk[2] as u32 * 114)
                    / 1000) as u8;
                gray.push(lum);
            }
            gray.resize(width * height, 255);
        }
        png::ColorType::Rgba => {
            let limit = info.buffer_size().min(buf.len());
            for chunk in buf[..limit].chunks_exact(4) {
                let alpha = chunk[3];
                if alpha < 128 {
                    gray.push(255); // Treat transparent as white
                } else {
                    let lum =
                        ((chunk[0] as u32 * 299 + chunk[1] as u32 * 587 + chunk[2] as u32 * 114)
                            / 1000) as u8;
                    gray.push(lum);
                }
            }
            gray.resize(width * height, 255);
        }
        png::ColorType::Grayscale => {
            let needed = (width * height).min(buf.len());
            gray.extend_from_slice(&buf[..needed]);
            gray.resize(width * height, 255);
        }
        png::ColorType::GrayscaleAlpha => {
            let limit = info.buffer_size().min(buf.len());
            for chunk in buf[..limit].chunks_exact(2) {
                let alpha = chunk[1];
                if alpha < 128 {
                    gray.push(255);
                } else {
                    gray.push(chunk[0]);
                }
            }
            gray.resize(width * height, 255);
        }
        _ => {
            // Fallback: fill with 255
            gray.resize(width * height, 255);
        }
    }

    Ok((width, height, gray))
}

/// The EXIF Orientation (tag 0x0112) of a JPEG's APP1 segment, 1 to 8, or
/// `None` when the file has none or it cannot be read.
fn jpeg_exif_orientation(bytes: &[u8]) -> Option<u16> {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut position = 2;
    while position + 4 <= bytes.len() {
        if bytes[position] != 0xFF {
            return None;
        }
        let marker = bytes[position + 1];
        if marker == 0xFF {
            position += 1;
            continue;
        }
        // Start of scan or end of image: no more metadata segments follow.
        if marker == 0xDA || marker == 0xD9 {
            return None;
        }
        let length = usize::from(u16::from_be_bytes([
            bytes[position + 2],
            bytes[position + 3],
        ]));
        let segment = bytes.get(position + 4..position + 2 + length)?;
        if marker == 0xE1
            && let Some(tiff) = segment.strip_prefix(b"Exif\0\0")
            && let Some(orientation) = tiff_orientation(tiff)
        {
            return Some(orientation);
        }
        position += 2 + length;
    }
    None
}

fn tiff_orientation(tiff: &[u8]) -> Option<u16> {
    let big_endian = match tiff.get(0..2)? {
        b"MM" => true,
        b"II" => false,
        _ => return None,
    };
    let read_u16 = |offset: usize| -> Option<u16> {
        let pair: [u8; 2] = tiff.get(offset..offset + 2)?.try_into().ok()?;
        Some(if big_endian {
            u16::from_be_bytes(pair)
        } else {
            u16::from_le_bytes(pair)
        })
    };
    let read_u32 = |offset: usize| -> Option<u32> {
        let quad: [u8; 4] = tiff.get(offset..offset + 4)?.try_into().ok()?;
        Some(if big_endian {
            u32::from_be_bytes(quad)
        } else {
            u32::from_le_bytes(quad)
        })
    };
    if read_u16(2)? != 42 {
        return None;
    }
    let directory = usize::try_from(read_u32(4)?).ok()?;
    let entries = usize::from(read_u16(directory)?);
    for index in 0..entries {
        let entry = directory + 2 + index * 12;
        // Tag 0x0112, type SHORT (3), one value, stored in the entry itself.
        if read_u16(entry)? == 0x0112 && read_u16(entry + 2)? == 3 {
            let value = read_u16(entry + 8)?;
            return (1..=8).contains(&value).then_some(value);
        }
    }
    None
}

/// Turns and mirrors a grayscale raster as EXIF Orientation `orientation`
/// asks, returning the upright width, height and pixels.
fn apply_exif_orientation(
    width: usize,
    height: usize,
    pixels: Vec<u8>,
    orientation: Option<u16>,
) -> (usize, usize, Vec<u8>) {
    let orientation = orientation.unwrap_or(1);
    if orientation == 1 || pixels.len() != width * height {
        return (width, height, pixels);
    }
    let swaps = orientation >= 5;
    let (out_width, out_height) = if swaps {
        (height, width)
    } else {
        (width, height)
    };
    let mut output = vec![0u8; pixels.len()];
    for y in 0..out_height {
        for x in 0..out_width {
            // The source pixel that lands at (x, y) once the image is upright.
            let (source_x, source_y) = match orientation {
                2 => (width - 1 - x, y),
                3 => (width - 1 - x, height - 1 - y),
                4 => (x, height - 1 - y),
                5 => (y, x),
                6 => (y, height - 1 - x),
                7 => (width - 1 - y, height - 1 - x),
                8 => (width - 1 - y, x),
                _ => (x, y),
            };
            output[y * out_width + x] = pixels[source_y * width + source_x];
        }
    }
    (out_width, out_height, output)
}

fn decode_jpeg(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>, Vec<String>)> {
    let mut decoder = jpeg_decoder::Decoder::new(bytes);
    decoder
        .read_info()
        .map_err(|e| Error::InvalidInput(format!("JPEG metadata error: {e}")))?;
    let metadata = decoder
        .info()
        .ok_or_else(|| Error::InvalidInput("JPEG metadata missing".into()))?;
    let width = metadata.width as usize;
    let height = metadata.height as usize;
    let pixel_count = validate_dimensions(width, height)?;
    let pixel_format = metadata.pixel_format;
    let pixels = decoder
        .decode()
        .map_err(|e| Error::InvalidInput(format!("JPEG error: {e}")))?;
    let mut gray = Vec::with_capacity(pixel_count);
    let mut warnings = Vec::new();

    match pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => {
            for chunk in pixels.chunks_exact(3) {
                let lum = ((chunk[0] as u32 * 299 + chunk[1] as u32 * 587 + chunk[2] as u32 * 114)
                    / 1000) as u8;
                gray.push(lum);
            }
        }
        jpeg_decoder::PixelFormat::L8 => {
            gray = pixels;
        }
        jpeg_decoder::PixelFormat::L16 => {
            if pixels.len() != pixel_count.saturating_mul(2) {
                return Err(Error::InvalidInput(
                    "16-bit JPEG output buffer size does not match its dimensions".into(),
                ));
            }
            for sample in pixels.chunks_exact(2) {
                let value = u16::from_ne_bytes([sample[0], sample[1]]);
                gray.push((value >> 8) as u8);
            }
            warnings.push("16-bit lossless JPEG samples were reduced to 8-bit grayscale".into());
        }
        jpeg_decoder::PixelFormat::CMYK32 => {
            if pixels.len() != pixel_count.saturating_mul(4) {
                return Err(Error::InvalidInput(
                    "CMYK JPEG output buffer size does not match its dimensions".into(),
                ));
            }
            for sample in pixels.chunks_exact(4) {
                let cyan = sample[0] as u32;
                let magenta = sample[1] as u32;
                let yellow = sample[2] as u32;
                let black = sample[3] as u32;
                let red = (255 - cyan) * (255 - black) / 255;
                let green = (255 - magenta) * (255 - black) / 255;
                let blue = (255 - yellow) * (255 - black) / 255;
                gray.push(((red * 299 + green * 587 + blue * 114) / 1000) as u8);
            }
            warnings.push(
                "CMYK JPEG pixels were approximated in RGB; embedded color profiles are not applied".into(),
            );
        }
    }

    Ok((width, height, gray, warnings))
}

fn decode_webp(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>, bool)> {
    let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes))
        .map_err(|error| Error::InvalidInput(format!("WebP decoder error: {error}")))?;
    let (width, height) = decoder.dimensions();
    let width = width as usize;
    let height = height as usize;
    let pixel_count = validate_dimensions(width, height)?;
    decoder.set_memory_limit(MAX_RASTER_PIXELS.saturating_mul(4));
    let animated = decoder.is_animated();
    let bytes_per_pixel = if decoder.has_alpha() { 4 } else { 3 };
    let expected_size = pixel_count
        .checked_mul(bytes_per_pixel)
        .ok_or_else(|| Error::LimitExceeded("WebP output size overflowed".into()))?;
    let output_size = decoder
        .output_buffer_size()
        .ok_or_else(|| Error::LimitExceeded("WebP output buffer size overflowed".into()))?;
    if output_size != expected_size {
        return Err(Error::InvalidInput(
            "WebP output buffer size does not match its declared dimensions".into(),
        ));
    }
    let mut decoded = vec![0u8; output_size];
    decoder
        .read_image(&mut decoded)
        .map_err(|error| Error::InvalidInput(format!("WebP decode error: {error}")))?;
    let mut gray = Vec::with_capacity(pixel_count);
    if bytes_per_pixel == 4 {
        for chunk in decoded.chunks_exact(4) {
            if chunk[3] < 128 {
                gray.push(255);
            } else {
                gray.push(luminance(chunk[0], chunk[1], chunk[2]));
            }
        }
    } else {
        for chunk in decoded.chunks_exact(3) {
            gray.push(luminance(chunk[0], chunk[1], chunk[2]));
        }
    }
    Ok((width, height, gray, animated))
}

fn decode_gif(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>, bool, bool)> {
    let memory_limit = (MAX_RASTER_PIXELS * 4) as u64;
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    options.set_memory_limit(gif::MemoryLimit::Bytes(
        NonZeroU64::new(memory_limit).expect("raster memory limit is nonzero"),
    ));
    options.check_frame_consistency(true);
    let mut decoder = options
        .read_info(std::io::Cursor::new(bytes))
        .map_err(|error| Error::InvalidInput(format!("GIF decoder error: {error}")))?;
    let width = decoder.width() as usize;
    let height = decoder.height() as usize;
    let pixel_count = validate_dimensions(width, height)?;
    let mut rgba = vec![0u8; pixel_count * 4];
    let (frame_left, frame_top, frame_width, frame_height) = {
        let frame = decoder
            .read_next_frame()
            .map_err(|error| Error::InvalidInput(format!("GIF frame error: {error}")))?
            .ok_or_else(|| Error::InvalidInput("GIF contains no image frames".into()))?;
        let frame_left = frame.left as usize;
        let frame_top = frame.top as usize;
        let frame_width = frame.width as usize;
        let frame_height = frame.height as usize;
        let frame_pixels = validate_dimensions(frame_width, frame_height)?;
        let expected_len = frame_pixels
            .checked_mul(4)
            .ok_or_else(|| Error::LimitExceeded("GIF frame size overflowed".into()))?;
        if frame.buffer.len() != expected_len {
            return Err(Error::InvalidInput(
                "GIF RGBA frame buffer does not match its dimensions".into(),
            ));
        }
        let right = frame_left
            .checked_add(frame_width)
            .ok_or_else(|| Error::InvalidInput("GIF frame horizontal offset overflowed".into()))?;
        let bottom = frame_top
            .checked_add(frame_height)
            .ok_or_else(|| Error::InvalidInput("GIF frame vertical offset overflowed".into()))?;
        if right > width || bottom > height {
            return Err(Error::InvalidInput(
                "GIF frame extends beyond its logical screen".into(),
            ));
        }
        for row in 0..frame_height {
            let source_start = row * frame_width * 4;
            let destination_start = ((frame_top + row) * width + frame_left) * 4;
            let bytes = frame_width * 4;
            rgba[destination_start..destination_start + bytes]
                .copy_from_slice(&frame.buffer[source_start..source_start + bytes]);
        }
        (frame_left, frame_top, frame_width, frame_height)
    };
    let animated = decoder
        .next_frame_info()
        .map_err(|error| Error::InvalidInput(format!("GIF next-frame metadata error: {error}")))?
        .is_some();
    let partial_first_frame =
        frame_left != 0 || frame_top != 0 || frame_width != width || frame_height != height;
    let mut gray = Vec::with_capacity(pixel_count);
    for pixel in rgba.chunks_exact(4) {
        if pixel[3] < 128 {
            gray.push(255);
        } else {
            gray.push(luminance(pixel[0], pixel[1], pixel[2]));
        }
    }
    Ok((width, height, gray, animated, partial_first_frame))
}

fn luminance(red: u8, green: u8, blue: u8) -> u8 {
    ((red as u32 * 299 + green as u32 * 587 + blue as u32 * 114) / 1000) as u8
}

fn validate_dimensions(width: usize, height: usize) -> Result<usize> {
    if width == 0 || height == 0 {
        return Err(Error::InvalidInput(
            "raster image dimensions must be greater than zero".into(),
        ));
    }
    if width > MAX_RASTER_DIMENSION || height > MAX_RASTER_DIMENSION {
        return Err(Error::LimitExceeded(format!(
            "raster image dimensions exceed {MAX_RASTER_DIMENSION} pixels per side"
        )));
    }
    let pixels = width
        .checked_mul(height)
        .ok_or_else(|| Error::LimitExceeded("raster pixel count overflowed".into()))?;
    if pixels > MAX_RASTER_PIXELS {
        return Err(Error::LimitExceeded(format!(
            "raster image has {pixels} pixels; maximum is {MAX_RASTER_PIXELS}"
        )));
    }
    Ok(pixels)
}

#[derive(Clone, Copy, Debug)]
struct ActiveSpan {
    x: usize,
    width: usize,
    y: usize,
    height: usize,
}

/// Converts a 2D grayscale bitmap into clean 2D merged vector rectangles.
///
/// Pixels darker than `threshold` are drawn black as one path of whole-pixel
/// rectangles, in pixel units with absolute commands and an identity
/// transform. A bitmap with no pixel that dark gives a page with no nodes.
pub fn vectorize_grayscale(
    width: usize,
    height: usize,
    pixels: &[u8],
    threshold: u8,
) -> Result<Page> {
    let pixel_count = validate_dimensions(width, height)?;
    check_pixel_buffer(pixels, pixel_count)?;
    let mut page = Page::new(1, width as f64, height as f64, "vectorized");
    page.nodes.extend(pixel_exact_path(
        width,
        height,
        |x, y| pixels.get(y * width + x).copied().unwrap_or(255) < threshold,
        None,
    )?);
    Ok(page)
}

/// One black path covering the whole pixels where `is_dark` holds, or `None`
/// when there are none. Without `units` it is written in pixels with absolute
/// commands; with them, in the compact relative form and `1 / units` scale the
/// curve tracer uses.
fn pixel_exact_path(
    width: usize,
    height: usize,
    is_dark: impl Fn(usize, usize) -> bool,
    units: Option<f64>,
) -> Result<Option<Node>> {
    let mut budget = MAX_VECTOR_SPANS;
    let node = match units {
        None => {
            let mut d = String::new();
            trace_mask(width, height, &mut budget, is_dark, |span| {
                d.push_str(&format!(
                    "M {},{} h {} v {} h -{} Z ",
                    span.x, span.y, span.width, span.height, span.width
                ));
            })?;
            (!d.is_empty()).then(|| mask_path("vectorized_path", d, "#000000"))
        }
        Some(units) => {
            let mut writer = contour::PathWriter::new(units, 0.0);
            trace_mask(width, height, &mut budget, is_dark, |span| {
                write_rect(&mut writer, span.x, span.y, span.width, span.height);
            })?;
            let d = writer.finish();
            (!d.is_empty()).then(|| {
                let unit = 1.0 / units;
                mask_path_scaled(
                    "vectorized_path",
                    d,
                    "#000000",
                    [unit, 0.0, 0.0, unit, 0.0, 0.0],
                )
            })
        }
    };
    Ok(node)
}

fn write_rect(writer: &mut contour::PathWriter, x: usize, y: usize, width: usize, height: usize) {
    let (x, y, width, height) = (x as f64, y as f64, width as f64, height as f64);
    writer.move_to([x, y]);
    writer.line_to([x + width, y]);
    writer.line_to([x + width, y + height]);
    writer.line_to([x, y + height]);
    writer.close();
}

/// Iso-level of the single outline traced when only one level is asked for.
const INK_THRESHOLD: u8 = 128;
/// Upper bound for [`vectorize_tones`] levels.
pub const MAX_RASTER_TONES: u8 = 16;
/// Path commands a standard tone trace may write before it drops to fewer
/// levels; a high-fidelity one may write four times as many.
const MAX_TONE_COMMANDS: usize = 1_000_000;

/// How closely [`vectorize_tones_at`] follows the image.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RasterFidelity {
    /// Outlines within about an eighth of a pixel of the image's contours,
    /// and faint specks of scan noise left out.
    #[default]
    Standard,
    /// Outlines within a twentieth of a pixel on a grid twice as fine, every
    /// speck kept and the blur correction run further. Closer to the source
    /// by one to two decibels, in a file about two thirds larger.
    High,
}

impl RasterFidelity {
    /// The names the command line and the bindings use.
    pub const NAMES: [&'static str; 2] = ["standard", "high"];

    /// The fidelity called `name`, as in [`Self::NAMES`].
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "standard" => Some(Self::Standard),
            "high" => Some(Self::High),
            _ => None,
        }
    }

    /// Path units per pixel the curves are written in: the `units` of the
    /// `scale(1 / units)` transform their paths carry. 4 for standard, 8 for
    /// high.
    pub fn path_units(self) -> f64 {
        self.settings().units
    }

    /// Pixels of surrounding image a [`TraceTile`] reads on each side when it
    /// gives no margin: as far as the blur correction reaches, plus one, so
    /// the corrected image inside the tile and along its edges is the same as
    /// in a trace of the whole image.
    pub fn tile_margin(self) -> usize {
        self.settings().precompensation + 1
    }

    fn settings(self) -> TraceSettings {
        match self {
            Self::Standard => PRECISE,
            Self::High => FINEST,
        }
    }
}

/// How closely a raster page is traced: the numbers behind a
/// [`RasterFidelity`]. A struct so the budgets can be tightened in tests.
#[derive(Clone, Copy, Debug)]
struct TraceSettings {
    /// Largest distance, in pixels, a fitted outline may stray from its
    /// sub-pixel contour.
    tolerance: f64,
    /// Loops enclosing fewer square pixels than this are dropped.
    min_area: f64,
    /// Van Cittert passes of [`precompensate`].
    precompensation: usize,
    /// How far past black and white, in gray levels, the corrected field may
    /// go. Only its iso-lines are drawn, never its values, and a stroke
    /// thinner than a pixel needs a value below black at its centre for those
    /// lines to enclose as much ink as the stroke has.
    overdrive: f32,
    /// Loops enclosing fewer square pixels than this are tested as specks.
    speck_area: f64,
    /// A speck is dropped when its area times the square of its depth (how
    /// far, in gray levels, the image inside goes past the loop's level) is
    /// below this: a shallow ripple in a tone goes, a small dark dot stays.
    speck_energy: f64,
    /// Path units per pixel: the grid outline coordinates are rounded to.
    units: f64,
    /// A fitted curve whose control points are within this many pixels of
    /// its chord is written as a line.
    straight: f64,
    /// Contour vertices one page may produce across all of its layers.
    max_vertices: usize,
    /// Path commands one page may produce across all of its layers.
    max_commands: usize,
}

const PRECISE: TraceSettings = TraceSettings {
    tolerance: 0.12,
    min_area: 0.1,
    precompensation: 4,
    overdrive: 255.0,
    speck_area: 32.0,
    speck_energy: 120.0,
    units: contour::PATH_UNITS_PER_PIXEL,
    straight: 0.12,
    max_vertices: 8_000_000,
    max_commands: MAX_TONE_COMMANDS,
};

/// [`RasterFidelity::High`]: each value is where measured accuracy against
/// scanned pages stopped improving for the size it cost.
const FINEST: TraceSettings = TraceSettings {
    tolerance: 0.05,
    min_area: 0.1,
    precompensation: 8,
    overdrive: 255.0,
    speck_area: 32.0,
    speck_energy: 0.0,
    units: 8.0,
    straight: 0.05,
    max_vertices: 8_000_000,
    max_commands: 4 * MAX_TONE_COMMANDS,
};

/// Converts a grayscale bitmap into smooth, stacked vector outlines that
/// reproduce its shading.
///
/// The luminance range is split into `levels` bands whose boundaries and
/// fills are fitted to the image's own histogram (Lloyd-Max quantization), so
/// the grays used are the grays the image has. The lightest band is the paper
/// and fills the page; every darker band is drawn on top of it as the region
/// darker than the band's upper boundary, lightest first, so each pixel ends
/// up showing its own band. `1` traces a single black outline at mid-gray.
///
/// Outlines are sub-pixel iso-contours of the image fitted with cubic Bézier
/// curves, so anti-aliased and scanned edges come out smooth rather than as
/// pixel staircases, and the image is first corrected for the blur that
/// tracing and rendering add (see [`precompensate`]), so thin strokes keep
/// their darkness. Small loops that only outline a shallow ripple in a tone,
/// which is what sensor and JPEG noise leave along every band boundary, are
/// dropped; small loops around something distinctly darker or lighter, such
/// as a full stop or the glint in an eye, are kept whatever their size.
///
/// An image with exactly two pixel values (a QR code, pixel art, a one-bit
/// scan), or only one, has no sub-pixel information to recover and is traced
/// pixel-exactly by [`vectorize_grayscale`] instead. When the outlines exceed
/// the vertex or command budget the level count is halved until they fit,
/// with a warning.
///
/// # Path coordinates
///
/// The curves are written in whole units of a fraction of a pixel
/// ([`RasterFidelity::path_units`]: a quarter pixel here) as compact relative
/// path data, and each path carries the matching `scale` in its `transform`.
/// The pixel-exact paths of a one- or two-valued image, and the paper
/// rectangle drawn when the lightest band is not white, are written in whole
/// pixels with absolute commands and an identity `transform` instead. Read
/// every path's `transform`, or trace with
/// [`ToneTraceOptions::uniform_units`] to get one grid and one form for every
/// path. A layer with nothing in it is left out, so an all-white image gives
/// a page with no nodes.
pub fn vectorize_tones(width: usize, height: usize, pixels: &[u8], levels: u8) -> Result<Page> {
    vectorize_tones_at(width, height, pixels, levels, RasterFidelity::Standard)
}

/// [`vectorize_tones`] at a chosen [`RasterFidelity`].
pub fn vectorize_tones_at(
    width: usize,
    height: usize,
    pixels: &[u8],
    levels: u8,
    fidelity: RasterFidelity,
) -> Result<Page> {
    vectorize_tones_with(width, height, pixels, levels, fidelity.settings())
}

/// A rectangle of a larger image traced on its own, as one of a grid of tiles
/// that together cover the image.
///
/// The trace reads `margin` pixels of the image around the tile, so the blur
/// correction and the outlines near the tile's edges see what lies beyond
/// them, and draws only what falls inside the tile, in the tile's own
/// coordinates (its top-left corner at 0, 0). Neighbouring tiles therefore
/// meet along the same edge instead of each closing its outlines short of it,
/// which leaves a thin light seam between them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TraceTile {
    /// Left edge, in pixels of the whole image.
    pub x: usize,
    /// Top edge, in pixels of the whole image.
    pub y: usize,
    pub width: usize,
    pub height: usize,
    /// Pixels of the surrounding image read on each side, where the image
    /// has them. `None` reads [`RasterFidelity::tile_margin`], which is what
    /// makes the outlines inside the tile follow the same contours as a trace
    /// of the whole image. `Some(0)` traces the tile as if it were the whole
    /// image.
    pub margin: Option<usize>,
}

impl TraceTile {
    /// The tile at (`x`, `y`) of `width` x `height` pixels, with the default
    /// margin.
    pub fn new(x: usize, y: usize, width: usize, height: usize) -> Self {
        Self {
            x,
            y,
            width,
            height,
            margin: None,
        }
    }
}

/// What [`vectorize_tones_with_options`] traces and how.
#[derive(Clone, Debug, PartialEq)]
pub struct ToneTraceOptions {
    /// Gray levels, black included, from 1 to [`MAX_RASTER_TONES`], as in
    /// [`vectorize_tones`]. Ignored when `thresholds` is set.
    pub levels: u8,
    pub fidelity: RasterFidelity,
    /// Band boundaries in gray levels, ascending, used instead of boundaries
    /// fitted to the image. One value traces a single black outline around
    /// what is darker than it, as one level does at 128. More values make
    /// one band more than there are values, each filled with the mean of the
    /// image inside it, the lightest being the paper. Passing the same
    /// boundaries to every tile of an image keeps a gray from being cut
    /// differently from one tile to the next.
    ///
    /// Like fitted boundaries, they apply to the blur-corrected image, and a
    /// one- or two-valued image is cut at the first of them. A trace with
    /// fixed boundaries that exceeds the vector budget fails instead of
    /// dropping levels.
    pub thresholds: Option<Vec<f32>>,
    /// When the trace has a single boundary (one level, or one threshold),
    /// clamp the image to this many gray levels either side of it before
    /// tracing. Only that boundary is drawn, and the blur correction
    /// overshoots most at strong edges far from it: clamping keeps that
    /// overshoot from moving the outline, so the outline follows the pixels
    /// darker than the boundary more closely. Measured on a 512-pixel
    /// illustration, the share of dark pixels outlined (IoU) at a boundary of
    /// 60 rose from 0.906 without a window to 0.944 with 32 and 0.924 with
    /// 64; narrower windows also make edges between pixels less smooth. Not
    /// used with more than one boundary.
    pub threshold_window: Option<f32>,
    /// Trace only this part of the image; see [`TraceTile`].
    pub tile: Option<TraceTile>,
    /// Write every path on the same grid and in the same form: the
    /// pixel-exact paths of one- and two-valued images and the paper
    /// rectangle are then written like the curves, in compact relative data of
    /// [`RasterFidelity::path_units`] per pixel with the matching `scale` as
    /// their `transform`.
    pub uniform_units: bool,
    /// Measure how closely the outlines follow the image; see
    /// [`ToneTrace::accuracy`].
    pub measure_accuracy: bool,
}

impl ToneTraceOptions {
    /// `levels` gray levels of the whole image at standard fidelity, written
    /// as [`vectorize_tones`] writes them.
    pub fn new(levels: u8) -> Self {
        Self {
            levels,
            fidelity: RasterFidelity::Standard,
            thresholds: None,
            threshold_window: None,
            tile: None,
            uniform_units: false,
            measure_accuracy: false,
        }
    }
}

/// The result of [`vectorize_tones_with_options`].
#[derive(Clone, Debug)]
pub struct ToneTrace {
    /// The traced page, as large as the tile when one was given.
    pub page: Page,
    /// Present when [`ToneTraceOptions::measure_accuracy`] was set.
    pub accuracy: Option<TraceAccuracy>,
}

/// How closely a trace follows the image it was made from.
///
/// Every outlined layer covers what is darker than its boundary. Its outline,
/// as written (vertices rounded to the path grid and curves flattened), is
/// filled the way an anti-aliasing renderer fills it, and a pixel counts as
/// in the layer when more than half of it is covered. That is compared with
/// the source pixels darker than the same boundary. It counts what the blur
/// correction, the dropped specks, the curve fitting and the tile edges
/// change, without writing or rendering the SVG.
#[derive(Clone, Debug, PartialEq)]
pub struct TraceAccuracy {
    /// Share of the pixels shown in a different band from the one their
    /// source value falls in.
    pub mismatch: f64,
    /// One entry per outlined layer, darkest first; the paper has none.
    pub layers: Vec<LayerAccuracy>,
}

/// How closely one layer of a trace follows the image; see [`TraceAccuracy`].
#[derive(Clone, Debug, PartialEq)]
pub struct LayerAccuracy {
    /// The layer stands for the pixels darker than this, in gray levels.
    pub threshold: f32,
    /// Intersection over union of the outlined pixels and the source pixels
    /// darker than `threshold`; 1 when both are empty.
    pub iou: f64,
    /// Share of all pixels in one of the two but not the other.
    pub mismatch: f64,
}

/// [`vectorize_tones`] with the boundaries, tile, path form and accuracy
/// measurement of `options`.
pub fn vectorize_tones_with_options(
    width: usize,
    height: usize,
    pixels: &[u8],
    options: &ToneTraceOptions,
) -> Result<ToneTrace> {
    trace_tones(width, height, pixels, options, options.fidelity.settings())
}

fn vectorize_tones_with(
    width: usize,
    height: usize,
    pixels: &[u8],
    levels: u8,
    settings: TraceSettings,
) -> Result<Page> {
    trace_tones(
        width,
        height,
        pixels,
        &ToneTraceOptions::new(levels),
        settings,
    )
    .map(|trace| trace.page)
}

fn trace_tones(
    width: usize,
    height: usize,
    pixels: &[u8],
    options: &ToneTraceOptions,
    settings: TraceSettings,
) -> Result<ToneTrace> {
    let requested = options.levels.clamp(1, MAX_RASTER_TONES);
    let pixel_count = validate_dimensions(width, height)?;
    check_pixel_buffer(pixels, pixel_count)?;
    let pixels = &pixels[..pixel_count];
    let thresholds = options
        .thresholds
        .as_deref()
        .map(checked_thresholds)
        .transpose()?;
    let region = TraceRegion::new(width, height, options.tile, settings.precompensation)?;
    let [_, _, tile_width, tile_height] = region.tile;
    let source = region.tile_of_image(pixels);
    let units = options.uniform_units.then_some(settings.units);
    let mut page = Page::new(1, tile_width as f64, tile_height as f64, "vectorized");

    if is_two_valued(&source) {
        let threshold = thresholds.map_or(f32::from(INK_THRESHOLD), |values| values[0]);
        page.nodes.extend(pixel_exact_path(
            tile_width,
            tile_height,
            |x, y| f32::from(source[y * tile_width + x]) < threshold,
            units,
        )?);
        // The rectangles are the source pixels darker than the threshold.
        let accuracy = options.measure_accuracy.then(|| TraceAccuracy {
            mismatch: 0.0,
            layers: vec![LayerAccuracy {
                threshold,
                iou: 1.0,
                mismatch: 0.0,
            }],
        });
        return Ok(ToneTrace { page, accuracy });
    }

    let [_, _, context_width, context_height] = region.context;
    let mut context = region.context_of(pixels);
    let single_boundary = match thresholds {
        Some([threshold]) => Some(*threshold),
        Some(_) => None,
        None => (requested == 1).then_some(f32::from(INK_THRESHOLD)),
    };
    if let (Some(window), Some(boundary)) = (options.threshold_window, single_boundary) {
        if !(window.is_finite() && window > 0.0) {
            return Err(Error::InvalidInput(
                "a threshold window must be a positive number of gray levels".into(),
            ));
        }
        let (low, high) = (boundary - window, boundary + window);
        context = Cow::Owned(
            context
                .iter()
                .map(|&value| f32::from(value).clamp(low, high).round().clamp(0.0, 255.0) as u8)
                .collect(),
        );
    }
    let field = precompensate(
        context_width,
        context_height,
        &context,
        settings.precompensation,
        settings.overdrive,
    );
    let tile_field = region.tile_of_context(&field);
    let mut levels = requested;
    let (bands, traced) = loop {
        let bands = match thresholds {
            Some(values) => threshold_bands(&tile_field, values),
            None if levels == 1 => ink_bands(f32::from(INK_THRESHOLD)),
            None => tone_bands(&tile_field, usize::from(levels)),
        };
        match trace_layers(
            &region,
            &field,
            &bands,
            &settings,
            units,
            options.measure_accuracy,
        ) {
            Ok(traced) => break (bands, traced),
            Err(Error::LimitExceeded(_)) if thresholds.is_none() && levels > 1 => levels /= 2,
            Err(error) => return Err(error),
        }
    };
    page.nodes = traced.nodes;
    if levels < requested {
        page.warn(format!(
            "raster image is too detailed for {requested} tone levels within the vector budget; traced {levels} instead"
        ));
    }
    let accuracy = options.measure_accuracy.then(|| {
        measure_accuracy(
            &source,
            tile_width,
            tile_height,
            &bands[..bands.len() - 1],
            &traced.outlines,
        )
    });
    Ok(ToneTrace { page, accuracy })
}

fn checked_thresholds(values: &[f32]) -> Result<&[f32]> {
    if values.is_empty() || values.len() >= usize::from(MAX_RASTER_TONES) {
        return Err(Error::InvalidInput(format!(
            "tone thresholds must number from 1 to {}",
            MAX_RASTER_TONES - 1
        )));
    }
    if values
        .iter()
        .any(|value| !(value.is_finite() && *value > 0.0 && *value < 256.0))
    {
        return Err(Error::InvalidInput(
            "tone thresholds must be gray levels between 0 and 256".into(),
        ));
    }
    if values.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(Error::InvalidInput(
            "tone thresholds must be in ascending order".into(),
        ));
    }
    Ok(values)
}

/// The part of the image a trace reads and the part it draws.
struct TraceRegion {
    /// Width of the whole image.
    image_width: usize,
    /// What is read, as `[x, y, width, height]` in the image.
    context: [usize; 4],
    /// What is drawn, as `[x, y, width, height]` within the context.
    tile: [usize; 4],
    /// The tile's edges `[left, top, right, bottom]` in context coordinates
    /// where the context reaches past them; infinite where it does not, so
    /// outlines there close as they would at the edge of the image.
    clip: [f64; 4],
}

impl TraceRegion {
    fn new(
        width: usize,
        height: usize,
        tile: Option<TraceTile>,
        precompensation: usize,
    ) -> Result<Self> {
        let Some(tile) = tile else {
            return Ok(Self {
                image_width: width,
                context: [0, 0, width, height],
                tile: [0, 0, width, height],
                clip: [
                    f64::NEG_INFINITY,
                    f64::NEG_INFINITY,
                    f64::INFINITY,
                    f64::INFINITY,
                ],
            });
        };
        let right = tile.x.checked_add(tile.width);
        let bottom = tile.y.checked_add(tile.height);
        if tile.width == 0
            || tile.height == 0
            || right.is_none_or(|right| right > width)
            || bottom.is_none_or(|bottom| bottom > height)
        {
            return Err(Error::InvalidInput(format!(
                "trace tile {}x{} at {},{} is empty or outside the {width}x{height} image",
                tile.width, tile.height, tile.x, tile.y
            )));
        }
        let (right, bottom) = (tile.x + tile.width, tile.y + tile.height);
        let margin = tile.margin.unwrap_or(precompensation + 1);
        let left = tile.x.saturating_sub(margin);
        let top = tile.y.saturating_sub(margin);
        let context_right = right.saturating_add(margin).min(width);
        let context_bottom = bottom.saturating_add(margin).min(height);
        let (x, y) = (tile.x - left, tile.y - top);
        let edge = |reaches: bool, at: usize, open: f64| if reaches { at as f64 } else { open };
        Ok(Self {
            image_width: width,
            context: [left, top, context_right - left, context_bottom - top],
            tile: [x, y, tile.width, tile.height],
            clip: [
                edge(left < tile.x, x, f64::NEG_INFINITY),
                edge(top < tile.y, y, f64::NEG_INFINITY),
                edge(context_right > right, x + tile.width, f64::INFINITY),
                edge(context_bottom > bottom, y + tile.height, f64::INFINITY),
            ],
        })
    }

    fn clips(&self) -> bool {
        self.clip.iter().any(|edge| edge.is_finite())
    }

    /// The context's part of the whole image.
    fn context_of<'a, T: Copy>(&self, image: &'a [T]) -> Cow<'a, [T]> {
        crop(image, self.image_width, self.context)
    }

    /// The tile's part of the whole image.
    fn tile_of_image<'a, T: Copy>(&self, image: &'a [T]) -> Cow<'a, [T]> {
        let [left, top, _, _] = self.context;
        let [x, y, width, height] = self.tile;
        crop(image, self.image_width, [left + x, top + y, width, height])
    }

    /// The tile's part of a buffer the size of the context.
    fn tile_of_context<'a, T: Copy>(&self, context: &'a [T]) -> Cow<'a, [T]> {
        crop(context, self.context[2], self.tile)
    }
}

/// The `[x, y, width, height]` part of a row-major buffer `stride` wide.
fn crop<T: Copy>(buffer: &[T], stride: usize, rect: [usize; 4]) -> Cow<'_, [T]> {
    let [x, y, width, height] = rect;
    if x == 0 && y == 0 && width == stride && buffer.len() == width * height {
        return Cow::Borrowed(buffer);
    }
    let mut part = Vec::with_capacity(width * height);
    for row in y..y + height {
        part.extend_from_slice(&buffer[row * stride + x..row * stride + x + width]);
    }
    Cow::Owned(part)
}

/// What [`trace_layers`] produced.
struct TracedLayers {
    nodes: Vec<Node>,
    /// The written outline of each band but the paper, darkest first, in
    /// tile pixels; empty unless recorded.
    outlines: Vec<Vec<Vec<contour::Point>>>,
}

fn trace_layers(
    region: &TraceRegion,
    field: &[f32],
    bands: &[ToneBand],
    settings: &TraceSettings,
    uniform_units: Option<f64>,
    record: bool,
) -> Result<TracedLayers> {
    // Darkest band first; the last one is the paper and needs no outline.
    let (paper, bands) = bands.split_last().expect("at least ink and paper");
    let [_, _, context_width, context_height] = region.context;
    let [tile_x, tile_y, tile_width, tile_height] = region.tile;
    let offset = [tile_x as f64, tile_y as f64];
    let clips = region.clips();

    let mut vertex_budget = settings.max_vertices;
    let mut commands = 0usize;
    let mut nodes = Vec::with_capacity(bands.len() + 1);
    let mut outlines = vec![Vec::new(); bands.len()];
    let unit = 1.0 / settings.units;
    let scaled = [unit, 0.0, 0.0, unit, 0.0, 0.0];
    if paper.fill < 255 {
        nodes.push(match uniform_units {
            None => mask_path(
                "vectorized_paper",
                format!("M 0,0 h {tile_width} v {tile_height} h -{tile_width} Z"),
                &gray(paper.fill),
            ),
            Some(units) => {
                let mut writer = contour::PathWriter::new(units, 0.0);
                write_rect(&mut writer, 0, 0, tile_width, tile_height);
                mask_path_scaled(
                    "vectorized_paper",
                    writer.finish(),
                    &gray(paper.fill),
                    scaled,
                )
            }
        });
    }
    // Lightest first, so each darker layer is painted over the ones before.
    for (index, band) in bands.iter().enumerate().rev() {
        let loops = contour::iso_contours(
            context_width,
            context_height,
            |x, y| field[y * context_width + x] - band.upper,
            &mut vertex_budget,
        )?;
        let mut writer = contour::PathWriter::new(settings.units, settings.straight);
        if record {
            writer = writer.recording();
        }
        for points in &loops {
            // Keep or drop the whole loop as a trace of the whole image
            // would, then draw only its part inside the tile.
            let area = contour::polygon_area(points).abs();
            if area < settings.min_area {
                continue;
            }
            if area < settings.speck_area {
                let depth = loop_depth(points, context_width, context_height, field, band.upper);
                if area * depth * depth < settings.speck_energy {
                    continue;
                }
            }
            if clips {
                let inside: Vec<contour::Point> = contour::clip_to_rect(points, region.clip)
                    .into_iter()
                    .map(|point| [point[0] - offset[0], point[1] - offset[1]])
                    .collect();
                if !inside.is_empty() {
                    contour::fit_loop(&inside, settings.tolerance, &mut writer);
                }
            } else {
                contour::fit_loop(points, settings.tolerance, &mut writer);
            }
        }
        commands = commands.saturating_add(writer.commands());
        if commands > settings.max_commands {
            return Err(Error::LimitExceeded(format!(
                "raster vectorization exceeds {} path commands",
                settings.max_commands
            )));
        }
        outlines[index] = writer.take_outline();
        let data = writer.finish();
        if data.is_empty() {
            continue;
        }
        let id = if index == 0 {
            "vectorized_path".to_string()
        } else {
            format!("vectorized_tone_{index}")
        };
        nodes.push(mask_path_scaled(&id, data, &gray(band.fill), scaled));
    }
    Ok(TracedLayers { nodes, outlines })
}

/// Compares each band's written outline with the source pixels darker than
/// its boundary; see [`TraceAccuracy`]. `bands` are the outlined ones,
/// darkest first, without the paper.
fn measure_accuracy(
    source: &[u8],
    width: usize,
    height: usize,
    bands: &[ToneBand],
    outlines: &[Vec<Vec<contour::Point>>],
) -> TraceAccuracy {
    const PAPER: u8 = u8::MAX;
    let count = source.len();
    let mut shown = vec![PAPER; count];
    let mut expected = vec![PAPER; count];
    let mut layers = Vec::with_capacity(bands.len());
    for (index, (band, outline)) in bands.iter().zip(outlines).enumerate() {
        let coverage = contour::area_coverage(outline, width, height);
        let (mut both, mut either) = (0usize, 0usize);
        for pixel in 0..count {
            // Rendered, a pixel more than half covered is darker than the
            // middle of the band's edge.
            let traced = coverage[pixel] > 0.5;
            let darker = f32::from(source[pixel]) < band.upper;
            both += usize::from(traced && darker);
            either += usize::from(traced || darker);
            // The darkest layer covering a pixel is the one it shows.
            if traced && shown[pixel] == PAPER {
                shown[pixel] = index as u8;
            }
            if darker && expected[pixel] == PAPER {
                expected[pixel] = index as u8;
            }
        }
        layers.push(LayerAccuracy {
            threshold: band.upper,
            iou: if either == 0 {
                1.0
            } else {
                both as f64 / either as f64
            },
            mismatch: (either - both) as f64 / count as f64,
        });
    }
    let differ = shown
        .iter()
        .zip(&expected)
        .filter(|(shown, expected)| shown != expected)
        .count();
    TraceAccuracy {
        mismatch: differ as f64 / count as f64,
        layers,
    }
}

/// How far, in gray levels, the image enclosed by a small loop goes past the
/// loop's own level: the depth of the dip (or height of the bump) the loop
/// outlines. Infinite when no pixel centre lies inside, so that such a loop
/// is never mistaken for a speck.
fn loop_depth(
    points: &[contour::Point],
    width: usize,
    height: usize,
    field: &[f32],
    level: f32,
) -> f64 {
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for point in points {
        min_x = min_x.min(point[0]);
        max_x = max_x.max(point[0]);
        min_y = min_y.min(point[1]);
        max_y = max_y.max(point[1]);
    }
    let first_column = (min_x - 0.5).ceil().max(0.0) as usize;
    let first_row = (min_y - 0.5).ceil().max(0.0) as usize;
    let last_column = ((max_x - 0.5).floor().max(0.0) as usize).min(width - 1);
    let last_row = ((max_y - 0.5).floor().max(0.0) as usize).min(height - 1);
    let mut depth: Option<f32> = None;
    for row in first_row..=last_row {
        let y = row as f64 + 0.5;
        for column in first_column..=last_column {
            let x = column as f64 + 0.5;
            // Even-odd ray cast towards +x.
            let mut inside = false;
            for (index, a) in points.iter().enumerate() {
                let b = points[(index + 1) % points.len()];
                if (a[1] > y) != (b[1] > y) && x < a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
                {
                    inside = !inside;
                }
            }
            if inside {
                let value = field[row * width + column].clamp(0.0, 255.0);
                let distance = (value - level).abs();
                depth = Some(depth.map_or(distance, |deepest| deepest.max(distance)));
            }
        }
    }
    depth.map_or(f64::INFINITY, f64::from)
}

fn gray(value: u8) -> String {
    format!("#{value:02X}{value:02X}{value:02X}")
}

/// The image whose rendering reproduces `pixels`.
///
/// Bands are bounded by iso-lines of the bilinear interpolant between pixel
/// centres, and a renderer then averages what falls inside each output pixel.
/// Together that convolves the image with a (1, 6, 1) / 8 kernel per axis,
/// which is enough to turn a one-pixel black stroke into a 25 % gray one.
/// Van Cittert iteration inverts the blur: starting from the image itself,
/// each pass adds back the difference between the image and the blurred
/// estimate.
///
/// The estimate is a field to take iso-lines of, not an image to show, so it
/// may leave the displayable range by `overdrive` gray levels. That is what
/// lets a hairline keep its ink: between a centre at black and neighbours at
/// white the darkest iso-lines enclose only a sliver, while a centre below
/// black pushes them out to the width the stroke really has. The bound keeps
/// ringing from building up.
fn precompensate(
    width: usize,
    height: usize,
    pixels: &[u8],
    iterations: usize,
    overdrive: f32,
) -> Vec<f32> {
    let mut estimate: Vec<f32> = pixels.iter().map(|&value| f32::from(value)).collect();
    let mut rows = vec![0f32; pixels.len()];
    for _ in 0..iterations {
        for y in 0..height {
            let row = &estimate[y * width..(y + 1) * width];
            for x in 0..width {
                let left = row[x.saturating_sub(1)];
                let right = row[(x + 1).min(width - 1)];
                rows[y * width + x] = (left + 6.0 * row[x] + right) / 8.0;
            }
        }
        for y in 0..height {
            let up = y.saturating_sub(1) * width;
            let here = y * width;
            let down = (y + 1).min(height - 1) * width;
            for x in 0..width {
                let blurred = (rows[up + x] + 6.0 * rows[here + x] + rows[down + x]) / 8.0;
                let corrected = estimate[here + x] + (f32::from(pixels[here + x]) - blurred);
                estimate[here + x] = corrected.clamp(-overdrive, 255.0 + overdrive);
            }
        }
    }
    estimate
}

fn is_two_valued(pixels: &[u8]) -> bool {
    let first = pixels[0];
    let mut second = None;
    for &value in pixels {
        if value == first {
            continue;
        }
        match second {
            None => second = Some(value),
            Some(other) if other == value => {}
            Some(_) => return false,
        }
    }
    true
}

struct ToneBand {
    /// Iso-level of the band's outer edge: pixels darker than this are inside.
    upper: f32,
    fill: u8,
}

/// Splits the luminance range into `bands` bands with Lloyd-Max quantization
/// over the image histogram: each fill is the mean of its band and each
/// boundary lies midway between neighbouring fills. Darkest band first.
///
/// The histogram is that of the corrected field, not of the source image:
/// the field's over- and undershoot at edges is what makes the rendering
/// match the source, so painting bands with source means would undo it.
fn tone_bands(field: &[f32], bands: usize) -> Vec<ToneBand> {
    let histogram = histogram(field);
    let (low, high) = (0.0, 256.0);
    let mut bounds: Vec<f64> = (0..=bands)
        .map(|k| low + (high - low) * k as f64 / bands as f64)
        .collect();
    let mut fills = vec![0.0; bands];
    for _ in 0..64 {
        fills = band_means(&histogram, &bounds);
        let mut moved = 0.0f64;
        for k in 1..bands {
            let boundary = (fills[k - 1] + fills[k]) / 2.0;
            moved = moved.max((boundary - bounds[k]).abs());
            bounds[k] = boundary;
        }
        if moved < 0.05 {
            break;
        }
    }
    bands_from(&bounds, &fills)
}

/// One black band below `threshold` and white paper above it.
fn ink_bands(threshold: f32) -> Vec<ToneBand> {
    vec![
        ToneBand {
            upper: threshold,
            fill: 0,
        },
        ToneBand {
            upper: 256.0,
            fill: 255,
        },
    ]
}

/// Bands between caller-given boundaries, each filled with the mean of the
/// field inside it; one boundary is ink and paper. Darkest band first.
fn threshold_bands(field: &[f32], thresholds: &[f32]) -> Vec<ToneBand> {
    if let [threshold] = thresholds {
        return ink_bands(*threshold);
    }
    let bounds: Vec<f64> = std::iter::once(0.0)
        .chain(thresholds.iter().map(|&value| f64::from(value)))
        .chain(std::iter::once(256.0))
        .collect();
    bands_from(&bounds, &band_means(&histogram(field), &bounds))
}

fn histogram(field: &[f32]) -> [u64; 256] {
    let mut histogram = [0u64; 256];
    for &value in field {
        histogram[value.round().clamp(0.0, 255.0) as usize] += 1;
    }
    histogram
}

/// The mean gray of each band between consecutive `bounds`, or its middle
/// when the image has no pixels in it.
fn band_means(histogram: &[u64; 256], bounds: &[f64]) -> Vec<f64> {
    bounds
        .windows(2)
        .map(|band| {
            let (from, to) = (band[0].ceil() as usize, (band[1].ceil() as usize).min(256));
            let (mut weight, mut sum) = (0u64, 0.0);
            for (value, &weight_at) in histogram.iter().enumerate().take(to).skip(from) {
                weight += weight_at;
                sum += weight_at as f64 * value as f64;
            }
            if weight == 0 {
                (band[0] + band[1]) / 2.0
            } else {
                sum / weight as f64
            }
        })
        .collect()
}

fn bands_from(bounds: &[f64], fills: &[f64]) -> Vec<ToneBand> {
    fills
        .iter()
        .enumerate()
        .map(|(k, fill)| ToneBand {
            upper: bounds[k + 1] as f32,
            fill: fill.round().clamp(0.0, 255.0) as u8,
        })
        .collect()
}

fn check_pixel_buffer(pixels: &[u8], pixel_count: usize) -> Result<()> {
    if pixels.len() < pixel_count {
        return Err(Error::InvalidInput(format!(
            "raster pixel buffer has {} bytes; expected at least {pixel_count}",
            pixels.len()
        )));
    }
    Ok(())
}

fn mask_path(id: &str, d: String, fill: &str) -> Node {
    mask_path_scaled(id, d, fill, IDENTITY)
}

fn mask_path_scaled(id: &str, d: String, fill: &str, transform: [f64; 6]) -> Node {
    Node::Path {
        id: id.to_string(),
        d,
        fill_rule: "evenodd".to_string(),
        fill: Paint::solid(fill),
        stroke: Stroke::default(),
        transform,
        clip_id: None,
        meta: SourceMeta::default(),
    }
}

/// Traces the set pixels of a mask as rectangles, merging vertically adjacent
/// identical row runs. `budget` is the number of rectangles still allowed and
/// is shared between the layers of one page.
fn trace_mask(
    width: usize,
    height: usize,
    budget: &mut usize,
    is_dark: impl Fn(usize, usize) -> bool,
    mut rectangle: impl FnMut(ActiveSpan),
) -> Result<()> {
    let mut active_spans: Vec<ActiveSpan> = Vec::new();
    let mut row_spans: Vec<(usize, usize)> = Vec::new();
    let mut next_active: Vec<ActiveSpan> = Vec::new();
    let mut matched_row_indices: Vec<bool> = Vec::new();
    let mut emit = |span: ActiveSpan| -> Result<()> {
        if *budget == 0 {
            return Err(Error::LimitExceeded(format!(
                "raster vectorization exceeds {MAX_VECTOR_SPANS} path spans"
            )));
        }
        *budget -= 1;
        rectangle(span);
        Ok(())
    };

    // 2D greedy vertical span merging
    for y in 0..height {
        row_spans.clear();
        let mut in_run = false;
        let mut run_start = 0;

        for x in 0..width {
            let dark = is_dark(x, y);
            if dark && !in_run {
                in_run = true;
                run_start = x;
            } else if !dark && in_run {
                in_run = false;
                if row_spans.len() >= MAX_VECTOR_SPANS {
                    return Err(Error::LimitExceeded(format!(
                        "raster row exceeds {MAX_VECTOR_SPANS} vector spans"
                    )));
                }
                row_spans.push((run_start, x - run_start));
            }
        }
        if in_run {
            if row_spans.len() >= MAX_VECTOR_SPANS {
                return Err(Error::LimitExceeded(format!(
                    "raster row exceeds {MAX_VECTOR_SPANS} vector spans"
                )));
            }
            row_spans.push((run_start, width - run_start));
        }

        next_active.clear();
        matched_row_indices.clear();
        matched_row_indices.resize(row_spans.len(), false);

        for mut span in active_spans.drain(..) {
            if let Ok(idx) = row_spans.binary_search(&(span.x, span.width))
                && !matched_row_indices[idx]
            {
                span.height += 1;
                next_active.push(span);
                matched_row_indices[idx] = true;
            } else {
                emit(span)?;
            }
        }

        for (idx, &(rx, rw)) in row_spans.iter().enumerate() {
            if !matched_row_indices[idx] {
                next_active.push(ActiveSpan {
                    x: rx,
                    width: rw,
                    y,
                    height: 1,
                });
            }
        }

        std::mem::swap(&mut active_spans, &mut next_active);
    }

    for span in active_spans {
        emit(span)?;
    }
    Ok(())
}

struct BmpChannelMasks {
    red: u32,
    green: u32,
    blue: u32,
    alpha: u32,
}

/// The bit masks of a 16- or 32-bit BMP: the defaults of BI_RGB (5-5-5 and
/// 8-8-8 with a spare byte), or the masks that follow a BITMAPINFOHEADER or
/// sit inside a V2-V5 header for BI_BITFIELDS.
fn bmp_channel_masks(bytes: &[u8], bpp: u16, compression: u32) -> Result<BmpChannelMasks> {
    if compression == 0 {
        return Ok(if bpp == 32 {
            BmpChannelMasks {
                red: 0x00FF_0000,
                green: 0x0000_FF00,
                blue: 0x0000_00FF,
                alpha: 0xFF00_0000,
            }
        } else {
            BmpChannelMasks {
                red: 0x7C00,
                green: 0x03E0,
                blue: 0x001F,
                alpha: 0,
            }
        });
    }
    let header_size = bytes
        .get(14..18)
        .and_then(|value| value.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| Error::InvalidInput("BMP header too short".into()))?
        as usize;
    let read = |index: usize| {
        bytes
            .get(54 + index * 4..58 + index * 4)
            .and_then(|value| value.try_into().ok())
            .map(u32::from_le_bytes)
    };
    let red = read(0).ok_or_else(|| Error::InvalidInput("BMP bit masks are missing".into()))?;
    let green = read(1).ok_or_else(|| Error::InvalidInput("BMP bit masks are missing".into()))?;
    let blue = read(2).ok_or_else(|| Error::InvalidInput("BMP bit masks are missing".into()))?;
    // The alpha mask is part of V3+ headers (56 bytes or more); a plain
    // BITMAPINFOHEADER is followed by three masks only.
    let alpha = if header_size >= 56 {
        read(3).unwrap_or(0)
    } else {
        0
    };
    if red == 0 && green == 0 && blue == 0 {
        return Err(Error::InvalidInput("BMP bit masks are all zero".into()));
    }
    Ok(BmpChannelMasks {
        red,
        green,
        blue,
        alpha,
    })
}

/// One channel of a masked BMP pixel, widened to 0-255.
fn scale_bmp_channel(value: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let maximum = u64::from(mask >> shift);
    let sample = u64::from((value & mask) >> shift);
    ((sample * 255 + maximum / 2) / maximum) as u8
}

fn decode_bmp(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>)> {
    if bytes.len() < 54 || &bytes[0..2] != b"BM" {
        return Err(Error::InvalidInput(
            "invalid BMP signature or header".into(),
        ));
    }
    let pixel_offset = u32::from_le_bytes(
        bytes[10..14]
            .try_into()
            .map_err(|_| Error::InvalidInput("BMP header too short".into()))?,
    ) as usize;
    let width = i32::from_le_bytes(
        bytes[18..22]
            .try_into()
            .map_err(|_| Error::InvalidInput("BMP header too short".into()))?,
    );
    let raw_height = i32::from_le_bytes(
        bytes[22..26]
            .try_into()
            .map_err(|_| Error::InvalidInput("BMP header too short".into()))?,
    );
    let bpp = u16::from_le_bytes(
        bytes[28..30]
            .try_into()
            .map_err(|_| Error::InvalidInput("BMP header too short".into()))?,
    );
    let compression = u32::from_le_bytes(
        bytes[30..34]
            .try_into()
            .map_err(|_| Error::InvalidInput("BMP header too short".into()))?,
    );

    if width <= 0 || raw_height == 0 {
        return Err(Error::InvalidInput("invalid BMP dimensions".into()));
    }
    // BI_RGB, or BI_BITFIELDS (3) / BI_ALPHABITFIELDS (6) for 16- and
    // 32-bit pixels: masks that say which bits hold each channel.
    let bitfields = matches!(compression, 3 | 6) && matches!(bpp, 16 | 32);
    if compression != 0 && !bitfields {
        return Err(Error::Unsupported("compressed BMP not supported".into()));
    }
    let masks = if matches!(bpp, 16 | 32) {
        Some(bmp_channel_masks(bytes, bpp, compression)?)
    } else {
        None
    };

    let w = width as usize;
    let h = raw_height.unsigned_abs() as usize;
    let pixel_count = validate_dimensions(w, h)?;
    let top_down = raw_height < 0;

    let mut palette = Vec::new();
    if bpp <= 8 {
        let bi_size = u32::from_le_bytes(
            bytes[14..18]
                .try_into()
                .map_err(|_| Error::InvalidInput("BMP header too short".into()))?,
        ) as usize;
        let clr_used = if bytes.len() >= 50 {
            u32::from_le_bytes(bytes[46..50].try_into().unwrap_or([0, 0, 0, 0])) as usize
        } else {
            0
        };
        let max_entries = 1usize << (bpp as usize);
        let num_colors = if clr_used > 0 && clr_used <= max_entries {
            clr_used
        } else {
            max_entries
        };
        let palette_offset = 14 + bi_size;
        for i in 0..num_colors {
            let entry_offset = palette_offset + i * 4;
            if entry_offset + 3 < bytes.len() && entry_offset + 3 < pixel_offset {
                let b = bytes[entry_offset] as u32;
                let g = bytes[entry_offset + 1] as u32;
                let r = bytes[entry_offset + 2] as u32;
                let lum = ((r * 299 + g * 587 + b * 114) / 1000) as u8;
                palette.push(lum);
            } else if bpp == 1 {
                palette.push(if i == 0 { 0 } else { 255 });
            } else {
                palette.push((i * 255 / (max_entries - 1).max(1)) as u8);
            }
        }
    }

    let row_stride = match bpp {
        32 => w * 4,
        24 => (w * 3 + 3) & !3,
        16 => (w * 2 + 3) & !3,
        8 => (w + 3) & !3,
        4 => (w.div_ceil(2) + 3) & !3,
        1 => (w.div_ceil(8) + 3) & !3,
        _ => return Err(Error::Unsupported(format!("unsupported BMP bpp: {bpp}"))),
    };

    if bytes.len() < pixel_offset.saturating_add(row_stride.saturating_mul(h)) {
        return Err(Error::InvalidInput("BMP file truncated".into()));
    }

    // A 32-bit BI_RGB file has no alpha channel by the format's definition,
    // yet many writers store one in the spare byte and many leave it zero.
    // Like browsers, read it as alpha only when some pixel sets it.
    let masks = masks.map(|mut masks| {
        if masks.alpha != 0 && compression == 0 {
            let any_alpha = (0..h).any(|row| {
                let start = pixel_offset + row * row_stride;
                (0..w).any(|col| bytes[start + col * 4 + 3] != 0)
            });
            if !any_alpha {
                masks.alpha = 0;
            }
        }
        masks
    });

    let mut gray = vec![0u8; pixel_count];
    for row in 0..h {
        let src_row = if top_down { row } else { h - 1 - row };
        let row_start = pixel_offset + src_row * row_stride;
        let dst_start = row * w;
        match bpp {
            32 | 16 => {
                let masks = masks
                    .as_ref()
                    .expect("masks are read for 16- and 32-bit BMPs");
                let bytes_per_pixel = usize::from(bpp / 8);
                for col in 0..w {
                    let at = row_start + col * bytes_per_pixel;
                    let value = if bpp == 32 {
                        u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
                    } else {
                        u32::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]))
                    };
                    let alpha = if masks.alpha == 0 {
                        255
                    } else {
                        scale_bmp_channel(value, masks.alpha)
                    };
                    gray[dst_start + col] = if alpha < 128 {
                        255
                    } else {
                        let r = scale_bmp_channel(value, masks.red) as u32;
                        let g = scale_bmp_channel(value, masks.green) as u32;
                        let b = scale_bmp_channel(value, masks.blue) as u32;
                        ((r * 299 + g * 587 + b * 114) / 1000) as u8
                    };
                }
            }
            24 => {
                for col in 0..w {
                    let b = bytes[row_start + col * 3];
                    let g = bytes[row_start + col * 3 + 1];
                    let r = bytes[row_start + col * 3 + 2];
                    let lum = ((r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000) as u8;
                    gray[dst_start + col] = lum;
                }
            }
            8 => {
                for col in 0..w {
                    let idx = bytes[row_start + col] as usize;
                    gray[dst_start + col] = palette.get(idx).copied().unwrap_or(idx as u8);
                }
            }
            4 => {
                for col in 0..w {
                    let byte_idx = row_start + col / 2;
                    let nibble = if col % 2 == 0 {
                        (bytes[byte_idx] >> 4) & 0x0F
                    } else {
                        bytes[byte_idx] & 0x0F
                    } as usize;
                    gray[dst_start + col] =
                        palette.get(nibble).copied().unwrap_or((nibble * 17) as u8);
                }
            }
            1 => {
                for col in 0..w {
                    let byte_idx = row_start + col / 8;
                    let bit = ((bytes[byte_idx] >> (7 - (col % 8))) & 1) as usize;
                    gray[dst_start + col] =
                        palette
                            .get(bit)
                            .copied()
                            .unwrap_or(if bit == 0 { 0 } else { 255 });
                }
            }
            _ => unreachable!(),
        }
    }

    Ok((w, h, gray))
}

pub fn decode_tiff(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>)> {
    let mut limits = tiff::decoder::Limits::default();
    limits.decoding_buffer_size = 96 * 1024 * 1024;
    limits.intermediate_buffer_size = 96 * 1024 * 1024;
    let mut decoder = tiff::decoder::Decoder::new(std::io::Cursor::new(bytes))
        .map_err(|e| Error::InvalidInput(format!("TIFF decoder error: {e}")))?
        .with_limits(limits);
    let (width, height) = decoder
        .dimensions()
        .map_err(|e| Error::InvalidInput(format!("TIFF dimensions error: {e}")))?;
    let w = width as usize;
    let h = height as usize;
    let pixel_count = validate_dimensions(w, h)?;
    let result = decoder
        .read_image()
        .map_err(|e| Error::InvalidInput(format!("TIFF read_image error: {e}")))?;
    let mut gray = Vec::with_capacity(pixel_count);

    match result {
        tiff::decoder::DecodingResult::U8(buf) => {
            let colortype = decoder
                .colortype()
                .map_err(|e| Error::InvalidInput(format!("TIFF colortype error: {e}")))?;
            match colortype {
                tiff::ColorType::Gray(8) => {
                    let needed = (w * h).min(buf.len());
                    gray.extend_from_slice(&buf[..needed]);
                    gray.resize(w * h, 255);
                }
                tiff::ColorType::RGB(8) => {
                    for chunk in buf.chunks_exact(3) {
                        let lum = ((chunk[0] as u32 * 299
                            + chunk[1] as u32 * 587
                            + chunk[2] as u32 * 114)
                            / 1000) as u8;
                        gray.push(lum);
                    }
                    gray.resize(w * h, 255);
                }
                tiff::ColorType::RGBA(8) => {
                    for chunk in buf.chunks_exact(4) {
                        if chunk[3] < 128 {
                            gray.push(255);
                        } else {
                            let lum = ((chunk[0] as u32 * 299
                                + chunk[1] as u32 * 587
                                + chunk[2] as u32 * 114)
                                / 1000) as u8;
                            gray.push(lum);
                        }
                    }
                    gray.resize(w * h, 255);
                }
                _ => {
                    let needed = (w * h).min(buf.len());
                    gray.extend_from_slice(&buf[..needed]);
                    gray.resize(w * h, 255);
                }
            }
        }
        _ => {
            gray.resize(w * h, 255);
        }
    }
    Ok((w, h, gray))
}

#[cfg(test)]
mod tests {
    use super::{apply_exif_orientation, jpeg_exif_orientation, vectorize_grayscale};
    use crate::error::Error;

    /// A 2x1 bottom-up BMP: `header_size` bytes of info header, then `masks`
    /// (if the header is 40 bytes), then one row of `pixels`.
    fn bmp(bpp: u16, compression: u32, header_size: u32, masks: &[u32], pixels: &[u8]) -> Vec<u8> {
        let mut info = Vec::new();
        info.extend_from_slice(&header_size.to_le_bytes());
        info.extend_from_slice(&2i32.to_le_bytes());
        info.extend_from_slice(&1i32.to_le_bytes());
        info.extend_from_slice(&1u16.to_le_bytes());
        info.extend_from_slice(&bpp.to_le_bytes());
        info.extend_from_slice(&compression.to_le_bytes());
        info.extend_from_slice(&[0; 20]);
        for mask in masks {
            info.extend_from_slice(&mask.to_le_bytes());
        }
        info.resize(info.len().max(header_size as usize), 0);
        let mut row = pixels.to_vec();
        row.resize(row.len().div_ceil(4) * 4, 0);
        let offset = 14 + info.len() as u32;
        let mut file = b"BM".to_vec();
        file.extend_from_slice(&(offset + row.len() as u32).to_le_bytes());
        file.extend_from_slice(&[0; 4]);
        file.extend_from_slice(&offset.to_le_bytes());
        file.extend_from_slice(&info);
        file.extend_from_slice(&row);
        file
    }

    #[test]
    fn reads_32_bit_bmps_whose_spare_byte_is_zero_as_opaque() {
        // Black then white, spare byte 0 in both: no alpha channel.
        let file = bmp(32, 0, 40, &[], &[0, 0, 0, 0, 255, 255, 255, 0]);
        assert_eq!(super::decode_bmp(&file).unwrap(), (2, 1, vec![0, 255]));
        // Once a pixel sets the byte, it is alpha: the clear black pixel
        // becomes background white.
        let file = bmp(32, 0, 40, &[], &[0, 0, 0, 0, 0, 0, 0, 255]);
        assert_eq!(super::decode_bmp(&file).unwrap(), (2, 1, vec![255, 0]));
    }

    #[test]
    fn reads_bitfield_and_16_bit_bmps() {
        // 16-bit 5-6-5 masks after a BITMAPINFOHEADER: red, then white.
        let file = bmp(
            16,
            3,
            40,
            &[0xF800, 0x07E0, 0x001F],
            &[0x00, 0xF8, 0xFF, 0xFF],
        );
        assert_eq!(super::decode_bmp(&file).unwrap(), (2, 1, vec![76, 255]));
        // 16-bit BI_RGB is 5-5-5: blue, then black.
        let file = bmp(16, 0, 40, &[], &[0x1F, 0x00, 0x00, 0x00]);
        assert_eq!(super::decode_bmp(&file).unwrap(), (2, 1, vec![29, 0]));
        // 32-bit masks inside a V4 header, red in the low byte, with alpha.
        let file = bmp(
            32,
            3,
            108,
            &[0x0000_00FF, 0x0000_FF00, 0x00FF_0000, 0xFF00_0000],
            &[255, 0, 0, 255, 0, 0, 0, 0],
        );
        assert_eq!(super::decode_bmp(&file).unwrap(), (2, 1, vec![76, 255]));
    }

    /// A JPEG prefix whose APP1 segment holds an EXIF IFD0 with only the
    /// Orientation tag, in the given byte order.
    fn jpeg_with_orientation(orientation: u16, big_endian: bool) -> Vec<u8> {
        let u16_bytes = |value: u16| {
            if big_endian {
                value.to_be_bytes()
            } else {
                value.to_le_bytes()
            }
        };
        let u32_bytes = |value: u32| {
            if big_endian {
                value.to_be_bytes()
            } else {
                value.to_le_bytes()
            }
        };
        let mut tiff = Vec::new();
        tiff.extend_from_slice(if big_endian { b"MM" } else { b"II" });
        tiff.extend_from_slice(&u16_bytes(42));
        tiff.extend_from_slice(&u32_bytes(8));
        tiff.extend_from_slice(&u16_bytes(1));
        tiff.extend_from_slice(&u16_bytes(0x0112));
        tiff.extend_from_slice(&u16_bytes(3));
        tiff.extend_from_slice(&u32_bytes(1));
        tiff.extend_from_slice(&u16_bytes(orientation));
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&u32_bytes(0));
        let mut segment = b"Exif\0\0".to_vec();
        segment.extend_from_slice(&tiff);
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xE1];
        jpeg.extend_from_slice(&((segment.len() + 2) as u16).to_be_bytes());
        jpeg.extend_from_slice(&segment);
        jpeg.extend_from_slice(&[0xFF, 0xDA]);
        jpeg
    }

    #[test]
    fn reads_the_exif_orientation_of_a_jpeg() {
        assert_eq!(
            jpeg_exif_orientation(&jpeg_with_orientation(6, false)),
            Some(6)
        );
        assert_eq!(
            jpeg_exif_orientation(&jpeg_with_orientation(8, true)),
            Some(8)
        );
        assert_eq!(jpeg_exif_orientation(&jpeg_with_orientation(9, true)), None);
        assert_eq!(jpeg_exif_orientation(&[0xFF, 0xD8, 0xFF, 0xDA]), None);
        // A segment length that runs past the end is not read.
        assert_eq!(
            jpeg_exif_orientation(&[0xFF, 0xD8, 0xFF, 0xE1, 0xFF, 0xFF]),
            None
        );
    }

    #[test]
    fn turns_a_raster_upright_for_every_exif_orientation() {
        // 3 wide, 2 high:  a b c / d e f
        let pixels = vec![1, 2, 3, 4, 5, 6];
        let expected: [(usize, usize, [u8; 6]); 8] = [
            (3, 2, [1, 2, 3, 4, 5, 6]),
            (3, 2, [3, 2, 1, 6, 5, 4]),
            (3, 2, [6, 5, 4, 3, 2, 1]),
            (3, 2, [4, 5, 6, 1, 2, 3]),
            (2, 3, [1, 4, 2, 5, 3, 6]),
            (2, 3, [4, 1, 5, 2, 6, 3]),
            (2, 3, [6, 3, 5, 2, 4, 1]),
            (2, 3, [3, 6, 2, 5, 1, 4]),
        ];
        for (index, (width, height, upright)) in expected.into_iter().enumerate() {
            let orientation = index as u16 + 1;
            assert_eq!(
                apply_exif_orientation(3, 2, pixels.clone(), Some(orientation)),
                (width, height, upright.to_vec()),
                "orientation {orientation}"
            );
        }
    }

    #[test]
    fn rejects_oversized_raster_dimensions_before_reading_pixels() {
        let error = vectorize_grayscale(5_000, 5_000, &[], 128).unwrap_err();
        assert!(matches!(error, Error::LimitExceeded(_)));
    }

    #[test]
    fn rejects_an_incomplete_pixel_buffer() {
        let error = vectorize_grayscale(2, 2, &[0, 0, 0], 128).unwrap_err();
        assert!(matches!(error, Error::InvalidInput(_)));
    }

    #[test]
    fn rejects_raster_images_with_pathological_vector_complexity() {
        let width = 1_001usize;
        let height = 1_000usize;
        let pixels = (0..width * height)
            .map(|index| {
                let x = index % width;
                let y = index / width;
                if (x + y).is_multiple_of(2) { 0 } else { 255 }
            })
            .collect::<Vec<_>>();

        let error = vectorize_grayscale(width, height, &pixels, 128).unwrap_err();

        assert!(matches!(error, Error::LimitExceeded(_)));
    }
}

#[cfg(test)]
mod tone_tests {
    use super::{
        PRECISE, RasterFidelity, ToneTrace, ToneTraceOptions, TraceSettings, TraceTile,
        trace_tones, vectorize_tones, vectorize_tones_with, vectorize_tones_with_options,
    };
    use crate::ir::Node;

    /// An anti-aliased dark disc on a light-gray panel on white paper.
    fn disc_on_panel(size: usize) -> Vec<u8> {
        let centre = size as f64 / 2.0;
        let radius = size as f64 / 4.0;
        (0..size * size)
            .map(|index| {
                let (x, y) = ((index % size) as f64 + 0.5, (index / size) as f64 + 0.5);
                let distance = ((x - centre).powi(2) + (y - centre).powi(2)).sqrt();
                let coverage = (radius - distance + 0.5).clamp(0.0, 1.0);
                let background = if x > size as f64 * 0.1 && x < size as f64 * 0.9 {
                    180.0
                } else {
                    255.0
                };
                (background * (1.0 - coverage)).round() as u8
            })
            .collect()
    }

    fn paths(page: &crate::ir::Page) -> Vec<(&str, &str)> {
        page.nodes
            .iter()
            .filter_map(|node| match node {
                Node::Path { id, d, .. } => Some((id.as_str(), d.as_str())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn tones_keep_a_gray_panel_under_smooth_ink() {
        let page = vectorize_tones(64, 64, &disc_on_panel(64), 4).unwrap();
        let paths = paths(&page);
        assert_eq!(
            paths.last().unwrap().0,
            "vectorized_path",
            "the darkest band is drawn last"
        );
        assert!(
            paths
                .iter()
                .any(|(id, d)| id.starts_with("vectorized_tone_") && !d.is_empty()),
            "the gray panel has a band of its own"
        );
        let (_, ink) = paths.last().unwrap();
        assert!(ink.contains('c'), "the disc is fitted with curves: {ink}");
        assert!(
            ink.len() < 600,
            "a disc is a run of curves, not a vertex per pixel: {ink}"
        );
        assert!(page.warnings.is_empty());
    }

    #[test]
    fn band_fills_are_the_grays_the_image_has() {
        // Three flat areas: the fills must be those three values, not an even
        // split of the range.
        let pixels: Vec<u8> = (0..60 * 60)
            .map(|index| match index % 60 {
                0..20 => 30,
                20..40 => 170,
                _ => 250,
            })
            .collect();
        let page = vectorize_tones(60, 60, &pixels, 3).unwrap();
        let fills: Vec<String> = page
            .nodes
            .iter()
            .filter_map(|node| match node {
                Node::Path { fill, .. } => Some(format!("{fill:?}")),
                _ => None,
            })
            .collect();
        assert_eq!(fills.len(), 3, "paper, one tone, ink: {fills:?}");
        // Edge correction shifts a band's mean by a level or two at most.
        for (fill, expected) in fills.iter().zip([250i32, 170, 30]) {
            let start = fill.find('#').unwrap() + 1;
            let value = i32::from_str_radix(&fill[start..start + 2], 16).unwrap();
            assert!(
                (value - expected).abs() <= 3,
                "{fill} should be near {expected}"
            );
        }
    }

    /// Black and white bars above and below two flat grays, 110 and 136, with
    /// one pixel of the lighter gray changed to `value`. With four levels, a
    /// band boundary falls midway between the two grays, at 123.
    fn page_with_dot(value: u8) -> Vec<u8> {
        let mut pixels: Vec<u8> = (0..24 * 24)
            .map(|index| match (index / 24, index % 24) {
                (0..4, _) => 0,
                (20.., _) => 250,
                (_, 0..12) => 110,
                _ => 136,
            })
            .collect();
        pixels[24 * 12 + 18] = value;
        pixels
    }

    /// Loops no bigger than a pixel or two: their path data is a handful of
    /// one-digit moves.
    fn specks(page: &crate::ir::Page) -> usize {
        paths(page)
            .iter()
            .flat_map(|(_, d)| d.split('z'))
            .filter(|loop_data| loop_data.starts_with('m') && loop_data.len() < 24)
            .count()
    }

    #[test]
    fn a_shallow_ripple_is_dropped_but_a_small_dark_dot_is_kept() {
        let plain = specks(&vectorize_tones(24, 24, &page_with_dot(136), 4).unwrap());
        // One pixel twelve levels darker dips just under the boundary: noise.
        let ripple = specks(&vectorize_tones(24, 24, &page_with_dot(124), 4).unwrap());
        // One black pixel is a full stop.
        let dot = specks(&vectorize_tones(24, 24, &page_with_dot(0), 4).unwrap());
        let unfiltered = TraceSettings {
            speck_energy: 0.0,
            ..PRECISE
        };
        let kept =
            specks(&vectorize_tones_with(24, 24, &page_with_dot(124), 4, unfiltered).unwrap());
        assert_eq!(plain, 0);
        assert_eq!(kept, 1, "without the filter the dip is outlined");
        assert_eq!(ripple, 0, "a shallow one-pixel dip adds no loop");
        assert_eq!(dot, 2, "a black pixel is outlined in both bands it reaches");
    }

    #[test]
    fn a_hairline_keeps_its_ink_only_when_the_field_may_pass_black() {
        // A black line one pixel wide on white paper.
        let (width, height) = (9, 9);
        let pixels: Vec<u8> = (0..width * height)
            .map(|index| if index % width == 4 { 0 } else { 255 })
            .collect();
        // What a renderer shows of the field's iso-lines: the field blurred
        // by (1, 6, 1) / 8 across the line.
        let shown = |field: &[f32]| {
            let row = &field[4 * width..5 * width];
            (row[3] + 6.0 * row[4] + row[5]) / 8.0
        };
        let bounded = super::precompensate(width, height, &pixels, 4, 0.0);
        let free = super::precompensate(width, height, &pixels, 4, 255.0);
        assert_eq!(bounded[4 * width + 4], 0.0);
        assert!(free[4 * width + 4] < -100.0);
        assert!(shown(&bounded) > 60.0, "clamped at black, the line is gray");
        assert!(shown(&free) < 25.0, "below black, the line is near black");
    }

    #[test]
    fn high_fidelity_keeps_what_standard_leaves_out() {
        use super::{RasterFidelity, vectorize_tones_at};
        let ripple = page_with_dot(124);
        let standard = vectorize_tones_at(24, 24, &ripple, 4, RasterFidelity::Standard).unwrap();
        let high = vectorize_tones_at(24, 24, &ripple, 4, RasterFidelity::High).unwrap();
        assert_eq!(specks(&standard), 0);
        assert_eq!(specks(&high), 1, "the shallow dip is outlined");

        // The finer grid shows in the scale the path data is drawn at.
        let scale = |page: &crate::ir::Page| {
            page.nodes
                .iter()
                .find_map(|node| match node {
                    Node::Path { id, transform, .. } if id == "vectorized_path" => {
                        Some(transform[0])
                    }
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(scale(&standard), 0.25);
        assert_eq!(scale(&high), 0.125);

        let disc = disc_on_panel(64);
        let standard = vectorize_tones_at(64, 64, &disc, 4, RasterFidelity::Standard).unwrap();
        let high = vectorize_tones_at(64, 64, &disc, 4, RasterFidelity::High).unwrap();
        let length =
            |page: &crate::ir::Page| paths(page).iter().map(|(_, d)| d.len()).sum::<usize>();
        assert!(length(&high) > length(&standard));
    }

    #[test]
    fn fidelity_names_round_trip() {
        use super::RasterFidelity;
        assert_eq!(
            RasterFidelity::from_name("standard"),
            Some(RasterFidelity::Standard)
        );
        assert_eq!(
            RasterFidelity::from_name("high"),
            Some(RasterFidelity::High)
        );
        assert_eq!(RasterFidelity::from_name("High"), None);
        assert!(
            RasterFidelity::NAMES
                .iter()
                .all(|name| RasterFidelity::from_name(name).is_some())
        );
        assert_eq!(RasterFidelity::default(), RasterFidelity::Standard);
    }

    #[test]
    fn one_tone_traces_ink_only() {
        let page = vectorize_tones(64, 64, &disc_on_panel(64), 1).unwrap();
        let paths = paths(&page);
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].0, "vectorized_path");
    }

    #[test]
    fn two_valued_images_stay_pixel_exact() {
        let pixels = [0u8, 255, 255, 0];
        let page = vectorize_tones(2, 2, &pixels, 4).unwrap();
        let paths = paths(&page);
        assert_eq!(paths.len(), 1);
        assert!(paths[0].1.starts_with("M 0,0 h 1 v 1"));
    }

    /// Anti-aliased dark discs and strokes of several sizes on a light gray
    /// ground: enough edges crossing tile borders to show a seam.
    fn drawing(size: usize) -> Vec<u8> {
        let discs = [
            (0.3, 0.3, 0.17),
            (0.72, 0.35, 0.09),
            (0.5, 0.75, 0.2),
            (0.15, 0.8, 0.04),
        ];
        (0..size * size)
            .map(|index| {
                let (x, y) = (
                    ((index % size) as f64 + 0.5) / size as f64,
                    ((index / size) as f64 + 0.5) / size as f64,
                );
                let mut ink: f64 = 0.0;
                for (cx, cy, r) in discs {
                    let distance = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
                    ink = ink.max(((r - distance) * size as f64 + 0.5).clamp(0.0, 1.0));
                }
                // A diagonal stroke two pixels wide.
                let off_line = ((x - y) / std::f64::consts::SQRT_2).abs() * size as f64;
                ink = ink.max((1.5 - off_line).clamp(0.0, 1.0));
                (230.0 * (1.0 - ink) + 10.0 * ink).round() as u8
            })
            .collect()
    }

    /// Fine work: a screen of dots growing from left to right, hairlines and a
    /// soft gradient, the kind of page whose tiles most often cut through
    /// detail.
    fn fine_work(size: usize) -> Vec<u8> {
        (0..size * size)
            .map(|index| {
                let (px, py) = ((index % size) as f64 + 0.5, (index / size) as f64 + 0.5);
                let period = 5.0;
                let (cx, cy) = (
                    (px / period).floor() * period + period / 2.0,
                    (py / period).floor() * period + period / 2.0,
                );
                let radius = 0.6 + 1.6 * px / size as f64;
                let distance = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                let mut ink: f64 = (radius - distance + 0.5).clamp(0.0, 1.0);
                if py > size as f64 * 0.6 {
                    ink = 0.0;
                }
                for line in [0.2, 0.47, 0.81] {
                    let off = (px - (line * size as f64 + 0.3 * py)).abs();
                    ink = ink.max((0.9 - off).clamp(0.0, 1.0));
                }
                let ground = 255.0 - 90.0 * (py / size as f64);
                (ground * (1.0 - ink) + 8.0 * ink).round() as u8
            })
            .collect()
    }

    fn options(levels: u8) -> ToneTraceOptions {
        ToneTraceOptions::new(levels)
    }

    #[test]
    fn an_all_white_image_draws_nothing() {
        let white = vec![255u8; 16 * 16];
        assert!(vectorize_tones(16, 16, &white, 1).unwrap().nodes.is_empty());
        assert!(vectorize_tones(16, 16, &white, 8).unwrap().nodes.is_empty());
        assert!(
            super::vectorize_grayscale(16, 16, &white, 128)
                .unwrap()
                .nodes
                .is_empty()
        );
    }

    #[test]
    fn uniform_units_write_every_path_on_the_curve_grid() {
        let transforms = |page: &crate::ir::Page| -> Vec<[f64; 6]> {
            page.nodes
                .iter()
                .filter_map(|node| match node {
                    Node::Path { transform, .. } => Some(*transform),
                    _ => None,
                })
                .collect()
        };
        let uniform = ToneTraceOptions {
            uniform_units: true,
            ..options(1)
        };
        // One value, all dark: a whole-tile rectangle.
        let dark = vectorize_tones_with_options(8, 8, &[20u8; 64], &uniform).unwrap();
        assert_eq!(
            paths(&dark.page),
            [("vectorized_path", "m0 0 32 0v32h-32z")]
        );
        assert_eq!(transforms(&dark.page), [[0.25, 0.0, 0.0, 0.25, 0.0, 0.0]]);
        // Without the option the same tile is written in pixels.
        let plain = vectorize_tones(8, 8, &[20u8; 64], 1).unwrap();
        assert_eq!(paths(&plain)[0].1, "M 0,0 h 8 v 8 h -8 Z ");
        assert_eq!(transforms(&plain)[0][0], 1.0);

        // Two values, and a paper rectangle under gray tones.
        let two: Vec<u8> = (0..64).map(|i| if i % 8 < 3 { 0 } else { 255 }).collect();
        let two = vectorize_tones_with_options(8, 8, &two, &uniform).unwrap();
        assert_eq!(paths(&two.page)[0].1, "m0 0 12 0v32h-12z");
        let panel = vectorize_tones_with_options(
            64,
            64,
            &disc_on_panel(64)
                .iter()
                .map(|&v| v.min(240))
                .collect::<Vec<_>>(),
            &ToneTraceOptions {
                uniform_units: true,
                ..options(4)
            },
        )
        .unwrap();
        assert_eq!(paths(&panel.page)[0].0, "vectorized_paper");
        assert!(
            transforms(&panel.page)
                .iter()
                .all(|transform| transform[0] == 0.25 && transform[3] == 0.25)
        );
        // High fidelity writes eighths.
        let high = vectorize_tones_with_options(
            8,
            8,
            &[20u8; 64],
            &ToneTraceOptions {
                fidelity: RasterFidelity::High,
                ..uniform
            },
        )
        .unwrap();
        assert_eq!(paths(&high.page)[0].1, "m0 0 64 0v64h-64z");
        assert_eq!(RasterFidelity::High.path_units(), 8.0);
    }

    #[test]
    fn a_threshold_moves_the_ink_outline() {
        let pixels = drawing(64);
        let at = |threshold: f32| {
            vectorize_tones_with_options(
                64,
                64,
                &pixels,
                &ToneTraceOptions {
                    thresholds: Some(vec![threshold]),
                    measure_accuracy: true,
                    ..options(1)
                },
            )
            .unwrap()
        };
        // 128 is the level one tone uses on its own.
        let default = vectorize_tones(64, 64, &pixels, 1).unwrap();
        assert_eq!(paths(&at(128.0).page), paths(&default));
        let light = at(200.0);
        let dark = at(40.0);
        let ink = |trace: &ToneTrace| paths(&trace.page)[0].1.len();
        assert_ne!(paths(&light.page), paths(&dark.page));
        assert!(ink(&light) > 0 && ink(&dark) > 0);
        for trace in [&light, &dark] {
            let accuracy = trace.accuracy.as_ref().unwrap();
            assert_eq!(accuracy.layers.len(), 1);
            assert!(accuracy.layers[0].iou > 0.9, "{accuracy:?}");
        }
        assert_eq!(light.accuracy.unwrap().layers[0].threshold, 200.0);
    }

    #[test]
    fn several_thresholds_make_bands_filled_with_their_means() {
        let pixels: Vec<u8> = (0..60 * 60)
            .map(|index| match index % 60 {
                0..20 => 30,
                20..40 => 170,
                _ => 250,
            })
            .collect();
        let trace = vectorize_tones_with_options(
            60,
            60,
            &pixels,
            &ToneTraceOptions {
                thresholds: Some(vec![100.0, 210.0]),
                ..options(8)
            },
        )
        .unwrap();
        let fills: Vec<String> = trace
            .page
            .nodes
            .iter()
            .filter_map(|node| match node {
                Node::Path { fill, .. } => Some(format!("{fill:?}")),
                _ => None,
            })
            .collect();
        assert_eq!(fills.len(), 3, "paper and two bands, whatever levels says");
        for (fill, expected) in fills.iter().zip([250i32, 170, 30]) {
            let start = fill.find('#').unwrap() + 1;
            let value = i32::from_str_radix(&fill[start..start + 2], 16).unwrap();
            assert!((value - expected).abs() <= 3, "{fill} near {expected}");
        }
    }

    #[test]
    fn thresholds_must_be_ascending_gray_levels() {
        for thresholds in [
            vec![],
            vec![0.0],
            vec![256.0],
            vec![f32::NAN],
            vec![120.0, 80.0],
            vec![90.0, 90.0],
            (1..=16).map(|k| k as f32 * 15.0).collect(),
        ] {
            let result = vectorize_tones_with_options(
                4,
                4,
                &[
                    0, 50, 100, 150, 200, 250, 0, 50, 100, 150, 200, 250, 0, 50, 100, 150,
                ],
                &ToneTraceOptions {
                    thresholds: Some(thresholds.clone()),
                    ..options(1)
                },
            );
            assert!(result.is_err(), "{thresholds:?}");
        }
    }

    #[test]
    fn a_threshold_window_applies_to_one_boundary_only() {
        let pixels = drawing(64);
        let trace = |thresholds: Option<Vec<f32>>, window: Option<f32>, levels: u8| {
            vectorize_tones_with_options(
                64,
                64,
                &pixels,
                &ToneTraceOptions {
                    thresholds,
                    threshold_window: window,
                    ..options(levels)
                },
            )
        };
        let plain = trace(Some(vec![100.0]), None, 1).unwrap();
        let windowed = trace(Some(vec![100.0]), Some(16.0), 1).unwrap();
        assert_ne!(paths(&plain.page), paths(&windowed.page));
        // One level is a single boundary at 128.
        assert_ne!(
            paths(&trace(None, Some(16.0), 1).unwrap().page),
            paths(&trace(None, None, 1).unwrap().page)
        );
        // Several boundaries ignore it.
        assert_eq!(
            paths(&trace(Some(vec![80.0, 160.0]), Some(16.0), 1).unwrap().page),
            paths(&trace(Some(vec![80.0, 160.0]), None, 1).unwrap().page)
        );
        assert_eq!(
            paths(&trace(None, Some(16.0), 4).unwrap().page),
            paths(&trace(None, None, 4).unwrap().page)
        );
        for window in [0.0, -4.0, f32::NAN] {
            assert!(trace(Some(vec![100.0]), Some(window), 1).is_err());
        }
    }

    /// The ink outline of `pixels`, traced whole or tile by tile, in image
    /// pixels.
    fn ink_outline(
        pixels: &[u8],
        size: usize,
        tile: usize,
        margin: Option<usize>,
    ) -> Vec<Vec<[f64; 2]>> {
        let mut loops = Vec::new();
        for y in (0..size).step_by(tile) {
            for x in (0..size).step_by(tile) {
                let region = super::TraceRegion::new(
                    size,
                    size,
                    Some(TraceTile {
                        margin,
                        ..TraceTile::new(x, y, tile, tile)
                    }),
                    PRECISE.precompensation,
                )
                .unwrap();
                let [_, _, width, height] = region.context;
                let field = super::precompensate(
                    width,
                    height,
                    &region.context_of(pixels),
                    PRECISE.precompensation,
                    PRECISE.overdrive,
                );
                let traced = super::trace_layers(
                    &region,
                    &field,
                    &super::ink_bands(128.0),
                    &PRECISE,
                    None,
                    true,
                )
                .unwrap();
                for ring in &traced.outlines[0] {
                    loops.push(
                        ring.iter()
                            .map(|p| [p[0] + x as f64, p[1] + y as f64])
                            .collect(),
                    );
                }
            }
        }
        loops
    }

    /// Share of 4x4 subsamples covered differently by two outlines, within a
    /// pixel of a tile edge and elsewhere.
    fn seam_difference(
        a: &[Vec<[f64; 2]>],
        b: &[Vec<[f64; 2]>],
        size: usize,
        tile: usize,
    ) -> (f64, f64) {
        let scale = |loops: &[Vec<[f64; 2]>]| -> Vec<Vec<[f64; 2]>> {
            loops
                .iter()
                .map(|ring| ring.iter().map(|p| [p[0] * 4.0, p[1] * 4.0]).collect())
                .collect()
        };
        let fine = size * 4;
        let (a, b) = (
            super::contour::even_odd_coverage(&scale(a), fine, fine),
            super::contour::even_odd_coverage(&scale(b), fine, fine),
        );
        let near = |v: usize| {
            let pixel = v as f64 / 4.0;
            let edge = (pixel / tile as f64).round() * tile as f64;
            (pixel - edge).abs() <= 1.0 && edge > 0.0 && edge < size as f64
        };
        let (mut band, mut band_total, mut rest, mut rest_total) = (0usize, 0usize, 0usize, 0usize);
        for y in 0..fine {
            for x in 0..fine {
                let differ = a[y * fine + x] != b[y * fine + x];
                if near(x) || near(y) {
                    band += usize::from(differ);
                    band_total += 1;
                } else {
                    rest += usize::from(differ);
                    rest_total += 1;
                }
            }
        }
        (
            band as f64 / band_total as f64,
            rest as f64 / rest_total as f64,
        )
    }

    #[test]
    fn tiles_read_around_themselves_and_meet_without_a_seam() {
        for (pixels, tile) in [(drawing(128), 32), (fine_work(128), 16)] {
            let whole = ink_outline(&pixels, 128, 128, Some(0));
            let (isolated, _) =
                seam_difference(&ink_outline(&pixels, 128, tile, Some(0)), &whole, 128, tile);
            let (band, elsewhere) =
                seam_difference(&ink_outline(&pixels, 128, tile, None), &whole, 128, tile);
            assert!(
                isolated > 0.05,
                "traced alone, tiles part along their edges: {isolated}"
            );
            assert!(
                band < isolated / 4.0 && band < 2.5 * elsewhere + 0.002,
                "with context, the edges differ about as little as the rest: {band} vs {elsewhere}, alone {isolated}"
            );
        }
    }

    #[test]
    fn a_tile_draws_in_its_own_coordinates_and_only_inside_itself() {
        let size = 64;
        let pixels = drawing(size);
        let trace = vectorize_tones_with_options(
            size,
            size,
            &pixels,
            &ToneTraceOptions {
                tile: Some(TraceTile::new(16, 8, 24, 16)),
                ..options(1)
            },
        )
        .unwrap();
        assert_eq!((trace.page.width, trace.page.height), (24.0, 16.0));
        let region = super::TraceRegion::new(
            size,
            size,
            Some(TraceTile::new(16, 8, 24, 16)),
            PRECISE.precompensation,
        )
        .unwrap();
        let [_, _, width, height] = region.context;
        let field = super::precompensate(
            width,
            height,
            &region.context_of(&pixels),
            PRECISE.precompensation,
            PRECISE.overdrive,
        );
        let traced = super::trace_layers(
            &region,
            &field,
            &super::ink_bands(128.0),
            &PRECISE,
            None,
            true,
        )
        .unwrap();
        let points: Vec<[f64; 2]> = traced.outlines[0].iter().flatten().copied().collect();
        assert!(!points.is_empty());
        // Curves may stray from the edge by the fit tolerance.
        for point in points {
            assert!(
                (-0.13..=24.13).contains(&point[0]) && (-0.13..=16.13).contains(&point[1]),
                "{point:?}"
            );
        }

        for tile in [
            TraceTile::new(60, 0, 8, 8),
            TraceTile::new(0, 0, 0, 8),
            TraceTile::new(usize::MAX, 0, 8, 8),
        ] {
            assert!(
                vectorize_tones_with_options(
                    size,
                    size,
                    &pixels,
                    &ToneTraceOptions {
                        tile: Some(tile),
                        ..options(1)
                    },
                )
                .is_err(),
                "{tile:?} is refused"
            );
        }
        let whole = vectorize_tones_with_options(
            size,
            size,
            &pixels,
            &ToneTraceOptions {
                tile: Some(TraceTile::new(0, 0, size, size)),
                ..options(4)
            },
        )
        .unwrap();
        assert_eq!(
            paths(&whole.page),
            paths(&vectorize_tones(size, size, &pixels, 4).unwrap()),
            "a tile that is the whole image is the whole-image trace"
        );
    }

    #[test]
    fn accuracy_falls_when_the_outline_strays() {
        let pixels = drawing(64);
        let measure = |settings: TraceSettings| {
            trace_tones(
                64,
                64,
                &pixels,
                &ToneTraceOptions {
                    measure_accuracy: true,
                    ..options(1)
                },
                settings,
            )
            .unwrap()
            .accuracy
            .unwrap()
        };
        let close = measure(PRECISE);
        let loose = measure(TraceSettings {
            tolerance: 2.0,
            straight: 2.0,
            ..PRECISE
        });
        assert!(close.mismatch < 0.01, "{close:?}");
        assert!(
            loose.mismatch > 2.0 * close.mismatch,
            "{loose:?} vs {close:?}"
        );
        assert!(loose.layers[0].iou < close.layers[0].iou);
        // Pixel-exact traces match by construction.
        let two: Vec<u8> = (0..64).map(|i| if i % 3 == 0 { 0 } else { 255 }).collect();
        let exact = vectorize_tones_with_options(
            8,
            8,
            &two,
            &ToneTraceOptions {
                measure_accuracy: true,
                ..options(4)
            },
        )
        .unwrap()
        .accuracy
        .unwrap();
        assert_eq!(exact.mismatch, 0.0);
    }

    #[test]
    fn levels_beyond_the_budget_are_halved_with_a_warning() {
        let pixels = disc_on_panel(64);
        let budget = |max_commands| TraceSettings {
            max_commands,
            ..PRECISE
        };
        // The smallest budget two levels fit in is too small for eight.
        let enough_for_two = (1..256)
            .find(|&n| {
                vectorize_tones_with(64, 64, &pixels, 2, budget(n))
                    .is_ok_and(|page| page.warnings.is_empty())
            })
            .unwrap();
        let page = vectorize_tones_with(64, 64, &pixels, 8, budget(enough_for_two)).unwrap();
        assert_eq!(page.warnings.len(), 1);
        assert!(
            page.warnings[0].contains("8 tone levels"),
            "{}",
            page.warnings[0]
        );
        assert!(paths(&page).len() <= 4);
    }
}
