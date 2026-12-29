//! Standalone EMF and WMF (Windows Metafile) to SVG converter using `emf-core`.

#![allow(clippy::collapsible_if)]

use std::path::Path;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::convert::{ConvertOptions, PageConsumer, read_limited_file};
use crate::error::{Error, Result};
use crate::ir::{IDENTITY, Node, Page, SourceMeta};
use crate::ooxml::{attribute, local_name};

/// The most memory that a bitmap inside a metafile may take when unpacked.
const MAX_BITMAP_BYTES: u64 = 256 * 1024 * 1024;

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

/// Converts an EMF or WMF picture with `emf-core`, for every reader that
/// embeds one. The crate does unchecked arithmetic on header fields, which
/// panics in a debug build and wraps in a release build; header bounds are
/// checked here so both refuse the same files, and any other panic in it is
/// a malformed metafile, reported like any other.
pub(crate) fn metafile_to_svg(bytes: &[u8]) -> std::result::Result<Vec<u8>, String> {
    check_emf_bounds(bytes)?;
    std::panic::catch_unwind(|| emf_core::converter::convert_to_svg(bytes))
        .map_err(|_| "the metafile converter rejected a malformed record".to_string())?
        .map_err(|error| error.to_string())
        .map(with_png_pictures)
}

/// The SVG of a metafile with the bitmaps in it as PNG, which every program
/// that shows SVG can read, and which takes a fraction of the room. One that
/// cannot be read stays as it is.
fn with_png_pictures(svg: Vec<u8>) -> Vec<u8> {
    const BITMAP: &str = "data:image/bmp;base64,";
    let Ok(text) = std::str::from_utf8(&svg) else {
        return svg;
    };
    if !text.contains(BITMAP) {
        return svg;
    }
    let mut parts = text.split(BITMAP);
    let mut output = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let end = part.find(['"', '\'', ')']).unwrap_or(part.len());
        let (data, rest) = part.split_at(end);
        match png_of_bitmap(data) {
            Some(png) => {
                output.push_str("data:image/png;base64,");
                output.push_str(&png);
            }
            None => {
                output.push_str(BITMAP);
                output.push_str(data);
            }
        }
        output.push_str(rest);
    }
    output.into_bytes()
}

fn png_of_bitmap(data: &str) -> Option<String> {
    let bytes = BASE64_STANDARD.decode(data.trim()).ok()?;
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(&bytes), image::ImageFormat::Bmp);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_BITMAP_BYTES);
    reader.limits(limits);
    let mut picture = reader.decode().ok()?;
    // Windows leaves the fourth byte of a pixel at zero where it means
    // nothing, and shows the picture.
    if let image::DynamicImage::ImageRgba8(pixels) = &picture
        && pixels.pixels().all(|pixel| pixel.0[3] == 0)
    {
        picture = image::DynamicImage::ImageRgb8(picture.to_rgb8());
    }
    let mut png = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(BASE64_STANDARD.encode(png.into_inner()))
}

/// An EMF header (record type 1, ` EMF` at byte 40) gives its bounds as four
/// `i32` at byte 8; the converter takes `right - left` and `bottom - top`.
fn check_emf_bounds(bytes: &[u8]) -> std::result::Result<(), String> {
    let read = |offset: usize| {
        bytes
            .get(offset..offset + 4)
            .map(|value| i32::from_le_bytes([value[0], value[1], value[2], value[3]]))
    };
    if read(0) != Some(1) || bytes.get(40..44) != Some(b" EMF") {
        return Ok(());
    }
    let (Some(left), Some(top), Some(right), Some(bottom)) =
        (read(8), read(12), read(16), read(20))
    else {
        return Ok(());
    };
    if right.checked_sub(left).is_none() || bottom.checked_sub(top).is_none() {
        return Err(format!(
            "EMF header bounds ({left}, {top}) to ({right}, {bottom}) are wider than 2^31 device units"
        ));
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmaps_in_a_metafile_become_png() {
        // Two pixels of 32 bits, whose fourth byte says nothing.
        let mut bitmap = b"BM".to_vec();
        for value in [62u32, 0, 54, 40, 2, 1, 0x0020_0001, 0, 8, 0, 0, 0, 0] {
            bitmap.extend(value.to_le_bytes());
        }
        bitmap.extend([255, 0, 0, 0, 0, 0, 255, 0]);
        let svg = format!(
            r#"<svg><image href="data:image/bmp;base64,{}" width="2"/><image href="data:image/bmp;base64,broken"/></svg>"#,
            BASE64_STANDARD.encode(bitmap)
        );
        let output = String::from_utf8(with_png_pictures(svg.into_bytes())).unwrap();
        let (_, rest) = output.split_once("data:image/png;base64,").unwrap();
        let (data, rest) = rest.split_once('"').unwrap();
        assert!(rest.starts_with(r#" width="2"/>"#), "{rest}");
        assert!(rest.contains("data:image/bmp;base64,broken"));
        let picture = image::load_from_memory(&BASE64_STANDARD.decode(data).unwrap()).unwrap();
        assert_eq!(
            picture.to_rgba8().into_raw(),
            [0, 0, 255, 255, 255, 0, 0, 255]
        );
    }
}
