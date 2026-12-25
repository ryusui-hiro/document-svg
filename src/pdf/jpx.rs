//! JPEG 2000 images as the samples that a PDF image has: every component as
//! large as the image, of one precision and from zero up, with its colours as
//! gray, RGB or CMYK.

use jpeg2k::{
    ColorSpace as Jpeg2000ColorSpace, DecodeParameters as Jpeg2000Parameters,
    Image as Jpeg2000Image,
};

use super::{MAX_PDF_JPX_DECODED_SAMPLE_BYTES, MAX_PDF_JPX_PIXELS};
use crate::error::{Error, Result};
use crate::jpeg2000::parse_jpx_header;

/// More components than any colour space of a page has.
const MAX_COMPONENTS: usize = 32;
/// The most often that a file can hold an image at half the size.
const MAX_HALVINGS: u32 = 32;

pub(super) struct JpxImage {
    pub(super) width: usize,
    pub(super) height: usize,
    /// The precision of all samples, 16 at most.
    pub(super) bits: usize,
    pub(super) components: Vec<Vec<i32>>,
    /// The first component that the file marks as its opacity.
    pub(super) alpha: Option<usize>,
    /// The file says that its colours are inks.
    pub(super) cmyk: bool,
}

impl JpxImage {
    /// The components that are not the opacity.
    pub(super) fn colors(&self) -> Vec<usize> {
        (0..self.components.len())
            .filter(|index| Some(*index) != self.alpha)
            .collect()
    }

    pub(super) fn largest(&self) -> u32 {
        (1 << self.bits) - 1
    }

    /// The samples of the components `indices`, packed in rows as those of
    /// any other PDF image.
    pub(super) fn packed(&self, indices: &[usize]) -> Vec<u8> {
        let row_bytes = (self.width * indices.len() * self.bits).div_ceil(8);
        let mut packed = vec![0u8; row_bytes * self.height];
        for (row, line) in packed.chunks_exact_mut(row_bytes).enumerate() {
            let start = row * self.width;
            let samples = (start..start + self.width).flat_map(|pixel| {
                indices
                    .iter()
                    .map(move |index| self.components[*index][pixel])
            });
            match self.bits {
                8 => {
                    for (byte, sample) in line.iter_mut().zip(samples) {
                        *byte = sample as u8;
                    }
                }
                16 => {
                    for (bytes, sample) in line.chunks_exact_mut(2).zip(samples) {
                        bytes.copy_from_slice(&(sample as u16).to_be_bytes());
                    }
                }
                bits => {
                    for (place, sample) in samples.enumerate() {
                        for bit in 0..bits {
                            if (sample >> (bits - bit - 1)) & 1 != 0 {
                                let target = place * bits + bit;
                                line[target / 8] |= 1 << (7 - target % 8);
                            }
                        }
                    }
                }
            }
        }
        packed
    }

    /// One component with a byte for each sample.
    pub(super) fn bytes(&self, index: usize) -> Vec<u8> {
        let largest = self.largest();
        self.components[index]
            .iter()
            .map(|sample| ((*sample as u32 * 255 + largest / 2) / largest) as u8)
            .collect()
    }
}

