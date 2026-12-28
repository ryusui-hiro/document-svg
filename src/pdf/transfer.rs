//! Transfer functions (ISO 32000-1 10.5): curves that an ExtGState puts
//! between a colour and what is painted, one for all channels or one each.

use lopdf::{Document, Object};

use super::function::evaluate_pdf_function;
use super::parse_pdf_hex_color;
use crate::ir::Paint;

/// What each level of red, green and blue becomes.
#[derive(Debug, PartialEq)]
pub(super) struct Transfer([[u8; 256]; 3]);

impl Transfer {
    /// The functions of a `/TR` or `/TR2` entry, or `None` when they change
    /// nothing or cannot be evaluated.
    pub(super) fn of(document: &Document, object: &Object) -> Option<Self> {
        let (_, object) = document.dereference(object).ok()?;
        let curves = match object {
            // One for each process colour; the fourth is for black.
            Object::Array(functions) if functions.len() >= 3 => {
                let mut curves = [[0; 256]; 3];
                for (curve, function) in curves.iter_mut().zip(functions) {
                    *curve = levels(document, function)?;
                }
                curves
            }
            Object::Array(functions) => [levels(document, functions.first()?)?; 3],
            function => [levels(document, function)?; 3],
        };
        let unchanged = |curve: &[u8; 256]| {
            curve
                .iter()
                .enumerate()
                .all(|(level, value)| level == usize::from(*value))
        };
        (!curves.iter().all(unchanged)).then_some(Self(curves))
    }

    /// Applies the curves to pixels of `channels` bytes, the last of which is
    /// alpha when there are two or four.
    pub(super) fn apply(&self, pixels: &mut [u8], channels: usize) {
        for pixel in pixels.chunks_exact_mut(channels) {
            if channels < 3 {
                pixel[0] = self.0[0][usize::from(pixel[0])];
                continue;
            }
            for (value, curve) in pixel.iter_mut().zip(&self.0) {
                *value = curve[usize::from(*value)];
            }
        }
    }

    /// Whether red, green and blue have the same curve, so that a gray stays
    /// one.
    pub(super) fn keeps_gray(&self) -> bool {
        self.0[0] == self.0[1] && self.0[1] == self.0[2]
    }

    /// A number that tells these curves from others on the page.
    pub(super) fn fingerprint(&self) -> u32 {
        // FNV-1a.
        self.0
            .as_flattened()
            .iter()
            .fold(0x811C_9DC5, |hash, level| {
                (hash ^ u32::from(*level)).wrapping_mul(0x0100_0193)
            })
    }

    fn color(&self, color: &mut String) {
        if let Some(mut rgb) = parse_pdf_hex_color(color) {
            self.apply(&mut rgb, 3);
            *color = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
        }
    }

    /// The paint as it is shown. What a tiling pattern paints has its own
    /// graphics state and is left alone.
    pub(super) fn paint(&self, paint: &Paint) -> Paint {
        let mut paint = paint.clone();
        match &mut paint {
            Paint::Solid { color, .. } => self.color(color),
            Paint::LinearGradient(gradient) => {
                for stop in &mut gradient.stops {
                    self.color(&mut stop.color);
                }
            }
            Paint::RadialGradient(gradient) => {
                for stop in &mut gradient.stops {
                    self.color(&mut stop.color);
                }
            }
            Paint::None | Paint::PatternRef { .. } => {}
        }
        paint
    }
}

fn levels(document: &Document, function: &Object) -> Option<[u8; 256]> {
    let (_, function) = document.dereference(function).ok()?;
    let mut levels = std::array::from_fn(|level| level as u8);
    if matches!(function, Object::Name(_)) {
        // `Identity`, or `Default` for the device's own curve.
        return Some(levels);
    }
    for level in &mut levels {
        let value = evaluate_pdf_function(document, function, f64::from(*level) / 255.0, 0)?;
        *level = (value.first()?.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    Some(levels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    fn inverting() -> Object {
        Object::Dictionary(dictionary! {
            "FunctionType" => 2, "N" => 1,
            "Domain" => vec![0.into(), 1.into()],
            "C0" => vec![1.into()], "C1" => vec![0.into()],
        })
    }

    #[test]
    fn one_function_serves_every_channel() {
        let document = Document::with_version("1.7");
        let transfer = Transfer::of(&document, &inverting()).expect("curves");
        let mut pixels = [0, 10, 255, 128];
        transfer.apply(&mut pixels, 4);
        assert_eq!(pixels, [255, 245, 0, 128]);
        assert!(transfer.keeps_gray());
        assert_eq!(
            transfer.paint(&Paint::solid("#00FF10")),
            Paint::solid("#FF00EF")
        );
    }

    #[test]
    fn each_channel_may_have_its_own() {
        let document = Document::with_version("1.7");
        let identity = || Object::Name(b"Identity".to_vec());
        let functions = Object::Array(vec![identity(), inverting(), identity(), identity()]);
        let transfer = Transfer::of(&document, &functions).expect("curves");
        let mut pixels = [1, 2, 3];
        transfer.apply(&mut pixels, 3);
        assert_eq!(pixels, [1, 253, 3]);
        assert!(!transfer.keeps_gray());
    }

    #[test]
    fn a_curve_that_changes_nothing_is_none() {
        let document = Document::with_version("1.7");
        assert!(Transfer::of(&document, &Object::Name(b"Identity".to_vec())).is_none());
        assert!(Transfer::of(&document, &Object::Name(b"Default".to_vec())).is_none());
    }
}
