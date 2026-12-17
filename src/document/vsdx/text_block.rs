//! Placing a Visio shape's text: its text block and margins, paragraph and
//! character formats, bullets and backgrounds, and vertical text with its
//! upright and turned characters.

use std::collections::HashMap;

use super::text::{self, PARAGRAPH_PREFIX};
use super::{
    MAX_COORD_IN, MAX_VSDX_TEXT_LINES, RenderContext, VisioShape, cell_number, opacity,
    parse_visio_color, safe_id, shape_text_transform, text_cell,
};
use crate::ir::{Node, Paint, SourceMeta, Stroke, TextAnchor, TextRun};
use crate::ooxml::text_advance_factor;

/// Takes a line's hanging bullet: as a line of its own, at its indent, for
/// left-aligned text; in front of the text otherwise.
pub(super) fn split_bullet(
    mut line: text::Line,
    anchor: TextAnchor,
) -> (text::Line, Option<text::Line>) {
    let Some((bullet, row, indent)) = line.bullet.take() else {
        return (line, None);
    };
    if !matches!(anchor, TextAnchor::Start) {
        line.runs.insert(0, (format!("{bullet} "), row));
        return (line, None);
    }
    let alone = text::Line {
        runs: vec![(bullet, row)],
        paragraph: line.paragraph,
        size: line.size,
        left: indent,
        right: 0.0,
        before: line.before,
        advance: line.advance,
        after: line.after,
        bullet: None,
    };
    (line, Some(alone))
}

/// Where a shape's text block is drawn: the shape's local-to-page transform,
/// the shape's rotation on the page and the text pin the block turns about
/// by `TxtAngle`.
pub(super) struct TextFrame {
    pub(super) transform: [f64; 6],
    pub(super) angle: f64,
    pub(super) pin: (f64, f64),
}

/// The centre of a shape's text block in its local coordinates.
pub(super) fn text_block_centre(
    cells: &HashMap<String, String>,
    width: f64,
    height: f64,
) -> (f64, f64) {
    let block_width = text_cell(cells, "TxtWidth", width);
    let block_height = text_cell(cells, "TxtHeight", height);
    let pin_x = text_cell(cells, "TxtPinX", width / 2.0);
    let pin_y = text_cell(cells, "TxtPinY", height / 2.0);
    (
        pin_x - text_cell(cells, "TxtLocPinX", block_width / 2.0) + block_width / 2.0,
        pin_y - text_cell(cells, "TxtLocPinY", block_height / 2.0) + block_height / 2.0,
    )
}

/// The text background color of `TextBkgnd`: 0 is none, other numbers are
/// a color index plus one, as Visio writes them.
fn text_background(cells: &HashMap<String, String>) -> Option<Paint> {
    let value = cells.get("TextBkgnd")?.trim();
    let color = match value.parse::<f64>() {
        Ok(number) if number < 1.0 || !number.is_finite() => return None,
        Ok(number) => parse_visio_color(&((number as usize).saturating_sub(1)).to_string())?,
        Err(_) => parse_visio_color(value)?,
    };
    let opacity = opacity(cells, "TextBkgndTrans");
    (opacity > 0.0).then_some(Paint::Solid { color, opacity })
}

/// Draws placed lines of text: each line with its anchor and position in
/// the text block, turned about the frame's pin by `TxtAngle`, over the
/// text background when the shape sets one.
/// A line of text placed in its text block: its anchor and baseline point,
/// and whether it is turned a quarter turn clockwise to read downward, as
/// Latin text in a vertical text block is.
pub(super) struct PlacedLine {
    line: text::Line,
    anchor: TextAnchor,
    x: f64,
    y: f64,
    sideways: bool,
}

impl PlacedLine {
    pub(super) fn new(line: text::Line, anchor: TextAnchor, x: f64, y: f64) -> Self {
        Self {
            line,
            anchor,
            x,
            y,
            sideways: false,
        }
    }
}

