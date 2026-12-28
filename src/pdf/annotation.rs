//! Annotation appearances that docsvg draws itself when an annotation has
//! no appearance stream (ISO 32000-1, 12.5): free text wrapped and styled
//! from its default appearance, and lines, polygons, ink, squares, circles,
//! highlights and other markup with their line endings.

use lopdf::{Dictionary, Document, Object, Stream};

use super::{fmt, gray_paint, number, numbers, parse_da_color_values, rgb_paint, string_bytes};
use crate::ir::{Paint, TextAnchor};

pub(super) fn wrap_free_text_annotation(
    text: &str,
    max_chars_per_line: usize,
    max_lines: usize,
) -> (Vec<String>, bool) {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut line_chars = 0usize;
    let mut truncated = false;
    for character in text.chars() {
        if character == '\r' {
            continue;
        }
        if character == '\n' {
            if lines.len() >= max_lines {
                truncated = true;
                break;
            }
            lines.push(std::mem::take(&mut line));
            line_chars = 0;
            continue;
        }
        let character = if character == '\t' { ' ' } else { character };
        if character.is_control() {
            continue;
        }
        if line_chars >= max_chars_per_line {
            if lines.len() >= max_lines {
                truncated = true;
                break;
            }
            lines.push(std::mem::take(&mut line));
            line_chars = 0;
        }
        line.push(character);
        line_chars += 1;
    }
    if !truncated && (!line.is_empty() || lines.is_empty()) {
        if lines.len() < max_lines {
            lines.push(line);
        } else {
            truncated = true;
        }
    }
    (lines, truncated)
}

pub(super) fn free_text_appearance_style(
    appearance: &[u8],
    quadding: i64,
    default_size: f64,
) -> (String, f64, Paint, TextAnchor) {
    let text = String::from_utf8_lossy(appearance);
    let tokens = text.split_whitespace().collect::<Vec<_>>();
    let mut font_name = "Helvetica";
    let mut font_size = default_size;
    let mut fill = Paint::solid("#000000");
    for (index, token) in tokens.iter().enumerate() {
        match *token {
            "Tf" if index >= 2 => {
                font_name = tokens[index - 2].trim_start_matches('/');
                if let Ok(size) = tokens[index - 1].parse::<f64>()
                    && size.is_finite()
                    && size >= 0.0
                {
                    font_size = if size == 0.0 { default_size } else { size };
                }
            }
            "g" if index >= 1 => {
                if let Ok(gray) = tokens[index - 1].parse::<f64>() {
                    fill = gray_paint(gray, 1.0);
                }
            }
            "rg" if index >= 3 => {
                if let Some(values) = parse_da_color_values(&tokens[index - 3..index]) {
                    fill = rgb_paint(&values, 1.0);
                }
            }
            "k" if index >= 4 => {
                if let Some(values) = parse_da_color_values(&tokens[index - 4..index]) {
                    let channel =
                        |index: usize| (1.0 - (values[index] + values[3]).clamp(0.0, 1.0)) * 255.0;
                    fill = Paint::solid(format!(
                        "#{:02X}{:02X}{:02X}",
                        channel(0).round() as u8,
                        channel(1).round() as u8,
                        channel(2).round() as u8
                    ));
                }
            }
            _ => {}
        }
    }
    font_size = font_size.clamp(4.0, 72.0);
    let font_family = match font_name {
        name if name.starts_with("Helv") || name.starts_with("Arial") => {
            "Arial, 'Hiragino Sans', Helvetica, sans-serif"
        }
        name if name.starts_with("Ti") || name.starts_with("Times") => {
            "'Times New Roman', Times, serif"
        }
        name if name.starts_with("Cour") => "'Courier New', Courier, monospace",
        _ => "Arial, 'Hiragino Sans', Helvetica, sans-serif",
    }
    .to_owned();
    let anchor = match quadding {
        1 => TextAnchor::Middle,
        2 => TextAnchor::End,
        _ => TextAnchor::Start,
    };
    (font_family, font_size, fill, anchor)
}

