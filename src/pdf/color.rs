//! Colour spaces (ISO 32000-1, 8.6): how many components a space takes,
//! whether it is a pattern space, and turning components in device, CIE,
//! ICC, indexed, separation and DeviceN spaces into sRGB.

use lopdf::{Document, Object};

use super::function::evaluate_pdf_function_inputs;
use super::{integer, number, numbers, object_bytes};

pub(super) fn pdf_color_component_count(
    document: &Document,
    color_space: Option<&Object>,
) -> usize {
    let color_space =
        color_space.and_then(|value| document.dereference(value).ok().map(|(_, value)| value));
    match color_space {
        Some(Object::Name(name)) if name == b"DeviceGray" || name == b"G" => 1,
        Some(Object::Name(name)) if name == b"DeviceCMYK" => 4,
        Some(Object::Array(array)) => match array.first().and_then(|value| value.as_name().ok()) {
            Some(b"Indexed") => 1,
            Some(b"Separation") => 1,
            Some(b"DeviceN") => array
                .get(1)
                .and_then(|value| value.as_array().ok())
                .map_or(1, Vec::len),
            Some(b"ICCBased") => array
                .get(1)
                .and_then(|value| document.dereference(value).ok().map(|(_, value)| value))
                .and_then(|value| value.as_stream().ok())
                .and_then(|stream| stream.dict.get(b"N").and_then(Object::as_i64).ok())
                .unwrap_or(3)
                .max(1) as usize,
            Some(b"CalGray") => 1,
            Some(b"CalRGB" | b"Lab") => 3,
            Some(b"Pattern") => array
                .get(1)
                .map(|base| pdf_color_component_count(document, Some(base)))
                .unwrap_or(0),
            _ => 3,
        },
        _ => 3,
    }
}

pub(super) fn pdf_color_space_is_pattern(document: &Document, color_space: &Object) -> bool {
    let color_space = document
        .dereference(color_space)
        .ok()
        .map(|(_, value)| value)
        .unwrap_or(color_space);
    matches!(color_space, Object::Name(name) if name == b"Pattern")
        || matches!(
            color_space,
            Object::Array(array)
                if array.first().and_then(|value| value.as_name().ok()) == Some(b"Pattern")
        )
}

pub(super) fn components_to_color(
    document: &Document,
    color_space: Option<&Object>,
    components: &[f64],
) -> String {
    let [red, green, blue] = components_to_rgb(document, color_space, components, 0)
        .unwrap_or_else(|| default_rgb_components(components));
    let [red, green, blue] = rgb_to_bytes([red, green, blue]);
    format!("#{red:02X}{green:02X}{blue:02X}")
}

