//! Form-field values and default appearances: the options of choice fields,
//! text strings decoded for display, the AcroForm `/DA` string bounded in
//! size, and the fill colours its `g`, `rg` and `k` operators set.

use lopdf::{Document, Object};

use super::color::{ink_to_rgb, rgb_to_bytes};
use super::{
    MAX_PDF_CHOICE_OPTIONS, MAX_PDF_CHOICE_TEXT_BYTES, MAX_PDF_DEFAULT_APPEARANCE_BYTES,
    string_bytes,
};
use crate::ir::Paint;

#[derive(Clone, Debug)]
pub(super) struct PdfChoiceOption {
    export_value: Vec<u8>,
    pub(super) display_value: Vec<u8>,
}

pub(super) fn pdf_string_array(document: &Document, array: &[Object]) -> Option<Vec<Vec<u8>>> {
    if array.len() > MAX_PDF_CHOICE_OPTIONS {
        return None;
    }
    let mut total_bytes = 0usize;
    let mut values = Vec::with_capacity(array.len());
    for item in array {
        let value = document.dereference(item).ok()?.1;
        let text = string_bytes(Some(value))?.to_vec();
        total_bytes = total_bytes.saturating_add(text.len());
        if total_bytes > MAX_PDF_CHOICE_TEXT_BYTES {
            return None;
        }
        values.push(text);
    }
    Some(values)
}

pub(super) fn pdf_choice_options(
    document: &Document,
    object: &Object,
) -> Option<Vec<PdfChoiceOption>> {
    let object = document.dereference(object).ok()?.1;
    let array = object.as_array().ok()?;
    if array.len() > MAX_PDF_CHOICE_OPTIONS {
        return None;
    }
    let mut total_bytes = 0usize;
    let mut options = Vec::with_capacity(array.len());
    for item in array {
        let item = document.dereference(item).ok()?.1;
        let (export_value, display_value) = if let Ok(bytes) = item.as_str() {
            (bytes.to_vec(), bytes.to_vec())
        } else if let Ok(pair) = item.as_array() {
            if pair.len() != 2 {
                continue;
            }
            let Some(export) = document
                .dereference(&pair[0])
                .ok()
                .and_then(|(_, value)| string_bytes(Some(value)))
                .map(ToOwned::to_owned)
            else {
                continue;
            };
            let Some(display) = document
                .dereference(&pair[1])
                .ok()
                .and_then(|(_, value)| string_bytes(Some(value)))
                .map(ToOwned::to_owned)
            else {
                continue;
            };
            (export, display)
        } else {
            continue;
        };
        total_bytes = total_bytes
            .saturating_add(export_value.len())
            .saturating_add(display_value.len());
        if total_bytes > MAX_PDF_CHOICE_TEXT_BYTES {
            return None;
        }
        options.push(PdfChoiceOption {
            export_value,
            display_value,
        });
    }
    Some(options)
}

/// The options a choice field has selected: those its /I names while they
/// agree with the value, otherwise the first one each value matches.
pub(super) fn selected_choice_options(
    options: &[PdfChoiceOption],
    values: &[Vec<u8>],
    indices: Option<Vec<usize>>,
) -> Vec<usize> {
    if let Some(indices) = indices.filter(|indices| {
        !indices.is_empty()
            && indices.iter().all(|index| {
                options.get(*index).is_some_and(|option| {
                    values.is_empty() || values.contains(&option.export_value)
                })
            })
    }) {
        return indices;
    }
    values
        .iter()
        .filter_map(|value| {
            options
                .iter()
                .position(|option| option.export_value == *value)
        })
        .collect()
}

pub(super) fn decode_pdf_annotation_text(bytes: &[u8]) -> String {
    let decoded = if let Some(bytes) = bytes.strip_prefix(&[0xfe, 0xff]) {
        if bytes.len().is_multiple_of(2) {
            char::decode_utf16(
                bytes
                    .chunks_exact(2)
                    .map(|pair| u16::from_be_bytes([pair[0], pair[1]])),
            )
            .map(|character| character.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect::<String>()
        } else {
            String::from_utf8_lossy(bytes).into_owned()
        }
    } else if let Some(bytes) = bytes.strip_prefix(&[0xff, 0xfe]) {
        if bytes.len().is_multiple_of(2) {
            char::decode_utf16(
                bytes
                    .chunks_exact(2)
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]])),
            )
            .map(|character| character.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect::<String>()
        } else {
            String::from_utf8_lossy(bytes).into_owned()
        }
    } else {
        encoding_rs::WINDOWS_1252
            .decode_without_bom_handling(bytes)
            .0
            .into_owned()
    };
    decoded
        .chars()
        .map(|character| match character {
            '\r' => '\n',
            '\0' => '\u{fffd}',
            other => other,
        })
        .collect()
}

fn acroform_default_appearance(document: &Document) -> Option<&[u8]> {
    let root = document
        .trailer
        .get_deref(b"Root", document)
        .ok()?
        .as_dict()
        .ok()?;
    let acroform = root.get_deref(b"AcroForm", document).ok()?.as_dict().ok()?;
    acroform
        .get_deref(b"DA", document)
        .ok()
        .and_then(|object| string_bytes(Some(object)))
}

pub(super) fn bounded_form_appearance(
    field_appearance: Option<Vec<u8>>,
    document: &Document,
) -> (Vec<u8>, bool) {
    if let Some(appearance) = field_appearance {
        return (appearance, false);
    }
    match acroform_default_appearance(document) {
        Some(appearance) if appearance.len() <= MAX_PDF_DEFAULT_APPEARANCE_BYTES => {
            (appearance.to_vec(), false)
        }
        Some(_) => (Vec::new(), true),
        None => (Vec::new(), false),
    }
}

pub(super) fn parse_da_color_values(tokens: &[&str]) -> Option<Vec<f64>> {
    tokens
        .iter()
        .map(|token| token.parse::<f64>().ok().filter(|value| value.is_finite()))
        .collect()
}

pub(super) fn gray_paint(gray: f64, opacity: f64) -> Paint {
    let channel = (gray.clamp(0.0, 1.0) * 255.0).round() as u8;
    Paint::Solid {
        color: format!("#{channel:02X}{channel:02X}{channel:02X}"),
        opacity,
    }
}

pub(super) fn rgb_paint(values: &[f64], opacity: f64) -> Paint {
    let value = |index: usize| {
        (values.get(index).copied().unwrap_or(0.0).clamp(0.0, 1.0) * 255.0).round() as u8
    };
    Paint::Solid {
        color: format!("#{:02X}{:02X}{:02X}", value(0), value(1), value(2)),
        opacity,
    }
}

pub(super) fn cmyk_paint(values: &[f64], opacity: f64) -> Paint {
    let ink = |index: usize| values.get(index).copied().unwrap_or(0.0);
    let [red, green, blue] = rgb_to_bytes(ink_to_rgb([ink(0), ink(1), ink(2), ink(3)]));
    Paint::Solid {
        color: format!("#{red:02X}{green:02X}{blue:02X}"),
        opacity,
    }
}

pub(super) fn set_paint_opacity(paint: &mut Paint, opacity: f64) {
    match paint {
        Paint::Solid {
            opacity: current, ..
        }
        | Paint::PatternRef {
            opacity: current, ..
        } => *current = opacity,
        Paint::LinearGradient(gradient) => {
            for stop in &mut gradient.stops {
                stop.opacity = opacity;
            }
        }
        Paint::RadialGradient(gradient) => {
            for stop in &mut gradient.stops {
                stop.opacity = opacity;
            }
        }
        Paint::None => {}
    }
}
