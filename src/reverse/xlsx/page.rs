//! A page that is not a worksheet this converter drew, rebuilt as a sheet.
//!
//! The page's own edges become the column and row grid: the sides of plain
//! rectangles, straight horizontal and vertical rules, and the box each line
//! of text needs. Then
//! - rectangles under everything else become cell fills and borders,
//! - rules become cell borders,
//! - each line of text becomes the value of the cell, or merged cells, it
//!   sits in, with its font and alignment,
//! - and whatever is left — shapes, curves, images, text drawn over shapes —
//!   becomes a drawing anchored to the cells it covers.
//!
//! Cells always sit under drawings, so anything the page paints after a
//! drawing that overlaps it stays a drawing too. Columns and rows are whole
//! pixels, as Excel draws them, so edges move by at most half a pixel.

use std::collections::{BTreeMap, BTreeSet};

use super::super::drawingml::{self, Placement};
use super::super::scene::{
    Anchor, Bounds, ImageGeometry, Item, Paint, Point, Rgba, Scene, Segment, Shape, ShapeKind,
    Stroke, TextBlock, TextLine,
};
use super::{BorderSide, Cell, CellStyle, CellValue, Font, parse_display_number};
use crate::ooxml::font_metrics::{line_of, reach_of};
use crate::ooxml::xlsx::TextGaps;

/// Excel lays columns and rows out in whole pixels at 96 dpi. These are the
/// points one takes on paper, in a workbook whose normal font is Calibri at 11
/// points: a column is printed wider than it is shown, and a row lower.
const COLUMN_PIXEL: f64 = 47.0 / 7.0 * 0.12;
const ROW_PIXEL: f64 = 0.72;
/// The space between a side of a text box and its text.
const BOX_PADDING: f64 = 3.0;
/// Half the height of the row band a line of text gets, as a share of its
/// font size: tall enough for ascenders, short enough that lines set 1.15
/// apart do not overlap.
const HALF_BAND: f64 = 0.56;
/// The tallest row Excel keeps, 409 points, in whole pixels with room to
/// spare.
const MAX_ROW_PIXELS: i64 = 544;
/// The widest column Excel keeps, 255 characters of 7 pixels.
const MAX_COLUMN_PIXELS: i64 = 1_785;
const MAX_COLUMNS: usize = 2_000;
const MAX_ROWS: usize = 5_000;
const MAX_STYLED_CELLS: usize = 100_000;
/// The widest stroke that is still a cell border: Excel's thick border.
const MAX_BORDER_WIDTH: f64 = 3.0;

/// What the page becomes.
pub(super) struct PageSheet {
    pub cells: BTreeMap<(u32, u32), Cell>,
    pub merges: BTreeSet<(u32, u32, u32, u32)>,
    pub drawings: Vec<Drawing>,
    /// The column and row edges, in points from the top left.
    pub columns: Vec<f64>,
    pub rows: Vec<f64>,
    pub counts: Counts,
}

#[derive(Default)]
pub(super) struct Counts {
    pub cells: usize,
    pub text_boxes: usize,
    pub shapes: usize,
    pub connectors: usize,
    pub images: usize,
    pub pictures: usize,
    pub mixed_runs: usize,
}

/// A drawing object over the cells, in sheet points.
pub(super) struct Drawing {
    pub bounds: Bounds,
    pub kind: DrawingKind,
}

pub(super) enum DrawingKind {
    /// An `xdr:sp`: its `xdr:spPr` and optional `xdr:txBody`.
    Shape {
        name: String,
        text_box: bool,
        body: String,
    },
    Image {
        data: Vec<u8>,
        extension: &'static str,
        /// What goes inside `a:blip`, such as an opacity.
        blip: String,
        /// The `a:srcRect`, if the image is cropped.
        crop: String,
        /// `a:xfrm`, the geometry, outline and shadow.
        properties: String,
    },
    /// An element kept as a picture: its SVG, with a PNG made at write
    /// time unless one is given.
    Picture {
        svg: Vec<u8>,
        png: Option<Vec<u8>>,
        reason: Option<&'static str>,
    },
}

/// Points to whole pixels.
fn pixels(points: f64, pixel: f64) -> i64 {
    (points / pixel).round() as i64
}

#[derive(Clone)]
struct FillPart {
    bounds: Bounds,
    color: Option<Rgba>,
    border: Option<BorderSide>,
}

