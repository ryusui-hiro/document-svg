//! The lines around a cell and the fills that are not one even colour.

use quick_xml::events::BytesStart;

use super::xlsx::{cell_reference, fmt};
use super::xlsx_color::Palette;
use super::xlsx_turned::Slant;
use super::{attribute, parse_f64};
use crate::ir::{
    GradientStop, IDENTITY, LinearGradient, Matrix, Node, Page, Paint, SourceMeta, Stroke,
    TilingPatternDefinition, compose,
};

/// `<border>`: the sides of a cell and its diagonals.
#[derive(Clone, Debug, Default)]
pub(super) struct CellBorder {
    left: Option<BorderLine>,
    right: Option<BorderLine>,
    top: Option<BorderLine>,
    bottom: Option<BorderLine>,
    diagonal: Option<BorderLine>,
    /// Between the rows and the columns of the part of a table that a table
    /// style gives this border; a cell has none.
    horizontal: Option<BorderLine>,
    vertical: Option<BorderLine>,
    /// From the bottom left to the top right.
    rising: bool,
    /// From the top left to the bottom right.
    falling: bool,
}

/// How wide Excel prints a thin line, in points.
const THIN: f64 = 0.96;

/// How far right and down of the edges of the cells, in points of the paper,
/// Excel prints their lines and fills.
const BEYOND_EDGE: f64 = 0.5;

/// Moves the lines and fills of cells to where Excel prints them. `scale` is
/// the one that the sheet is printed in. Text and pictures stay.
pub(super) fn settle_lines(nodes: &mut [Node], scale: f64) {
    for node in nodes {
        match node {
            Node::Group { nodes, .. } => settle_lines(nodes, scale),
            Node::Path {
                id, d, transform, ..
            } if id.starts_with("cell-border-") || id.starts_with("cell-fill-") => {
                let by = BEYOND_EDGE / scale;
                match shifted(d, by).filter(|_| *transform == IDENTITY) {
                    Some(there) => *d = there,
                    None => *transform = compose([1.0, 0.0, 0.0, 1.0, by, by], *transform),
                }
            }
            _ => {}
        }
    }
}

/// Path data moved by the same way right and down, where it has only straight
/// lines between points of the page.
fn shifted(d: &str, by: f64) -> Option<String> {
    let mut moved = String::with_capacity(d.len() + 16);
    for word in d.split_ascii_whitespace() {
        if !moved.is_empty() {
            moved.push(' ');
        }
        match word {
            "M" | "L" | "H" | "V" | "Z" => moved.push_str(word),
            number => moved.push_str(&fmt(number.parse::<f64>().ok()? + by)),
        }
    }
    Some(moved)
}

#[derive(Clone, Debug, PartialEq)]
struct BorderLine {
    color: String,
    width: f64,
    dashes: &'static [f64],
    double: bool,
}

impl BorderLine {
    /// The widths are those of a PDF Excel exports; the dashes are the ones
    /// it draws on the screen, in points.
    fn of(style: Option<&str>) -> Option<Self> {
        const DOTTED: &[f64] = &[1.5, 1.5];
        const DASHED: &[f64] = &[2.25, 0.75];
        const LONG_DASHED: &[f64] = &[6.75, 2.25];
        const DASH_DOT: &[f64] = &[6.75, 2.25, 2.25, 2.25];
        const DASH_DOT_DOT: &[f64] = &[6.75, 2.25, 2.25, 2.25, 2.25, 2.25];
        let (width, dashes): (f64, &'static [f64]) = match style? {
            "none" => return None,
            "hair" => (0.25, &[]),
            "medium" => (2.0 * THIN, &[]),
            "thick" => (3.0 * THIN, &[]),
            "dotted" => (THIN, DOTTED),
            "dashed" => (THIN, DASHED),
            "dashDot" => (THIN, DASH_DOT),
            "dashDotDot" => (THIN, DASH_DOT_DOT),
            "mediumDashed" => (2.0 * THIN, LONG_DASHED),
            "mediumDashDot" | "slantDashDot" => (2.0 * THIN, DASH_DOT),
            "mediumDashDotDot" => (2.0 * THIN, DASH_DOT_DOT),
            _ => (THIN, &[]),
        };
        Some(Self {
            color: "#000000".into(),
            width,
            dashes,
            double: style == Some("double"),
        })
    }

