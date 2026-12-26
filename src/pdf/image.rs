//! Image samples: undoing PNG predictors, padding or trimming packed
//! samples to the declared size, stencil masks, CMYK samples, JPX matte
//! un-blending and resampling a colour image together with its soft mask.

use lopdf::{Document, Object, Stream};

use super::color::{ink_to_rgb, rgb_to_bytes};
use super::{JpxSampleLayout, integer, numbers, parse_pdf_hex_color};
use crate::error::{Error, Result};
use crate::ir::Paint;
use crate::pdf::content::decoded_content;

/// How the samples of a Flate or LZW stream were predicted.
fn predictor_of(document: &Document, stream: &Stream) -> Option<Predictor> {
    let raw = [b"DecodeParms".as_slice(), b"DP".as_slice()]
        .into_iter()
        .find_map(|key| stream.dict.get(key).ok())?;
    let resolved = document
        .dereference(raw)
        .ok()
        .map(|(_, value)| value)
        .unwrap_or(raw);
    let parameters = match resolved {
        Object::Dictionary(dictionary) => dictionary.clone(),
        Object::Array(entries) => entries
            .iter()
            .filter_map(|entry| {
                document
                    .dereference(entry)
                    .ok()
                    .map(|(_, value)| value)
                    .unwrap_or(entry)
                    .as_dict()
                    .ok()
                    .cloned()
            })
            // Predictors only apply to Flate and LZW, so the parallel entry
            // that carries one is the entry that matters.
            .find(|dictionary| dictionary.get(b"Predictor").is_ok())?,
        _ => return None,
    };
    let predictor = parameters.get(b"Predictor").and_then(Object::as_i64).ok()?;
    if predictor != 2 && !(10..=15).contains(&predictor) {
        return None;
    }
    let colors = parameters
        .get(b"Colors")
        .and_then(Object::as_i64)
        .unwrap_or(1)
        .max(1) as usize;
    let bits = parameters
        .get(b"BitsPerComponent")
        .and_then(Object::as_i64)
        .unwrap_or(8)
        .max(1) as usize;
    let columns = parameters
        .get(b"Columns")
        .and_then(Object::as_i64)
        .unwrap_or(1)
        .max(1) as usize;
    let row_bytes = columns
        .checked_mul(colors)?
        .checked_mul(bits)?
        .div_ceil(8)
        .max(1);
    Some(if predictor == 2 {
        Predictor::Tiff {
            colors,
            bits,
            row_bytes,
        }
    } else {
        Predictor::Png(PngPredictor {
            bytes_per_pixel: colors.checked_mul(bits)?.div_ceil(8).max(1),
            row_bytes,
        })
    })
}

#[derive(Clone, Copy, Debug)]
enum Predictor {
    Png(PngPredictor),
    /// Each sample is the difference from the one of the same colour to its
    /// left (TIFF 6.0, section 14).
    Tiff {
        colors: usize,
        bits: usize,
        row_bytes: usize,
    },
}

