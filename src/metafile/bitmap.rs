//! Bitmaps inside metafiles: a device-independent bitmap is a BMP file
//! without its first 14 bytes, with the picture's own header in front.

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};

/// The most memory that a bitmap inside a metafile may take when unpacked.
const MAX_BITMAP_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(super) struct Bitmap {
    pixels: RgbaImage,
}

/// How the dots of a bitmap meet what is there already.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mixing {
    Copy,
    /// White leaves what is there: a mask before its picture.
    And,
    /// Black leaves what is there: a picture after its mask.
    Or,
    /// The dots the other way round.
    Not,
    /// One colour leaves what is there.
    Except([u8; 3]),
    /// The fourth channel says how much of each dot is seen; the others hold
    /// that share of the colour.
    Alpha,
    /// The fourth channel says how much is seen of the colours as they are.
    Seen,
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let bytes = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

/// How many bytes the header of a bitmap takes, with its masks and colours.
fn header_length(header: &[u8]) -> Option<usize> {
    let size = read_u32(header, 0)? as usize;
    if size == 12 {
        let bits = read_u16(header, 10)?;
        let colors = if bits <= 8 { 1usize << bits } else { 0 };
        return Some(12 + colors * 3);
    }
    if !(40..=1_024).contains(&size) {
        return None;
    }
    let (bits, compression) = (read_u16(header, 14)?, read_u32(header, 16)?);
    let used = read_u32(header, 32)? as usize;
    let colors = match (used, bits) {
        (0, 1..=8) => 1 << bits,
        (used, _) => used.min(256),
    };
    let masks = match (size, compression) {
        (40, 3) => 12,
        (40, 6) => 16,
        _ => 0,
    };
    Some(size + masks + colors * 4)
}

impl Bitmap {
    /// A bitmap whose header and dots lie apart.
    pub fn from_parts(header: &[u8], dots: &[u8]) -> Option<Self> {
        let size = read_u32(header, 0)? as usize;
        // The dots may be a whole JPEG or PNG file.
        if size >= 40 && matches!(read_u32(header, 16)?, 4 | 5) {
            return Self::from_file(dots);
        }
        let length = header_length(header)?.min(header.len());
        let mut file = Vec::with_capacity(14 + length + dots.len());
        file.extend_from_slice(b"BM");
        file.extend_from_slice(&u32::try_from(14 + length + dots.len()).ok()?.to_le_bytes());
        file.extend_from_slice(&[0; 4]);
        file.extend_from_slice(&u32::try_from(14 + length).ok()?.to_le_bytes());
        file.extend_from_slice(&header[..length]);
        file.extend_from_slice(dots);
        // Files leave off dots at the end, which are then black or unseen.
        let (width, height, bits) = if size == 12 {
            (
                u64::from(read_u16(header, 4)?),
                u64::from(read_u16(header, 6)?),
                u64::from(read_u16(header, 10)?),
            )
        } else {
            (
                u64::from(read_u32(header, 4)?),
                u64::from(read_u32(header, 8)?.cast_signed().unsigned_abs()),
                u64::from(read_u16(header, 14)?),
            )
        };
        if size == 12 || matches!(read_u32(header, 16)?, 0 | 3) {
            let needed = width
                .checked_mul(bits)?
                .div_ceil(32)
                .checked_mul(4)?
                .checked_mul(height)?;
            if needed > MAX_BITMAP_BYTES {
                return None;
            }
            let needed = 14 + length + usize::try_from(needed).ok()?;
            if file.len() < needed {
                file.resize(needed, 0);
            }
        }
        let mut bitmap = Self::decoded(&file, ImageFormat::Bmp)?;
        if bits == 32 && matches!(read_u32(header, 16)?, 0 | 3) {
            bitmap.read_alpha(
                file.get(14 + length..)?,
                read_u32(header, 8)?.cast_signed() > 0,
            );
        }
        Some(bitmap)
    }

    /// Takes the fourth byte of each dot of a 32-bit bitmap, which readers of
    /// picture files leave out. Zero in all of them means nothing.
    fn read_alpha(&mut self, dots: &[u8], upwards: bool) {
        let (width, height) = (self.pixels.width() as usize, self.pixels.height() as usize);
        let alphas = || dots.iter().skip(3).step_by(4).take(width * height);
        if width == 0 || alphas().all(|alpha| *alpha == 0) {
            return;
        }
        for (index, alpha) in alphas().enumerate() {
            let (column, row) = (index % width, index / width);
            let row = if upwards { height - 1 - row } else { row };
            self.pixels.get_pixel_mut(column as u32, row as u32).0[3] = *alpha;
        }
    }