pub(super) fn push_text_block(
    context: &mut RenderContext<'_>,
    shape: &VisioShape,
    lines: Vec<PlacedLine>,
    formats: &HashMap<u32, RunFormat>,
    frame: TextFrame,
    meta: &SourceMeta,
) {
    let text_angle = text_cell(&shape.cells, "TxtAngle", 0.0);
    let (sin, cos) = text_angle.sin_cos();
    let (pin_x, pin_y) = frame.pin;
    let turn = |x: f64, y: f64| {
        let (dx, dy) = (x - pin_x, y - pin_y);
        (pin_x + dx * cos - dy * sin, pin_y + dx * sin + dy * cos)
    };
    if let Some(background) = text_background(&shape.cells) {
        let mut extent: Option<(f64, f64, f64, f64)> = None;
        for placed in &lines {
            let (line, anchor, x, baseline) = (&placed.line, &placed.anchor, &placed.x, &placed.y);
            if line.runs.is_empty() {
                continue;
            }
            let width: f64 = line
                .runs
                .iter()
                .map(|(text, row)| {
                    let size =
                        context.paper(formats.get(row).map_or(12.0 / 72.0, |format| format.size));
                    text.chars()
                        .map(|character| text_advance_factor(character) * size)
                        .sum::<f64>()
                })
                .sum();
            let left = match anchor {
                TextAnchor::Start => *x,
                TextAnchor::Middle => x - width / 2.0,
                TextAnchor::End => x - width,
            };
            // A sideways line reads down from its point, its tops to the right.
            let (x0, y0, x1, y1) = if placed.sideways {
                (
                    x - 0.25 * line.size,
                    baseline - width,
                    x + 0.85 * line.size,
                    *baseline,
                )
            } else {
                (
                    left,
                    baseline - 0.25 * line.size,
                    left + width,
                    baseline + 0.85 * line.size,
                )
            };
            extent = Some(match extent {
                None => (x0, y0, x1, y1),
                Some((a, b, c, d)) => (a.min(x0), b.min(y0), c.max(x1), d.max(y1)),
            });
        }
        if let Some((x0, y0, x1, y1)) = extent {
            let padding = context.paper(0.03);
            let corners = [
                turn(x0 - padding, y0 - padding),
                turn(x1 + padding, y0 - padding),
                turn(x1 + padding, y1 + padding),
                turn(x0 - padding, y1 + padding),
            ];
            let d = format!(
                "M {} {} L {} {} L {} {} L {} {} Z",
                corners[0].0,
                corners[0].1,
                corners[1].0,
                corners[1].1,
                corners[2].0,
                corners[2].1,
                corners[3].0,
                corners[3].1
            );
            context.page.nodes.push(Node::Path {
                id: format!("visio-text-background-{}", safe_id(&shape.id)),
                d,
                fill_rule: "nonzero".into(),
                fill: background,
                stroke: Stroke::default(),
                transform: frame.transform,
                clip_id: None,
                meta: meta.clone(),
            });
        }
    }
    for (line_index, placed) in lines.iter().enumerate() {
        if placed.line.runs.is_empty() {
            continue;
        }
        let (x, y) = turn(placed.x, placed.y);
        let sideways = if placed.sideways {
            -std::f64::consts::FRAC_PI_2
        } else {
            0.0
        };
        context.page.nodes.push(Node::Text {
            id: format!("visio-text-{}-{line_index}", safe_id(&shape.id)),
            x: 0.0,
            y: 0.0,
            runs: text_runs(&placed.line, formats),
            anchor: placed.anchor,
            transform: shape_text_transform(
                frame.transform,
                frame.angle + text_angle + sideways,
                x,
                y,
            ),
            opacity: 1.0,
            stroke: Stroke::default(),
            clip_id: None,
            meta: meta.clone(),
        });
    }
}

/// A cell of Paragraph row `row`, falling back to row 0 for cells the row
/// leaves unset.
fn paragraph_cell<'a>(
    cells: &'a HashMap<String, String>,
    row: u32,
    name: &str,
) -> Option<&'a String> {
    if row == 0 {
        return cells.get(name);
    }
    cells
        .get(&format!("{PARAGRAPH_PREFIX}{row}.{name}"))
        .or_else(|| cells.get(name))
}

/// The indents and spacing of Paragraph row `row`, from paper inches into
/// drawing units, `scale` paper inches each. `SpLine` below zero is a share
/// of the font size and stays as it is.
fn paragraph_format(
    cells: &HashMap<String, String>,
    row: u32,
    scale: f64,
) -> text::ParagraphFormat {
    let length = |name: &str, low: f64| {
        paragraph_cell(cells, row, name)
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite())
            .map_or(0.0, |value| value.clamp(low, 100.0))
    };
    let line = length("SpLine", -10.0);
    text::ParagraphFormat {
        first: length("IndFirst", -100.0) / scale,
        left: length("IndLeft", 0.0) / scale,
        right: length("IndRight", 0.0) / scale,
        line: if line > 0.0 { line / scale } else { line },
        before: length("SpBefore", 0.0) / scale,
        after: length("SpAfter", 0.0) / scale,
    }
}

