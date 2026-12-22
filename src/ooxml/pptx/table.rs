//! PowerPoint tables (`<a:tbl>` inside a graphic frame): reading the grid,
//! the cells and their styles, and drawing them.

use quick_xml::Reader;
use quick_xml::events::Event;

use super::{
    EMU_PER_POINT, FrameNodes, MAX_PPTX_PARAGRAPH_LINES, Paragraph, Theme,
    apply_drawingml_text_lines, apply_glow_color_transform, deduplicate, drawingml_glow,
    drawingml_outer_shadow, rectangle_path, rotation_matrix, run_typeface, set_paint_opacity,
    transformed_drawingml_color, wrap_pptx_runs, xml_contains_local_element,
};
use crate::error::{Error, Result};
use crate::ir::{
    ClipPath, GlowEffect, Node, OuterShadow, Paint, SourceMeta, Stroke, TextAnchor, TextRun,
};
use crate::ooxml::{attribute, color_from_hex, decode_xml_reference, local_name, parse_i64};

#[derive(Default)]
struct PptxTableFrame {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    rotation: f64,
    name: String,
    is_table: bool,
    first_row: bool,
    band_row: bool,
    column_widths: Vec<f64>,
    rows: Vec<PptxTableRow>,
}

#[derive(Default)]
struct PptxTableRow {
    height: f64,
    cells: Vec<PptxTableCell>,
}

struct PptxTableCell {
    paragraphs: Vec<Paragraph>,
    fill: Option<Paint>,
    margin_left: f64,
    margin_right: f64,
    margin_top: f64,
    margin_bottom: f64,
    vertical_anchor: Option<String>,
    grid_span: usize,
    row_span: usize,
    horizontal_merge: bool,
    vertical_merge: bool,
    text_outer_shadow: Option<OuterShadow>,
    text_glow: Option<GlowEffect>,
    /// The cell's own left border (`a:lnL`): its width in points and its
    /// paint, `Paint::None` for `a:noFill`. Without one the cell gets the
    /// default border.
    border_width: Option<f64>,
    border_paint: Option<Paint>,
}

impl Default for PptxTableCell {
    fn default() -> Self {
        Self {
            paragraphs: Vec::new(),
            fill: None,
            margin_left: 7.2,
            margin_right: 7.2,
            margin_top: 3.0,
            margin_bottom: 3.0,
            vertical_anchor: None,
            grid_span: 1,
            row_span: 1,
            horizontal_merge: false,
            vertical_merge: false,
            text_outer_shadow: None,
            text_glow: None,
            border_width: None,
            border_paint: None,
        }
    }
}

type PptxTableRender = (FrameNodes, Vec<ClipPath>, Vec<String>);

/// Ends the open run at an `<a:br>` and adds the break as a run of its own.
fn push_table_line_break(
    run: &mut Option<TextRun>,
    paragraph: &mut Option<Paragraph>,
    theme: &Theme,
) {
    let Some(paragraph) = paragraph else {
        return;
    };
    paragraph.runs.extend(run.take());
    paragraph.runs.push(TextRun {
        text: "\n".into(),
        ..default_table_run(theme)
    });
}

