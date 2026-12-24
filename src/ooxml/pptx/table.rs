//! PowerPoint tables (`<a:tbl>` inside a graphic frame): reading the grid,
//! the cells and their styles, and drawing them.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use super::table_style::{Border, CellStyle, OWN_BORDER, StyleOfTable, TableParts, TableStyles};
use super::text::{LaidOutText, Run, TextFrame, draw_text, lay_out_text};
use super::{
    EMU_PER_POINT, FrameNodes, MAX_PPTX_PARAGRAPH_LINES, Paragraph, PresentationTextStyles, Shape,
    Theme, apply_start, deduplicate, finalize_shape_gradient, fmt, is_true, line_break,
    push_line_break, rectangle_path, rotation_matrix, xml_contains_local_element,
};
use crate::error::{Error, Result};
use crate::ir::{ClipPath, IDENTITY, Matrix, Node, Paint, SourceMeta, Stroke, compose};
use crate::ooxml::{attribute, decode_xml_reference, local_name, parse_i64};

#[derive(Default)]
struct TableFrame {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    rotation: f64,
    name: String,
    is_table: bool,
    parts: TableParts,
    style_id: String,
    column_widths: Vec<f64>,
    rows: Vec<TableRow>,
}

#[derive(Default)]
struct TableRow {
    height: f64,
    cells: Vec<TableCell>,
}

/// The lines of `<a:tcPr>`: the four borders and the two diagonals.
const LINES: [&str; 6] = ["lnL", "lnR", "lnT", "lnB", "lnTlToBr", "lnBlToTr"];

struct TableCell {
    /// Holds the cell's text, fill, insets and anchor, read the way those of
    /// a shape are.
    shape: Shape,
    has_fill: bool,
    /// One stand-in per line, whose stroke is the line.
    lines: [Option<Box<Shape>>; LINES.len()],
    grid_span: usize,
    row_span: usize,
    /// Covered by the cell to its left or above it.
    merged: bool,
}

type TableRender = (FrameNodes, Vec<ClipPath>, Vec<String>);