/// The bullet of Paragraph row `row`: its `BulletStr`, or a round bullet
/// for any `Bullet` style without one. `None` when the row has no bullet.
pub(super) fn bullet(cells: &HashMap<String, String>, row: u32) -> Option<String> {
    let style = paragraph_cell(cells, row, "Bullet")
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(0.0);
    if !(style.is_finite() && style >= 1.0) {
        return None;
    }
    let custom = paragraph_cell(cells, row, "BulletStr")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(|value| value.chars().take(8).collect::<String>());
    Some(custom.unwrap_or_else(|| "\u{2022}".to_owned()))
}

/// The look of one Character row.
pub(super) struct RunFormat {
    family: String,
    size: f64,
    bold: bool,
    italic: bool,
    color: String,
}

/// A cell of Character row `row`, falling back to row 0 for cells the row
/// leaves unset.
fn character_cell<'a>(
    cells: &'a HashMap<String, String>,
    row: u32,
    name: &str,
) -> Option<&'a String> {
    if row == 0 {
        return cells.get(name);
    }
    cells
        .get(&format!("{row}.{name}"))
        .or_else(|| cells.get(name))
}

fn run_format(shape: &VisioShape, row: u32, unsupported_size: &mut bool) -> RunFormat {
    let cells = &shape.character_cells;
    let size = character_cell(cells, row, "Size")
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(12.0 / 72.0);
    let size = if size.is_finite() && (4.0 / 72.0..=2.0).contains(&size) {
        size
    } else {
        *unsupported_size = true;
        12.0 / 72.0
    };
    let color = character_cell(cells, row, "Color")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#1f2937".into());
    let mut row_cells = HashMap::new();
    for name in ["Font", "Style"] {
        if let Some(value) = character_cell(cells, row, name) {
            row_cells.insert(name.to_owned(), value.clone());
        }
    }
    let (family, bold, italic) = character_style(&row_cells);
    RunFormat {
        family,
        size,
        bold,
        italic,
        color,
    }
}

/// A shape's text, wrapped to `available_width` inches, with the formats
/// of the Character rows it uses. Lines past the page's limit are dropped
/// with a warning.
pub(super) fn layout_text(
    context: &mut RenderContext<'_>,
    shape: &VisioShape,
    available_width: f64,
    kind: &str,
) -> (Vec<text::Line>, HashMap<u32, RunFormat>) {
    let mut paragraphs = text::paragraphs(&shape.text, &shape.text_marks);
    for paragraph in &mut paragraphs {
        paragraph.bullet = bullet(&shape.cells, paragraph.row);
    }
    let mut unsupported_size = false;
    let mut formats = HashMap::new();
    formats.insert(0, run_format(shape, 0, &mut unsupported_size));
    for paragraph in &paragraphs {
        for &(_, row) in &paragraph.characters {
            formats
                .entry(row)
                .or_insert_with(|| run_format(shape, row, &mut unsupported_size));
        }
    }
    if unsupported_size {
        context.warn(format!(
            "Visio {kind} '{}' has unsupported character sizing; 12-point text is used",
            shape.name
        ));
    }
    let scale = context.scale;
    let mut lines = text::wrap(
        &paragraphs,
        available_width,
        &|row| formats.get(&row).map_or(12.0 / 72.0, |format| format.size) / scale,
        &|row| paragraph_format(&shape.cells, row, scale),
    );
    let remaining_lines = MAX_VSDX_TEXT_LINES.saturating_sub(context.text_lines);
    if lines.len() > remaining_lines {
        context.warn(format!(
            "Visio {kind} '{}' text lines were truncated at the page limit of {MAX_VSDX_TEXT_LINES}",
            shape.name
        ));
        lines.truncate(remaining_lines);
    }
    context.text_lines = context.text_lines.saturating_add(lines.len());
    (lines, formats)
}

fn text_runs(line: &text::Line, formats: &HashMap<u32, RunFormat>) -> Vec<TextRun> {
    line.runs
        .iter()
        .filter_map(|(text, row)| {
            let format = formats.get(row).or_else(|| formats.get(&0))?;
            Some(TextRun {
                text: text.clone(),
                font_family: format.family.clone(),
                font_size: format.size * 72.0,
                bold: format.bold,
                italic: format.italic,
                fill: Paint::solid(format.color.clone()),
                ..TextRun::default()
            })
        })
        .collect()
}