pub(super) fn parse_pptx_table_frames(
    xml: &[u8],
    page_number: usize,
    theme: &Theme,
    max_events: usize,
) -> Result<PptxTableRender> {
    if !xml_contains_local_element(xml, b"tbl") {
        return Ok((Vec::new(), Vec::new(), Vec::new()));
    }
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut stack = Vec::<String>::new();
    let mut frame = None::<PptxTableFrame>;
    let mut row = None::<PptxTableRow>;
    let mut cell = None::<PptxTableCell>;
    let mut paragraph = None::<Paragraph>;
    let mut run = None::<TextRun>;
    let mut text_buffer = String::new();
    let mut frames = Vec::new();
    let mut events = 0usize;
    let mut ordinal = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "slide table frames exceed {max_events} XML events"
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                match name.as_str() {
                    "graphicFrame" => {
                        ordinal += 1;
                        frame = Some(PptxTableFrame::default());
                    }
                    "br" if paragraph.is_some() => {
                        push_table_line_break(&mut run, &mut paragraph, theme);
                    }
                    "tbl" if frame.is_some() => {
                        if let Some(frame) = frame.as_mut() {
                            frame.is_table = true;
                        }
                    }
                    "tr" if frame.as_ref().is_some_and(|frame| frame.is_table) => {
                        row = Some(PptxTableRow {
                            height: parse_i64(attribute(&start, b"h"), 0).max(0) as f64
                                / EMU_PER_POINT,
                            cells: Vec::new(),
                        });
                    }
                    "tc" if row.is_some() => {
                        // DrawingML puts spans and merges on `a:tc` itself.
                        cell = Some(PptxTableCell {
                            grid_span: parse_i64(attribute(&start, b"gridSpan"), 1).max(1) as usize,
                            row_span: parse_i64(attribute(&start, b"rowSpan"), 1).max(1) as usize,
                            horizontal_merge: drawingml_toggle(attribute(&start, b"hMerge")),
                            vertical_merge: drawingml_toggle(attribute(&start, b"vMerge")),
                            ..PptxTableCell::default()
                        });
                    }
                    "p" if cell.is_some() && stack.iter().any(|item| item == "txBody") => {
                        paragraph = Some(Paragraph::default());
                    }
                    "r" | "fld"
                        if paragraph.is_some() && stack.iter().any(|item| item == "txBody") =>
                    {
                        run = Some(default_table_run(theme));
                    }
                    "t" if paragraph.is_some() => text_buffer.clear(),
                    _ => apply_pptx_table_event(
                        &start,
                        &name,
                        &stack,
                        theme,
                        frame.as_mut(),
                        cell.as_mut(),
                        paragraph.as_mut(),
                        run.as_mut(),
                    ),
                }
                stack.push(name);
            }
            Event::Empty(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                if name == "br" && paragraph.is_some() {
                    push_table_line_break(&mut run, &mut paragraph, theme);
                } else {
                    apply_pptx_table_event(
                        &start,
                        &name,
                        &stack,
                        theme,
                        frame.as_mut(),
                        cell.as_mut(),
                        paragraph.as_mut(),
                        run.as_mut(),
                    );
                }
            }
            Event::Text(text) if stack.last().is_some_and(|item| item == "t") => {
                text_buffer.push_str(&text.decode().map_err(|error| {
                    Error::InvalidInput(format!("invalid PPTX table text: {error}"))
                })?);
            }
            Event::GeneralRef(reference) if stack.last().is_some_and(|item| item == "t") => {
                text_buffer.push_str(&decode_xml_reference(&reference, "PPTX table text")?);
            }
            Event::End(end) => {
                let name = String::from_utf8_lossy(local_name(end.name().as_ref())).into_owned();
                match name.as_str() {
                    "t" => {
                        run.get_or_insert_with(|| default_table_run(theme))
                            .text
                            .push_str(&text_buffer);
                        text_buffer.clear();
                    }
                    "r" | "fld" => {
                        if let (Some(paragraph), Some(run)) = (paragraph.as_mut(), run.take()) {
                            paragraph.runs.push(run);
                        }
                    }
                    "p" => {
                        if let Some(mut finished) = paragraph.take() {
                            if let Some(run) = run.take() {
                                finished.runs.push(run);
                            }
                            if let Some(cell) = cell.as_mut() {
                                cell.paragraphs.push(finished);
                            }
                        }
                    }
                    "tc" => {
                        if let (Some(row), Some(cell)) = (row.as_mut(), cell.take()) {
                            row.cells.push(cell);
                        }
                    }
                    "tr" => {
                        if let (Some(frame), Some(row)) = (frame.as_mut(), row.take()) {
                            frame.rows.push(row);
                        }
                    }
                    "graphicFrame" => {
                        if let Some(frame) = frame.take()
                            && frame.is_table
                        {
                            frames.push((ordinal - 1, frame));
                        }
                    }
                    _ => {}
                }
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    let mut nodes = Vec::new();
    let mut clips = Vec::new();
    let mut warnings = Vec::new();
    for (index, (ordinal, frame)) in frames.iter().enumerate() {
        let mut drawn = Vec::new();
        render_pptx_table(
            frame,
            page_number,
            index + 1,
            theme,
            &mut drawn,
            &mut clips,
            &mut warnings,
        );
        nodes.push((*ordinal, drawn));
    }
    Ok((nodes, clips, deduplicate(warnings)))
}

