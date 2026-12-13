//! How close a drawn SVG is to the picture it was meant to match.
//!
//! Work on turning images into SVG with language models trains and judges
//! the model by drawing its SVG and comparing the drawing with the target
//! picture. Rendering-aware reinforcement learning (RLRF, arXiv:2505.20793)
//! rewards pixel similarity and similarity of edge maps and penalises code
//! much longer than needed; SVGEditBench, UniSVG, OmniSVG and InternSVG score
//! answers by MSE, SSIM and learned similarities of the drawings. StarVector
//! (arXiv:2312.11556) shows where pixel scores mislead: on a plain
//! background an empty drawing scores well. [`compare`] gives the scores that
//! need no learned model (pixels, structure and edges) and says when the
//! pictures are of the kind pixel scores misjudge, and [`difference_image`]
//! shows where the drawing and the target differ, so a person or a model can
//! fix the part that is wrong.
//!
//! Both pictures are laid on white, the drawing is resized to the target's
//! size, and the scores run from 0 (unrelated) to 1 (identical). Opacity is
//! compared separately, before flattening onto white.

use image::{GrayImage, ImageDecoder, Luma, Rgba, RgbaImage, imageops};
use serde::Serialize;

/// How alike two pictures are.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Similarity {
    /// One minus the mean absolute difference of the red, green and blue
    /// values. Sensitive to colour and position, blind to structure.
    pub pixels: f64,
    /// The mean structural similarity (SSIM) of the grey levels over 8 × 8
    /// blocks: edges, shapes and contrast, as people see them more than
    /// exact colours.
    pub structure: f64,
    /// How much the outlines agree: the edge strengths of both pictures
    /// (Sobel, lightly blurred) compared as one minus the share of edge
    /// strength they do not have in common. Blind to colour and fill.
    pub edges: f64,
    /// Reasons the scores may mislead, such as a target of one colour.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// The size both pictures were compared at.
    pub width: u32,
    pub height: u32,
}

/// Lay `image` on white, so transparent parts compare as the page they are
/// shown on.
pub(crate) fn on_white(image: &RgbaImage) -> RgbaImage {
    let mut out = image.clone();
    for pixel in out.pixels_mut() {
        let alpha = f64::from(pixel[3]) / 255.0;
        for channel in 0..3 {
            let value = f64::from(pixel[channel]) * alpha + 255.0 * (1.0 - alpha);
            pixel[channel] = value.round().clamp(0.0, 255.0) as u8;
        }
        pixel[3] = 255;
    }
    out
}

fn grey(pixel: &Rgba<u8>) -> f64 {
    0.299 * f64::from(pixel[0]) + 0.587 * f64::from(pixel[1]) + 0.114 * f64::from(pixel[2])
}

/// The longest side pictures are compared at; larger ones are shrunk first.
pub const MAX_SIDE: u32 = 1024;
/// The widest or tallest reference picture read.
pub const MAX_REFERENCE_SIDE: u32 = 16_384;

/// Read a PNG or JPEG reference picture and apply JPEG viewing orientation,
/// refusing images that exceed the existing decode limits.
pub fn open_reference(path: &std::path::Path) -> Result<RgbaImage, String> {
    let reader = image::ImageReader::open(path)
        .map_err(|problem| format!("{}: {problem}", path.display()))?;
    decode_reader(reader, &path.display().to_string())
}

/// [`open_reference`] for a picture already in memory.
pub fn decode_reference(bytes: &[u8]) -> Result<RgbaImage, String> {
    decode_reader(
        image::ImageReader::new(std::io::Cursor::new(bytes)),
        "the reference picture",
    )
}

fn decode_reader<R: std::io::BufRead + std::io::Seek>(
    reader: image::ImageReader<R>,
    label: &str,
) -> Result<RgbaImage, String> {
    let error = |problem: image::ImageError| format!("{label}: {problem}");
    let mut reader = reader
        .with_guessed_format()
        .map_err(|problem| format!("{label}: {problem}"))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_REFERENCE_SIDE);
    limits.max_image_height = Some(MAX_REFERENCE_SIDE);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits.clone());
    if reader.format() != Some(image::ImageFormat::Jpeg) {
        return reader
            .decode()
            .map(image::DynamicImage::into_rgba8)
            .map_err(error);
    }

    let mut decoder = reader.into_decoder().map_err(error)?;
    // Match ImageReader::decode's output-buffer reservation before decoding
    // pixels. A rotation can swap the two identically bounded sides.
    limits.reserve(decoder.total_bytes()).map_err(error)?;
    decoder.set_limits(limits).map_err(error)?;
    let orientation = decoder.orientation().map_err(error)?;
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(error)?;
    image.apply_orientation(orientation);
    Ok(image.into_rgba8())
}