#[derive(Clone)]
struct RulePart {
    horizontal: bool,
    /// The rule's y when horizontal, else its x.
    at: f64,
    from: f64,
    to: f64,
    side: BorderSide,
}

struct TextPart<'a> {
    line: &'a TextLine,
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
    rotation: f64,
    name: Option<String>,
}

enum Part<'a> {
    Fill(FillPart),
    Rule(RulePart),
    Text(TextPart<'a>),
    Drawing(&'a Item),
    TextBox(TextPart<'a>),
}

fn overlaps(a: &Bounds, b: &Bounds) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

fn opaque(paint: &Paint) -> Option<Rgba> {
    match paint {
        Paint::Solid(color) if color.a >= 0.999 => Some(*color),
        _ => None,
    }
}

fn border_side(stroke: &Stroke) -> Option<BorderSide> {
    let color = opaque(&stroke.paint)?;
    if !stroke.dash.is_empty()
        || stroke.arrow_start
        || stroke.arrow_end
        || stroke.width > MAX_BORDER_WIDTH
        || stroke.width <= 0.0
    {
        return None;
    }
    Some(BorderSide {
        style: if stroke.width <= 1.0 {
            "thin"
        } else if stroke.width <= 1.9 {
            "medium"
        } else {
            "thick"
        },
        color: color.hex(),
    })
}

/// A plain rectangle that cells can stand for: opaque or no fill, a solid
/// thin outline or none, no shadow.
fn fill_part(shape: &Shape) -> Option<FillPart> {
    // Thinner than a pixel, a rectangle would fall between two grid lines.
    if shape.kind != ShapeKind::Rect
        || shape.shadow.is_some()
        || shape.bounds.width() < COLUMN_PIXEL
        || shape.bounds.height() < ROW_PIXEL
    {
        return None;
    }
    let color = match &shape.fill {
        None => None,
        Some(paint) => Some(opaque(paint)?),
    };
    let border = match &shape.stroke {
        None => None,
        Some(stroke) => Some(border_side(stroke)?),
    };
    if color.is_none() && border.is_none() {
        return None;
    }
    Some(FillPart {
        bounds: shape.bounds,
        color,
        border,
    })
}

/// Straight horizontal and vertical strokes with nothing filled: the rules
/// of a table, drawn one by one or as one path.
fn rule_parts(shape: &Shape) -> Option<Vec<RulePart>> {
    if !matches!(shape.kind, ShapeKind::Line | ShapeKind::Path)
        || shape.fill.is_some()
        || shape.shadow.is_some()
    {
        return None;
    }
    let side = border_side(shape.stroke.as_ref()?)?;
    let mut rules = Vec::new();
    let mut current: Option<Point> = None;
    for segment in &shape.segments {
        match segment {
            Segment::Move(point) => current = Some(*point),
            Segment::Line(point) => {
                let start = current?;
                if (start.y - point.y).abs() < 0.01 && (start.x - point.x).abs() >= 0.01 {
                    rules.push(RulePart {
                        horizontal: true,
                        at: start.y,
                        from: start.x.min(point.x),
                        to: start.x.max(point.x),
                        side: side.clone(),
                    });
                } else if (start.x - point.x).abs() < 0.01 && (start.y - point.y).abs() >= 0.01 {
                    rules.push(RulePart {
                        horizontal: false,
                        at: start.x,
                        from: start.y.min(point.y),
                        to: start.y.max(point.y),
                        side: side.clone(),
                    });
                } else {
                    return None;
                }
                current = Some(*point);
            }
            Segment::Cubic(..) | Segment::Close => return None,
        }
    }
    (!rules.is_empty()).then_some(rules)
}

/// The box a line of text needs as a cell: its padding either side, and a
/// band whose middle puts the baseline where the page has it.
fn text_part<'a>(line: &'a TextLine, block: &TextBlock) -> TextPart<'a> {
    let size = line.max_size().max(1.0);
    let width = line.estimated_width() * 1.1 + 2.0;
    let x = line.origin.x;
    let gaps = TextGaps::on_paper(1.0);
    let gap = gaps.across;
    let (left, right) = match line.anchor {
        Anchor::Start => (x - gap.0, x + width + gap.2),
        Anchor::Middle => {
            let half = width / 2.0 + gap.0;
            (x - gap.1 - half, x - gap.1 + half)
        }
        Anchor::End => (x - width - gap.0, x + gap.2),
    };
    let (above, below) = reach_of(&line.runs[0].family);
    let down = gaps.down.map_or(0.0, |(_, middle, _)| middle);
    let middle = line.origin.y - (above - below) / 2.0 * size - down;
    TextPart {
        line,
        left,
        right,
        top: middle - HALF_BAND * size,
        bottom: middle + HALF_BAND * size,
        rotation: block.rotation,
        name: block.id.clone(),
    }
}