#[allow(clippy::too_many_arguments)]
fn apply_pptx_table_event(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    theme: &Theme,
    frame: Option<&mut PptxTableFrame>,
    cell: Option<&mut PptxTableCell>,
    paragraph: Option<&mut Paragraph>,
    run: Option<&mut TextRun>,
) {
    if stack
        .iter()
        .any(|item| matches!(item.as_str(), "hiddenFill" | "hiddenLine" | "hiddenEffects"))
    {
        return;
    }
    match name {
        "cNvPr" if !stack.iter().any(|item| item == "pic") => {
            if let Some(frame) = frame {
                frame.name = attribute(start, b"name").unwrap_or_default();
            }
        }
        "xfrm" if frame.is_some() => {
            if let Some(frame) = frame {
                frame.rotation = parse_i64(attribute(start, b"rot"), 0) as f64 / 60_000.0;
            }
        }
        "off" if frame.is_some() && stack.iter().any(|item| item == "xfrm") => {
            if let Some(frame) = frame {
                frame.x = parse_i64(attribute(start, b"x"), 0) as f64 / EMU_PER_POINT;
                frame.y = parse_i64(attribute(start, b"y"), 0) as f64 / EMU_PER_POINT;
            }
        }
        "ext" if frame.is_some() && stack.iter().any(|item| item == "xfrm") => {
            if let Some(frame) = frame {
                frame.width = parse_i64(attribute(start, b"cx"), 0).max(0) as f64 / EMU_PER_POINT;
                frame.height = parse_i64(attribute(start, b"cy"), 0).max(0) as f64 / EMU_PER_POINT;
            }
        }
        "tblPr" => {
            if let Some(frame) = frame {
                frame.first_row = drawingml_toggle(attribute(start, b"firstRow"));
                frame.band_row = drawingml_toggle(attribute(start, b"bandRow"));
            }
        }
        "gridCol" => {
            if let Some(frame) = frame {
                frame
                    .column_widths
                    .push(parse_i64(attribute(start, b"w"), 0).max(0) as f64 / EMU_PER_POINT);
            }
        }
        "gridSpan" => {
            if let Some(cell) = cell {
                cell.grid_span = parse_i64(attribute(start, b"val"), 1).max(1) as usize;
            }
        }
        "rowSpan" => {
            if let Some(cell) = cell {
                cell.row_span = parse_i64(attribute(start, b"val"), 1).max(1) as usize;
            }
        }
        "hMerge" => {
            if let Some(cell) = cell {
                cell.horizontal_merge =
                    attribute(start, b"val").is_none_or(|value| drawingml_toggle(Some(value)));
            }
        }
        "vMerge" => {
            if let Some(cell) = cell {
                cell.vertical_merge =
                    attribute(start, b"val").is_none_or(|value| drawingml_toggle(Some(value)));
            }
        }
        "marL" | "marR" | "marT" | "marB" => {
            if let Some(cell) = cell {
                let value = parse_i64(attribute(start, b"w"), 0).max(0) as f64 / EMU_PER_POINT;
                match name {
                    "marL" => cell.margin_left = value,
                    "marR" => cell.margin_right = value,
                    "marT" => cell.margin_top = value,
                    _ => cell.margin_bottom = value,
                }
            }
        }
        "bodyPr" => {
            if let Some(cell) = cell {
                cell.vertical_anchor = attribute(start, b"anchor");
            }
        }
        "lnL" if stack.iter().any(|item| item == "tcPr") => {
            if let Some(cell) = cell {
                cell.border_width =
                    Some(parse_i64(attribute(start, b"w"), 12_700).max(0) as f64 / EMU_PER_POINT);
            }
        }
        "srgbClr" | "schemeClr" | "noFill"
            if stack.iter().any(|item| item == "tcPr")
                && stack
                    .last()
                    .is_some_and(|item| item == "lnL" || item == "solidFill")
                && stack.iter().any(|item| item == "lnL") =>
        {
            if let Some(cell) = cell {
                cell.border_paint = Some(match name {
                    "noFill" => Paint::None,
                    "schemeClr" => {
                        Paint::solid(theme.color(&attribute(start, b"val").unwrap_or_default()))
                    }
                    _ => Paint::solid(color_from_hex(
                        &attribute(start, b"val").unwrap_or_default(),
                        "#000000",
                    )),
                });
            }
        }
        // DrawingML gives a cell's insets and anchor as attributes of
        // `a:tcPr`, in EMU; the elements above are kept for older files.
        "tcPr" => {
            if let Some(cell) = cell {
                for (key, margin) in [
                    (&b"marL"[..], &mut cell.margin_left),
                    (b"marR", &mut cell.margin_right),
                    (b"marT", &mut cell.margin_top),
                    (b"marB", &mut cell.margin_bottom),
                ] {
                    if let Some(value) = attribute(start, key) {
                        *margin = parse_i64(Some(value), 0).max(0) as f64 / EMU_PER_POINT;
                    }
                }
                if let Some(anchor) = attribute(start, b"anchor") {
                    cell.vertical_anchor = Some(anchor);
                }
            }
        }
        "pPr" => {
            if let Some(paragraph) = paragraph {
                paragraph.alignment = Some(match attribute(start, b"algn").as_deref() {
                    Some("ctr") => TextAnchor::Middle,
                    Some("r") => TextAnchor::End,
                    _ => TextAnchor::Start,
                });
                paragraph.level = parse_i64(attribute(start, b"lvl"), 0).max(0) as usize;
            }
        }
        "rPr" | "endParaRPr" => {
            if let Some(run) = run {
                if let Some(size) = attribute(start, b"sz") {
                    run.font_size = size.parse::<f64>().unwrap_or(1_200.0) / 100.0;
                }
                if let Some(bold) = attribute(start, b"b") {
                    run.bold = drawingml_toggle(Some(bold));
                }
                if let Some(italic) = attribute(start, b"i") {
                    run.italic = drawingml_toggle(Some(italic));
                }
                apply_drawingml_text_lines(run, start);
            }
        }
        "outerShdw"
            if stack.iter().any(|item| item == "effectLst")
                && !stack.iter().any(|item| item == "hiddenEffects") =>
        {
            if let Some(cell) = cell {
                cell.text_outer_shadow = Some(drawingml_outer_shadow(start).0);
            }
        }
        "glow"
            if stack.iter().any(|item| item == "effectLst")
                && !stack.iter().any(|item| item == "hiddenEffects") =>
        {
            if let Some(cell) = cell {
                cell.text_glow = Some(drawingml_glow(start));
            }
        }
        "latin" | "ea" | "cs" => {
            if let Some(run) = run
                && let Some(font_family) = run_typeface(name, start, theme)
            {
                run.font_family = font_family;
            }
        }
        "srgbClr" | "schemeClr"
            if stack.iter().any(|item| item == "outerShdw")
                && !stack.iter().any(|item| item == "hiddenEffects") =>
        {
            if let Some(shadow) = cell.and_then(|cell| cell.text_outer_shadow.as_mut()) {
                shadow.color = if name == "schemeClr" {
                    theme.color(&attribute(start, b"val").unwrap_or_default())
                } else {
                    color_from_hex(&attribute(start, b"val").unwrap_or_default(), "#000000")
                };
            }
        }
        "srgbClr" | "schemeClr"
            if stack.iter().any(|item| item == "glow")
                && !stack.iter().any(|item| item == "hiddenEffects") =>
        {
            if let Some(glow) = cell.and_then(|cell| cell.text_glow.as_mut()) {
                glow.color = if name == "schemeClr" {
                    theme.color(&attribute(start, b"val").unwrap_or_default())
                } else {
                    color_from_hex(&attribute(start, b"val").unwrap_or_default(), "#000000")
                };
            }
        }
        "srgbClr" | "schemeClr" => {
            let color = if name == "schemeClr" {
                theme.color(&attribute(start, b"val").unwrap_or_default())
            } else {
                color_from_hex(&attribute(start, b"val").unwrap_or_default(), "#000000")
            };
            if table_color_targets_cell_fill(stack) {
                if let Some(cell) = cell {
                    cell.fill = Some(Paint::solid(color));
                }
            } else if let Some(run) = run {
                run.fill = Paint::solid(color);
            }
        }
        "alpha"
            if stack.iter().any(|item| item == "outerShdw")
                && !stack.iter().any(|item| item == "hiddenEffects") =>
        {
            if let Some(shadow) = cell.and_then(|cell| cell.text_outer_shadow.as_mut()) {
                shadow.opacity = (parse_i64(attribute(start, b"val"), 100_000) as f64 / 100_000.0)
                    .clamp(0.0, 1.0);
            }
        }
        "alpha"
            if stack.iter().any(|item| item == "glow")
                && !stack.iter().any(|item| item == "hiddenEffects") =>
        {
            if let Some(glow) = cell.and_then(|cell| cell.text_glow.as_mut()) {
                glow.opacity = (parse_i64(attribute(start, b"val"), 100_000) as f64 / 100_000.0)
                    .clamp(0.0, 1.0);
            }
        }
        "hueOff" | "hueMod" | "satOff" | "satMod" | "lumOff" | "lumMod" | "tint" | "shade"
        | "alphaOff" | "alphaMod"
            if stack.iter().any(|item| item == "glow")
                && !stack.iter().any(|item| item == "hiddenEffects") =>
        {
            if let Some(glow) = cell.and_then(|cell| cell.text_glow.as_mut()) {
                apply_glow_color_transform(
                    glow,
                    name,
                    parse_i64(attribute(start, b"val"), 0) as f64,
                );
            }
        }
        "alpha" => {
            let opacity = parse_i64(attribute(start, b"val"), 100_000) as f64 / 100_000.0;
            if table_color_targets_cell_fill(stack) {
                if let Some(paint) = cell.and_then(|cell| cell.fill.as_mut()) {
                    set_paint_opacity(paint, opacity);
                }
            } else if let Some(run) = run {
                set_paint_opacity(&mut run.fill, opacity);
            }
        }
        "noFill" if table_color_targets_cell_fill(stack) => {
            if let Some(cell) = cell {
                cell.fill = Some(Paint::None);
            }
        }
        _ => {}
    }
}