    /// How light the colour is, from 0 to 255.
    fn luminance(&self) -> u32 {
        let channel = |start| {
            let digits = self.color.get(start..start + 2);
            digits.and_then(|digits| u32::from_str_radix(digits, 16).ok())
        };
        let [red, green, blue] = [1, 3, 5].map(|start| channel(start).unwrap_or(0));
        (red * 299 + green * 587 + blue * 114) / 1000
    }

    /// Where the cells on both sides of an edge give it a line, Excel draws
    /// the wider one, or else the darker one.
    fn yields(own: Option<&Self>, other: Option<&Self>) -> bool {
        own.zip(other).is_some_and(|(own, other)| {
            other.width > own.width
                || (other.width - own.width).abs() < 0.01 && other.luminance() < own.luminance()
        })
    }
}

impl CellBorder {
    /// `<border diagonalUp="1">`.
    pub(super) fn new(start: &BytesStart<'_>) -> Self {
        let flag = |name: &[u8]| {
            attribute(start, name).is_some_and(|value| value == "1" || value == "true")
        };
        Self {
            rising: flag(b"diagonalUp"),
            falling: flag(b"diagonalDown"),
            ..Self::default()
        }
    }

    fn side(&mut self, name: &str) -> Option<&mut Option<BorderLine>> {
        match name {
            "left" | "start" => Some(&mut self.left),
            "right" | "end" => Some(&mut self.right),
            "top" => Some(&mut self.top),
            "bottom" => Some(&mut self.bottom),
            "diagonal" => Some(&mut self.diagonal),
            "horizontal" => Some(&mut self.horizontal),
            "vertical" => Some(&mut self.vertical),
            _ => None,
        }
    }

    pub(super) fn set_side(&mut self, name: &str, start: &BytesStart<'_>) {
        if let Some(side) = self.side(name) {
            *side = BorderLine::of(attribute(start, b"style").as_deref());
        }
    }

    pub(super) fn set_line(&mut self, side: &str, style: &str, color: Option<String>) {
        if let Some(side) = self.side(side) {
            *side = BorderLine::of(Some(style)).map(|line| BorderLine {
                color: color.unwrap_or(line.color),
                ..line
            });
        }
    }

    /// Whether there are lines at the left, right, top and bottom.
    pub(super) fn sides(&self) -> [bool; 4] {
        [&self.left, &self.right, &self.top, &self.bottom].map(Option::is_some)
    }

    /// Whether the line at the left gives way to that at the right of the cell
    /// before this one.
    pub(super) fn left_yields(&self, before: &Self) -> bool {
        BorderLine::yields(self.left.as_ref(), before.right.as_ref())
    }

    /// Whether the line at the top gives way to that at the foot of the cell
    /// above this one.
    pub(super) fn top_yields(&self, above: &Self) -> bool {
        BorderLine::yields(self.top.as_ref(), above.bottom.as_ref())
    }

    pub(super) fn has(&self, side: &str) -> bool {
        self.clone().side(side).is_some_and(|line| line.is_some())
    }

    pub(super) fn clear(&mut self, side: &str) {
        if let Some(side) = self.side(side) {
            *side = None;
        }
    }

    /// The border that a cell of a part of a table has, given whether it is at
    /// the left, right, top and bottom of that part.
    pub(super) fn of_cell(&self, [left, right, top, bottom]: [bool; 4]) -> Self {
        let pick = |at_edge: bool, edge: &Option<BorderLine>, inside: &Option<BorderLine>| {
            if at_edge { edge } else { inside }.clone()
        };
        Self {
            left: pick(left, &self.left, &self.vertical),
            right: pick(right, &self.right, &self.vertical),
            top: pick(top, &self.top, &self.horizontal),
            bottom: pick(bottom, &self.bottom, &self.horizontal),
            ..Self::default()
        }
    }

    /// Takes the lines of another border on the sides that have none.
    pub(super) fn add(&mut self, other: &Self) {
        for (mine, theirs) in [
            (&mut self.left, &other.left),
            (&mut self.right, &other.right),
            (&mut self.top, &other.top),
            (&mut self.bottom, &other.bottom),
        ] {
            if mine.is_none() {
                mine.clone_from(theirs);
            }
        }
    }

    /// A side without a style has no line, whatever colour it names.
    pub(super) fn set_color(&mut self, name: &str, color: String) {
        if let Some(Some(line)) = self.side(name) {
            line.color = color;
        }
    }

