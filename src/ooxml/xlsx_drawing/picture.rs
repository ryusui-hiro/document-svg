//! Pictures of a drawing: read from the package once, metafiles converted
//! to SVG, palette TIFFs to PNG, and each turned into a `data:` URI.

use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::Path;

use base64::Engine;

use super::MAX_METAFILE_BYTES;
use crate::error::Result;
use crate::ooxml::{ZipPackage, sniff_image_mime};

/// A picture ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::ooxml) struct LoadedPicture {
    pub href: String,
    /// The picture's pixel size, when the format says.
    pub pixels: Option<(u32, u32)>,
    /// `converted-metafile-image` for EMF and WMF, `drawing-image` otherwise.
    pub kind: &'static str,
}

/// Pictures already read from the package, by part name. A failure is kept
/// as its warning so a picture used twice is not converted, or reported, twice.
#[derive(Default)]
pub(in crate::ooxml) struct PictureCache {
    loaded: HashMap<String, std::result::Result<LoadedPicture, String>>,
}

impl PictureCache {
    /// Read the picture at `part`, converting a metafile to SVG.
    pub fn load(
        &mut self,
        package: &mut ZipPackage<impl Read + Seek>,
        part: &str,
    ) -> Result<std::result::Result<LoadedPicture, String>> {
        if let Some(found) = self.loaded.get(part) {
            return Ok(found.clone());
        }
        let loaded = match package.read_optional(part)? {
            None => Err(format!("picture part {part} is missing")),
            Some(bytes) => Ok(picture_from_bytes(part, bytes)),
        };
        let loaded = loaded.and_then(|picture| picture);
        self.loaded.insert(part.into(), loaded.clone());
        Ok(loaded)
    }
}

pub(in crate::ooxml) fn picture_from_bytes(
    part: &str,
    bytes: Vec<u8>,
) -> std::result::Result<LoadedPicture, String> {
    let sniffed = sniff_image_mime(&bytes);
    let metafile = match sniffed {
        Some("image/x-emf") => Some("EMF"),
        Some("image/x-wmf") => Some("WMF"),
        _ => metafile_label(part),
    };
    if let Some(label) = metafile {
        if bytes.len() > MAX_METAFILE_BYTES {
            return Err(format!(
                "picture {part} uses {label} and exceeds the {MAX_METAFILE_BYTES}-byte conversion limit; a placeholder was drawn"
            ));
        }
        return match crate::metafile::metafile_to_svg(&bytes) {
            Ok(svg) => Ok(LoadedPicture {
                href: format!(
                    "data:image/svg+xml;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(svg)
                ),
                pixels: None,
                kind: "converted-metafile-image",
            }),
            Err(error) => Err(format!(
                "picture {part} uses {label} but conversion failed ({error}); a placeholder was drawn"
            )),
        };
    }
    let mime = sniffed.unwrap_or_else(|| mime_from_extension(part));
    // A browser can decode the SVG successfully yet silently skip a TIFF.
    // Normalize once per cached part, before any cropping or group transforms.
    let (mime, bytes) = if mime == "image/tiff" {
        match palette_tiff_png(&bytes).or_else(|| crate::document::tiff::first_image_png(&bytes)) {
            Some(png) => ("image/png", png),
            None => (mime, bytes),
        }
    } else if mime == "image/jpeg"
        && let Some(jpeg) = crate::pdf::screen_jpeg(&bytes)
    {
        (mime, jpeg)
    } else {
        (mime, bytes)
    };
    Ok(LoadedPicture {
        pixels: pixel_size(&bytes),
        href: format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ),
        kind: "drawing-image",
    })
}