pub(super) fn annotation_rect(annotation: &Dictionary, document: &Document) -> Option<Vec<f64>> {
    annotation
        .get_deref(b"Rect", document)
        .ok()
        .and_then(|object| object.as_array().ok())
        .map(|array| numbers(array, 4))
        .filter(|rect| rect.len() == 4 && rect.iter().all(|value| value.is_finite()))
}

/// Annotation subtypes that [`synthesized_annotation_appearance`] can draw
/// when the annotation carries no `/AP` stream of its own.
pub(super) const SYNTHESIZED_ANNOTATION_SUBTYPES: &[&[u8]] = &[
    b"Square",
    b"Circle",
    b"Line",
    b"Ink",
    b"Polygon",
    b"PolyLine",
    b"Highlight",
    b"Underline",
    b"StrikeOut",
    b"Squiggly",
    b"Text",
];

/// Bound on the coordinates read from one annotation's `/QuadPoints`,
/// `/Vertices` or `/InkList`, so a hostile file cannot make the synthesized
/// appearance stream arbitrarily large.
const MAX_SYNTHESIZED_ANNOTATION_COORDINATES: usize = 200_000;

/// PDF operators that set the colour in an annotation `/C` or `/IC` array:
/// no components means transparent, which PDF32000 12.5.2 allows.
fn annotation_color_operator(
    document: &Document,
    annotation: &Dictionary,
    key: &[u8],
    stroke: bool,
) -> Option<String> {
    let array = annotation.get_deref(key, document).ok()?.as_array().ok()?;
    let values = numbers(array, 4);
    let values = values
        .iter()
        .map(|value| fmt(value.clamp(0.0, 1.0)))
        .collect::<Vec<_>>();
    let operator = match (values.len(), stroke) {
        (1, false) => "g",
        (1, true) => "G",
        (3, false) => "rg",
        (3, true) => "RG",
        (4, false) => "k",
        (4, true) => "K",
        _ => return None,
    };
    Some(format!("{} {operator}\n", values.join(" ")))
}

/// The stroking form of the last colour a default appearance string
/// (`/DA`) sets with `g`, `rg` or `k`.
fn default_appearance_stroke_color(appearance: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(appearance);
    let mut numbers = Vec::new();
    let mut color = None;
    for token in text.split_whitespace() {
        if let Ok(value) = token.parse::<f64>() {
            numbers.push(value);
            continue;
        }
        let (count, operator) = match token {
            "g" => (1, "G"),
            "rg" => (3, "RG"),
            "k" => (4, "K"),
            _ => (0, ""),
        };
        if count > 0 && numbers.len() >= count {
            let values = numbers[numbers.len() - count..]
                .iter()
                .map(|value| fmt(value.clamp(0.0, 1.0)))
                .collect::<Vec<_>>();
            color = Some(format!("{} {operator}\n", values.join(" ")));
        }
        numbers.clear();
    }
    color
}

/// Flattened numbers of one annotation array entry (`/QuadPoints`,
/// `/Vertices`, `/L`), bounded by [`MAX_SYNTHESIZED_ANNOTATION_COORDINATES`].
fn annotation_numbers(document: &Document, annotation: &Dictionary, key: &[u8]) -> Vec<f64> {
    annotation
        .get_deref(key, document)
        .ok()
        .and_then(|object| object.as_array().ok())
        .map(|array| numbers(array, MAX_SYNTHESIZED_ANNOTATION_COORDINATES))
        .unwrap_or_default()
        .into_iter()
        .filter(|value| value.is_finite())
        .collect()
}

fn annotation_point_path(points: &[f64], close: bool) -> String {
    let mut path = String::new();
    for (index, pair) in points.chunks_exact(2).enumerate() {
        let operator = if index == 0 { "m" } else { "l" };
        path.push_str(&format!("{} {} {operator}\n", fmt(pair[0]), fmt(pair[1])));
    }
    if close && !path.is_empty() {
        path.push_str("h\n");
    }
    path
}