pub(super) fn parse_pptx_table_frames(
    xml: &[u8],
    page_number: usize,
    theme: &Theme,
    text_styles: &PresentationTextStyles,
    table_styles: &TableStyles,
    max_events: usize,
) -> Result<TableRender> {
    if !xml_contains_local_element(xml, b"tbl") {
        return Ok((Vec::new(), Vec::new(), Vec::new()));
    }
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut stack = Vec::<String>::new();
    let mut frame = None::<TableFrame>;
    let mut row = None::<TableRow>;
    let mut cell = None::<TableCell>;
    let mut paragraph = None::<Paragraph>;
    let mut run = None::<Run>;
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
                        frame = Some(TableFrame::default());
                    }
                    "tr" if frame.as_ref().is_some_and(|frame| frame.is_table) => {
                        row = Some(TableRow {
                            height: points(&start, b"h"),
                            cells: Vec::new(),
                        });
                    }
                    "tc" if row.is_some() => cell = Some(TableCell::read(&start)),
                    "p" if cell.is_some() => paragraph = Some(Paragraph::default()),
                    "br" if paragraph.is_some() && run.is_none() => run = Some(line_break()),
                    "r" | "fld" if paragraph.is_some() => run = Some(Run::default()),
                    "t" if paragraph.is_some() => text_buffer.clear(),
                    _ => apply_table_event(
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
                match name.as_str() {
                    "br" if paragraph.is_some() => {
                        push_line_break(run.as_mut(), paragraph.as_mut());
                    }
                    "p" => {
                        if let Some(cell) = cell.as_mut() {
                            cell.shape.paragraphs.push(Paragraph::default());
                        }
                    }
                    "tc" => {
                        if let Some(row) = row.as_mut() {
                            row.cells.push(TableCell::read(&start));
                        }
                    }
                    _ => apply_table_event(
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
                        run.get_or_insert_with(Run::default)
                            .text
                            .push_str(&text_buffer);
                        text_buffer.clear();
                    }
                    "r" | "fld" | "br" => {
                        if let (Some(paragraph), Some(run)) = (paragraph.as_mut(), run.take()) {
                            paragraph.runs.push(run);
                        }
                    }
                    "p" => {
                        if let Some(mut finished) = paragraph.take() {
                            finished.runs.extend(run.take());
                            if let Some(cell) = cell.as_mut() {
                                cell.shape.paragraphs.push(finished);
                            }
                        }
                    }
                    "tableStyleId" => {}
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
            Event::Text(text) if stack.last().is_some_and(|item| item == "tableStyleId") => {
                if let Some(frame) = frame.as_mut() {
                    frame.style_id = text.decode().unwrap_or_default().trim().to_owned();
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    let mut nodes = Vec::new();
    let mut clips = Vec::new();
    let mut warnings = Vec::new();
    for (index, (ordinal, frame)) in frames.into_iter().enumerate() {
        let mut table = TableRenderer {
            id: format!("pptx-table-{page_number}-{}", index + 1),
            label: if frame.name.is_empty() {
                format!("Table {}", index + 1)
            } else {
                frame.name.clone()
            },
            theme,
            text_styles,
            nodes: Vec::new(),
            clips: Vec::new(),
            warnings: Vec::new(),
        };
        table.render(frame, table_styles);
        nodes.push((ordinal, table.nodes));
        clips.extend(table.clips);
        warnings.extend(table.warnings);
    }
    Ok((nodes, clips, deduplicate(warnings)))
}

/// A length in EMU, in points.
fn points(start: &BytesStart<'_>, name: &[u8]) -> f64 {
    parse_i64(attribute(start, name), 0).max(0) as f64 / EMU_PER_POINT
}

impl TableCell {
    /// DrawingML puts spans and merges on `<a:tc>` itself.
    fn read(start: &BytesStart<'_>) -> Self {
        let span = |name: &[u8]| parse_i64(attribute(start, name), 1).max(1) as usize;
        Self {
            shape: Shape::default(),
            has_fill: false,
            lines: Default::default(),
            grid_span: span(b"gridSpan"),
            row_span: span(b"rowSpan"),
            merged: is_true(attribute(start, b"hMerge")) || is_true(attribute(start, b"vMerge")),
        }
    }

    /// The line `index` of `LINES` as the cell sets it. One without a colour
    /// of its own changes nothing.
    fn line(&self, index: usize) -> Option<Border> {
        let line = self.lines[index].as_ref()?;
        line.has_direct_line_paint.then(|| Border {
            paint: line.stroke.paint.clone(),
            width: line.stroke.width,
            dash: line.stroke.dash_array.clone(),
            rank: OWN_BORDER,
        })
    }

    fn is_vertical(&self) -> bool {
        matches!(
            self.shape.text_vertical.as_str(),
            "vert" | "vert270" | "eaVert" | "mongolianVert" | "wordArtVertRtl"
        )
    }

    fn margins(&self) -> [f64; 4] {
        [
            self.shape.text_margin_left.unwrap_or(7.2),
            self.shape.text_margin_right.unwrap_or(7.2),
            self.shape.text_margin_top.unwrap_or(3.6),
            self.shape.text_margin_bottom.unwrap_or(3.6),
        ]
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_table_event(
    start: &BytesStart<'_>,
    name: &str,
    stack: &[String],
    theme: &Theme,
    frame: Option<&mut TableFrame>,
    cell: Option<&mut TableCell>,
    paragraph: Option<&mut Paragraph>,
    run: Option<&mut Run>,
) {
    if let Some(cell) = cell {
        apply_cell_event(start, name, stack, theme, cell, paragraph, run);
        return;
    }
    let Some(frame) = frame else {
        return;
    };
    let parent = stack.last().map_or("", String::as_str);
    match name {
        "tbl" => frame.is_table = true,
        "cNvPr" if frame.name.is_empty() => {
            frame.name = attribute(start, b"name").unwrap_or_default();
        }
        "xfrm" => frame.rotation = parse_i64(attribute(start, b"rot"), 0) as f64 / 60_000.0,
        "off" if parent == "xfrm" => {
            frame.x = parse_i64(attribute(start, b"x"), 0) as f64 / EMU_PER_POINT;
            frame.y = parse_i64(attribute(start, b"y"), 0) as f64 / EMU_PER_POINT;
        }
        "ext" if parent == "xfrm" => {
            frame.width = points(start, b"cx");
            frame.height = points(start, b"cy");
        }
        "tblPr" => {
            let flag = |name: &[u8]| is_true(attribute(start, name));
            frame.parts = TableParts {
                first_row: flag(b"firstRow"),
                last_row: flag(b"lastRow"),
                first_column: flag(b"firstCol"),
                last_column: flag(b"lastCol"),
                band_rows: flag(b"bandRow"),
                band_columns: flag(b"bandCol"),
            };
        }
        "gridCol" => frame.column_widths.push(points(start, b"w")),
        _ => {}
    }
}

fn apply_cell_event(
    start: &BytesStart<'_>,
    name: &str,
    stack: &[String],
    theme: &Theme,
    cell: &mut TableCell,
    paragraph: Option<&mut Paragraph>,
    run: Option<&mut Run>,
) {
    let parent = stack.last().map_or("", String::as_str);
    // DrawingML gives a cell's insets and anchor as attributes of `a:tcPr`.
    if name == "tcPr" {
        let margin = |name: &[u8]| {
            attribute(start, name)
                .map(|value| parse_i64(Some(value), 0).max(0) as f64 / EMU_PER_POINT)
        };
        let shape = &mut cell.shape;
        shape.text_margin_left = margin(b"marL");
        shape.text_margin_right = margin(b"marR");
        shape.text_margin_top = margin(b"marT");
        shape.text_margin_bottom = margin(b"marB");
        shape.vertical_anchor = attribute(start, b"anchor").unwrap_or_default();
        shape.text_vertical = attribute(start, b"vert").unwrap_or_default();
        return;
    }
    if let Some(line) = LINES
        .iter()
        .position(|line| name == *line || stack.iter().any(|item| item == line))
    {
        let line = cell.lines[line].get_or_insert_with(Box::default);
        if LINES.contains(&name) {
            line.stroke.width =
                parse_i64(attribute(start, b"w"), 12_700).max(0) as f64 / EMU_PER_POINT;
            return;
        }
        line.has_direct_line_paint |=
            LINES.contains(&parent) && matches!(name, "noFill" | "solidFill" | "gradFill");
        // Read like the line of a shape.
        let stack = stack
            .iter()
            .map(|item| {
                if LINES.contains(&item.as_str()) {
                    "ln".to_owned()
                } else {
                    item.clone()
                }
            })
            .collect::<Vec<_>>();
        apply_start(
            start,
            name,
            &stack,
            Some(line),
            None,
            None,
            theme,
            &mut None,
        );
        return;
    }
    // A cell takes its anchor from `a:tcPr`; its `a:bodyPr` is there for the
    // schema and says nothing.
    if name == "bodyPr" {
        return;
    }
    cell.has_fill |= parent == "tcPr"
        && matches!(
            name,
            "noFill" | "solidFill" | "gradFill" | "pattFill" | "blipFill"
        );
    apply_start(
        start,
        name,
        stack,
        Some(&mut cell.shape),
        run,
        paragraph,
        theme,
        &mut None,
    );
}

/// The widths or heights of a grid, for which a broken file may give 0.
fn recover_table_metrics(values: &[f64], total: f64) -> Vec<f64> {
    if values.iter().any(|value| *value > 0.0) {
        return values.to_vec();
    }
    #[allow(clippy::cast_precision_loss)]
    let share = total / values.len().max(1) as f64;
    vec![share; values.len()]
}

struct TableRenderer<'a> {
    id: String,
    label: String,
    theme: &'a Theme,
    text_styles: &'a PresentationTextStyles,
    nodes: Vec<Node>,
    clips: Vec<ClipPath>,
    warnings: Vec<String>,
}

/// A cell that is drawn, with the first and last row and column it covers.
struct PlacedCell {
    rows: (usize, usize),
    columns: (usize, usize),
    cell: TableCell,
    style: CellStyle,
    text: Option<LaidOutText>,
}

impl TableRenderer<'_> {
    fn render(&mut self, frame: TableFrame, table_styles: &TableStyles) {
        if frame.column_widths.is_empty() || frame.rows.is_empty() {
            self.warnings.push(format!(
                "PPTX table {} has no grid columns or rows",
                frame.name
            ));
            return;
        }
        let style = table_styles.get(&frame.style_id);
        if style.is_none() && !frame.style_id.is_empty() {
            self.warnings.push(format!(
                "PPTX table {} names a table style that is not in the file; it is drawn without one",
                self.label
            ));
        }
        let (row_count, column_count) = (frame.rows.len(), frame.column_widths.len());
        let columns = positions(
            frame.x,
            &recover_table_metrics(&frame.column_widths, frame.width),
        );
        let mut heights = recover_table_metrics(
            &frame.rows.iter().map(|row| row.height).collect::<Vec<_>>(),
            frame.height,
        );
        let transform = rotation_matrix(
            frame.rotation,
            f64::midpoint(frame.x, columns[column_count]),
            frame.y + heights.iter().sum::<f64>() / 2.0,
        );
        let mut cells = self.place_cells(frame.rows, column_count, style.as_ref(), frame.parts);
        for placed in &mut cells {
            self.measure(placed, &columns, &mut heights);
        }
        let rows = positions(frame.y, &heights);
        for placed in &cells {
            self.draw_fill(placed, &rows, &columns, transform);
        }
        self.draw_borders(
            &cells,
            (row_count, column_count),
            &rows,
            &columns,
            transform,
        );
        for placed in cells {
            self.draw_cell_text(placed, &rows, &columns, transform);
        }
    }

    fn place_cells(
        &mut self,
        rows: Vec<TableRow>,
        column_count: usize,
        style: Option<&StyleOfTable>,
        parts: TableParts,
    ) -> Vec<PlacedCell> {
        let row_count = rows.len();
        let mut placed = Vec::new();
        for (row, cells) in rows.into_iter().enumerate() {
            for (column, mut cell) in cells.cells.into_iter().enumerate() {
                if column >= column_count {
                    self.warnings.push(format!(
                        "PPTX table {} row {} has more cells than grid columns",
                        self.label,
                        row + 1
                    ));
                    break;
                }
                if cell.merged {
                    continue;
                }
                let rows = (row, (row + cell.row_span).min(row_count) - 1);
                let columns = (column, (column + cell.grid_span).min(column_count) - 1);
                let style = style.map_or_else(CellStyle::default, |style| {
                    style.cell(rows, columns, (row_count, column_count), parts, self.theme)
                });
                cell.shape.cell_text = Some(style.text.clone());
                placed.push(PlacedCell {
                    rows,
                    columns,
                    cell,
                    style,
                    text: None,
                });
            }
        }
        placed
    }

    /// Lays out the text of a cell and makes its row as high as it needs:
    /// `<a:tr h="...">` is a minimum. Vertical text is laid out later, in the
    /// height the others give the row.
    fn measure(&self, placed: &mut PlacedCell, columns: &[f64], heights: &mut [f64]) {
        if placed.cell.is_vertical() {
            return;
        }
        let [left, right, top, bottom] = placed.cell.margins();
        let width = columns[placed.columns.1 + 1] - columns[placed.columns.0] - left - right;
        let text = lay_out_text(
            &placed.cell.shape,
            self.theme,
            self.text_styles,
            width.max(4.0),
        );
        // Well past any real slide, so a malformed cell cannot stretch a
        // table without bound.
        let needed = (text.height + top + bottom).min(10_000.0);
        placed.text = Some(text);
        // A cell over several rows makes the last of them higher.
        let (first, last) = placed.rows;
        let others = heights[first..last].iter().sum::<f64>();
        heights[last] = heights[last].max(needed - others);
    }

    fn meta(&self, placed: &PlacedCell, kind: &str) -> SourceMeta {
        SourceMeta {
            kind: kind.into(),
            source_id: format!(
                "{}!R{}C{}",
                self.label,
                placed.rows.0 + 1,
                placed.columns.0 + 1
            ),
            semantic_role: "table-cell".into(),
            ..SourceMeta::default()
        }
    }

    fn draw_fill(&mut self, placed: &PlacedCell, rows: &[f64], columns: &[f64], transform: Matrix) {
        let fill = if placed.cell.has_fill {
            let mut shape = placed.cell.shape.clone();
            finalize_shape_gradient(&mut shape);
            shape.fill
        } else {
            placed.style.fill.clone().unwrap_or(Paint::None)
        };
        let node = Node::Path {
            id: format!(
                "{}-cell-{}-{}",
                self.id,
                placed.rows.0 + 1,
                placed.columns.0 + 1
            ),
            d: cell_path(placed, rows, columns),
            fill_rule: "nonzero".into(),
            fill,
            stroke: Stroke::default(),
            transform,
            clip_id: None,
            meta: self.meta(placed, "table-cell"),
        };
        self.nodes.push(node);
    }

    /// Draws the borders over the fills. Two cells share an edge: a border
    /// that one of them sets itself wins over the style's, and among those
    /// of the style the one of the stronger part does.
    fn draw_borders(
        &mut self,
        cells: &[PlacedCell],
        size: (usize, usize),
        rows: &[f64],
        columns: &[f64],
        transform: Matrix,
    ) {
        let mut vertical = vec![None::<Border>; size.0 * (size.1 + 1)];
        let mut horizontal = vec![None::<Border>; (size.0 + 1) * size.1];
        let claim = |slot: &mut Option<Border>, border: &Border| {
            if slot
                .as_ref()
                .is_none_or(|current| current.rank <= border.rank)
            {
                *slot = Some(border.clone());
            }
        };
        let mut diagonals = Vec::new();
        for placed in cells {
            let side = |index: usize| {
                placed
                    .cell
                    .line(index)
                    .or_else(|| placed.style.borders[index].clone())
            };
            for (index, edge) in [placed.columns.0, placed.columns.1 + 1]
                .into_iter()
                .enumerate()
            {
                if let Some(border) = side(index) {
                    for row in placed.rows.0..=placed.rows.1 {
                        claim(&mut vertical[row * (size.1 + 1) + edge], &border);
                    }
                }
            }
            for (index, edge) in [placed.rows.0, placed.rows.1 + 1].into_iter().enumerate() {
                if let Some(border) = side(index + 2) {
                    for column in placed.columns.0..=placed.columns.1 {
                        claim(&mut horizontal[edge * size.1 + column], &border);
                    }
                }
            }
            let (left, right) = (columns[placed.columns.0], columns[placed.columns.1 + 1]);
            let (top, bottom) = (rows[placed.rows.0], rows[placed.rows.1 + 1]);
            for (index, (from, to)) in [(4, (top, bottom)), (5, (bottom, top))] {
                if let Some(border) = placed.cell.line(index) {
                    diagonals.push((border, (left, from), (right, to)));
                }
            }
        }
        let mut lines = Vec::new();
        for edge in 0..=size.0 {
            let row = &horizontal[edge * size.1..(edge + 1) * size.1];
            for (border, first, last) in joined(row.iter()) {
                let y = rows[edge];
                lines.push((border, (columns[first], y), (columns[last + 1], y)));
            }
        }
        for edge in 0..=size.1 {
            let column = (0..size.0).map(|row| &vertical[row * (size.1 + 1) + edge]);
            for (border, first, last) in joined(column) {
                let x = columns[edge];
                lines.push((border, (x, rows[first]), (x, rows[last + 1])));
            }
        }
        for (index, (border, from, to)) in lines.into_iter().chain(diagonals).enumerate() {
            if border.paint == Paint::None || border.width <= 0.0 {
                continue;
            }
            self.nodes.push(Node::Path {
                id: format!("{}-border-{}", self.id, index + 1),
                d: format!(
                    "M {} {} L {} {}",
                    fmt(from.0),
                    fmt(from.1),
                    fmt(to.0),
                    fmt(to.1)
                ),
                fill_rule: "nonzero".into(),
                fill: Paint::None,
                stroke: Stroke {
                    paint: border.paint,
                    width: border.width,
                    dash_array: border.dash,
                    miter_limit: 10.0,
                    ..Stroke::default()
                },
                transform,
                clip_id: None,
                meta: SourceMeta {
                    kind: "table-border".into(),
                    source_id: self.label.clone(),
                    ..SourceMeta::default()
                },
            });
        }
    }

    fn draw_cell_text(
        &mut self,
        mut placed: PlacedCell,
        rows: &[f64],
        columns: &[f64],
        transform: Matrix,
    ) {
        let (x, y) = (columns[placed.columns.0], rows[placed.rows.0]);
        let width = columns[placed.columns.1 + 1] - x;
        let height = rows[placed.rows.1 + 1] - y;
        let [left, right, top, bottom] = placed.cell.margins();
        let mut inner = [
            x + left,
            y + top,
            width - left - right,
            height - top - bottom,
        ];
        let vertical = placed.cell.is_vertical();
        let mut text_transform = transform;
        let text = match placed.text.take() {
            Some(text) => text,
            // Vertical text is laid out in the box turned on its side.
            None => {
                let center = (inner[0] + inner[2] / 2.0, inner[1] + inner[3] / 2.0);
                inner = [
                    center.0 - inner[3] / 2.0,
                    center.1 - inner[2] / 2.0,
                    inner[3],
                    inner[2],
                ];
                let turn = if placed.cell.shape.text_vertical == "vert270" {
                    -90.0
                } else {
                    90.0
                };
                text_transform = compose(
                    if transform == IDENTITY {
                        IDENTITY
                    } else {
                        transform
                    },
                    rotation_matrix(turn, center.0, center.1),
                );
                lay_out_text(
                    &placed.cell.shape,
                    self.theme,
                    self.text_styles,
                    inner[2].max(4.0),
                )
            }
        };
        let (row, column) = (placed.rows.0 + 1, placed.columns.0 + 1);
        if text.truncated {
            self.warnings.push(format!(
                "PPTX table {} has a cell paragraph that wraps to more than {MAX_PPTX_PARAGRAPH_LINES} lines; the rest is omitted",
                self.label
            ));
        }
        let clip_id = format!("{}-clip-{row}-{column}", self.id);
        self.clips.push(ClipPath {
            id: clip_id.clone(),
            d: cell_path(&placed, rows, columns),
            transform,
            fill_rule: "nonzero".into(),
            parent_id: None,
            additional_paths: Vec::new(),
        });
        let room = inner[3] - text.height;
        let frame = TextFrame {
            id: format!("{}-{row}-{column}", self.id),
            left: inner[0],
            top: inner[1]
                + match placed.cell.shape.vertical_anchor.as_str() {
                    "ctr" => room / 2.0,
                    "b" => room,
                    _ => 0.0,
                },
            transform: text_transform,
            clip_id: Some(clip_id),
            kind: "table-cell-text",
            upright: vertical && placed.cell.shape.text_vertical == "eaVert",
            columns: None,
        };
        let meta = SourceMeta {
            outer_shadow: placed.cell.shape.text_outer_shadow.clone(),
            glow: placed.cell.shape.text_glow.clone(),
            ..self.meta(&placed, "table-cell-text")
        };
        draw_text(text, &frame, &meta, &mut self.nodes);
    }
}

/// The edges of a grid that starts at `origin`.
fn positions(origin: f64, sizes: &[f64]) -> Vec<f64> {
    let mut positions = Vec::with_capacity(sizes.len() + 1);
    let mut position = origin;
    positions.push(position);
    for size in sizes {
        position += size;
        positions.push(position);
    }
    positions
}

fn cell_path(placed: &PlacedCell, rows: &[f64], columns: &[f64]) -> String {
    let (x, y) = (columns[placed.columns.0], rows[placed.rows.0]);
    rectangle_path(
        x,
        y,
        columns[placed.columns.1 + 1] - x,
        rows[placed.rows.1 + 1] - y,
    )
}

/// Neighbouring edges with the same border as one line: the border and the
/// first and last edge it covers.
fn joined<'a>(edges: impl Iterator<Item = &'a Option<Border>>) -> Vec<(Border, usize, usize)> {
    let mut lines = Vec::<(Border, usize, usize)>::new();
    for (index, border) in edges.enumerate() {
        let Some(border) = border else {
            continue;
        };
        match lines.last_mut() {
            Some((last, _, end))
                if *end + 1 == index
                    && last.paint == border.paint
                    && last.width.to_bits() == border.width.to_bits()
                    && last.dash == border.dash =>
            {
                *end = index;
            }
            _ => lines.push((border.clone(), index, index)),
        }
    }
    lines
}