/// The TIFF decoder reads the directory but does not expand RGBPalette.
/// Only accept one uncompressed strip of unsigned 8-bit palette indices.
/// Use the main image, not a thumbnail SubIFD. Preserve a supported RGB
/// profile for the viewer rather than doing a color transform here.
fn palette_tiff_png(bytes: &[u8]) -> Option<Vec<u8>> {
    use tiff::decoder::Decoder;
    use tiff::tags::{Tag, Type};

    const MAX_PIXELS: usize = 4_000_000;
    if bytes.len() > 8 * 1024 * 1024 {
        return None;
    }
    let mut decoder = Decoder::new(std::io::Cursor::new(bytes)).ok()?;
    let (width, height) = decoder.dimensions().ok()?;
    let count = (width as usize).checked_mul(height as usize)?;
    if count == 0
        || count > MAX_PIXELS
        || decoder.more_images()
        || decoder
            .find_tag_unsigned::<u32>(Tag::NewSubfileType)
            .ok()?
            .unwrap_or(0)
            != 0
        || decoder.get_tag_u32(Tag::PhotometricInterpretation).ok()? != 3
        || decoder.get_tag_u32(Tag::BitsPerSample).ok()? != 8
        || decoder.strip_count().ok()? != 1
        || decoder.image_ifd().find_entry(Tag::ExtraSamples).is_some()
    {
        return None;
    }
    for tag in [
        Tag::SubfileType,
        Tag::Compression,
        Tag::SamplesPerPixel,
        Tag::SampleFormat,
        Tag::Orientation,
        Tag::PlanarConfiguration,
        Tag::FillOrder,
        Tag::Predictor,
    ] {
        if decoder.find_tag_unsigned::<u32>(tag).ok()?.unwrap_or(1) != 1 {
            return None;
        }
    }
    let offset = decoder.get_tag_unsigned::<usize>(Tag::StripOffsets).ok()?;
    if decoder
        .get_tag_unsigned::<usize>(Tag::StripByteCounts)
        .ok()?
        != count
    {
        return None;
    }
    let indices = bytes.get(offset..offset.checked_add(count)?)?;
    let entry = decoder.image_ifd().find_entry(Tag::ColorMap)?;
    if entry.field_type() != Type::SHORT || entry.count() != 3 * 256 {
        return None;
    }
    let map = decoder.get_tag_u16_vec(Tag::ColorMap).ok()?;
    // TIFF stores three planes of 16-bit channels. Do not copy unused
    // palette values or unrelated TIFF metadata into the output.
    let mut rgb = Vec::with_capacity(count * 3);
    for &index in indices {
        for base in [0, 256, 512] {
            let sample = *map.get(base + usize::from(index))?;
            rgb.push(((u32::from(sample) + 128) / 257) as u8);
        }
    }
    let mut info = png::Info::with_size(width, height);
    if let Some(entry) = decoder.image_ifd().find_entry(Tag::IccProfile) {
        if entry.field_type() != Type::UNDEFINED || !(132..=262_144).contains(&entry.count()) {
            return None;
        }
        let mut profile = vec![0; entry.count() as usize];
        let read = decoder
            .image_ifd()
            .find_tag_bytes(Tag::IccProfile, &mut profile, 0)
            .ok()??;
        if read != profile.len() || !rgb_display_profile(&profile) {
            return None;
        }
        info.icc_profile = Some(profile.into());
    }
    let mut png = Vec::new();
    let mut encoder = png::Encoder::with_info(&mut png, info).ok()?;
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&rgb).ok()?;
    writer.finish().ok()?;
    Some(png)
}

/// Conservative envelope check for passing through display-profile bytes,
/// not an ICC interpreter. Do not strip an unrecognized profile.
pub(super) fn rgb_display_profile(profile: &[u8]) -> bool {
    if profile.len() < 132
        || profile[..4] != (profile.len() as u32).to_be_bytes()
        || &profile[12..24] != b"mntrRGB XYZ "
        || &profile[36..40] != b"acsp"
    {
        return false;
    }
    let u32_at =
        |bytes: &[u8]| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let count = u32_at(&profile[128..]);
    if count == 0 || count > (profile.len() - 132) / 12 {
        return false;
    }
    let end = 132 + 12 * count;
    profile[132..end].chunks_exact(12).all(|entry| {
        let start = u32_at(&entry[4..]);
        let size = u32_at(&entry[8..]);
        start >= end
            && start.is_multiple_of(4)
            && size >= 8
            && size <= profile.len().saturating_sub(start)
    })
}

fn extension(path: &str) -> Option<String> {
    Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
}

fn metafile_label(path: &str) -> Option<&'static str> {
    match extension(path).as_deref() {
        Some("emf" | "emz") => Some("EMF"),
        Some("wmf" | "wmz") => Some("WMF"),
        _ => None,
    }
}

fn mime_from_extension(path: &str) -> &'static str {
    match extension(path).as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        Some("tif" | "tiff") => "image/tiff",
        _ => "image/png",
    }
}

/// Width and height in pixels of a PNG, GIF or JPEG, read from its header.
pub(super) fn pixel_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.len() >= 24 {
        let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return (width > 0 && height > 0).then_some((width, height));
    }
    if (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) && bytes.len() >= 10 {
        let width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
        let height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
        return (width > 0 && height > 0).then_some((width, height));
    }
    if bytes.starts_with(&[0xff, 0xd8]) {
        let mut index = 2usize;
        while index + 9 < bytes.len() {
            if bytes[index] != 0xff {
                index += 1;
                continue;
            }
            let marker = bytes[index + 1];
            if marker == 0xff {
                index += 1;
                continue;
            }
            if matches!(marker, 0xd8 | 0x01 | 0xd0..=0xd7) {
                index += 2;
                continue;
            }
            let length = usize::from(u16::from_be_bytes([bytes[index + 2], bytes[index + 3]]));
            if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
                let height = u32::from(u16::from_be_bytes([bytes[index + 5], bytes[index + 6]]));
                let width = u32::from(u16::from_be_bytes([bytes[index + 7], bytes[index + 8]]));
                return (width > 0 && height > 0).then_some((width, height));
            }
            index += 2 + length;
        }
    }
    None
}