impl TextPart<'_> {
    fn bounds(&self) -> Bounds {
        Bounds {
            x0: self.left,
            y0: self.top,
            x1: self.right,
            y1: self.bottom,
        }
    }

    /// Whether every run looks the same, so one cell style can hold it.
    fn one_style(&self) -> bool {
        let first = &self.line.runs[0];
        self.line.runs.iter().all(|run| {
            run.family == first.family
                && (run.size - first.size).abs() < 0.01
                && run.bold == first.bold
                && run.italic == first.italic
                && run.underline == first.underline
                && run.strike == first.strike
                && run.color == first.color
                && run.shift == super::super::scene::Shift::Baseline
        })
    }
}

/// The sheet for `scene`, or why it cannot be one.
pub(super) fn page_sheet(scene: &Scene) -> Result<PageSheet, &'static str> {
    let width = scene.width;
    let height = scene.height;
    let items = scene.flatten();
    let mut parts = Vec::<Part<'_>>::new();
    let mut drawn = Vec::<Bounds>::new();
    let under_drawing =
        |bounds: &Bounds, drawn: &[Bounds]| drawn.iter().any(|other| overlaps(bounds, other));
    for (index, item) in items.iter().enumerate() {
        match item {
            Item::Shape(shape) => {
                if index == 0
                    && let Some(color) = super::super::pptx::page_background(shape, width, height)
                    && color.hex() == "FFFFFF"
                {
                    continue;
                }
                if !under_drawing(&shape.bounds, &drawn) {
                    if let Some(fill) = fill_part(shape) {
                        parts.push(Part::Fill(fill));
                        continue;
                    }
                    if let Some(rules) = rule_parts(shape) {
                        parts.extend(rules.into_iter().map(Part::Rule));
                        continue;
                    }
                }
                drawn.push(shape.bounds);
                parts.push(Part::Drawing(item));
            }
            Item::Text(block) => {
                for line in &block.lines {
                    if line.runs.is_empty() {
                        continue;
                    }
                    let part = text_part(line, block);
                    let inside = part.left >= 0.0
                        && part.top >= 0.0
                        && part.right <= width
                        && part.bottom <= height;
                    if block.rotation.abs() > 0.01
                        || !inside
                        || !part.one_style()
                        || under_drawing(&part.bounds(), &drawn)
                    {
                        parts.push(Part::TextBox(part));
                    } else {
                        parts.push(Part::Text(part));
                    }
                }
            }
            Item::Image(_) | Item::Picture(_) => {
                drawn.push(item.bounds());
                parts.push(Part::Drawing(item));
            }
            Item::Group(_) => {}
        }
    }

    // The grid, in whole pixels.
    let clamp_x = |value: f64| pixels(value.clamp(0.0, width), COLUMN_PIXEL);
    let clamp_y = |value: f64| pixels(value.clamp(0.0, height), ROW_PIXEL);
    let mut xs = BTreeSet::from([0, clamp_x(width)]);
    let mut ys = BTreeSet::from([0, clamp_y(height)]);
    // A cell centres its text, so a line's two edges are snapped as a pair
    // that keeps its middle within a quarter pixel.
    let paired = |first: f64, second: f64, limit: f64, pixel: f64| {
        let limit = pixels(limit, pixel);
        let start = pixels(first, pixel).clamp(0, limit);
        let end = (pixels(first + second, pixel) - start).clamp(start + 1, limit.max(start + 1));
        (start as f64 * pixel, end as f64 * pixel)
    };
    for part in &mut parts {
        if let Part::Text(text) = part {
            if text.line.anchor == Anchor::Middle {
                (text.left, text.right) = paired(text.left, text.right, width, COLUMN_PIXEL);
            }
            (text.top, text.bottom) = paired(text.top, text.bottom, height, ROW_PIXEL);
        }
    }
    for part in &parts {
        match part {
            Part::Fill(fill) => {
                xs.extend([clamp_x(fill.bounds.x0), clamp_x(fill.bounds.x1)]);
                ys.extend([clamp_y(fill.bounds.y0), clamp_y(fill.bounds.y1)]);
            }
            Part::Rule(rule) if rule.horizontal => {
                ys.insert(clamp_y(rule.at));
                xs.extend([clamp_x(rule.from), clamp_x(rule.to)]);
            }
            Part::Rule(rule) => {
                xs.insert(clamp_x(rule.at));
                ys.extend([clamp_y(rule.from), clamp_y(rule.to)]);
            }
            Part::Text(text) => {
                xs.extend([clamp_x(text.left), clamp_x(text.right)]);
                ys.extend([clamp_y(text.top), clamp_y(text.bottom)]);
            }
            Part::Drawing(_) | Part::TextBox(_) => {}
        }
    }
    // Excel holds a row to 409 points and a column to 255 characters, and
    // clamps anything larger, which shortened the page: a longer stretch of
    // the page is split into rows or columns Excel keeps.
    let xs = split_long(xs.into_iter().collect(), MAX_COLUMN_PIXELS);
    let ys = split_long(ys.into_iter().collect(), MAX_ROW_PIXELS);
    if xs.len() - 1 > MAX_COLUMNS || ys.len() - 1 > MAX_ROWS {
        return Err("page with more edges than a sheet grid should hold");
    }
    // The 1-based first and last column (or row) between two edges.
    let span = |edges: &[i64], from: i64, to: i64| -> Option<(u32, u32)> {
        let start = edges.binary_search(&from).ok()?;
        let end = edges.binary_search(&to).ok()?;
        (end > start).then_some((start as u32 + 1, end as u32))
    };
    let edge = |edges: &[i64], at: i64| edges.binary_search(&at).ok().map(|index| index as u32);

    let mut styles = BTreeMap::<(u32, u32), CellStyle>::new();
    let mut styled = 0usize;
    for part in &parts {
        match part {
            Part::Fill(fill) => {
                let (x0, x1) = (clamp_x(fill.bounds.x0), clamp_x(fill.bounds.x1));
                let (y0, y1) = (clamp_y(fill.bounds.y0), clamp_y(fill.bounds.y1));
                let (Some(columns), Some(rows)) = (span(&xs, x0, x1), span(&ys, y0, y1)) else {
                    continue;
                };
                if let Some(color) = fill.color {
                    styled += ((columns.1 - columns.0 + 1) * (rows.1 - rows.0 + 1)) as usize;
                    if styled > MAX_STYLED_CELLS {
                        return Err("page with more edges than a sheet grid should hold");
                    }
                    for row in rows.0..=rows.1 {
                        for column in columns.0..=columns.1 {
                            styles.entry((row, column)).or_default().fill = Some(color.hex());
                        }
                    }
                }
                if let Some(border) = &fill.border {
                    let (top, bottom) = (edge(&ys, y0), edge(&ys, y1));
                    let (left, right) = (edge(&xs, x0), edge(&xs, x1));
                    for at in [top, bottom].into_iter().flatten() {
                        horizontal_border(&mut styles, at, columns, border);
                    }
                    for at in [left, right].into_iter().flatten() {
                        vertical_border(&mut styles, at, rows, border);
                    }
                }
            }
            Part::Rule(rule) if rule.horizontal => {
                if let (Some(at), Some(columns)) = (
                    edge(&ys, clamp_y(rule.at)),
                    span(&xs, clamp_x(rule.from), clamp_x(rule.to)),
                ) {
                    horizontal_border(&mut styles, at, columns, &rule.side);
                }
            }
            Part::Rule(rule) => {
                if let (Some(at), Some(rows)) = (
                    edge(&xs, clamp_x(rule.at)),
                    span(&ys, clamp_y(rule.from), clamp_y(rule.to)),
                ) {
                    vertical_border(&mut styles, at, rows, &rule.side);
                }
            }
            _ => {}
        }
    }

    // Text into cells, in paint order. A line whose cells are taken, or
    // that would merge cells across fills or borders, becomes a text box.
    let mut taken = BTreeSet::<(u32, u32)>::new();
    let mut cells = BTreeMap::<(u32, u32), Cell>::new();
    let mut merges = BTreeSet::new();
    let mut counts = Counts::default();
    let mut boxed = BTreeSet::<usize>::new();
    for (index, part) in parts.iter().enumerate() {
        let Part::Text(text) = part else {
            continue;
        };
        let placed = span(&xs, clamp_x(text.left), clamp_x(text.right))
            .zip(span(&ys, clamp_y(text.top), clamp_y(text.bottom)))
            .filter(|(columns, rows)| {
                let range = || {
                    (rows.0..=rows.1).flat_map(move |row| {
                        (columns.0..=columns.1).map(move |column| (row, column))
                    })
                };
                if range().any(|address| taken.contains(&address)) {
                    return false;
                }
                if columns.0 == columns.1 && rows.0 == rows.1 {
                    return true;
                }
                let first = styles
                    .get(&(rows.0, columns.0))
                    .and_then(|style| style.fill.clone());
                range().all(|address| {
                    let style = styles.get(&address);
                    style.and_then(|style| style.fill.clone()) == first
                        && style.is_none_or(|style| style.borders.iter().all(Option::is_none))
                })
            });
        let Some((columns, rows)) = placed else {
            boxed.insert(index);
            continue;
        };
        for row in rows.0..=rows.1 {
            for column in columns.0..=columns.1 {
                taken.insert((row, column));
            }
        }
        if columns.0 != columns.1 || rows.0 != rows.1 {
            merges.insert((rows.0, columns.0, rows.1, columns.1));
        }
        let run = &text.line.runs[0];
        let content = text
            .line
            .runs
            .iter()
            .map(|run| run.text.as_str())
            .collect::<String>();
        let style = styles.entry((rows.0, columns.0)).or_default();
        style.font = Some(Font {
            family: run.family.clone(),
            size: (run.size * 100.0).round() / 100.0,
            bold: run.bold,
            italic: run.italic,
            underline: run.underline,
            strike: run.strike,
            color: run.color.hex(),
        });
        style.horizontal = Some(match text.line.anchor {
            Anchor::Start => "left",
            Anchor::Middle => "center",
            Anchor::End => "right",
        });
        let value = match parse_display_number(&content) {
            Some((number, format)) => {
                style.number_format = format;
                CellValue::Number(number)
            }
            None => CellValue::Text(content),
        };
        cells.insert(
            (rows.0, columns.0),
            Cell {
                value: Some(value),
                style: CellStyle::default(),
            },
        );
        counts.cells += 1;
    }
    for (address, style) in styles {
        cells.entry(address).or_default().style = style;
    }
    // A styled cell centres its text in its row, where the page's line
    // was measured from.
    for cell in cells.values_mut() {
        if cell.style != CellStyle::default() {
            cell.style.vertical = Some("center");
        }
    }

    // Drawings, in paint order.
    let placement = Placement {
        scale: 1.0,
        offset_x: 0.0,
        offset_y: 0.0,
    };
    let mut drawings = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        match part {
            Part::Drawing(item) => {
                if let Some(drawing) = drawing(item, &placement, &mut counts) {
                    drawings.push(drawing);
                }
            }
            Part::TextBox(text) => drawings.push(text_box(text, &placement, &mut counts)),
            Part::Text(text) if boxed.contains(&index) => {
                drawings.push(text_box(text, &placement, &mut counts));
            }
            _ => {}
        }
    }

    // The last edges are those of the page.
    let edges = |pixels: &[i64], pixel: f64, last: f64| {
        let inner = pixels[..pixels.len() - 1].iter();
        inner
            .map(|value| *value as f64 * pixel)
            .chain([last])
            .collect::<Vec<_>>()
    };
    Ok(PageSheet {
        cells,
        merges,
        drawings,
        columns: edges(&xs, COLUMN_PIXEL, width),
        rows: edges(&ys, ROW_PIXEL, height),
        counts,
    })
}