pub(super) fn components_to_rgb(
    document: &Document,
    color_space: Option<&Object>,
    components: &[f64],
    depth: usize,
) -> Option<[f64; 3]> {
    if depth > 16 {
        return None;
    }
    let color_space =
        color_space.and_then(|value| document.dereference(value).ok().map(|(_, value)| value));
    match color_space {
        Some(Object::Name(name)) if name == b"DeviceGray" || name == b"G" => {
            let gray = components.first().copied().unwrap_or(0.0);
            Some([gray, gray, gray])
        }
        Some(Object::Name(name)) if name == b"DeviceCMYK" || name == b"CMYK" => {
            Some(cmyk_components_to_rgb(components))
        }
        Some(Object::Name(name)) if name == b"DeviceRGB" || name == b"RGB" => {
            Some(default_rgb_components(components))
        }
        Some(Object::Array(array)) => {
            let kind = array.first().and_then(|value| value.as_name().ok())?;
            match kind {
                b"Separation" => {
                    let alternate = array.get(2)?;
                    let function = array.get(3)?;
                    let converted = evaluate_pdf_function_inputs(
                        document,
                        function,
                        &components[..components.len().min(1)],
                        0,
                    )?;
                    components_to_rgb(document, Some(alternate), &converted, depth + 1)
                }
                b"DeviceN" => {
                    let alternate = array.get(2)?;
                    let function = array.get(3)?;
                    let converted =
                        evaluate_pdf_function_inputs(document, function, components, 0)?;
                    components_to_rgb(document, Some(alternate), &converted, depth + 1)
                }
                b"Indexed" => {
                    let base = array.get(1)?;
                    let maximum = integer(array.get(2)).unwrap_or(255).clamp(0, 255) as usize;
                    let lookup = object_bytes(array.get(3)?)?;
                    let count = pdf_color_component_count(document, Some(base));
                    let index = components
                        .first()
                        .copied()
                        .unwrap_or(0.0)
                        .round()
                        .clamp(0.0, maximum as f64) as usize;
                    let offset = index.checked_mul(count)?;
                    let sample = lookup.get(offset..offset.checked_add(count)?)?;
                    let sample = sample
                        .iter()
                        .map(|value| f64::from(*value) / 255.0)
                        .collect::<Vec<_>>();
                    components_to_rgb(document, Some(base), &sample, depth + 1)
                }
                b"ICCBased" => {
                    let profile = array
                        .get(1)
                        .and_then(|value| document.dereference(value).ok().map(|(_, value)| value))
                        .and_then(|value| value.as_stream().ok())?;
                    if let Ok(alternate) = profile.dict.get(b"Alternate") {
                        return components_to_rgb(document, Some(alternate), components, depth + 1);
                    }
                    match profile.dict.get(b"N").and_then(Object::as_i64).unwrap_or(3) {
                        1 => {
                            let gray = components.first().copied().unwrap_or(0.0);
                            Some([gray, gray, gray])
                        }
                        4 => Some(cmyk_components_to_rgb(components)),
                        _ => Some(default_rgb_components(components)),
                    }
                }
                b"CalGray" => {
                    let dictionary =
                        parameters(document, array).and_then(|value| value.as_dict().ok());
                    let gamma = dictionary
                        .and_then(|value| value.get(b"Gamma").ok())
                        .and_then(|value| number(Some(value)))
                        .unwrap_or(1.0);
                    // CalGray is inherently achromatic -- X, Y and Z are
                    // always the same WhitePoint-scaled luminance -- so
                    // the correct sRGB rendering is always a neutral
                    // R=G=B, gamma-encoding the luminance directly, not a
                    // full XYZ -> sRGB matrix. Routing it through that
                    // matrix (as CalRGB and Lab below correctly do, since
                    // their X/Y/Z can differ) would introduce a spurious
                    // color tint whenever the declared WhitePoint isn't
                    // exactly D65 -- as in this file's own `[1 1 1]`
                    // "equal energy" white point. Treating A^Gamma as a
                    // direct sRGB gray, as this used to, skipped the
                    // encoding curve entirely and rendered every midtone
                    // too dark.
                    let gray = srgb_encode(
                        components
                            .first()
                            .copied()
                            .unwrap_or(0.0)
                            .clamp(0.0, 1.0)
                            .powf(gamma),
                    );
                    Some([gray, gray, gray])
                }
                b"CalRGB" => cal_rgb_to_srgb(parameters(document, array), components),
                b"Lab" => lab_to_srgb(parameters(document, array), components),
                b"Pattern" => array.get(1).and_then(|base| {
                    components_to_rgb(document, Some(base), components, depth + 1)
                }),
                _ => Some(default_rgb_components(components)),
            }
        }
        _ => Some(default_rgb_components(components)),
    }
}

pub(super) fn default_rgb_components(components: &[f64]) -> [f64; 3] {
    let red = components.first().copied().unwrap_or(0.0);
    [
        red,
        components.get(1).copied().unwrap_or(red),
        components.get(2).copied().unwrap_or(red),
    ]
}

fn cmyk_components_to_rgb(components: &[f64]) -> [f64; 3] {
    let ink = |index: usize| components.get(index).copied().unwrap_or(0.0);
    ink_to_rgb([ink(0), ink(1), ink(2), ink(3)])
}