/// The size both pictures are compared at: the target's, shrunk to fit
/// [`MAX_SIDE`].
fn compared_size(target: &RgbaImage) -> (u32, u32) {
    let (width, height) = target.dimensions();
    let longest = width.max(height);
    if longest <= MAX_SIDE {
        return (width, height);
    }
    let scale = f64::from(MAX_SIDE) / f64::from(longest);
    (
        ((f64::from(width) * scale).round() as u32).max(1),
        ((f64::from(height) * scale).round() as u32).max(1),
    )
}

/// `drawing` and `target` at the compared size, both on white.
fn aligned(drawing: &RgbaImage, target: &RgbaImage) -> (RgbaImage, RgbaImage) {
    let (width, height) = compared_size(target);
    let fit = |image: &RgbaImage| {
        if image.dimensions() == (width, height) {
            on_white(image)
        } else {
            on_white(&imageops::resize(
                image,
                width,
                height,
                imageops::FilterType::Triangle,
            ))
        }
    };
    (fit(drawing), fit(target))
}

/// The uncomposited alpha channel at the reference size, aligned exactly
/// like the flattened drawing.
fn alpha_at(image: &RgbaImage, width: u32, height: u32) -> GrayImage {
    let alpha = GrayImage::from_fn(image.width(), image.height(), |x, y| {
        Luma([image.get_pixel(x, y)[3]])
    });
    if image.dimensions() == (width, height) {
        alpha
    } else {
        imageops::resize(&alpha, width, height, imageops::FilterType::Triangle)
    }
}

/// Compare a drawing with the picture it should look like. `None` when
/// either picture is empty.
pub fn compare(drawing: &RgbaImage, target: &RgbaImage) -> Option<Similarity> {
    if drawing.width() == 0 || drawing.height() == 0 || target.width() == 0 || target.height() == 0
    {
        return None;
    }
    let ratio = |image: &RgbaImage| f64::from(image.width()) / f64::from(image.height());
    let stretched = (ratio(drawing) / ratio(target) - 1.0).abs() > 0.02;
    let shrunk = target.width().max(target.height()) > MAX_SIDE;
    let (drawing, target) = aligned(drawing, target);
    let (width, height) = target.dimensions();

    let mut difference = 0.0;
    for (a, b) in drawing.pixels().zip(target.pixels()) {
        for channel in 0..3 {
            difference += (f64::from(a[channel]) - f64::from(b[channel])).abs();
        }
    }
    let pixels = 1.0 - difference / (f64::from(width) * f64::from(height) * 3.0 * 255.0);

    // SSIM over 8 × 8 blocks (the last row and column of blocks may be
    // smaller), with the usual constants for 8-bit images.
    const BLOCK: u32 = 8;
    let c1 = (0.01 * 255.0f64).powi(2);
    let c2 = (0.03 * 255.0f64).powi(2);
    let mut total = 0.0;
    let mut blocks_weight = 0.0;
    let mut top = 0;
    while top < height {
        let mut left = 0;
        while left < width {
            let (right, bottom) = ((left + BLOCK).min(width), (top + BLOCK).min(height));
            let count = f64::from((right - left) * (bottom - top));
            let (mut sum_a, mut sum_b, mut sum_aa, mut sum_bb, mut sum_ab) =
                (0.0, 0.0, 0.0, 0.0, 0.0);
            for y in top..bottom {
                for x in left..right {
                    let a = grey(drawing.get_pixel(x, y));
                    let b = grey(target.get_pixel(x, y));
                    sum_a += a;
                    sum_b += b;
                    sum_aa += a * a;
                    sum_bb += b * b;
                    sum_ab += a * b;
                }
            }
            let (mean_a, mean_b) = (sum_a / count, sum_b / count);
            let var_a = (sum_aa / count - mean_a * mean_a).max(0.0);
            let var_b = (sum_bb / count - mean_b * mean_b).max(0.0);
            let covariance = sum_ab / count - mean_a * mean_b;
            // Partial blocks at the edges count by their share of a block.
            let weight = count / f64::from(BLOCK * BLOCK);
            total += weight * ((2.0 * mean_a * mean_b + c1) * (2.0 * covariance + c2))
                / ((mean_a * mean_a + mean_b * mean_b + c1) * (var_a + var_b + c2));
            blocks_weight += weight;
            left += BLOCK;
        }
        top += BLOCK;
    }
    let structure = (total / blocks_weight).clamp(0.0, 1.0);

    let (edges_a, edges_b) = (edge_map(&drawing), edge_map(&target));
    let (mut apart, mut together) = (0.0, 0.0);
    for (a, b) in edges_a.iter().zip(&edges_b) {
        apart += (a - b).abs();
        together += a + b;
    }
    let edges = if together > 0.0 {
        1.0 - apart / together
    } else {
        1.0
    };

    let mut notes = Vec::new();
    if stretched {
        notes.push(
            "the drawing and the reference have different proportions; the drawing was stretched to compare them"
                .to_string(),
        );
    }
    if shrunk {
        notes.push(format!("both pictures were compared at {width} x {height}"));
    }
    if spread(&target) < 2.0 {
        notes.push(
            "the reference is nearly one colour, so the pixel score says little: an empty drawing scores high"
                .to_string(),
        );
    } else if spread(&drawing) < 2.0 {
        notes.push("the drawing is nearly one colour: it may be empty or cropped".to_string());
    }
    Some(Similarity {
        pixels: pixels.clamp(0.0, 1.0),
        structure,
        edges: edges.clamp(0.0, 1.0),
        notes,
        width,
        height,
    })
}