/// Borders sit on the cell before an edge, or on the first cell for the
/// grid's own top and left. Sides are left, right, top, bottom.
/// Grid edges with every gap wider than `limit` pixels split evenly.
fn split_long(edges: Vec<i64>, limit: i64) -> Vec<i64> {
    let mut split = Vec::with_capacity(edges.len());
    for pair in edges.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        split.push(start);
        let parts = (end - start + limit - 1) / limit;
        for part in 1..parts {
            split.push(start + (end - start) * part / parts);
        }
    }
    split.extend(edges.last());
    split
}

fn horizontal_border(
    styles: &mut BTreeMap<(u32, u32), CellStyle>,
    at: u32,
    columns: (u32, u32),
    border: &BorderSide,
) {
    for column in columns.0..=columns.1 {
        let (row, side) = if at == 0 { (1, 2) } else { (at, 3) };
        styles.entry((row, column)).or_default().borders[side] = Some(border.clone());
    }
}

fn vertical_border(
    styles: &mut BTreeMap<(u32, u32), CellStyle>,
    at: u32,
    rows: (u32, u32),
    border: &BorderSide,
) {
    for row in rows.0..=rows.1 {
        let (column, side) = if at == 0 { (1, 0) } else { (at, 1) };
        styles.entry((row, column)).or_default().borders[side] = Some(border.clone());
    }
}