/// What the four printing inks look like together on a screen. Each corner
/// is a full coat of some of them, by the measured colours of the SWOP inks
/// that poppler uses too, and an ink between none and full mixes its corners.
/// Adding the inks up instead gave a cyan of #00FFFF, which no press prints
/// and no viewer shows (Acrobat: #00ADEF). Black and the greys made with
/// black alone stay neutral, so that black text is #000000.
pub(super) fn ink_to_rgb(inks: [f64; 4]) -> [f64; 3] {
    // Red, green and blue of paper, yellow, magenta, red (magenta and
    // yellow), cyan, green, blue and all three.
    const COLORED: [[f64; 3]; 8] = [
        [1.0, 1.0, 1.0],
        [1.0, 0.949, 0.0],
        [0.9255, 0.0, 0.549],
        [0.9294, 0.1098, 0.1412],
        [0.0, 0.6784, 0.9373],
        [0.0, 0.651, 0.3137],
        [0.1804, 0.1922, 0.5725],
        [0.2118, 0.2119, 0.2235],
    ];
    let [cyan, magenta, yellow, black] = inks.map(|ink| ink.clamp(0.0, 1.0));
    let mut rgb = [0.0; 3];
    for (corner, color) in COLORED.iter().enumerate() {
        let part = |ink: f64, on: bool| if on { ink } else { 1.0 - ink };
        let weight = part(cyan, corner & 4 != 0)
            * part(magenta, corner & 2 != 0)
            * part(yellow, corner & 1 != 0);
        for (channel, value) in rgb.iter_mut().zip(color) {
            *channel += weight * value;
        }
    }
    rgb.map(|channel| (channel * (1.0 - black)).clamp(0.0, 1.0))
}

/// A single-ink image has at most 256 distinct normalized samples. Reuse
/// their RGB values only within this image: evaluating a tint can decompress
/// and parse a PDF calculator function. Keep the existing black fallback.
pub(super) fn expand_single_ink_tints(
    samples: &[u8],
    mut convert: impl FnMut(u8) -> Option<[u8; 3]>,
) -> Vec<u8> {
    let mut palette = [None; 256];
    let mut rgb = Vec::with_capacity(samples.len().saturating_mul(3));
    for &sample in samples {
        let color =
            palette[usize::from(sample)].get_or_insert_with(|| convert(sample).unwrap_or([0; 3]));
        rgb.extend_from_slice(color);
    }
    rgb
}

pub(super) fn rgb_to_bytes(rgb: [f64; 3]) -> [u8; 3] {
    rgb.map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// The parameters of a CIE-based space, which may stand elsewhere.
fn parameters<'a>(document: &'a Document, array: &'a [Object]) -> Option<&'a Object> {
    document
        .dereference(array.get(1)?)
        .ok()
        .map(|(_, value)| value)
}

fn cal_rgb_to_srgb(parameters: Option<&Object>, components: &[f64]) -> Option<[f64; 3]> {
    let dictionary = parameters.and_then(|value| value.as_dict().ok())?;
    let gamma = dictionary
        .get(b"Gamma")
        .and_then(Object::as_array)
        .ok()
        .map(|values| numbers(values, 3))
        .filter(|values| values.len() == 3)
        .unwrap_or_else(|| vec![1.0, 1.0, 1.0]);
    let matrix = dictionary
        .get(b"Matrix")
        .and_then(Object::as_array)
        .ok()
        .map(|values| numbers(values, 9))
        .filter(|values| values.len() == 9)
        .unwrap_or_else(|| vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
    let adjusted = [
        components
            .first()
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, 1.0)
            .powf(gamma[0]),
        components
            .get(1)
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, 1.0)
            .powf(gamma[1]),
        components
            .get(2)
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, 1.0)
            .powf(gamma[2]),
    ];
    xyz_to_srgb([
        matrix[0] * adjusted[0] + matrix[3] * adjusted[1] + matrix[6] * adjusted[2],
        matrix[1] * adjusted[0] + matrix[4] * adjusted[1] + matrix[7] * adjusted[2],
        matrix[2] * adjusted[0] + matrix[5] * adjusted[1] + matrix[8] * adjusted[2],
    ])
}