/// Decodes a JP2 file or a bare codestream. `None` is one that the decoder
/// cannot read. With `raw`, the samples stay as they are stored, though the
/// file may have a palette for them.
pub(super) fn decode_jpx(
    encoded: &[u8],
    content_limit: usize,
    raw: bool,
) -> Result<Option<JpxImage>> {
    if encoded.len() > content_limit {
        return Err(Error::LimitExceeded(format!(
            "PDF JPX image stream exceeds {content_limit} bytes"
        )));
    }
    let header = parse_jpx_header(encoded)?;
    // The format keeps an image at half its size, a quarter and so on, too:
    // of one that is too large to show, the largest of these that is not.
    let limit = content_limit.min(MAX_PDF_JPX_DECODED_SAMPLE_BYTES);
    let size = |halvings: u32| {
        let halved = |length: u32| u64::from(length).div_ceil(1 << halvings) as usize;
        (halved(header.width), halved(header.height))
    };
    let fits = |(width, height): (usize, usize), components: usize| {
        let pixels = width.saturating_mul(height);
        pixels <= MAX_PDF_JPX_PIXELS
            && pixels
                .saturating_mul(components)
                .saturating_mul(std::mem::size_of::<i32>())
                <= limit
    };
    let too_large = || {
        Error::LimitExceeded(format!(
            "PDF JPX image is {}x{} with {} component(s); maximum is {MAX_PDF_JPX_PIXELS} pixels and {limit} bytes of samples",
            header.width,
            header.height,
            header.components.len()
        ))
    };
    let halvings = (0..=MAX_HALVINGS)
        .find(|halvings| fits(size(*halvings), header.components.len()))
        .ok_or_else(too_large)?;
    let (width, height) = size(halvings);
    if header.components.len() > MAX_COMPONENTS
        || header
            .components
            .iter()
            .any(|component| !(1..=31).contains(&component.precision))
    {
        return Ok(None);
    }
    let mut parameters = Jpeg2000Parameters::new().reduce(halvings);
    if raw {
        parameters = parameters.ignore_pclr_cmap_cdef();
    }
    let image = match Jpeg2000Image::from_bytes_with(encoded, parameters) {
        Ok(image) => image,
        // It may not hold a size that small.
        Err(_) if halvings > 0 => return Err(too_large()),
        Err(_) => return Ok(None),
    };
    // A palette in the file is applied by the decoder, so that there can be
    // more components than the header has.
    let decoded = image.components();
    if decoded.is_empty() || decoded.len() > MAX_COMPONENTS {
        return Ok(None);
    }
    if !fits((width, height), decoded.len()) {
        return Err(too_large());
    }
    let bits = decoded
        .iter()
        .map(jpeg2k::ImageComponent::precision)
        .max()
        .unwrap_or(8)
        .clamp(1, 16);
    let mut components = Vec::with_capacity(decoded.len());
    for component in decoded {
        let size = (component.width() as usize, component.height() as usize);
        let precision = component.precision();
        if size.0 == 0
            || size.1 == 0
            || component.data().len() < size.0.saturating_mul(size.1)
            || !(1..=31).contains(&precision)
        {
            return Ok(None);
        }
        let largest = (1i64 << precision) - 1;
        let below = if component.is_signed() {
            1i64 << (precision - 1)
        } else {
            0
        };
        let level = |sample: i32| {
            let sample = (i64::from(sample) + below).clamp(0, largest);
            if precision == bits {
                sample as i32
            } else {
                let target = (1i64 << bits) - 1;
                ((sample * target + largest / 2) / largest) as i32
            }
        };
        components.push(enlarged(component.data(), size, (width, height), level));
    }
    let alpha = decoded.iter().position(jpeg2k::ImageComponent::is_alpha);
    let color_space = image.color_space();
    let mut image = JpxImage {
        width,
        height,
        bits: bits as usize,
        components,
        alpha,
        cmyk: matches!(color_space, Jpeg2000ColorSpace::CMYK),
    };
    // Colour that is stored coarser than the light is no RGB, whatever the
    // file leaves out about it.
    let coarser = |index: usize| {
        decoded
            .get(index)
            .is_some_and(|component| component.width() < decoded[0].width())
    };
    let light_and_color = match color_space {
        Jpeg2000ColorSpace::SYCC | Jpeg2000ColorSpace::EYCC => true,
        Jpeg2000ColorSpace::SRGB | Jpeg2000ColorSpace::CMYK | Jpeg2000ColorSpace::Gray => false,
        _ => coarser(1) && coarser(2),
    };
    if light_and_color && let [y, blue, red] = image.colors()[..] {
        ycc_to_rgb(&mut image, [y, blue, red]);
    }
    Ok(Some(image))
}