fn annotation_ellipse_path(x: f64, y: f64, width: f64, height: f64) -> String {
    const KAPPA: f64 = 0.552_284_749_8;
    let (rx, ry) = (width / 2.0, height / 2.0);
    let (cx, cy) = (x + rx, y + ry);
    let (ox, oy) = (rx * KAPPA, ry * KAPPA);
    let point = |value: f64| fmt(value);
    format!(
        "{} {} m\n{} {} {} {} {} {} c\n{} {} {} {} {} {} c\n{} {} {} {} {} {} c\n{} {} {} {} {} {} c\nh\n",
        point(cx + rx),
        point(cy),
        point(cx + rx),
        point(cy + oy),
        point(cx + ox),
        point(cy + ry),
        point(cx),
        point(cy + ry),
        point(cx - ox),
        point(cy + ry),
        point(cx - rx),
        point(cy + oy),
        point(cx - rx),
        point(cy),
        point(cx - rx),
        point(cy - oy),
        point(cx - ox),
        point(cy - ry),
        point(cx),
        point(cy - ry),
        point(cx + ox),
        point(cy - ry),
        point(cx + rx),
        point(cy - oy),
        point(cx + rx),
        point(cy),
    )
}

/// The size of a line ending, as poppler draws it: six times the border
/// width, but no more than half the segment it ends.
fn annotation_line_ending_size(width: f64, segment_length: f64) -> f64 {
    (width * 6.0).min(segment_length / 2.0).max(0.0)
}

/// How far the line is cut back under a closed line ending, so that it
/// does not show inside an unfilled shape (poppler's
/// `lineEndingXShorten`).
fn annotation_line_ending_shortening(style: &[u8], size: f64) -> f64 {
    if matches!(style, b"ClosedArrow" | b"Circle" | b"Square" | b"Diamond") {
        size
    } else {
        0.0
    }
}

/// One line ending (PDF32000 Table 179) drawn at `tip`, pointing away from
/// `from`, laid out as poppler lays it out: arrows have their point at
/// `tip` and spread by 30° to each side, and squares, circles and
/// diamonds end at `tip` on the inside of the line.
fn annotation_line_ending(
    style: &[u8],
    tip: (f64, f64),
    from: (f64, f64),
    width: f64,
    has_interior: bool,
) -> String {
    let (dx, dy) = (tip.0 - from.0, tip.1 - from.1);
    let length = dx.hypot(dy);
    if length <= f64::EPSILON {
        return String::new();
    }
    let (ux, uy) = (dx / length, dy / length);
    let size = annotation_line_ending_size(width, length);
    if size <= 0.0 {
        return String::new();
    }
    let spread = size * (std::f64::consts::PI / 6.0).tan();
    let back = |distance: f64, side: f64| {
        (
            tip.0 - ux * distance - uy * side,
            tip.1 - uy * distance + ux * side,
        )
    };
    let point = |(x, y): (f64, f64)| format!("{} {}", fmt(x), fmt(y));
    let paint = if has_interior { "b" } else { "s" };
    match style {
        b"OpenArrow" | b"ClosedArrow" | b"ROpenArrow" | b"RClosedArrow" => {
            let reversed = style.starts_with(b"R");
            let closed = style.ends_with(b"ClosedArrow");
            let (base, apex) = if reversed { (0.0, size) } else { (size, 0.0) };
            let left = back(base, spread);
            let right = back(base, -spread);
            let apex = back(apex, 0.0);
            if closed {
                format!(
                    "{} m {} l {} l h {paint}\n",
                    point(left),
                    point(apex),
                    point(right)
                )
            } else {
                format!("{} m {} l {} l S\n", point(left), point(apex), point(right))
            }
        }
        b"Square" => format!(
            "{} m {} l {} l {} l h {paint}\n",
            point(back(0.0, size / 2.0)),
            point(back(size, size / 2.0)),
            point(back(size, -size / 2.0)),
            point(back(0.0, -size / 2.0))
        ),
        b"Circle" => {
            let (cx, cy) = back(size / 2.0, 0.0);
            let half = size / 2.0;
            format!(
                "{}{paint}\n",
                annotation_ellipse_path(cx - half, cy - half, size, size)
            )
        }
        b"Diamond" => format!(
            "{} m {} l {} l {} l h {paint}\n",
            point(back(0.0, 0.0)),
            point(back(size / 2.0, size / 2.0)),
            point(back(size, 0.0)),
            point(back(size / 2.0, -size / 2.0))
        ),
        b"Butt" => format!(
            "{} m {} l S\n",
            point(back(0.0, size / 2.0)),
            point(back(0.0, -size / 2.0))
        ),
        b"Slash" => format!(
            "{} m {} l S\n",
            point(back(
                -size / 2.0 * (std::f64::consts::PI / 6.0).tan(),
                size / 2.0
            )),
            point(back(
                size / 2.0 * (std::f64::consts::PI / 6.0).tan(),
                -size / 2.0
            ))
        ),
        _ => String::new(),
    }
}