pub(super) const VISIO_FONT_FAMILY: &str = "Arial, 'Hiragino Sans', 'Yu Gothic', sans-serif";

/// The font family, bold and italic of a shape's first character format.
/// `Style` is a bit field: 1 bold, 2 italic.
pub(super) fn character_style(cells: &HashMap<String, String>) -> (String, bool, bool) {
    let style = cell_number(cells, "Style", 0.0);
    let style = if style.is_finite() && style >= 0.0 {
        style as u32
    } else {
        0
    };
    let family = cells
        .get("Font")
        .map(|font| {
            font.chars()
                .filter(|character| !matches!(character, '\'' | '"' | ';' | '<' | '>' | '\\'))
                .collect::<String>()
        })
        .map(|font| font.trim().to_owned())
        .filter(|font| {
            !font.is_empty()
                && !font.eq_ignore_ascii_case("Themed")
                && font.parse::<f64>().is_err()
                && font.len() <= 64
        })
        .map(|font| format!("'{font}', {VISIO_FONT_FAMILY}"))
        .unwrap_or_else(|| VISIO_FONT_FAMILY.to_owned());
    (family, style & 1 != 0, style & 2 != 0)
}

/// Where a shape's lines of text start, as the top of their stack and the
/// share of a line's size its baseline sits below the line's top, for the
/// text block, its margins and `VerticalAlign`. `content` is the height of
/// the lines. Margins are in paper inches, `scale` to a drawing unit.
pub(super) fn text_block_top(
    cells: &HashMap<String, String>,
    height: f64,
    content: f64,
    scale: f64,
) -> (f64, f64) {
    let block_height = text_cell(cells, "TxtHeight", height);
    let block_bottom = text_cell(cells, "TxtPinY", height / 2.0)
        - text_cell(cells, "TxtLocPinY", block_height / 2.0);
    let top = block_bottom + block_height - text_cell(cells, "TopMargin", 0.0).max(0.0) / scale;
    let bottom = block_bottom + text_cell(cells, "BottomMargin", 0.0).max(0.0) / scale;
    match cell_number(cells, "VerticalAlign", 1.0) as i32 {
        0 => (top, 0.85),
        2 => (bottom + content, 0.95),
        _ => ((top + bottom) / 2.0 + content / 2.0, 0.95),
    }
}

/// The form a character takes in vertical text, where fonts have one:
/// punctuation and brackets move to the top right of their square or turn
/// with the column.
fn vertical_form(character: char) -> char {
    match character {
        '\u{3001}' => '\u{FE11}',
        '\u{3002}' => '\u{FE12}',
        '\u{FF0C}' => '\u{FE10}',
        '\u{FF1A}' => '\u{FE13}',
        '\u{FF1B}' => '\u{FE14}',
        '\u{FF01}' => '\u{FE15}',
        '\u{FF1F}' => '\u{FE16}',
        '\u{3016}' => '\u{FE17}',
        '\u{3017}' => '\u{FE18}',
        '\u{FF08}' => '\u{FE35}',
        '\u{FF09}' => '\u{FE36}',
        '\u{FF5B}' => '\u{FE37}',
        '\u{FF5D}' => '\u{FE38}',
        '\u{3014}' => '\u{FE39}',
        '\u{3015}' => '\u{FE3A}',
        '\u{3010}' => '\u{FE3B}',
        '\u{3011}' => '\u{FE3C}',
        '\u{300A}' => '\u{FE3D}',
        '\u{300B}' => '\u{FE3E}',
        '\u{3008}' => '\u{FE3F}',
        '\u{3009}' => '\u{FE40}',
        '\u{300C}' => '\u{FE41}',
        '\u{300D}' => '\u{FE42}',
        '\u{300E}' => '\u{FE43}',
        '\u{300F}' => '\u{FE44}',
        other => other,
    }
}

/// Small kana, which sit toward the top right of their square in vertical
/// text.
fn small_kana(character: char) -> bool {
    "ぁぃぅぇぉっゃゅょゎゕゖァィゥェォッャュョヮヵヶㇰㇱㇲㇳㇴㇵㇶㇷㇸㇹㇺㇻㇼㇽㇾㇿ"
        .contains(character)
}