fn table_color_targets_cell_fill(stack: &[String]) -> bool {
    stack.iter().any(|item| item == "tcPr")
        && !stack.iter().any(|item| {
            matches!(
                item.as_str(),
                "lnL" | "lnR" | "lnT" | "lnB" | "lnTlToBr" | "lnBlToTr"
            )
        })
}

fn default_table_run(theme: &Theme) -> TextRun {
    TextRun {
        font_family: theme.minor_font.clone(),
        font_size: 12.0,
        fill: Paint::None,
        ..TextRun::default()
    }
}

fn drawingml_toggle(value: Option<String>) -> bool {
    value.is_some_and(|value| matches!(value.as_str(), "1" | "true" | "on"))
}

fn recover_table_metrics(values: &[f64]) -> Vec<f64> {
    let positive = values
        .iter()
        .copied()
        .filter(|value| *value > 0.0 && value.is_finite())
        .collect::<Vec<_>>();
    let fallback = if positive.is_empty() {
        1.0
    } else {
        positive.iter().sum::<f64>() / positive.len() as f64
    };
    values
        .iter()
        .map(|value| {
            if *value > 0.0 && value.is_finite() {
                *value
            } else {
                fallback
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
/// Lay a table cell's paragraphs out into wrapped lines.
///
/// Shared by the measuring pass that sizes rows and the pass that emits nodes,
/// so a row is never sized against different wrapping than it is drawn with.
/// Also returns whether a paragraph wrapped past `MAX_PPTX_PARAGRAPH_LINES`.
fn table_cell_lines(
    cell: &PptxTableCell,
    cell_width: f64,
    theme: &Theme,
    header: bool,
) -> (Vec<(Vec<TextRun>, TextAnchor, f64)>, bool) {
    let available_width = (cell_width - cell.margin_left - cell.margin_right).max(4.0);
    let mut lines = Vec::new();
    let mut truncated = false;
    for paragraph in &cell.paragraphs {
        let anchor = paragraph.alignment.unwrap_or(TextAnchor::Start);
        let mut paragraph_runs = paragraph.runs.clone();
        for run in &mut paragraph_runs {
            if run.font_family.is_empty() {
                run.font_family.clone_from(&theme.minor_font);
            }
            if run.font_size <= 0.0 {
                run.font_size = 12.0;
            }
            if matches!(run.fill, Paint::None) {
                run.fill = Paint::solid(if header { "#FFFFFF" } else { "#000000" });
            }
        }
        let mut wrapped = wrap_pptx_runs(&paragraph_runs, available_width);
        truncated |= wrapped.len() > MAX_PPTX_PARAGRAPH_LINES;
        wrapped.truncate(MAX_PPTX_PARAGRAPH_LINES);
        for runs in wrapped {
            if runs.is_empty() {
                continue;
            }
            let font_size = runs.iter().map(|run| run.font_size).fold(1.0, f64::max);
            lines.push((runs, anchor, font_size * 1.15));
        }
    }
    (lines, truncated)
}

/// The height a row needs for its own text to fit.
///
/// `<a:tr h="...">` is a minimum: PowerPoint grows a row when its cells wrap to
/// more lines than the declared height allows. Treating the declared height as
/// final clipped the second line off every cell in a wrapped table.
fn table_row_content_height(
    row: &PptxTableRow,
    column_positions: &[f64],
    theme: &Theme,
    header: bool,
) -> f64 {
    let mut needed: f64 = 0.0;
    for (column_index, cell) in row.cells.iter().enumerate() {
        if cell.horizontal_merge || cell.vertical_merge || cell.row_span > 1 {
            continue;
        }
        let end_column = (column_index + cell.grid_span)
            .min(column_positions.len().saturating_sub(1))
            .max(column_index + 1);
        let Some(&start) = column_positions.get(column_index) else {
            continue;
        };
        let Some(&end) = column_positions.get(end_column) else {
            continue;
        };
        let (lines, _) = table_cell_lines(cell, end - start, theme, header);
        let text_height = lines.iter().map(|(_, _, height)| height).sum::<f64>();
        needed = needed.max(cell.margin_top + text_height + cell.margin_bottom);
    }
    // Well past any real slide, so a malformed cell cannot stretch a table
    // without bound.
    needed.min(10_000.0)
}

fn render_pptx_table(
    frame: &PptxTableFrame,
    page_number: usize,
    table_index: usize,
    theme: &Theme,
    nodes: &mut Vec<Node>,
    clips: &mut Vec<ClipPath>,
    warnings: &mut Vec<String>,
) {
    if frame.column_widths.is_empty() || frame.rows.is_empty() {
        warnings.push(format!(
            "PPTX table {} has no grid columns or rows",
            frame.name
        ));
        return;
    }
    let column_metrics = recover_table_metrics(&frame.column_widths);
    let row_metrics =
        recover_table_metrics(&frame.rows.iter().map(|row| row.height).collect::<Vec<_>>());
    let raw_width = column_metrics.iter().sum::<f64>();
    let raw_height = row_metrics.iter().sum::<f64>();
    if (frame.width <= 0.0 && raw_width <= 0.0) || (frame.height <= 0.0 && raw_height <= 0.0) {
        warnings.push(format!(
            "PPTX table {} has invalid grid extents",
            frame.name
        ));
        return;
    }
    let width = if frame.width > 0.0 {
        frame.width
    } else {
        raw_width
    };
    let height = if frame.height > 0.0 {
        frame.height
    } else {
        raw_height
    };
    let scale_x = width / raw_width;
    let scale_y = height / raw_height;
    let mut column_positions = Vec::with_capacity(frame.column_widths.len() + 1);
    column_positions.push(frame.x);
    for column_width in &column_metrics {
        let next = column_positions.last().copied().unwrap_or(frame.x) + column_width * scale_x;
        column_positions.push(next);
    }
    let mut row_positions = Vec::with_capacity(frame.rows.len() + 1);
    row_positions.push(frame.y);
    for (row_index, row_height) in row_metrics.iter().enumerate() {
        let declared = row_height * scale_y;
        let needed = frame
            .rows
            .get(row_index)
            .map(|row| {
                table_row_content_height(
                    row,
                    &column_positions,
                    theme,
                    frame.first_row && row_index == 0,
                )
            })
            .unwrap_or(0.0);
        let next = row_positions.last().copied().unwrap_or(frame.y) + declared.max(needed);
        row_positions.push(next);
    }
    let transform = rotation_matrix(
        frame.rotation,
        frame.x + width / 2.0,
        frame.y + height / 2.0,
    );
    let accent = theme.color("accent1");
    let border_color = "#1F2937";
    let band_color = transformed_drawingml_color(&accent, "tint", 10_000.0);
    for (row_index, row) in frame.rows.iter().enumerate() {
        for (column_index, cell) in row.cells.iter().enumerate() {
            if column_index >= frame.column_widths.len() {
                warnings.push(format!(
                    "PPTX table {} row {} has more cells than grid columns",
                    frame.name,
                    row_index + 1
                ));
                break;
            }
            if cell.horizontal_merge || cell.vertical_merge {
                continue;
            }
            let end_column = (column_index + cell.grid_span)
                .min(frame.column_widths.len())
                .max(column_index + 1);
            let end_row = (row_index + cell.row_span)
                .min(frame.rows.len())
                .max(row_index + 1);
            let x = column_positions[column_index];
            let y = row_positions[row_index];
            let cell_width = column_positions[end_column] - x;
            let cell_height = row_positions[end_row] - y;
            let fallback_fill = if frame.first_row && row_index == 0 {
                Paint::solid(accent.clone())
            } else if frame.band_row && row_index % 2 == 1 {
                Paint::solid(band_color.clone())
            } else {
                Paint::solid("#FFFFFF")
            };
            let fill = cell.fill.clone().unwrap_or(fallback_fill);
            let source_id = format!(
                "{}!R{}C{}",
                if frame.name.is_empty() {
                    format!("Table {table_index}")
                } else {
                    frame.name.clone()
                },
                row_index + 1,
                column_index + 1
            );
            let meta = SourceMeta {
                kind: "table-cell".into(),
                source_id,
                semantic_role: "table-cell".into(),
                ..SourceMeta::default()
            };
            nodes.push(Node::Path {
                id: format!(
                    "pptx-table-{page_number}-{table_index}-cell-{}-{}",
                    row_index + 1,
                    column_index + 1
                ),
                d: rectangle_path(x, y, cell_width, cell_height),
                fill_rule: "nonzero".into(),
                fill,
                stroke: Stroke {
                    paint: cell
                        .border_paint
                        .clone()
                        .unwrap_or_else(|| Paint::solid(border_color)),
                    width: cell.border_width.unwrap_or(0.75),
                    miter_limit: 10.0,
                    ..Stroke::default()
                },
                transform,
                clip_id: None,
                meta: meta.clone(),
            });
            let clip_id = format!(
                "pptx-table-{page_number}-{table_index}-clip-{}-{}",
                row_index + 1,
                column_index + 1
            );
            clips.push(ClipPath {
                id: clip_id.clone(),
                d: rectangle_path(x, y, cell_width, cell_height),
                transform,
                fill_rule: "nonzero".into(),
                parent_id: None,
                additional_paths: Vec::new(),
            });
            let (lines, truncated) =
                table_cell_lines(cell, cell_width, theme, frame.first_row && row_index == 0);
            if truncated {
                let warning = format!(
                    "PPTX table {table_index} has a cell paragraph that wraps to more than {MAX_PPTX_PARAGRAPH_LINES} lines; the rest is omitted"
                );
                if !warnings.contains(&warning) {
                    warnings.push(warning);
                }
            }
            let total_text_height = lines.iter().map(|(_, _, height)| height).sum::<f64>();
            let mut text_y = match cell.vertical_anchor.as_deref() {
                Some("b") => y + cell_height - cell.margin_bottom - total_text_height,
                Some("ctr") => y + (cell_height - total_text_height).max(0.0) / 2.0,
                None if frame.first_row && row_index == 0 => {
                    y + (cell_height - total_text_height).max(0.0) / 2.0
                }
                _ => y + cell.margin_top,
            };
            for (line_index, (runs, anchor, line_height)) in lines.into_iter().enumerate() {
                let font_size = runs.iter().map(|run| run.font_size).fold(1.0, f64::max);
                text_y += font_size;
                let text_x = match anchor {
                    TextAnchor::Start => x + cell.margin_left,
                    TextAnchor::Middle => x + cell_width / 2.0,
                    TextAnchor::End => x + cell_width - cell.margin_right,
                };
                nodes.push(Node::Text {
                    id: format!(
                        "pptx-table-{page_number}-{table_index}-text-{}-{}-{}",
                        row_index + 1,
                        column_index + 1,
                        line_index + 1
                    ),
                    x: text_x,
                    y: text_y,
                    runs,
                    anchor,
                    transform,
                    opacity: 1.0,
                    stroke: Stroke::default(),
                    clip_id: Some(clip_id.clone()),
                    meta: SourceMeta {
                        kind: "table-cell-text".into(),
                        outer_shadow: cell.text_outer_shadow.clone(),
                        glow: cell.text_glow.clone(),
                        ..meta.clone()
                    },
                });
                text_y += line_height - font_size;
            }
        }
    }
}