    pub(super) fn draw(
        &self,
        page: &mut Page,
        (row, column): (usize, usize),
        [x, y, width, height]: [f64; 4],
        slant: &Slant,
    ) {
        let (right, bottom) = (x + width, y + height);
        let sides = [
            (self.left.as_ref(), [x, y, x, bottom]),
            (self.right.as_ref(), [right, y, right, bottom]),
            (self.top.as_ref(), [x, y, right, y]),
            (self.bottom.as_ref(), [x, bottom, right, bottom]),
            (
                self.diagonal.as_ref().filter(|_| self.falling),
                [x, y, right, bottom],
            ),
            (
                self.diagonal.as_ref().filter(|_| self.rising),
                [x, bottom, right, y],
            ),
        ];
        for (index, (line, ends)) in sides.into_iter().enumerate() {
            if let Some(line) = line.filter(|_| slant.shows(index)) {
                line.draw(page, (row, column), index, slant.place(index, ends, bottom));
            }
        }
    }

    /// The border of merged cells: each cell on the edge has its own lines
    /// there, as in Excel. `columns` and `rows` are where the cells begin,
    /// with the end of the last one, and `border` is that of a cell in the
    /// file. A cell that is not in it has none, unless the file has the first
    /// one alone, whose lines then go around them all.
    pub(super) fn draw_merged<'a>(
        &'a self,
        page: &mut Page,
        (row, column): (usize, usize),
        columns: &[f64],
        rows: &[f64],
        slant: &Slant,
        border: impl Fn(usize, usize) -> Option<&'a CellBorder>,
    ) {
        let (&[x, .., right], &[y, .., bottom]) = (columns, rows) else {
            return;
        };
        let (last_row, last_column) = (row + rows.len() - 2, column + columns.len() - 2);
        let none = Self::default();
        let sides = (row..=last_row).flat_map(|row| [(row, column), (row, last_column)]);
        let ends = (column..=last_column).flat_map(|column| [(row, column), (last_row, column)]);
        let alone = !sides
            .chain(ends)
            .any(|cell| cell != (row, column) && border(cell.0, cell.1).is_some());
        let of = |at_row: usize, at_column: usize| {
            if alone || (at_row, at_column) == (row, column) {
                self
            } else {
                border(at_row, at_column).unwrap_or(&none)
            }
        };
        for index in 0..4 {
            let positions = if index < 2 { rows } else { columns };
            let cell = |step: usize| match index {
                0 => (row + step, column),
                1 => (row + step, last_column),
                2 => (row, column + step),
                _ => (last_row, column + step),
            };
            let line = |step: usize| {
                let (row, column) = cell(step);
                let border = of(row, column);
                [&border.left, &border.right, &border.top, &border.bottom][index].as_ref()
            };
            let count = positions.len() - 1;
            let mut start = 0;
            while start < count {
                let here = line(start);
                let end = (start + 1..count)
                    .find(|step| line(*step) != here)
                    .unwrap_or(count);
                if let Some(line) = here.filter(|_| slant.shows(index)) {
                    let (from, to) = (positions[start], positions[end]);
                    let ends = match index {
                        0 => [x, from, x, to],
                        1 => [right, from, right, to],
                        2 => [from, y, to, y],
                        _ => [from, bottom, to, bottom],
                    };
                    // A line along the whole side is that of the first cell.
                    let owner = if end - start == count {
                        (row, column)
                    } else {
                        cell(start)
                    };
                    line.draw(page, owner, index, slant.place(index, ends, bottom));
                }
                start = end;
            }
        }
        let diagonals = Self {
            left: None,
            right: None,
            top: None,
            bottom: None,
            ..self.clone()
        };
        diagonals.draw(page, (row, column), [x, y, right - x, bottom - y], slant);
    }
}