/// Compare colours on white (as in [`compare`]), and also return an independent
/// opacity score. The opacity score is one minus the mean absolute normalized
/// difference in alpha, and is independent of invisible RGB values.
pub fn compare_with_alpha(drawing: &RgbaImage, target: &RgbaImage) -> Option<(Similarity, f64)> {
    let score = compare(drawing, target)?;
    let (width, height) = target.dimensions();
    let alpha_a = alpha_at(drawing, width, height);
    let alpha_b = alpha_at(target, width, height);
    let difference: u64 = alpha_a
        .as_raw()
        .iter()
        .zip(alpha_b.as_raw())
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    let alpha = 1.0 - difference as f64 / (f64::from(width) * f64::from(height) * 255.0);
    Some((score, alpha.clamp(0.0, 1.0)))
}

/// The standard deviation of the grey levels.
fn spread(image: &RgbaImage) -> f64 {
    let count = f64::from(image.width()) * f64::from(image.height());
    let (mut sum, mut squares) = (0.0, 0.0);
    for pixel in image.pixels() {
        let value = grey(pixel);
        sum += value;
        squares += value * value;
    }
    let mean = sum / count;
    (squares / count - mean * mean).max(0.0).sqrt()
}

/// Sobel edge strength of each pixel, blurred over 3 × 3 so that an outline
/// one pixel off still meets its twin.
fn edge_map(image: &RgbaImage) -> Vec<f64> {
    let (width, height) = (image.width() as usize, image.height() as usize);
    let grey_at = |x: usize, y: usize| grey(image.get_pixel(x as u32, y as u32));
    let mut strength = vec![0.0; width * height];
    for y in 1..height.saturating_sub(1) {
        for x in 1..width.saturating_sub(1) {
            let gx = grey_at(x + 1, y - 1) + 2.0 * grey_at(x + 1, y) + grey_at(x + 1, y + 1)
                - grey_at(x - 1, y - 1)
                - 2.0 * grey_at(x - 1, y)
                - grey_at(x - 1, y + 1);
            let gy = grey_at(x - 1, y + 1) + 2.0 * grey_at(x, y + 1) + grey_at(x + 1, y + 1)
                - grey_at(x - 1, y - 1)
                - 2.0 * grey_at(x, y - 1)
                - grey_at(x + 1, y - 1);
            strength[y * width + x] = (gx * gx + gy * gy).sqrt();
        }
    }
    let mut blurred = vec![0.0; width * height];
    for y in 0..height {
        for x in 0..width {
            let (mut sum, mut count) = (0.0, 0.0);
            for ny in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                    sum += strength[ny * width + nx];
                    count += 1.0;
                }
            }
            blurred[y * width + x] = sum / count;
        }
    }
    blurred
}