/// Characters that stand upright in vertical text: CJK ideographs, kana,
/// Hangul, full-width forms and CJK punctuation. Other characters are
/// turned to read downward with their neighbours, and so are the long
/// vowel mark, wave dash and ellipses, which run along the column.
fn upright_in_vertical_text(character: char) -> bool {
    if matches!(
        character,
        '\u{30FC}'
            | '\u{301C}'
            | '\u{FF5E}'
            | '\u{2026}'
            | '\u{2025}'
            | '\u{2014}'
            | '\u{2015}'
            | '\u{FF0D}'
    ) {
        return false;
    }
    matches!(character as u32,
        0x1100..=0x11FF
        | 0x2E80..=0x303F
        | 0x3040..=0x30FF
        | 0x3100..=0x31FF
        | 0x3200..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA960..=0xA97F
        | 0xAC00..=0xD7FF
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFFEF
        | 0x20000..=0x3FFFF)
}

/// Text of `TextDirection` 1, as East Asian drawings set it: columns read
/// top to bottom and follow each other from right to left. CJK characters
/// stand upright, one after another; runs of other characters are turned a
/// quarter turn to read downward. `VerticalAlign` places the columns across
/// the block (top is the right edge) and each paragraph's `HorzAlign`
/// places its text along the column (left is the top).
fn render_vertical_text(
    context: &mut RenderContext<'_>,
    shape: &VisioShape,
    transform: [f64; 6],
    angle: f64,
    width: f64,
    height: f64,
    meta: &SourceMeta,
) {
    let cells = &shape.cells;
    let block_width = text_cell(cells, "TxtWidth", width).clamp(0.0, MAX_COORD_IN);
    let block_height = text_cell(cells, "TxtHeight", height).clamp(0.0, MAX_COORD_IN);
    let block_left = text_cell(cells, "TxtPinX", width / 2.0)
        - text_cell(cells, "TxtLocPinX", block_width / 2.0);
    let block_bottom = text_cell(cells, "TxtPinY", height / 2.0)
        - text_cell(cells, "TxtLocPinY", block_height / 2.0);
    let margin = |name: &str, fallback: f64| {
        context
            .paper(text_cell(cells, name, fallback))
            .clamp(0.0, block_width.max(block_height))
    };
    let (left, right) = (margin("LeftMargin", 0.1), margin("RightMargin", 0.1));
    let (top, bottom) = (margin("TopMargin", 0.1), margin("BottomMargin", 0.1));
    let column_top = block_bottom + block_height - top;
    let column_bottom = block_bottom + bottom;
    let column_length = (column_top - column_bottom).clamp(0.05, MAX_COORD_IN);
    let (columns, formats) = layout_text(context, shape, column_length, "shape");
    let across = text::block_height(&columns);
    let (right_edge, left_edge) = (block_left + block_width - right, block_left + left);
    let mut cursor = match cell_number(cells, "VerticalAlign", 1.0) as i32 {
        0 => right_edge,
        2 => left_edge + across,
        _ => (left_edge + right_edge) / 2.0 + across / 2.0,
    };
    let size_of = |row: &u32| context.paper(formats.get(row).map_or(12.0 / 72.0, |f| f.size));
    let mut placed = Vec::new();
    for column in columns {
        cursor -= column.before;
        let centre = cursor - column.advance / 2.0;
        cursor -= column.advance + column.after;
        let length: f64 = column
            .runs
            .iter()
            .map(|(text, row)| {
                let size = size_of(row);
                text.chars()
                    .map(|character| text_advance_factor(character) * size)
                    .sum::<f64>()
            })
            .sum();
        let align = paragraph_cell(cells, column.paragraph, "HorzAlign")
            .and_then(|value| value.parse::<f64>().ok())
            .map_or(1, |value| value as i32);
        let mut y = match align {
            0 => column_top - column.left,
            2 => column_bottom + column.right + length,
            _ => (column_top - column.left + column_bottom + column.right) / 2.0 + length / 2.0,
        };
        let line = |text: String, row: u32, size: f64| text::Line {
            runs: vec![(text, row)],
            paragraph: column.paragraph,
            size,
            left: 0.0,
            right: 0.0,
            before: 0.0,
            advance: 0.0,
            after: 0.0,
            bullet: None,
        };
        for (text, row) in &column.runs {
            let size = size_of(row);
            let mut sideways = String::new();
            let mut sideways_start = y;
            let flush = |sideways: &mut String, start: f64, placed: &mut Vec<PlacedLine>| {
                if !sideways.trim().is_empty() {
                    placed.push(PlacedLine {
                        line: line(std::mem::take(sideways), *row, size),
                        anchor: TextAnchor::Start,
                        x: centre - 0.3 * size,
                        y: start,
                        sideways: true,
                    });
                }
                sideways.clear();
            };
            for character in text.chars() {
                let advance = text_advance_factor(character) * size;
                if upright_in_vertical_text(character) {
                    flush(&mut sideways, sideways_start, &mut placed);
                    let nudge = if small_kana(character) {
                        0.1 * size
                    } else {
                        0.0
                    };
                    placed.push(PlacedLine::new(
                        line(vertical_form(character).to_string(), *row, size),
                        TextAnchor::Middle,
                        centre + nudge,
                        y - advance / 2.0 - 0.35 * size + nudge,
                    ));
                    y -= advance;
                    sideways_start = y;
                } else {
                    if sideways.is_empty() {
                        sideways_start = y;
                    }
                    sideways.push(character);
                    y -= advance;
                }
            }
            flush(&mut sideways, sideways_start, &mut placed);
        }
    }
    let pin = (
        text_cell(cells, "TxtPinX", width / 2.0),
        text_cell(cells, "TxtPinY", height / 2.0),
    );
    push_text_block(
        context,
        shape,
        placed,
        &formats,
        TextFrame {
            transform,
            angle,
            pin,
        },
        meta,
    );
}