impl BorderLine {
    fn draw(&self, page: &mut Page, (row, column): (usize, usize), index: usize, ends: [f64; 4]) {
        let d = if self.double {
            // Two lines, one width apart.
            let (dx, dy) = (ends[2] - ends[0], ends[3] - ends[1]);
            let length = dx.hypot(dy).max(0.01);
            let (dx, dy) = (-dy / length * self.width, dx / length * self.width);
            format!(
                "{} {}",
                path([ends[0] - dx, ends[1] - dy, ends[2] - dx, ends[3] - dy]),
                path([ends[0] + dx, ends[1] + dy, ends[2] + dx, ends[3] + dy])
            )
        } else {
            path(ends)
        };
        page.nodes.push(Node::Path {
            id: format!("cell-border-{row}-{column}-{index}"),
            d,
            fill_rule: "nonzero".into(),
            fill: Paint::None,
            stroke: Stroke {
                paint: Paint::solid(&self.color),
                width: self.width,
                miter_limit: 10.0,
                dash_array: self.dashes.to_vec(),
                ..Stroke::default()
            },
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta {
                kind: "cell-border".into(),
                source_id: cell_reference(row, column),
                ..SourceMeta::default()
            },
        });
    }
}

fn path([x1, y1, x2, y2]: [f64; 4]) -> String {
    let start = format!("M {} {}", fmt(x1), fmt(y1));
    if x1 == x2 {
        format!("{start} V {}", fmt(y2))
    } else if y1 == y2 {
        format!("{start} H {}", fmt(x2))
    } else {
        format!("{start} L {} {}", fmt(x2), fmt(y2))
    }
}

/// `<gradientFill>`.
#[derive(Clone, Debug, Default)]
pub(super) struct GradientFill {
    /// Clockwise from left to right.
    degree: f64,
    /// Left, right, top and bottom of the rectangle a `path` gradient closes
    /// in on, as parts of the cell.
    path: Option<[f64; 4]>,
    /// Where the colours being read stand.
    position: f64,
    stops: Vec<GradientStop>,
}

impl GradientFill {
    pub(super) fn new(start: &BytesStart<'_>) -> Self {
        let part = |name: &[u8]| parse_f64(attribute(start, name), 0.0).clamp(0.0, 1.0);
        Self {
            degree: parse_f64(attribute(start, b"degree"), 0.0),
            path: (attribute(start, b"type").as_deref() == Some("path"))
                .then(|| [part(b"left"), part(b"right"), part(b"top"), part(b"bottom")]),
            ..Self::default()
        }
    }

    pub(super) fn read(&mut self, start: &BytesStart<'_>, name: &str, palette: &Palette) {
        match name {
            "stop" => {
                self.position = parse_f64(attribute(start, b"position"), 0.0).clamp(0.0, 1.0);
            }
            "color" if self.stops.len() < 64 => {
                if let Some(color) = palette.color(start) {
                    self.stops.push(GradientStop {
                        offset: self.position,
                        color,
                        opacity: 1.0,
                    });
                }
            }
            _ => {}
        }
    }

    /// Paints a cell. A gradient towards a point or a corner is drawn as
    /// rectangles, one inside the other.
    fn draw(&self, [x, y, width, height]: [f64; 4]) -> Vec<([f64; 4], Paint)> {
        const RINGS: usize = 16;
        let whole = [x, y, width, height];
        let Some([left, right, top, bottom]) = self.path else {
            let angle = self.degree.to_radians();
            let (dx, dy) = (angle.cos(), angle.sin());
            let half = (width * dx.abs() + height * dy.abs()) / 2.0;
            let (cx, cy) = (x + width / 2.0, y + height / 2.0);
            return vec![(
                whole,
                Paint::LinearGradient(Box::new(LinearGradient {
                    x1: cx - dx * half,
                    y1: cy - dy * half,
                    x2: cx + dx * half,
                    y2: cy + dy * half,
                    stops: self.stops.clone(),
                })),
            )];
        };
        let (last_x, last_y) = (1.0 - left - right, 1.0 - top - bottom);
        (0..RINGS)
            .map(|ring| {
                let part = ring as f64 / (RINGS - 1) as f64;
                let rectangle = [
                    x + width * left * part,
                    y + height * top * part,
                    width * (1.0 - (1.0 - last_x.max(0.0)) * part),
                    height * (1.0 - (1.0 - last_y.max(0.0)) * part),
                ];
                // The first stop is at the inner rectangle.
                (rectangle, Paint::solid(self.color_at(1.0 - part)))
            })
            .collect()
    }

    fn color_at(&self, offset: f64) -> String {
        let after = self
            .stops
            .iter()
            .position(|stop| stop.offset >= offset)
            .unwrap_or(self.stops.len() - 1);
        let (one, other) = (&self.stops[after.saturating_sub(1)], &self.stops[after]);
        let span = other.offset - one.offset;
        let share = if span > 0.0 {
            ((offset - one.offset) / span).clamp(0.0, 1.0)
        } else {
            1.0
        };
        super::xlsx_color::mix(&one.color, &other.color, share)
    }
}