/// Undo TIFF's horizontal differencing. lopdf leaves the differences as they
/// are, which drew a photograph nearly black.
fn undo_differences(data: &mut [u8], colors: usize, bits: usize, row_bytes: usize) {
    for row in data.chunks_mut(row_bytes) {
        match bits {
            8 => {
                for index in colors..row.len() {
                    row[index] = row[index].wrapping_add(row[index - colors]);
                }
            }
            16 => {
                for index in (colors * 2..row.len().saturating_sub(1)).step_by(2) {
                    let left =
                        u16::from_be_bytes([row[index - colors * 2], row[index - colors * 2 + 1]]);
                    let sum = u16::from_be_bytes([row[index], row[index + 1]]).wrapping_add(left);
                    row[index..index + 2].copy_from_slice(&sum.to_be_bytes());
                }
            }
            1 | 2 | 4 => {
                let mask = (1u8 << bits) - 1;
                let shift = |sample: usize| 8 - bits - sample * bits % 8;
                for sample in colors..row.len() * 8 / bits {
                    let left = sample - colors;
                    let left = row[left * bits / 8] >> shift(left);
                    let byte = &mut row[sample * bits / 8];
                    let sum = (*byte >> shift(sample)).wrapping_add(left) & mask;
                    *byte = (*byte & !(mask << shift(sample))) | (sum << shift(sample));
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct PngPredictor {
    bytes_per_pixel: usize,
    row_bytes: usize,
}

impl PngPredictor {
    /// Undo the per-row PNG filters described in RFC 2083 section 6.
    ///
    /// This is done here rather than by the PDF library because lopdf 0.44's
    /// Average filter reconstructs `left + above / 2` instead of
    /// `(left + above) / 2`. Every Average row and everything after it until the
    /// next unfiltered row decodes to noise, and nothing reports an error.
    fn unfilter(&self, data: &[u8]) -> Vec<u8> {
        let stride = self.row_bytes;
        let bpp = self.bytes_per_pixel.min(stride);
        let rows = data.len() / (stride + 1);
        if rows == 0 {
            // The file names the row length, so it may be of any size.
            return Vec::new();
        }
        let mut output = Vec::with_capacity(rows * stride);
        let mut previous = vec![0u8; stride];
        let mut current = vec![0u8; stride];
        for row in 0..rows {
            let start = row * (stride + 1);
            let filter = data[start];
            current.copy_from_slice(&data[start + 1..start + 1 + stride]);
            match filter {
                1 => {
                    for index in bpp..stride {
                        current[index] = current[index].wrapping_add(current[index - bpp]);
                    }
                }
                2 => {
                    for index in 0..stride {
                        current[index] = current[index].wrapping_add(previous[index]);
                    }
                }
                3 => {
                    for index in 0..stride {
                        let left = if index >= bpp {
                            u16::from(current[index - bpp])
                        } else {
                            0
                        };
                        let above = u16::from(previous[index]);
                        current[index] = current[index].wrapping_add(((left + above) / 2) as u8);
                    }
                }
                4 => {
                    for index in 0..stride {
                        let (left, upper_left) = if index >= bpp {
                            (current[index - bpp], previous[index - bpp])
                        } else {
                            (0, 0)
                        };
                        current[index] =
                            current[index].wrapping_add(paeth(left, previous[index], upper_left));
                    }
                }
                // 0 is an unfiltered row; anything else is malformed and is
                // best left as written rather than guessed at.
                _ => {}
            }
            output.extend_from_slice(&current);
            previous.copy_from_slice(&current);
        }
        output
    }
}

fn paeth(left: u8, above: u8, upper_left: u8) -> u8 {
    let estimate = i16::from(left) + i16::from(above) - i16::from(upper_left);
    let distance_left = (estimate - i16::from(left)).abs();
    let distance_above = (estimate - i16::from(above)).abs();
    let distance_upper_left = (estimate - i16::from(upper_left)).abs();
    if distance_left <= distance_above && distance_left <= distance_upper_left {
        left
    } else if distance_above <= distance_upper_left {
        above
    } else {
        upper_left
    }
}

/// Decompress an image or soft-mask stream, undoing any predictor here.
pub(super) fn decode_predicted_content(
    document: &Document,
    stream: &Stream,
    content_limit: usize,
) -> Result<Vec<u8>> {
    let Some(predictor) = predictor_of(document, stream) else {
        return Ok(decoded_content(stream, content_limit)?);
    };
    // Hide the predictor so the library returns the still-predicted rows.
    let mut raw = stream.clone();
    for key in [b"DecodeParms".as_slice(), b"DP"] {
        match raw.dict.get_mut(key) {
            Ok(Object::Dictionary(parameters)) => {
                parameters.remove(b"Predictor");
            }
            Ok(Object::Array(entries)) => {
                for entry in entries {
                    match entry {
                        Object::Dictionary(parameters) => {
                            parameters.remove(b"Predictor");
                        }
                        entry => *entry = Object::Null,
                    }
                }
            }
            _ => {
                raw.dict.remove(key);
            }
        }
    }
    let mut rows = decoded_content(&raw, content_limit)?;
    Ok(match predictor {
        Predictor::Png(predictor) => predictor.unfilter(&rows),
        Predictor::Tiff {
            colors,
            bits,
            row_bytes,
        } => {
            undo_differences(&mut rows, colors, bits, row_bytes);
            rows
        }
    })
}

pub(super) fn cmyk_samples_to_rgb(samples: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(samples.len() / 4 * 3);
    // Neighbouring samples are often the same.
    let mut last = ([0u8; 4], [255u8; 3]);
    for sample in samples.chunks_exact(4) {
        if sample != last.0 {
            let inks = [sample[0], sample[1], sample[2], sample[3]];
            last = (
                inks,
                rgb_to_bytes(ink_to_rgb(inks.map(|ink| f64::from(ink) / 255.0))),
            );
        }
        rgb.extend_from_slice(&last.1);
    }
    rgb
}

/// Most bytes of padding added to image data that stops short, so a tiny
/// file cannot make docsvg build a large image out of nothing; past it the
/// image is skipped, as before padding was added.
pub(super) const MAX_PDF_IMAGE_PADDING_BYTES: usize = 16 * 1024 * 1024;

/// The bytes of packed samples an image of this size needs, each row
/// starting on a byte.
pub(super) fn image_sample_bytes(
    width: usize,
    height: usize,
    bits_per_component: usize,
    components: usize,
) -> Option<usize> {
    width
        .checked_mul(components)?
        .checked_mul(bits_per_component)?
        .div_ceil(8)
        .checked_mul(height)
}

pub(super) fn normalize_image_samples(
    stream: &Stream,
    samples: &[u8],
    width: usize,
    height: usize,
    bits_per_component: usize,
    components: usize,
    color_space: Option<&Object>,
) -> Option<Vec<u8>> {
    if components == 0 {
        return None;
    }
    let samples_per_row = width.checked_mul(components)?;
    let row_bits = samples_per_row.checked_mul(bits_per_component)?;
    let row_bytes = row_bits.div_ceil(8);
    // Data cut short is padded with 0xFF bytes, as poppler pads a short
    // image stream, so the rows that are there are still drawn.
    let needed = row_bytes.checked_mul(height)?;
    if needed.saturating_sub(samples.len()) > MAX_PDF_IMAGE_PADDING_BYTES {
        return None;
    }
    let padded;
    let samples = if samples.len() < needed {
        padded = [samples, &vec![0xFF; needed - samples.len()]].concat();
        padded.as_slice()
    } else {
        samples
    };
    let decode = stream
        .dict
        .get(b"Decode")
        .and_then(Object::as_array)
        .ok()
        .map(|values| numbers(values, usize::MAX));
    let indexed_maximum = match color_space {
        Some(Object::Array(values))
            if values.first().and_then(|value| value.as_name().ok()) == Some(b"Indexed") =>
        {
            integer(values.get(2)).map(|value| value.max(0) as f64)
        }
        _ => None,
    };
    let is_lab = matches!(
        color_space,
        Some(Object::Array(values))
            if values.first().and_then(|value| value.as_name().ok()) == Some(b"Lab")
    );
    let largest = (1u64 << bits_per_component) - 1;
    let mut output = Vec::with_capacity(width.checked_mul(height)?.checked_mul(components)?);
    for row in 0..height {
        let row_bit_start = row.checked_mul(row_bytes)?.checked_mul(8)?;
        for sample_index in 0..samples_per_row {
            let raw = read_bits_at(
                samples,
                row_bit_start.checked_add(sample_index.checked_mul(bits_per_component)?)?,
                bits_per_component,
            )?;
            let component = sample_index % components;
            // An index's default Decode is [0 2^bpc-1], the sample itself
            // (ISO 32000-1, Table 90), not [0 hival]: an 8-bit index into
            // a 16-colour palette is not rescaled onto the palette.
            let default_end = if indexed_maximum.is_some() {
                largest as f64
            } else {
                1.0
            };
            let minimum = decode
                .as_ref()
                .and_then(|values| values.get(component * 2))
                .copied()
                .unwrap_or(0.0);
            let maximum = decode
                .as_ref()
                .and_then(|values| values.get(component * 2 + 1))
                .copied()
                .unwrap_or(default_end);
            let decoded = minimum + raw as f64 / largest as f64 * (maximum - minimum);
            output.push(if is_lab {
                (raw as f64 / largest as f64 * 255.0).round() as u8
            } else if let Some(indexed_maximum) = indexed_maximum {
                decoded.clamp(0.0, indexed_maximum).round() as u8
            } else {
                (decoded.clamp(0.0, 1.0) * 255.0).round() as u8
            });
        }
    }
    Some(output)
}

pub(super) fn decode_stencil_image(
    stream: &Stream,
    samples: &[u8],
    width: usize,
    height: usize,
    bits_per_component: usize,
    paint: &Paint,
) -> Option<Vec<u8>> {
    let row_bits = width.checked_mul(bits_per_component)?;
    let row_bytes = row_bits.div_ceil(8);
    if samples.len() < row_bytes.checked_mul(height)? {
        return None;
    }
    let (color, opacity) = match paint {
        Paint::Solid { color, opacity } => {
            (parse_pdf_hex_color(color).unwrap_or([0, 0, 0]), *opacity)
        }
        _ => ([0, 0, 0], 1.0),
    };
    let decode = stream
        .dict
        .get(b"Decode")
        .and_then(Object::as_array)
        .ok()
        .map(|values| numbers(values, 2))
        .filter(|values| values.len() == 2)
        .unwrap_or_else(|| vec![0.0, 1.0]);
    let largest = (1u64 << bits_per_component) - 1;
    let mut output = Vec::with_capacity(width.checked_mul(height)?.checked_mul(4)?);
    for row in 0..height {
        let row_bit_start = row.checked_mul(row_bytes)?.checked_mul(8)?;
        for column in 0..width {
            let raw = read_bits_at(
                samples,
                row_bit_start.checked_add(column.checked_mul(bits_per_component)?)?,
                bits_per_component,
            )?;
            let decoded = decode[0] + raw as f64 / largest as f64 * (decode[1] - decode[0]);
            let alpha = if decoded < 0.5 {
                (opacity.clamp(0.0, 1.0) * 255.0).round() as u8
            } else {
                0
            };
            output.extend_from_slice(&[color[0], color[1], color[2], alpha]);
        }
    }
    Some(output)
}

fn read_bits_at(data: &[u8], bit_start: usize, bits: usize) -> Option<u64> {
    if bits == 0 || bits > 16 || bit_start.checked_add(bits)? > data.len().checked_mul(8)? {
        return None;
    }
    let mut value = 0u64;
    for position in bit_start..bit_start + bits {
        value = (value << 1) | u64::from((data[position / 8] >> (7 - position % 8)) & 1);
    }
    Some(value)
}

/// Undoes the preblending of a soft-masked image whose mask has `/Matte`
/// (ISO 32000-1, 11.6.5.3): each colour was stored as
/// `m + alpha * (c - m)`, so `c = m + (stored - m) / alpha`. `pixels` hold
/// `components` colour bytes followed by one alpha byte; the matte is in
/// the image's colour space, which is only used when its component count
/// matches the output's.
pub(super) fn unpremultiply_matte(pixels: &mut [u8], components: usize, matte: &[f64]) {
    for pixel in pixels.chunks_exact_mut(components + 1) {
        let alpha = f64::from(pixel[components]) / 255.0;
        if alpha <= 0.0 {
            continue;
        }
        for (value, matte) in pixel[..components].iter_mut().zip(matte) {
            let matte = matte.clamp(0.0, 1.0) * 255.0;
            *value = (matte + (f64::from(*value) - matte) / alpha)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
}

/// Unblends JPX color samples for PDF `SMaskInData=2` images. The color
/// samples and `/Matte` values are in the same directly-supported DeviceGray,
/// DeviceRGB, CalGray, or CalRGB component space, so the PDF preblend equation can be inverted
/// before the samples are converted to 8-bit PNG output.
pub(super) fn unblend_jpx_matte_samples(
    packed: &mut [u8],
    layout: JpxSampleLayout,
    alpha_samples: &[i32],
    maximum_sample: u32,
    matte: &[f64],
) -> Result<()> {
    let JpxSampleLayout {
        row_bytes,
        width,
        height,
        components,
        bits,
    } = layout;
    let pixel_count = width
        .checked_mul(height)
        .ok_or_else(|| Error::LimitExceeded("PDF JPX matte pixel count overflowed".into()))?;
    let required_bytes = row_bytes
        .checked_mul(height)
        .ok_or_else(|| Error::LimitExceeded("PDF JPX matte packed size overflowed".into()))?;
    if !(1..=16).contains(&bits)
        || components == 0
        || alpha_samples.len() != pixel_count
        || matte.len() != components
        || packed.len() < required_bytes
        || maximum_sample == 0
    {
        return Err(Error::InvalidInput(
            "PDF JPX matte dimensions or sample counts are inconsistent".into(),
        ));
    }
    let maximum = f64::from(maximum_sample);
    for row in 0..height {
        let row_bit_start = row
            .checked_mul(row_bytes)
            .and_then(|bytes| bytes.checked_mul(8))
            .ok_or_else(|| Error::LimitExceeded("PDF JPX matte row offset overflowed".into()))?;
        for column in 0..width {
            let pixel = row * width + column;
            let alpha = alpha_samples[pixel];
            if !(0..=maximum_sample as i32).contains(&alpha) {
                return Err(Error::InvalidInput(
                    "PDF JPX alpha sample is outside its declared precision".into(),
                ));
            }
            let alpha = f64::from(alpha as u32) / maximum;
            for (component, matte_component) in matte.iter().copied().enumerate() {
                let component_index = column
                    .checked_mul(components)
                    .and_then(|offset| offset.checked_add(component))
                    .ok_or_else(|| {
                        Error::LimitExceeded("PDF JPX matte component offset overflowed".into())
                    })?;
                let bit_start = row_bit_start
                    .checked_add(component_index.checked_mul(bits).ok_or_else(|| {
                        Error::LimitExceeded("PDF JPX matte bit offset overflowed".into())
                    })?)
                    .ok_or_else(|| {
                        Error::LimitExceeded("PDF JPX matte bit offset overflowed".into())
                    })?;
                let sample = read_bits_at(packed, bit_start, bits).ok_or_else(|| {
                    Error::InvalidInput("PDF JPX matte sample is truncated".into())
                })?;
                if sample > u64::from(maximum_sample) {
                    return Err(Error::InvalidInput(
                        "PDF JPX sample is outside its declared precision".into(),
                    ));
                }
                let preblended = sample as f64 / maximum;
                let unblended = if alpha == 0.0 {
                    0.0
                } else {
                    matte_component + (preblended - matte_component) / alpha
                };
                let unblended = (unblended.clamp(0.0, 1.0) * maximum).round() as u32;
                for bit in 0..bits {
                    let position = bit_start + bit;
                    let bit_mask = 1 << (7 - position % 8);
                    let sample_bit = ((unblended >> (bits - bit - 1)) & 1) as u8;
                    if sample_bit == 0 {
                        packed[position / 8] &= !bit_mask;
                    } else {
                        packed[position / 8] |= bit_mask;
                    }
                }
            }
        }
    }
    Ok(())
}

/// Resamples a packed color image and its grayscale soft mask directly into
/// the interleaved alpha output. This avoids holding separate color and mask
/// resample buffers while also allocating the final PNG samples.
pub(super) fn resample_image_with_alpha(
    color: &[u8],
    color_dimensions: (usize, usize),
    components: usize,
    alpha: &[u8],
    alpha_dimensions: (usize, usize),
    target_dimensions: (usize, usize),
) -> Vec<u8> {
    let (color_width, color_height) = color_dimensions;
    let (alpha_width, alpha_height) = alpha_dimensions;
    let (target_width, target_height) = target_dimensions;
    let pixel_count = target_width.saturating_mul(target_height);
    let mut output = Vec::with_capacity(pixel_count.saturating_mul(components + 1));
    let color_width = color_width.max(1);
    let color_height = color_height.max(1);
    let alpha_width = alpha_width.max(1);
    let alpha_height = alpha_height.max(1);
    for y in 0..target_height {
        let color_y = (y.saturating_mul(color_height) / target_height.max(1)).min(color_height - 1);
        let alpha_y = (y.saturating_mul(alpha_height) / target_height.max(1)).min(alpha_height - 1);
        for x in 0..target_width {
            let color_x =
                (x.saturating_mul(color_width) / target_width.max(1)).min(color_width - 1);
            let alpha_x =
                (x.saturating_mul(alpha_width) / target_width.max(1)).min(alpha_width - 1);
            let color_start =
                (color_y.saturating_mul(color_width) + color_x).saturating_mul(components);
            match color.get(color_start..color_start.saturating_add(components)) {
                Some(pixel) => output.extend_from_slice(pixel),
                None => output.extend(std::iter::repeat_n(0u8, components)),
            }
            output.push(
                alpha
                    .get(alpha_y.saturating_mul(alpha_width) + alpha_x)
                    .copied()
                    .unwrap_or(0),
            );
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unblends_packed_jpx_matte_samples_at_each_supported_precision() {
        for components in [1usize, 3] {
            for bits in [1usize, 2, 4, 8, 16] {
                let maximum = (1u32 << bits) - 1;
                let alpha = if bits == 1 { maximum } else { maximum / 2 };
                let row_bytes = (components * bits).div_ceil(8);
                let mut packed = vec![0u8; row_bytes];
                for component in 0..components {
                    for bit in 0..bits {
                        if (alpha >> (bits - bit - 1)) & 1 != 0 {
                            let position = component * bits + bit;
                            packed[position / 8] |= 1 << (7 - position % 8);
                        }
                    }
                }

                let matte = vec![0.0; components];
                unblend_jpx_matte_samples(
                    &mut packed,
                    JpxSampleLayout {
                        row_bytes,
                        width: 1,
                        height: 1,
                        components,
                        bits,
                    },
                    &[alpha as i32],
                    maximum,
                    &matte,
                )
                .unwrap();

                for component in 0..components {
                    assert_eq!(
                        read_bits_at(&packed, component * bits, bits),
                        Some(u64::from(maximum))
                    );
                }
            }
        }
    }

    #[test]
    fn unpacks_subbyte_image_rows_and_stencil_alpha() {
        let grayscale = Stream::new(
            lopdf::dictionary! { "Decode" => vec![0.into(), 1.into()] },
            Vec::new(),
        );
        let samples = normalize_image_samples(
            &grayscale,
            &[0x08, 0xF0, 0xF8, 0x00],
            3,
            2,
            4,
            1,
            Some(&Object::Name(b"DeviceGray".to_vec())),
        )
        .unwrap();
        assert_eq!(samples, vec![0, 136, 255, 255, 136, 0]);

        let stencil = Stream::new(
            lopdf::dictionary! { "Decode" => vec![0.into(), 1.into()] },
            Vec::new(),
        );
        let rgba = decode_stencil_image(
            &stencil,
            &[0b1010_1010],
            8,
            1,
            1,
            &Paint::Solid {
                color: "#00FF00".into(),
                opacity: 0.5,
            },
        )
        .unwrap();
        assert_eq!(&rgba[0..4], &[0, 255, 0, 0]);
        assert_eq!(&rgba[4..8], &[0, 255, 0, 128]);
    }
}