fn lab_to_srgb(parameters: Option<&Object>, components: &[f64]) -> Option<[f64; 3]> {
    let dictionary = parameters.and_then(|value| value.as_dict().ok())?;
    let white = dictionary
        .get(b"WhitePoint")
        .and_then(Object::as_array)
        .ok()
        .map(|values| numbers(values, 3))
        .filter(|values| values.len() == 3)
        .unwrap_or_else(|| vec![0.95047, 1.0, 1.08883]);
    let lightness = components.first().copied().unwrap_or(0.0).clamp(0.0, 100.0);
    let a = components.get(1).copied().unwrap_or(0.0);
    let b = components.get(2).copied().unwrap_or(0.0);
    let fy = (lightness + 16.0) / 116.0;
    let fx = fy + a / 500.0;
    let fz = fy - b / 200.0;
    let inverse = |value: f64| {
        let cube = value * value * value;
        if cube > 216.0 / 24_389.0 {
            cube
        } else {
            (116.0 * value - 16.0) / 903.3
        }
    };
    xyz_to_srgb([
        white[0] * inverse(fx),
        white[1] * inverse(fy),
        white[2] * inverse(fz),
    ])
}

fn xyz_to_srgb(xyz: [f64; 3]) -> Option<[f64; 3]> {
    if xyz.iter().any(|value| !value.is_finite()) {
        return None;
    }
    let linear = [
        3.2406 * xyz[0] - 1.5372 * xyz[1] - 0.4986 * xyz[2],
        -0.9689 * xyz[0] + 1.8758 * xyz[1] + 0.0415 * xyz[2],
        0.0557 * xyz[0] - 0.2040 * xyz[1] + 1.0570 * xyz[2],
    ];
    Some(linear.map(srgb_encode))
}

/// The sRGB opto-electronic transfer function: gamma-encodes a linear
/// light value into the nonlinear value a display (or this SVG output)
/// actually expects.
fn srgb_encode(value: f64) -> f64 {
    if value <= 0.003_130_8 {
        12.92 * value
    } else {
        1.055 * value.max(0.0).powf(1.0 / 2.4) - 0.055
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    #[test]
    fn single_ink_tint_evaluation_is_lazy_bounded_and_local() {
        let mut calls = [0_u32; 256];
        let rgb = expand_single_ink_tints(&[7, 7, 255, 7, 255], |sample| {
            calls[usize::from(sample)] += 1;
            (sample != 255).then_some([sample, 2, 3])
        });
        assert_eq!(calls.iter().sum::<u32>(), 2);
        assert_eq!(rgb, [7, 2, 3, 7, 2, 3, 0, 0, 0, 7, 2, 3, 0, 0, 0]);

        let mut calls = 0;
        let samples: Vec<_> = (0..=255).chain((0..=255).rev()).collect();
        let rgb = expand_single_ink_tints(&samples, |sample| {
            calls += 1;
            Some([sample, 255 - sample, 9])
        });
        assert_eq!(calls, 256);
        for (&sample, pixel) in samples.iter().zip(rgb.chunks_exact(3)) {
            assert_eq!(pixel, [sample, 255 - sample, 9]);
        }
    }
    #[test]
    fn converts_calgray_to_a_neutral_gamma_encoded_srgb_value() {
        // Real-world regression (pdf.js's own calgray.pdf): CalGray's A^Gamma
        // is a linear luminance the CIE WhitePoint scales, not an
        // already-encoded sRGB value ready to use as-is -- returning it
        // directly, as this used to, rendered every midtone far too dark.
        // Found via a visual diff against poppler's own rendering: 73% of
        // sampled pixels differed before this fix, under 2% after.
        let document = Document::with_version("1.7");
        let color_space = Object::Array(vec![
            Object::Name(b"CalGray".to_vec()),
            dictionary! {
                "WhitePoint" => vec![Object::Integer(1), Object::Integer(1), Object::Integer(1)],
                "Gamma" => Object::Integer(1),
            }
            .into(),
        ]);
        let [r, g, b] = components_to_rgb(&document, Some(&color_space), &[0.5], 0).unwrap();
        assert_eq!(r, g);
        assert_eq!(g, b);
        let expected = 1.055 * 0.5f64.powf(1.0 / 2.4) - 0.055;
        assert!((r - expected).abs() < 1e-9, "r={r} expected={expected}");
    }
}