/// The target in pale grey with the places the drawing differs from it in
/// red, stronger where the colour on white or the opacity differs more.
pub fn difference_image(drawing: &RgbaImage, target: &RgbaImage) -> RgbaImage {
    let (width, height) = target.dimensions();
    let alpha_a = alpha_at(drawing, width, height);
    let alpha_b = alpha_at(target, width, height);
    let (drawing, target) = aligned(drawing, target);
    let mut out = RgbaImage::new(width, height);
    for (i, ((a, b), pixel)) in drawing
        .pixels()
        .zip(target.pixels())
        .zip(out.pixels_mut())
        .enumerate()
    {
        let alpha_difference = f64::from(alpha_a.as_raw()[i].abs_diff(alpha_b.as_raw()[i]));
        let difference = (0..3)
            .map(|channel| (f64::from(a[channel]) - f64::from(b[channel])).abs())
            .fold(alpha_difference, f64::max)
            / 255.0;
        // The target, faded to a light grey background.
        let base = 200.0 + grey(b) * 55.0 / 255.0;
        let strength = (difference * 1.5).min(1.0);
        let mix = |colour: f64| (base * (1.0 - strength) + colour * strength).round() as u8;
        *pixel = Rgba([mix(220.0), mix(30.0), mix(30.0), 255]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_reference_jpeg(width: u32, height: u32) -> Vec<u8> {
        let source = image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x % 191) as u8, (y % 251) as u8, ((x + y) % 87) as u8])
        });
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
            .encode_image(&source)
            .unwrap();
        jpeg
    }

    fn tag_reference_jpeg(jpeg: &[u8], orientation: u8) -> Vec<u8> {
        // JPEG APP1 with a little-endian TIFF IFD containing the EXIF
        // Orientation SHORT. Only the metadata changes; not one coded pixel.
        let app1 = [
            0xff,
            0xe1,
            0,
            34,
            b'E',
            b'x',
            b'i',
            b'f',
            0,
            0,
            b'I',
            b'I',
            42,
            0,
            8,
            0,
            0,
            0,
            1,
            0,
            0x12,
            1,
            3,
            0,
            1,
            0,
            0,
            0,
            orientation,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ];
        [&jpeg[..2], &app1, &jpeg[2..]].concat()
    }

    #[test]
    fn jpeg_reference_uses_viewing_orientation_without_changing_untagged_pixels() {
        let folder = tempfile::tempdir().unwrap();
        let jpeg = encode_reference_jpeg(120, 60);
        let raw = image::load_from_memory(&jpeg).unwrap().into_rgba8();
        for (tag, expected) in [
            (None, raw.clone()),
            (Some(2), imageops::flip_horizontal(&raw)),
            (Some(6), imageops::rotate90(&raw)),
            (Some(8), imageops::rotate270(&raw)),
        ] {
            let path = folder.path().join("reference.jpg");
            std::fs::write(
                &path,
                tag.map_or_else(|| jpeg.clone(), |tag| tag_reference_jpeg(&jpeg, tag)),
            )
            .unwrap();
            let png = folder.path().join("control.png");
            expected.save(&png).unwrap();
            let reference = open_reference(&path).unwrap();
            let control = open_reference(&png).unwrap();
            assert_eq!(reference.dimensions(), expected.dimensions(), "{tag:?}");
            assert_eq!(reference, control, "{tag:?}");
            assert_eq!(
                compare_with_alpha(&expected, &reference),
                compare_with_alpha(&expected, &control)
            );
            assert_eq!(
                difference_image(&expected, &reference),
                difference_image(&expected, &control)
            );
        }
    }

    #[test]
    fn tagged_jpeg_reference_still_enforces_dimension_limits() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("large.jpg");
        let input = encode_reference_jpeg(MAX_REFERENCE_SIDE + 1, 1);
        std::fs::write(&path, tag_reference_jpeg(&input, 6)).unwrap();
        assert!(open_reference(&path).is_err());
    }

    fn square(size: u32, left: u32, colour: [u8; 4]) -> RgbaImage {
        RgbaImage::from_fn(size, size, |x, y| {
            if x >= left && x < left + size / 2 && y >= size / 4 && y < size * 3 / 4 {
                Rgba(colour)
            } else {
                Rgba([255, 255, 255, 255])
            }
        })
    }

    #[test]
    fn identical_pictures_score_one() {
        let picture = square(64, 8, [20, 90, 200, 255]);
        let score = compare(&picture, &picture).unwrap();
        assert_eq!((score.pixels, score.edges), (1.0, 1.0));
        assert!((score.structure - 1.0).abs() < 1e-9, "{score:?}");
        assert!(score.notes.is_empty());
        assert_eq!((score.width, score.height), (64, 64));
    }

    #[test]
    fn a_moved_shape_scores_lower_than_a_recoloured_one() {
        let target = square(64, 8, [20, 90, 200, 255]);
        let recoloured = square(64, 8, [40, 110, 220, 255]);
        let moved = square(64, 30, [20, 90, 200, 255]);
        let near = compare(&recoloured, &target).unwrap();
        let far = compare(&moved, &target).unwrap();
        assert!(near.structure > far.structure, "{near:?} {far:?}");
        assert!(near.pixels > far.pixels, "{near:?} {far:?}");
        assert!(near.edges > far.edges, "{near:?} {far:?}");
        assert!(far.structure < 0.9);
        let empty = RgbaImage::from_pixel(64, 64, Rgba([255, 255, 255, 255]));
        let blank = compare(&empty, &target).unwrap();
        assert_eq!(blank.edges, 0.0);
        assert!(blank.notes[0].contains("drawing is nearly one colour"));
        assert!(
            compare(&target, &empty).unwrap().notes[0].contains("reference is nearly one colour")
        );
    }

    #[test]
    fn transparency_is_compared_on_white_and_sizes_are_matched() {
        let clear = RgbaImage::from_pixel(32, 32, Rgba([0, 0, 0, 0]));
        let white = RgbaImage::from_pixel(64, 48, Rgba([255, 255, 255, 255]));
        let (score, alpha) = compare_with_alpha(&clear, &white).unwrap();
        assert_eq!(
            (score.pixels, score.structure, score.edges),
            (1.0, 1.0, 1.0)
        );
        assert_eq!(alpha, 0.0);
        assert_eq!((score.width, score.height), (64, 48));
        assert_eq!(
            difference_image(&clear, &white).get_pixel(10, 10).0,
            [220, 30, 30, 255]
        );
    }

    #[test]
    fn alpha_agreement_ignores_invisible_rgb_and_matches_semitransparent_pixels() {
        let a = RgbaImage::from_fn(16, 16, |x, _| {
            if x < 8 {
                Rgba([100, 0, 0, 0])
            } else {
                Rgba([20, 30, 40, 128])
            }
        });
        let mut b = a.clone();
        for (_, _, pixel) in b.enumerate_pixels_mut().filter(|(x, _, _)| *x < 8) {
            *pixel = Rgba([0, 200, 100, 0]);
        }
        let (score, alpha) = compare_with_alpha(&a, &b).unwrap();
        assert_eq!((alpha, score.pixels), (1.0, 1.0));
        let pixel = difference_image(&a, &b).get_pixel(3, 5).0;
        assert_eq!(pixel[0], pixel[1]);
    }

    #[test]
    fn the_difference_image_marks_only_what_differs() {
        let target = square(16, 0, [0, 0, 0, 255]);
        let drawing = RgbaImage::from_pixel(16, 16, Rgba([255, 255, 255, 255]));
        let diff = difference_image(&drawing, &target);
        let inside = diff.get_pixel(2, 8);
        let outside = diff.get_pixel(14, 1);
        assert!(inside[0] > inside[1] + 100, "{inside:?}");
        assert_eq!(outside[0], outside[1], "{outside:?}");
    }
}