/// The `/LE` line ending names of a Line or PolyLine annotation.
fn annotation_line_ending_styles(document: &Document, annotation: &Dictionary) -> Vec<Vec<u8>> {
    annotation
        .get_deref(b"LE", document)
        .ok()
        .and_then(|object| object.as_array().ok())
        .map(|array| {
            array
                .iter()
                .take(2)
                .filter_map(|value| value.as_name().ok().map(<[u8]>::to_vec))
                .collect()
        })
        .unwrap_or_default()
}

/// Draws the line endings of an open path given by `points` (x, y pairs),
/// cutting the path back under closed endings first.
fn annotation_open_path_with_endings(
    points: &[f64],
    styles: &[Vec<u8>],
    width: f64,
    has_interior: bool,
) -> String {
    let mut points = points.to_vec();
    let count = points.len() / 2;
    let mut endings = String::new();
    if count >= 2 {
        let ends = [(0, 1), (count - 1, count - 2)];
        let mut tips = Vec::new();
        for (index, ((tip, from), style)) in ends.iter().zip(styles).enumerate() {
            let tip_point = (points[tip * 2], points[tip * 2 + 1]);
            let from_point = (points[from * 2], points[from * 2 + 1]);
            let (dx, dy) = (tip_point.0 - from_point.0, tip_point.1 - from_point.1);
            let length = dx.hypot(dy);
            if length <= f64::EPSILON {
                continue;
            }
            let size = annotation_line_ending_size(width, length);
            tips.push((index, tip_point, from_point, style));
            let cut = annotation_line_ending_shortening(style, size);
            points[tip * 2] -= dx / length * cut;
            points[tip * 2 + 1] -= dy / length * cut;
        }
        for (_, tip, from, style) in tips {
            endings.push_str(&annotation_line_ending(
                style,
                tip,
                from,
                width,
                has_interior,
            ));
        }
    }
    let mut content = annotation_point_path(&points, false);
    content.push_str("S\n[] 0 d\n");
    content.push_str(&endings);
    content
}

/// The box a form field without an appearance asks for: `/MK /BG` fills it
/// and `/MK /BC` strokes it with the width of the border style.
pub(super) fn widget_box_appearance(
    annotation: &Dictionary,
    document: &Document,
) -> Option<(Stream, Vec<f64>)> {
    let rect = annotation_rect(annotation, document)?;
    let (width, height) = ((rect[2] - rect[0]).abs(), (rect[3] - rect[1]).abs());
    let characteristics = annotation
        .get_deref(b"MK", document)
        .ok()
        .and_then(|object| object.as_dict().ok())?;
    let mut content = String::new();
    if let Some(color) = annotation_color_operator(document, characteristics, b"BG", false) {
        content.push_str(&format!("{color}0 0 {} {} re f\n", fmt(width), fmt(height)));
    }
    let border = annotation
        .get_deref(b"BS", document)
        .ok()
        .and_then(|object| object.as_dict().ok())
        .and_then(|style| number(style.get(b"W").ok()))
        .unwrap_or(1.0);
    if border > 0.0
        && border < width.min(height)
        && let Some(color) = annotation_color_operator(document, characteristics, b"BC", true)
    {
        content.push_str(&format!(
            "{color}{} w {} {} {} {} re S\n",
            fmt(border),
            fmt(border * 0.5),
            fmt(border * 0.5),
            fmt(width - border),
            fmt(height - border),
        ));
    }
    if content.is_empty() {
        return None;
    }
    let mut dictionary = Dictionary::new();
    dictionary.set(
        "BBox",
        [0.0, 0.0, width as f32, height as f32]
            .map(Object::Real)
            .to_vec(),
    );
    Some((Stream::new(dictionary, content.into_bytes()), rect))
}