/// A fill that is not one even colour.
#[derive(Clone, Debug)]
pub(super) enum CellFill {
    Gradient(GradientFill),
    /// The lines of a hatch: its name, their colour and the ground's.
    Hatch(String, String, Option<String>),
}

impl CellFill {
    pub(super) fn gradient(gradient: GradientFill) -> Option<Self> {
        (!gradient.stops.is_empty()).then_some(Self::Gradient(gradient))
    }

    /// `patternFill` with one of the patterns of lines; the dotted greys are
    /// an even colour.
    pub(super) fn hatch(
        pattern: Option<&str>,
        foreground: Option<&str>,
        background: Option<&str>,
    ) -> Option<Self> {
        let pattern = pattern?;
        let kind = pattern
            .strip_prefix("dark")
            .or_else(|| pattern.strip_prefix("light"))?;
        matches!(
            kind,
            "Horizontal" | "Vertical" | "Down" | "Up" | "Grid" | "Trellis"
        )
        .then(|| {
            Self::Hatch(
                pattern.to_owned(),
                foreground.unwrap_or("#000000").to_owned(),
                background.map(str::to_owned),
            )
        })
    }

    /// What fills the cell, one over the other.
    pub(super) fn paint(&self, page: &mut Page, place: [f64; 4]) -> Vec<([f64; 4], Paint)> {
        match self {
            Self::Gradient(gradient) => gradient.draw(place),
            Self::Hatch(pattern, line, ground) => {
                let id = format!(
                    "cell-hatch-{pattern}-{}-{}",
                    line.trim_start_matches('#'),
                    ground.as_deref().unwrap_or("none").trim_start_matches('#')
                );
                if !page.patterns.iter().any(|pattern| pattern.id == id) {
                    page.patterns
                        .push(hatch(&id, pattern, line, ground.as_deref()));
                }
                vec![(place, Paint::PatternRef { id, opacity: 1.0 })]
            }
        }
    }
}

/// Excel's hatches repeat every four pixels, 3 points. Dark ones have lines
/// of two pixels, light ones of one.
fn hatch(id: &str, pattern: &str, line: &str, ground: Option<&str>) -> TilingPatternDefinition {
    const SIZE: f64 = 3.0;
    let width = if pattern.starts_with("dark") {
        1.5
    } else {
        0.75
    };
    let kind = pattern
        .trim_start_matches("dark")
        .trim_start_matches("light");
    let slanted = matches!(kind, "Down" | "Up" | "Trellis");
    let mut d = String::new();
    if kind != "Vertical" {
        d.push_str("M 0 1.5 H 3");
    }
    if !matches!(kind, "Horizontal" | "Down" | "Up") {
        d.push_str("M 1.5 0 V 3");
    }
    let node = |id: String, d: &str, fill: Paint, stroke: Stroke| Node::Path {
        id,
        d: d.to_owned(),
        fill_rule: "nonzero".into(),
        fill,
        stroke,
        transform: IDENTITY,
        clip_id: None,
        meta: SourceMeta::default(),
    };
    let mut nodes = Vec::new();
    if let Some(ground) = ground {
        nodes.push(node(
            format!("{id}-ground"),
            "M 0 0 H 3 V 3 H 0 Z",
            Paint::solid(ground),
            Stroke::default(),
        ));
    }
    nodes.push(node(
        format!("{id}-lines"),
        &d,
        Paint::None,
        Stroke {
            paint: Paint::solid(line),
            // A slanted tile is turned, so that its lines are as wide across.
            width: if slanted {
                width * std::f64::consts::FRAC_1_SQRT_2
            } else {
                width
            },
            ..Stroke::default()
        },
    ));
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let transform: Matrix = if !slanted {
        IDENTITY
    } else if kind == "Up" {
        [half, -half, half, half, 0.0, 0.0]
    } else {
        [half, half, -half, half, 0.0, 0.0]
    };
    TilingPatternDefinition {
        id: id.to_owned(),
        x: 0.0,
        y: 0.0,
        width: SIZE,
        height: SIZE,
        transform,
        nodes,
    }
}
