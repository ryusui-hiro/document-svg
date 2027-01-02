//! Windows metafiles, EMF and WMF: on their own, and as the pictures that
//! Office files hold of charts, drawings, equations and embedded objects.

mod bitmap;
mod canvas;
mod emf;
mod plus;
mod wmf;

use std::io::Read;
use std::path::Path;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::convert::{ConvertOptions, PageConsumer, read_limited_file};
use crate::error::{Error, Result};
use crate::ir::{IDENTITY, Node, Page, SourceMeta};
use crate::ooxml::{attribute, local_name};

pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let bytes = read_limited_file(path, options.max_input_bytes, "metafile")?;

    let svg_bytes = metafile_to_svg(&bytes)
        .map_err(|e| Error::InvalidInput(format!("failed to convert metafile to SVG: {e}")))?;

    let (width, height) = std::str::from_utf8(&svg_bytes)
        .ok()
        .and_then(parse_svg_dimensions)
        .unwrap_or((612.0, 792.0));

    let mut page = Page::new(1, width, height, "metafile");
    let base64_data = BASE64_STANDARD.encode(&svg_bytes);

    page.nodes.push(Node::Image {
        id: "metafile-0".into(),
        href: format!("data:image/svg+xml;base64,{base64_data}"),
        x: 0.0,
        y: 0.0,
        width,
        height,
        transform: IDENTITY,
        opacity: 1.0,
        clip_id: None,
        meta: SourceMeta {
            kind: "converted-metafile".into(),
            ..Default::default()
        },
    });

    sink.consume(page)?;
    Ok(Vec::new())
}

/// An EMF or WMF picture as SVG, for every reader that embeds one.
pub(crate) fn metafile_to_svg(bytes: &[u8]) -> std::result::Result<Vec<u8>, String> {
    let unpacked;
    let bytes = if bytes.starts_with(&[0x1F, 0x8B]) {
        // EMZ and WMZ are the same, packed with gzip.
        let mut output = Vec::new();
        flate2::read::GzDecoder::new(bytes)
            .take(MAX_UNPACKED_BYTES)
            .read_to_end(&mut output)
            .map_err(|error| format!("the packed metafile cannot be read: {error}"))?;
        unpacked = output;
        &unpacked
    } else {
        bytes
    };
    let svg = if bytes.get(40..44) == Some(b" EMF") {
        emf::to_svg(bytes)
    } else {
        wmf::to_svg(bytes)
    };
    svg.map(String::into_bytes)
}

/// The most bytes that a packed metafile may come to.
const MAX_UNPACKED_BYTES: u64 = 256 * 1024 * 1024;

/// Text of a font in this character set, and how many bytes each character
/// took.
fn decoded(bytes: &[u8], charset: u8) -> (String, Vec<usize>) {
    use encoding_rs as known;
    let encoding = match charset {
        128 => known::SHIFT_JIS,
        129 | 130 => known::EUC_KR,
        134 => known::GBK,
        136 => known::BIG5,
        161 => known::WINDOWS_1253,
        162 => known::WINDOWS_1254,
        163 => known::WINDOWS_1258,
        177 => known::WINDOWS_1255,
        178 => known::WINDOWS_1256,
        186 => known::WINDOWS_1257,
        204 => known::WINDOWS_1251,
        222 => known::WINDOWS_874,
        238 => known::WINDOWS_1250,
        // Symbol fonts: the codes themselves.
        2 => {
            return (
                bytes.iter().map(|byte| char::from(*byte)).collect(),
                vec![1; bytes.len()],
            );
        }
        _ => known::WINDOWS_1252,
    };
    let double = matches!(charset, 128 | 129 | 130 | 134 | 136);
    let (mut text, mut sizes, mut at) = (String::new(), Vec::new(), 0);
    while at < bytes.len() {
        let single =
            !double || bytes[at] < 0x80 || (charset == 128 && (0xA0..0xE0).contains(&bytes[at]));
        let size = if single { 1 } else { 2 }.min(bytes.len() - at);
        let (part, _) = encoding.decode_without_bom_handling(&bytes[at..at + size]);
        for (index, character) in part.chars().enumerate() {
            text.push(character);
            sizes.push(if index == 0 { size } else { 0 });
        }
        at += size;
    }
    (text, sizes)
}

fn parse_svg_dimensions(svg: &str) -> Option<(f64, f64)> {
    let mut reader = Reader::from_str(svg);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();

    while let Ok(event) = reader.read_event_into(&mut buf) {
        match event {
            Event::Start(ref e) | Event::Empty(ref e)
                if local_name(e.name().as_ref()) == b"svg" =>
            {
                let width = attribute(e, b"width").and_then(|v| parse_length(&v));
                let height = attribute(e, b"height").and_then(|v| parse_length(&v));
                if let (Some(w), Some(h)) = (width, height)
                    && w > 0.0
                    && h > 0.0
                {
                    return Some((w, h));
                }
                if let Some(vb) = attribute(e, b"viewBox") {
                    let parts: Vec<f64> = vb
                        .split(|c: char| c.is_whitespace() || c == ',')
                        .filter_map(|s| s.parse::<f64>().ok())
                        .collect();
                    if parts.len() == 4 && parts[2] > 0.0 && parts[3] > 0.0 {
                        return Some((parts[2], parts[3]));
                    }
                }
                return None;
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    None
}

fn parse_length(s: &str) -> Option<f64> {
    let value = s.trim();
    let lower = value.to_ascii_lowercase();
    let (number, unit) = ["pt", "px", "in", "cm", "mm", "pc"]
        .into_iter()
        .find_map(|unit| lower.strip_suffix(unit).map(|number| (number.trim(), unit)))
        .unwrap_or((value, ""));
    let number = number.parse::<f64>().ok()?;
    let points = match unit {
        "pt" | "" => number,
        "px" => number * 0.75,
        "in" => number * 72.0,
        "cm" => number * 72.0 / 2.54,
        "mm" => number * 72.0 / 25.4,
        "pc" => number * 12.0,
        _ => number,
    };
    Some(points)
}