/// An appearance stream for an annotation that has no `/AP` of its own.
///
/// PDF32000 12.5.5 lets a reader build one from the annotation's own
/// dictionary, and every mainstream viewer does so for the markup types;
/// without this, Square, Ink or Highlight annotations written by tools
/// that omit `/AP` vanished from the page. The stream's `/BBox` equals the
/// annotation `/Rect`, so its content is written in page space.
pub(super) fn synthesized_annotation_appearance(
    document: &Document,
    subtype: &[u8],
    annotation: &Dictionary,
) -> Option<(Stream, Vec<f64>)> {
    let rect = annotation_rect(annotation, document)?;
    let (x0, y0) = (rect[0].min(rect[2]), rect[1].min(rect[3]));
    let (x1, y1) = (rect[0].max(rect[2]), rect[1].max(rect[3]));
    let border_style = annotation
        .get_deref(b"BS", document)
        .ok()
        .and_then(|object| object.as_dict().ok());
    let border_width = border_style
        .and_then(|style| number(style.get(b"W").ok()))
        .or_else(|| {
            annotation
                .get_deref(b"Border", document)
                .ok()
                .and_then(|object| object.as_array().ok())
                .and_then(|border| numbers(border, 3).get(2).copied())
        })
        .unwrap_or(1.0)
        .clamp(0.0, 1000.0);
    let dash = border_style
        .filter(|style| {
            style
                .get(b"S")
                .ok()
                .and_then(|object| object.as_name().ok())
                == Some(b"D".as_slice())
        })
        .map(|style| {
            let values = style
                .get_deref(b"D", document)
                .ok()
                .and_then(|object| object.as_array().ok())
                .map(|array| numbers(array, 16))
                .filter(|values| values.iter().any(|value| *value > 0.0))
                .unwrap_or_else(|| vec![3.0]);
            format!(
                "[{}] 0 d\n",
                values
                    .iter()
                    .map(|value| fmt(value.max(0.0)))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        })
        .unwrap_or_default();
    let opacity = number(annotation.get(b"CA").ok())
        .filter(|value| value.is_finite())
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    // Without /C at all (an empty array means no colour), poppler and pdf.js
    // draw the border of a shape annotation in black; docsvg drew nothing.
    let stroke_color = annotation_color_operator(document, annotation, b"C", true).or_else(|| {
        (annotation.get(b"C").is_err()
            && matches!(
                subtype,
                b"Square" | b"Circle" | b"Line" | b"Polygon" | b"PolyLine" | b"Ink"
            ))
        .then(|| "0 G\n".to_owned())
    });
    let fill_color = annotation_color_operator(document, annotation, b"C", false);
    let interior = annotation_color_operator(document, annotation, b"IC", false);
    let mut blend_mode = "Normal";
    let mut content = String::new();
    let stroke_setup = |content: &mut String| {
        if let Some(color) = &stroke_color {
            content.push_str(color);
        }
        content.push_str(&format!("{} w\n{dash}", fmt(border_width)));
    };
    // Paint operator for a closed shape: interior colour fills, `/C` strokes.
    let closed_paint = |has_stroke: bool| match (interior.is_some(), has_stroke) {
        (true, true) => Some("b"),
        (true, false) => Some("f"),
        (false, true) => Some("s"),
        (false, false) => None,
    };
    let has_stroke = stroke_color.is_some() && border_width > 0.0;
    let quads = || {
        annotation_numbers(document, annotation, b"QuadPoints")
            .chunks_exact(8)
            .map(|quad| quad.to_vec())
            .collect::<Vec<_>>()
    };
    match subtype {
        // Only the box: the text is drawn separately. As in poppler, the
        // border takes the colour of the `/DA` text and `/C` fills the box.
        b"FreeText" => {
            let border_color = annotation
                .get_deref(b"DA", document)
                .ok()
                .and_then(|object| string_bytes(Some(object)))
                .and_then(default_appearance_stroke_color)
                .unwrap_or_else(|| "0 G\n".to_owned());
            let stroked = border_width > 0.0;
            let paint = match (fill_color.is_some(), stroked) {
                (true, true) => "b",
                (true, false) => "f",
                (false, true) => "S",
                (false, false) => return None,
            };
            let inset = if stroked { border_width / 2.0 } else { 0.0 };
            let (width, height) = (x1 - x0 - 2.0 * inset, y1 - y0 - 2.0 * inset);
            if width <= 0.0 || height <= 0.0 {
                return None;
            }
            content.push_str(&border_color);
            content.push_str(&format!("{} w\n{dash}", fmt(border_width)));
            if let Some(color) = &fill_color {
                content.push_str(color);
            }
            content.push_str(&format!(
                "{} {} {} {} re {paint}\n",
                fmt(x0 + inset),
                fmt(y0 + inset),
                fmt(width),
                fmt(height)
            ));
        }
        b"Square" | b"Circle" => {
            let paint = closed_paint(has_stroke)?;
            let inset = if has_stroke { border_width / 2.0 } else { 0.0 };
            let difference = annotation_numbers(document, annotation, b"RD");
            let (left, bottom, right, top) = if difference.len() == 4 {
                (difference[0], difference[3], difference[2], difference[1])
            } else {
                (0.0, 0.0, 0.0, 0.0)
            };
            let x = x0 + left + inset;
            let y = y0 + bottom + inset;
            let width = (x1 - right - inset) - x;
            let height = (y1 - top - inset) - y;
            if width <= 0.0 || height <= 0.0 {
                return None;
            }
            stroke_setup(&mut content);
            if let Some(color) = &interior {
                content.push_str(color);
            }
            let shape = |x: f64, y: f64, width: f64, height: f64| {
                if subtype == b"Square" {
                    format!("{} {} {} {} re ", fmt(x), fmt(y), fmt(width), fmt(height))
                } else {
                    annotation_ellipse_path(x, y, width, height)
                }
            };
            // A filled and stroked shape fills only inside the border, so with
            // /CA below 1 the border does not darken where it overlaps the
            // interior; poppler composites the two as one shape.
            let (inner_x, inner_y) = (x + border_width / 2.0, y + border_width / 2.0);
            let (inner_width, inner_height) = (width - border_width, height - border_width);
            if paint == "b" && opacity < 1.0 && inner_width > 0.0 && inner_height > 0.0 {
                content.push_str(&shape(inner_x, inner_y, inner_width, inner_height));
                content.push_str("f\n");
                content.push_str(&shape(x, y, width, height));
                content.push_str("s\n");
            } else {
                content.push_str(&shape(x, y, width, height));
                content.push_str(paint);
                content.push('\n');
            }
        }
        b"Line" => {
            let line = annotation_numbers(document, annotation, b"L");
            if line.len() < 4 || !has_stroke {
                return None;
            }
            stroke_setup(&mut content);
            if let Some(color) = &interior {
                content.push_str(color);
            }
            // /LL moves the line sideways by that length, with leader lines
            // from the end points (/LLO leaves a gap at the points, /LLE
            // carries them past the line), as poppler draws it: to the left
            // of the line's direction for a positive /LL.
            let leader = number(annotation.get(b"LL").ok())
                .filter(|value| value.is_finite() && value.abs() <= 1.0e5)
                .unwrap_or(0.0);
            let mut line = line[..4].to_vec();
            let (dx, dy) = (line[2] - line[0], line[3] - line[1]);
            let length = dx.hypot(dy);
            if leader != 0.0 && length > 0.0 {
                let (nx, ny) = (-dy / length, dx / length);
                let sign = leader.signum();
                let extension = number(annotation.get(b"LLE").ok())
                    .filter(|value| value.is_finite())
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0e5);
                let offset = number(annotation.get(b"LLO").ok())
                    .filter(|value| value.is_finite())
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0e5);
                for point in [0, 2] {
                    let (px, py) = (line[point], line[point + 1]);
                    let from = sign * offset;
                    let to = leader + sign * extension;
                    content.push_str(&annotation_point_path(
                        &[px + nx * from, py + ny * from, px + nx * to, py + ny * to],
                        false,
                    ));
                    content.push_str("S\n");
                }
                for point in [0, 2] {
                    line[point] += nx * leader;
                    line[point + 1] += ny * leader;
                }
            }
            content.push_str(&annotation_open_path_with_endings(
                &line,
                &annotation_line_ending_styles(document, annotation),
                border_width,
                interior.is_some(),
            ));
        }
        b"Polygon" | b"PolyLine" => {
            let vertices = annotation_numbers(document, annotation, b"Vertices");
            if vertices.len() < 4 {
                return None;
            }
            let paint = if subtype == b"Polygon" {
                closed_paint(has_stroke)?
            } else if has_stroke {
                "S"
            } else {
                return None;
            };
            stroke_setup(&mut content);
            if let Some(color) = &interior {
                content.push_str(color);
            }
            if subtype == b"PolyLine" {
                // A PolyLine's interior colour fills its closed line
                // endings, as on a Line.
                content.push_str(&annotation_open_path_with_endings(
                    &vertices,
                    &annotation_line_ending_styles(document, annotation),
                    border_width,
                    interior.is_some(),
                ));
            } else {
                content.push_str(&annotation_point_path(&vertices, true));
                content.push_str(paint);
                content.push('\n');
            }
        }
        b"Ink" => {
            if !has_stroke {
                return None;
            }
            let strokes = annotation
                .get_deref(b"InkList", document)
                .ok()
                .and_then(|object| object.as_array().ok())?;
            stroke_setup(&mut content);
            content.push_str("1 J 1 j\n");
            let mut budget = MAX_SYNTHESIZED_ANNOTATION_COORDINATES;
            for stroke in strokes {
                let Some(points) = document
                    .dereference(stroke)
                    .ok()
                    .and_then(|(_, object)| object.as_array().ok())
                else {
                    continue;
                };
                let points = numbers(points, budget);
                budget = budget.saturating_sub(points.len());
                if points.len() >= 2 {
                    content.push_str(&annotation_point_path(&points, false));
                    if points.len() == 2 {
                        content.push_str(&format!("{} {} l\n", fmt(points[0]), fmt(points[1])));
                    }
                    content.push_str("S\n");
                }
                if budget == 0 {
                    break;
                }
            }
        }
        b"Highlight" => {
            let color = fill_color.clone()?;
            blend_mode = "Multiply";
            content.push_str(&color);
            for quad in quads() {
                // QuadPoints list the corners top-left, top-right,
                // bottom-left, bottom-right in Acrobat's own order.
                let corners = [
                    quad[0], quad[1], quad[2], quad[3], quad[6], quad[7], quad[4], quad[5],
                ];
                content.push_str(&annotation_point_path(&corners, true));
                content.push_str("f\n");
            }
        }
        b"Underline" | b"StrikeOut" | b"Squiggly" => {
            let color = stroke_color.clone()?;
            content.push_str(&color);
            for quad in quads() {
                let top_left = (quad[0], quad[1]);
                let (bottom_left, bottom_right) = ((quad[4], quad[5]), (quad[6], quad[7]));
                let height = (top_left.0 - bottom_left.0).hypot(top_left.1 - bottom_left.1);
                if height <= f64::EPSILON {
                    continue;
                }
                // Unit vector from the bottom edge towards the top edge.
                let (ux, uy) = (
                    (top_left.0 - bottom_left.0) / height,
                    (top_left.1 - bottom_left.1) / height,
                );
                // Viewers draw these one unit wide whatever the line height.
                let thickness = 1.0;
                content.push_str("1 w\n");
                let along =
                    |from: (f64, f64), offset: f64| (from.0 + ux * offset, from.1 + uy * offset);
                match subtype {
                    b"Underline" => {
                        let start = along(bottom_left, thickness);
                        let end = along(bottom_right, thickness);
                        content.push_str(&annotation_point_path(
                            &[start.0, start.1, end.0, end.1],
                            false,
                        ));
                    }
                    b"StrikeOut" => {
                        let start = along(bottom_left, height / 2.0);
                        let end = along(bottom_right, height / 2.0);
                        content.push_str(&annotation_point_path(
                            &[start.0, start.1, end.0, end.1],
                            false,
                        ));
                    }
                    _ => {
                        // poppler's zigzag: from a sixth of the line height
                        // down to the bottom edge and back, two units per
                        // step, until it reaches the end of the line.
                        let length =
                            (bottom_right.0 - bottom_left.0).hypot(bottom_right.1 - bottom_left.1);
                        let (dx, dy) = if length > f64::EPSILON {
                            (
                                (bottom_right.0 - bottom_left.0) / length,
                                (bottom_right.1 - bottom_left.1) / length,
                            )
                        } else {
                            (uy, -ux)
                        };
                        let step = 2.0_f64.max(length / 10_000.0);
                        let steps = ((length / step).ceil() as usize).max(1);
                        let amplitude = height / 6.0;
                        let mut points = Vec::with_capacity(steps * 2 + 2);
                        for index in 0..=steps {
                            let distance = index as f64 * step;
                            let base =
                                (bottom_left.0 + dx * distance, bottom_left.1 + dy * distance);
                            let offset = if index % 2 == 0 { amplitude } else { 0.0 };
                            let point = along(base, offset);
                            points.extend([point.0, point.1]);
                        }
                        content.push_str(&annotation_point_path(&points, false));
                    }
                }
                content.push_str("S\n");
            }
        }
        b"Text" => {
            // A sticky-note icon: viewers draw their own artwork at a
            // fixed size in the Rect's top-left corner.
            let size = (x1 - x0).min(y1 - y0).clamp(4.0, 24.0);
            let (left, top) = (x0, y1);
            let fill = fill_color.clone().unwrap_or_else(|| "1 1 0 rg\n".into());
            content.push_str(&fill);
            content.push_str(&format!(
                "0 G 0.75 w\n{} {} {} {} re b\n",
                fmt(left + 0.5),
                fmt(top - size + 0.5),
                fmt(size - 1.0),
                fmt(size - 1.0)
            ));
            for line in 1..=3 {
                let y = top - size * (line as f64) / 4.0;
                content.push_str(&format!(
                    "{} {} m {} {} l S\n",
                    fmt(left + size * 0.2),
                    fmt(y),
                    fmt(left + size * 0.8),
                    fmt(y)
                ));
            }
        }
        _ => return None,
    }
    if content.is_empty() {
        return None;
    }
    let mut state = Dictionary::new();
    state.set("CA", Object::Real(opacity as f32));
    state.set("ca", Object::Real(opacity as f32));
    state.set("BM", Object::Name(blend_mode.as_bytes().to_vec()));
    let mut states = Dictionary::new();
    states.set("A0", Object::Dictionary(state));
    let mut resources = Dictionary::new();
    resources.set("ExtGState", Object::Dictionary(states));
    let mut dictionary = Dictionary::new();
    dictionary.set(
        "BBox",
        Object::Array(
            [x0, y0, x1, y1]
                .iter()
                .map(|value| Object::Real(*value as f32))
                .collect(),
        ),
    );
    dictionary.set("Resources", Object::Dictionary(resources));
    let content = format!("q\n/A0 gs\n{content}Q\n");
    Some((Stream::new(dictionary, content.into_bytes()), rect))
}