pub(super) fn render_shape_text(
    context: &mut RenderContext<'_>,
    shape: &VisioShape,
    transform: [f64; 6],
    angle: f64,
    width: f64,
    height: f64,
    meta: &SourceMeta,
) {
    if cell_number(&shape.cells, "TextDirection", 0.0) == 1.0 {
        render_vertical_text(context, shape, transform, angle, width, height, meta);
        return;
    }
    let block_width = text_cell(&shape.cells, "TxtWidth", width).clamp(0.0, MAX_COORD_IN);
    let block_left = text_cell(&shape.cells, "TxtPinX", width / 2.0)
        - text_cell(&shape.cells, "TxtLocPinX", block_width / 2.0);
    let left_margin = context
        .paper(text_cell(&shape.cells, "LeftMargin", 0.1))
        .clamp(0.0, block_width);
    let right_margin = context
        .paper(text_cell(&shape.cells, "RightMargin", 0.1))
        .clamp(0.0, block_width);
    let available_width = (block_width - left_margin - right_margin).clamp(0.05, MAX_COORD_IN);
    let (lines, formats) = layout_text(context, shape, available_width, "shape");
    let (top, ascent) = text_block_top(
        &shape.cells,
        height,
        text::block_height(&lines),
        context.scale,
    );
    let baselines = text::baselines(&lines, top, ascent);
    let placed = lines
        .into_iter()
        .zip(baselines)
        .flat_map(|(line, local_y)| {
            let align = if line.paragraph == 0 {
                shape.cells.get("HorzAlign")
            } else {
                shape
                    .cells
                    .get(&format!("{PARAGRAPH_PREFIX}{}.HorzAlign", line.paragraph))
                    .or_else(|| shape.cells.get("HorzAlign"))
            };
            let anchor = match align.and_then(|value| value.parse::<f64>().ok()) {
                Some(value) if value as i32 == 0 => TextAnchor::Start,
                Some(value) if value as i32 == 2 => TextAnchor::End,
                _ => TextAnchor::Middle,
            };
            let local_x = match anchor {
                TextAnchor::Start => block_left + left_margin + line.left,
                TextAnchor::Middle => {
                    block_left
                        + (block_width + left_margin - right_margin + line.left - line.right) / 2.0
                }
                TextAnchor::End => block_left + block_width - right_margin - line.right,
            };
            let (line, bullet) = split_bullet(line, anchor);
            let bullet = bullet.map(|bullet| {
                let x = block_left + left_margin + bullet.left;
                PlacedLine::new(bullet, TextAnchor::Start, x, local_y)
            });
            bullet
                .into_iter()
                .chain([PlacedLine::new(line, anchor, local_x, local_y)])
        })
        .collect();
    let pin = (
        text_cell(&shape.cells, "TxtPinX", width / 2.0),
        text_cell(&shape.cells, "TxtPinY", height / 2.0),
    );
    push_text_block(
        context,
        shape,
        placed,
        &formats,
        TextFrame {
            transform,
            angle,
            pin,
        },
        meta,
    );
}