    /// A bitmap with its dots straight after its header.
    pub fn packed(bytes: &[u8]) -> Option<Self> {
        let length = header_length(bytes)?;
        Self::from_parts(bytes, bytes.get(length..)?)
    }

    /// A picture file of any kind that the program reads.
    pub fn from_file(bytes: &[u8]) -> Option<Self> {
        Self::decoded(bytes, image::guess_format(bytes).ok()?)
    }

    fn decoded(file: &[u8], format: ImageFormat) -> Option<Self> {
        let mut reader = image::ImageReader::with_format(std::io::Cursor::new(file), format);
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(MAX_BITMAP_BYTES);
        reader.limits(limits);
        let mut pixels = reader.decode().ok()?.to_rgba8();
        // Windows leaves the fourth byte of a dot at zero where it means
        // nothing, and shows the dot.
        if format == ImageFormat::Bmp && pixels.pixels().all(|pixel| pixel.0[3] == 0) {
            for pixel in pixels.pixels_mut() {
                pixel.0[3] = 255;
            }
        }
        Some(Self { pixels })
    }

    pub fn from_raw(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        Some(Self {
            pixels: RgbaImage::from_raw(width, height, rgba)?,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.pixels.dimensions()
    }

    /// The part at `x`, `y` of this size, as far as there is one.
    pub fn part(&self, x: i32, y: i32, width: i32, height: i32) -> Option<Self> {
        let (whole_width, whole_height) = self.size();
        let (x, y) = (u32::try_from(x.max(0)).ok()?, u32::try_from(y.max(0)).ok()?);
        let width = width.unsigned_abs().min(whole_width.checked_sub(x)?);
        let height = height.unsigned_abs().min(whole_height.checked_sub(y)?);
        if width == 0 || height == 0 {
            return None;
        }
        if (width, height) == self.size() {
            return Some(self.clone());
        }
        Some(Self {
            pixels: image::imageops::crop_imm(&self.pixels, x, y, width, height).to_image(),
        })
    }

    /// The dots as they are to be seen.
    pub fn mixed(mut self, mixing: Mixing) -> Self {
        for Rgba([red, green, blue, alpha]) in self.pixels.pixels_mut() {
            match mixing {
                Mixing::Copy => *alpha = 255,
                Mixing::Seen => {}
                Mixing::And => {
                    let light = (u16::from(*red) + u16::from(*green) + u16::from(*blue)) / 3;
                    *alpha = 255 - light as u8;
                    (*red, *green, *blue) = (0, 0, 0);
                }
                Mixing::Or => {
                    *alpha = if (*red, *green, *blue) == (0, 0, 0) {
                        0
                    } else {
                        255
                    };
                }
                Mixing::Not => {
                    (*red, *green, *blue, *alpha) = (255 - *red, 255 - *green, 255 - *blue, 255);
                }
                Mixing::Except(color) => {
                    *alpha = if [*red, *green, *blue] == color {
                        0
                    } else {
                        255
                    };
                }
                Mixing::Alpha => {
                    for channel in [red, green, blue] {
                        if *alpha > 0 {
                            *channel =
                                (u16::from(*channel) * 255 / u16::from(*alpha)).min(255) as u8;
                        }
                    }
                }
            }
        }
        self
    }

    /// The picture as a `data:` address.
    pub fn href(&self) -> Option<String> {
        let mut png = std::io::Cursor::new(Vec::new());
        let whole = self.pixels.pixels().all(|pixel| pixel.0[3] == 255);
        let picture = if whole {
            DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(self.pixels.clone()).to_rgb8())
        } else {
            DynamicImage::ImageRgba8(self.pixels.clone())
        };
        picture.write_to(&mut png, ImageFormat::Png).ok()?;
        Some(format!(
            "data:image/png;base64,{}",
            BASE64_STANDARD.encode(png.into_inner())
        ))
    }
}

/// How a raster operation of a bitmap mixes; `None` where nothing of the
/// bitmap is seen.
pub(super) fn mixing_of(operation: u32) -> Option<Mixing> {
    match operation >> 16 & 0xFF {
        0xCC | 0xC0 | 0xCA => Some(Mixing::Copy),
        0x88 => Some(Mixing::And),
        0xEE | 0x66 | 0xFB => Some(Mixing::Or),
        0x33 => Some(Mixing::Not),
        0xBB => Some(Mixing::Or),
        // Nothing, black, white, the brush and the other way round.
        0xAA | 0x00 | 0xFF | 0xF0 | 0x55 | 0x5A => None,
        _ => Some(Mixing::Copy),
    }
}