/// A component at the size of the image; the samples between those it has
/// are taken from the ones around them.
fn enlarged(
    samples: &[i32],
    size: (usize, usize),
    target: (usize, usize),
    level: impl Fn(i32) -> i32,
) -> Vec<i32> {
    if size == target {
        return samples[..size.0 * size.1]
            .iter()
            .map(|sample| level(*sample))
            .collect();
    }
    let places = |from: usize, to: usize| {
        (0..to)
            .map(|index| {
                let at = ((index as f64 + 0.5) * from as f64 / to as f64 - 0.5)
                    .clamp(0.0, (from - 1) as f64);
                let first = at as usize;
                (first, (first + 1).min(from - 1), at - first as f64)
            })
            .collect::<Vec<_>>()
    };
    let columns = places(size.0, target.0);
    let mut result = Vec::with_capacity(target.0 * target.1);
    for (above, below, down) in places(size.1, target.1) {
        let sample = |row: usize, column: usize| f64::from(level(samples[row * size.0 + column]));
        for (left, right, across) in &columns {
            let mix =
                |row: usize| sample(row, *left) * (1.0 - across) + sample(row, *right) * across;
            result.push((mix(above) * (1.0 - down) + mix(below) * down).round() as i32);
        }
    }
    result
}

/// ITU-R BT.601, as JPEG has it.
fn ycc_to_rgb(image: &mut JpxImage, indices: [usize; 3]) {
    let largest = f64::from(image.largest());
    let middle = f64::from(1u32 << (image.bits - 1));
    for pixel in 0..image.width * image.height {
        let [y, blue, red] = indices.map(|index| f64::from(image.components[index][pixel]));
        let (blue, red) = (blue - middle, red - middle);
        let rgb = [
            y + 1.402 * red,
            y - 0.344_136 * blue - 0.714_136 * red,
            y + 1.772 * blue,
        ];
        for (index, value) in indices.into_iter().zip(rgb) {
            image.components[index][pixel] = value.round().clamp(0.0, largest) as i32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_are_enlarged_between_their_samples() {
        let same = |sample| sample;
        assert_eq!(enlarged(&[0, 100], (2, 1), (4, 1), same), [0, 25, 75, 100]);
        assert_eq!(enlarged(&[7], (1, 1), (2, 2), same), [7; 4]);
    }

    #[test]
    fn light_and_colour_become_red_green_and_blue() {
        let mut image = JpxImage {
            width: 3,
            height: 1,
            bits: 8,
            components: vec![vec![76, 128, 29], vec![85, 128, 255], vec![255, 128, 107]],
            alpha: None,
            cmyk: false,
        };
        ycc_to_rgb(&mut image, [0, 1, 2]);
        let pixel = |index: usize| [0, 1, 2].map(|part: usize| image.components[part][index]);
        assert_eq!(pixel(0), [254, 0, 0]);
        assert_eq!(pixel(1), [128, 128, 128]);
        assert_eq!(pixel(2), [0, 0, 254]);
    }

    #[test]
    fn an_image_too_large_to_show_is_refused_before_it_is_decoded() {
        // A codestream that is no more than the size it announces.
        let side = 100_000u32.to_be_bytes();
        let mut encoded = vec![0xff, 0x4f, 0xff, 0x51, 0, 47, 0, 0];
        for part in [side, side, [0; 4], [0; 4], side, side, [0; 4], [0; 4]] {
            encoded.extend(part);
        }
        encoded.extend([0, 3]);
        encoded.extend([7, 1, 1].repeat(3));
        let error = decode_jpx(&encoded, usize::MAX, false).err().unwrap();
        assert!(error.to_string().contains("100000x100000"), "{error}");
    }

    #[test]
    fn samples_are_packed_by_row() {
        let image = JpxImage {
            width: 3,
            height: 2,
            bits: 2,
            components: vec![vec![0, 1, 2, 3, 2, 1]],
            alpha: None,
            cmyk: false,
        };
        assert_eq!(image.packed(&[0]), [0b0001_1000, 0b1110_0100]);
        assert_eq!(image.bytes(0), [0, 85, 170, 255, 170, 85]);
    }
}
