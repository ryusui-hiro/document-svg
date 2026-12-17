//! Bounded PNG/JPEG/BMP/TIFF/WebP/Netpbm grayscale raster vectorization,
//! traced as stacked flat-gray layers with smooth sub-pixel outlines.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::{Error, Result};
use crate::ir::{Node, Page};

pub(crate) mod contour;
mod decode;
mod tone;

pub use decode::decode_tiff;
use decode::{
    apply_exif_orientation, decode_bmp, decode_gif, decode_jpeg, decode_png, decode_pnm,
    decode_webp, jpeg_exif_orientation, validate_dimensions,
};
pub use tone::{
    LayerAccuracy, MAX_RASTER_TONES, RasterFidelity, ToneTrace, ToneTraceOptions, TraceAccuracy,
    TraceTile, vectorize_tones, vectorize_tones_at, vectorize_tones_with_options,
};
use tone::{check_pixel_buffer, mask_path, mask_path_scaled, trace_mask};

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