fn frame(placement: &Placement, bounds: &Bounds, extra: &str) -> String {
    let (x, y, cx, cy) = placement.rect(bounds);
    format!(r#"<a:xfrm{extra}><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>"#)
}

fn drawing(item: &Item, placement: &Placement, counts: &mut Counts) -> Option<Drawing> {
    match item {
        Item::Shape(shape) => {
            let name = shape
                .id
                .clone()
                .unwrap_or_else(|| format!("Shape {}", counts.shapes + counts.connectors + 1));
            let (_, _, cx, cy) = placement.rect(&shape.bounds);
            let straight = match shape.segments.as_slice() {
                [Segment::Move(start), Segment::Line(end)] => Some((*start, *end)),
                _ => None,
            };
            let (flips, geometry) = match (shape.kind, straight) {
                (ShapeKind::Line, Some((start, end))) | (ShapeKind::Path, Some((start, end)))
                    if shape.fill.is_none() =>
                {
                    counts.connectors += 1;
                    let mut flips = String::new();
                    if end.x < start.x {
                        flips.push_str(r#" flipH="1""#);
                    }
                    if end.y < start.y {
                        flips.push_str(r#" flipV="1""#);
                    }
                    (
                        flips,
                        r#"<a:prstGeom prst="line"><a:avLst/></a:prstGeom>"#.to_owned(),
                    )
                }
                (kind, _) => {
                    counts.shapes += 1;
                    let geometry = match kind {
                        ShapeKind::Rect => {
                            drawingml::preset_geometry(ImageGeometry::Rect, cx, cy, placement)
                        }
                        ShapeKind::Ellipse => {
                            drawingml::preset_geometry(ImageGeometry::Ellipse, cx, cy, placement)
                        }
                        ShapeKind::RoundRect(radius) => drawingml::preset_geometry(
                            ImageGeometry::RoundRect(radius),
                            cx,
                            cy,
                            placement,
                        ),
                        ShapeKind::Line | ShapeKind::Path => drawingml::custom_geometry(
                            &shape.segments,
                            &shape.bounds,
                            placement,
                            shape.fill.is_some(),
                        ),
                    };
                    (String::new(), geometry)
                }
            };
            let body = format!(
                "<xdr:spPr>{}{geometry}{}{}{}</xdr:spPr>",
                frame(placement, &shape.bounds, &flips),
                drawingml::fill(shape.fill.as_ref()),
                drawingml::line(shape.stroke.as_ref(), placement),
                drawingml::shadow(shape.shadow.as_ref(), placement),
            );
            Some(Drawing {
                bounds: shape.bounds,
                kind: DrawingKind::Shape {
                    name,
                    text_box: false,
                    body,
                },
            })
        }
        Item::Image(image) => {
            counts.images += 1;
            let bounds = Bounds {
                x0: image.center.x - image.width / 2.0,
                y0: image.center.y - image.height / 2.0,
                x1: image.center.x + image.width / 2.0,
                y1: image.center.y + image.height / 2.0,
            };
            let (_, _, cx, cy) = placement.rect(&bounds);
            let rotation = if image.rotation.abs() > 0.01 {
                format!(r#" rot="{}""#, drawingml::angle(image.rotation))
            } else {
                String::new()
            };
            let blip = if image.opacity < 0.999 {
                format!(
                    r#"<a:alphaModFix amt="{}"/>"#,
                    (image.opacity * 100_000.0).round() as i64
                )
            } else {
                String::new()
            };
            let properties = format!(
                "{}{}{}{}",
                frame(placement, &bounds, &rotation),
                drawingml::preset_geometry(image.geometry, cx, cy, placement),
                image
                    .outline
                    .as_deref()
                    .map_or_else(String::new, |stroke| drawingml::line(
                        Some(stroke),
                        placement
                    )),
                drawingml::shadow(image.shadow.as_ref(), placement),
            );
            Some(Drawing {
                bounds,
                kind: DrawingKind::Image {
                    data: image.data.clone(),
                    extension: image.format.extension(),
                    blip,
                    crop: image.crop.map_or_else(String::new, drawingml::source_rect),
                    properties,
                },
            })
        }
        Item::Picture(picture) => {
            counts.pictures += 1;
            Some(Drawing {
                bounds: picture.bounds,
                kind: DrawingKind::Picture {
                    svg: picture.svg.clone(),
                    png: None,
                    reason: Some(picture.reason),
                },
            })
        }
        Item::Text(_) | Item::Group(_) => None,
    }
}

/// One line of text as a text box whose first baseline, with docsvg's
/// reader and Excel alike, falls where the page has it.
fn text_box(text: &TextPart<'_>, placement: &Placement, counts: &mut Counts) -> Drawing {
    counts.text_boxes += 1;
    if !text.one_style() {
        counts.mixed_runs += 1;
    }
    let line = text.line;
    let size = line.max_size().max(1.0);
    let width = line.estimated_width() * 1.1 + 2.0 + 2.0 * BOX_PADDING;
    // Of the font that has the most above its baseline.
    let (line_height, rise) = line
        .runs
        .iter()
        .map(|run| {
            let (height, rise) = line_of(&run.family, run.bold, run.italic);
            (height * run.size, rise * run.size)
        })
        .reduce(|a, b| if b.1 > a.1 { b } else { a })
        .unwrap_or((size * 1.2, size));
    let height = line_height.max(size * 1.2);
    let left = match line.anchor {
        Anchor::Start => -BOX_PADDING,
        Anchor::Middle => -width / 2.0,
        Anchor::End => BOX_PADDING - width,
    };
    let top = -rise;
    let (sin, cos) = text.rotation.to_radians().sin_cos();
    let local = (left + width / 2.0, top + height / 2.0);
    let center = Point {
        x: line.origin.x + local.0 * cos - local.1 * sin,
        y: line.origin.y + local.0 * sin + local.1 * cos,
    };
    let bounds = Bounds {
        x0: center.x - width / 2.0,
        y0: center.y - height / 2.0,
        x1: center.x + width / 2.0,
        y1: center.y + height / 2.0,
    };
    let rotation = if text.rotation.abs() > 0.01 {
        format!(r#" rot="{}""#, drawingml::angle(text.rotation))
    } else {
        String::new()
    };
    let alignment = match line.anchor {
        Anchor::Start => "l",
        Anchor::Middle => "ctr",
        Anchor::End => "r",
    };
    let runs = line
        .runs
        .iter()
        .map(|run| drawingml::text_run(run, 1.0))
        .collect::<String>();
    let inset = placement.length(BOX_PADDING);
    let body = format!(
        r#"<xdr:spPr>{}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></xdr:spPr><xdr:txBody><a:bodyPr wrap="none" lIns="{inset}" tIns="0" rIns="{inset}" bIns="0" rtlCol="0" anchor="t"><a:noAutofit/></a:bodyPr><a:lstStyle/><a:p><a:pPr algn="{alignment}"/>{runs}</a:p></xdr:txBody>"#,
        frame(placement, &bounds, &rotation),
    );
    Drawing {
        bounds,
        kind: DrawingKind::Shape {
            name: text
                .name
                .clone()
                .unwrap_or_else(|| format!("Text {}", counts.text_boxes)),
            text_box: true,
            body,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_gaps_longer_than_excel_holds_into_even_parts() {
        assert_eq!(
            split_long(vec![0, 100, 1200], 544),
            vec![0, 100, 466, 833, 1200]
        );
        assert_eq!(split_long(vec![0, 544], 544), vec![0, 544]);
        assert_eq!(split_long(vec![7], 544), vec![7]);
        assert!(
            split_long(vec![0, 5000], MAX_COLUMN_PIXELS)
                .windows(2)
                .all(|pair| pair[1] - pair[0] <= MAX_COLUMN_PIXELS)
        );
    }
}
