//! The small parts that every kind of chart is drawn from: boxes, words,
//! markers and data labels.

use super::look::{Font, Labels, Marker, OwnLabel, Shape, Symbol};
use super::{ChartSeries, DataLabels, number, path_node, rectangle};
use crate::ir::{IDENTITY, LinearGradient, Node, Paint, SourceMeta, Stroke, TextAnchor, TextRun};

/// Between a point, or the end of a bar, and the text of its label.
pub(super) const LABEL_GAP: f64 = 4.46;
/// How near the edge of the chart a label may come.
const LABEL_EDGE: f64 = 1.45;

pub(super) type Box4 = [f64; 4];

/// A gradient is read over a box of one by one; this lays it over `area`.
pub(super) fn paint_over(paint: &Paint, [x, y, width, height]: Box4) -> Paint {
    match paint {
        Paint::LinearGradient(gradient) => Paint::LinearGradient(Box::new(LinearGradient {
            x1: x + gradient.x1 * width,
            y1: y + gradient.y1 * height,
            x2: x + gradient.x2 * width,
            y2: y + gradient.y2 * height,
            ..(**gradient).clone()
        })),
        paint => paint.clone(),
    }
}

pub(super) fn is_drawn(stroke: &Stroke) -> bool {
    stroke.paint != Paint::None && stroke.width >= 0.0
}

/// A box filled and lined as `shape` says, if it says anything.
pub(super) fn push_box(shape: &Shape, area: Box4, id: String, kind: &str, nodes: &mut Vec<Node>) {
    let fill = shape.fill.clone().unwrap_or_default();
    let line = shape.line.clone().unwrap_or_default();
    if fill == Paint::None && !is_drawn(&line) {
        return;
    }
    let [x, y, width, height] = area;
    nodes.push(path_node(
        id,
        rectangle(x, y, width, height),
        paint_over(&fill, area),
        line,
        kind,
    ));
}

/// One line of words. `turn` is in degrees clockwise about the start.
pub(super) fn words_node(
    id: String,
    (x, y): (f64, f64),
    runs: Vec<TextRun>,
    anchor: TextAnchor,
    turn: f64,
    kind: &str,
) -> Node {
    let transform = if turn == 0.0 {
        IDENTITY
    } else {
        let (sin, cos) = turn.to_radians().sin_cos();
        [
            cos,
            sin,
            -sin,
            cos,
            x - x * cos + y * sin,
            y - x * sin - y * cos,
        ]
    };
    Node::Text {
        id,
        x,
        y,
        runs,
        anchor,
        transform,
        opacity: 1.0,
        stroke: Stroke::default(),
        clip_id: None,
        meta: SourceMeta {
            kind: kind.into(),
            ..SourceMeta::default()
        },
    }
}

pub(super) fn text(
    id: String,
    at: (f64, f64),
    text: impl Into<String>,
    font: &Font,
    anchor: TextAnchor,
    kind: &str,
) -> Node {
    words_node(id, at, vec![font.run(text.into())], anchor, 0.0, kind)
}

/// The lines of `name` in a column `room` wide, broken at spaces and between
/// Japanese or Chinese characters. A word that is wider has a line of its
/// own; the second value says whether there is one.
pub(super) fn wrapped(name: &str, room: f64, font: &Font) -> (Vec<String>, bool) {
    let mut lines = vec![String::new()];
    let mut word = String::new();
    let mut wide = false;
    let mut place = |word: &mut String| {
        let bare = word.trim_end();
        wide |= font.width(bare) > room;
        if let Some(last) = lines.last_mut() {
            if !last.is_empty() && font.width(&format!("{last}{bare}")) > room {
                lines.push(std::mem::take(word));
            } else {
                last.push_str(word);
                word.clear();
            }
        }
    };
    let mut before = ' ';
    for character in name.trim().chars() {
        let closes = "、。，．）」』】〉》・ー々".contains(character);
        let opens = "（「『【〈《".contains(before);
        let breaks = character >= '\u{2e80}' || before >= '\u{2e80}' || before.is_whitespace();
        if breaks && !closes && !opens && !word.is_empty() {
            place(&mut word);
        }
        word.push(character);
        before = character;
    }
    place(&mut word);
    (
        lines.iter().map(|line| line.trim().to_owned()).collect(),
        wide,
    )
}

/// The markers that series take in turn.
const AUTOMATIC: [Symbol; 9] = [
    Symbol::Diamond,
    Symbol::Square,
    Symbol::Triangle,
    Symbol::X,
    Symbol::Star,
    Symbol::Circle,
    Symbol::Plus,
    Symbol::Dot,
    Symbol::Dash,
];

/// A marker ready to draw.
#[derive(Clone, Debug)]
pub(super) struct Mark {
    pub symbol: Symbol,
    pub size: f64,
    pub fill: Paint,
    pub line: Stroke,
}

/// The marker of a series, or of one of its points, whose line is `width`
/// wide. `color` and `line` are those of the style.
pub(super) fn mark(
    point: Option<&Marker>,
    series: &Marker,
    index: usize,
    (color, line): (&str, Stroke),
    width: f64,
) -> Option<Mark> {
    let symbol = match point.and_then(|point| point.symbol).or(series.symbol) {
        Some(symbol) => symbol?,
        None => AUTOMATIC[index % AUTOMATIC.len()],
    };
    let shape = match point {
        Some(point) => point.shape.over(&series.shape),
        None => series.shape.clone(),
    };
    // Lines alone make up a cross, a star and a plus.
    let lines_only = matches!(symbol, Symbol::X | Symbol::Star | Symbol::Plus);
    Some(Mark {
        symbol,
        size: point
            .and_then(|point| point.size)
            .or(series.size)
            .unwrap_or_else(|| (3.0 + 2.0 * width).floor().max(3.0)),
        fill: if lines_only {
            Paint::None
        } else {
            shape.fill.unwrap_or_else(|| Paint::solid(color))
        },
        line: shape.line.unwrap_or_else(|| Stroke {
            width: shape.line_width.unwrap_or(line.width),
            ..line
        }),
    })
}

fn circle(cx: f64, cy: f64, radius: f64) -> String {
    let (x, y, r) = (number(cx - radius), number(cy), number(radius));
    let right = number(cx + radius);
    format!("M {x} {y} A {r} {r} 0 1 1 {right} {y} A {r} {r} 0 1 1 {x} {y} Z")
}

impl Mark {
    pub fn node(&self, id: String, (x, y): (f64, f64), kind: &str) -> Node {
        let half = self.size / 2.0;
        let [left, right, top, bottom] =
            [x - half, x + half, y - half, y + half].map(super::number);
        let (cx, cy) = (number(x), number(y));
        let d = match self.symbol {
            Symbol::Circle => circle(x, y, half),
            Symbol::Square => rectangle(x - half, y - half, self.size, self.size),
            Symbol::Diamond => {
                format!("M {cx} {top} L {right} {cy} L {cx} {bottom} L {left} {cy} Z")
            }
            Symbol::Triangle => format!("M {cx} {top} L {right} {bottom} L {left} {bottom} Z"),
            Symbol::X => {
                format!("M {right} {bottom} L {left} {top} M {left} {bottom} L {right} {top}")
            }
            Symbol::Star => format!(
                "M {right} {bottom} L {left} {top} M {cx} {top} L {cx} {bottom} M {left} {bottom} L {right} {top}"
            ),
            Symbol::Plus => format!("M {cx} {top} L {cx} {bottom} M {left} {cy} L {right} {cy}"),
            Symbol::Dot => rectangle(x, y - self.size * 0.1, half, self.size * 0.2),
            Symbol::Dash => rectangle(x - half, y - self.size * 0.1, self.size, self.size * 0.2),
        };
        path_node(
            id,
            d,
            paint_over(&self.fill, [x - half, y - half, self.size, self.size]),
            self.line.clone(),
            kind,
        )
    }
}

/// Where a label goes from its point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Toward {
    Up,
    Down,
    Left,
    Right,
    Middle,
}

/// The settings of a series' labels, or of its group's.
#[derive(Clone, Copy)]
pub(super) struct LabelSettings<'a> {
    pub shown: DataLabels,
    pub look: Option<&'a Labels>,
    pub font: &'a Font,
    /// The number format of the values, where they are written as the cells
    /// are.
    pub value_format: Option<&'a str>,
    /// The names of the categories, which all series of a chart share.
    pub names: Option<&'a [Option<String>]>,
    pub date_1904: bool,
}

pub(super) struct Label<'a> {
    pub lines: Vec<Vec<TextRun>>,
    pub width: f64,
    pub height: f64,
    above: Vec<f64>,
    below: Vec<f64>,
    pub position: Option<&'a str>,
    pub shape: Shape,
    pub moved: Option<(f64, f64)>,
    pub legend_key: bool,
}

/// A number under a number format, as cells show it.
pub(super) fn formatted(value: f64, format: Option<&str>, date_1904: bool) -> String {
    match format {
        Some(format) if !format.trim().is_empty() && !format.eq_ignore_ascii_case("general") => {
            super::super::xlsx::format_number_as(value, format, date_1904)
        }
        _ => super::axes::value_text(value),
    }
}

impl<'a> LabelSettings<'a> {
    /// The label of point `index`, or `None` where it has none.
    pub fn label(
        &self,
        series: &ChartSeries,
        index: usize,
        value: f64,
        share: Option<f64>,
    ) -> Option<Label<'a>> {
        let own: Option<&'a OwnLabel> = self.look.and_then(|look| look.own.get(&index));
        if self
            .look
            .is_some_and(|look| look.deleted.contains(&index) || look.all_deleted)
        {
            return None;
        }
        let mut shown = self.shown;
        if let Some([value, percent, category, series_name]) = own.and_then(|own| own.shows) {
            shown = DataLabels {
                value,
                percent,
                category,
                series_name,
                set: true,
            };
        }
        let font = own
            .and_then(|own| own.font.as_ref())
            .or_else(|| self.look.and_then(|look| look.font.as_ref()))
            .unwrap_or(self.font);
        let lines = match own {
            Some(own) if own.lines.iter().any(|line| !line.is_empty()) => own.lines.clone(),
            _ => {
                if !shown.any() {
                    return None;
                }
                let format = self.look.and_then(|look| look.format.as_deref());
                let mut parts = Vec::new();
                if shown.series_name && !series.name.is_empty() {
                    parts.push(series.name.clone());
                }
                if shown.category {
                    match (self.names, series.x_values.get(index)) {
                        (Some(names), _) => {
                            parts.extend(names.get(index).cloned().flatten());
                        }
                        (None, Some(Some(x))) => parts.push(formatted(*x, None, false)),
                        _ => parts.push((index + 1).to_string()),
                    }
                }
                if shown.value {
                    parts.push(formatted(
                        value,
                        format.filter(|_| !shown.percent).or(self.value_format),
                        self.date_1904,
                    ));
                }
                if shown.percent
                    && let Some(share) = share
                {
                    parts.push(formatted(
                        share,
                        Some(format.filter(|format| format.contains('%')).unwrap_or("0%")),
                        false,
                    ));
                }
                if parts.is_empty() {
                    return None;
                }
                let separator = self
                    .look
                    .and_then(|look| look.separator.as_deref())
                    .unwrap_or(if shown.percent && parts.len() == 2 {
                        "\n"
                    } else {
                        ", "
                    });
                parts
                    .join(separator)
                    .split('\n')
                    .map(|line| vec![(font.clone(), line.to_owned())])
                    .collect()
            }
        };
        let mut width = 0.0_f64;
        let (mut above, mut below) = (Vec::new(), Vec::new());
        for line in &lines {
            let mut reach = font.reach("");
            for (font, text) in line {
                let (up, down) = font.reach(text);
                reach = (reach.0.max(up), reach.1.max(down));
            }
            width = width.max(line.iter().map(|(font, text)| font.width(text)).sum());
            above.push(reach.0);
            below.push(reach.1);
        }
        Some(Label {
            lines: lines
                .into_iter()
                .map(|line| {
                    line.into_iter()
                        .map(|(font, text)| font.run(text))
                        .collect()
                })
                .collect(),
            width,
            height: above.iter().sum::<f64>() + below.iter().sum::<f64>(),
            above,
            below,
            position: own
                .and_then(|own| own.position.as_deref())
                .or_else(|| self.look.and_then(|look| look.position.as_deref())),
            shape: match (own, self.look) {
                (Some(own), Some(look)) => own.shape.over(&look.shape),
                (Some(own), None) => own.shape.clone(),
                (None, Some(look)) => look.shape.clone(),
                (None, None) => Shape::default(),
            },
            moved: own
                .and_then(|own| own.place)
                .map(|place| (place.x.unwrap_or(0.0), place.y.unwrap_or(0.0))),
            legend_key: self.look.is_some_and(|look| look.legend_key),
        })
    }
}

impl Label<'_> {
    /// Writes the label beside (`x`, `y`), `reach` from it, inside `frame`.
    pub fn push(
        &self,
        id: &str,
        (x, y): (f64, f64),
        toward: Toward,
        reach: f64,
        frame: Box4,
        key: Option<&Key>,
        nodes: &mut Vec<Node>,
    ) {
        let gap = reach + LABEL_GAP;
        let (mut middle, mut top) = match toward {
            Toward::Up => (x, y - gap - self.height),
            Toward::Down => (x, y + gap),
            Toward::Left => (x - gap - self.width / 2.0, y - self.height / 2.0),
            Toward::Right => (x + gap + self.width / 2.0, y - self.height / 2.0),
            Toward::Middle => (x, y - self.height / 2.0),
        };
        if let Some((across, down)) = self.moved {
            middle += across * frame[2];
            top += down * frame[3];
        }
        let half = self.width / 2.0;
        middle = middle
            .min(frame[0] + frame[2] - LABEL_EDGE - half)
            .max(frame[0] + LABEL_EDGE + half);
        top = top
            .min(frame[1] + frame[3] - LABEL_EDGE - self.height)
            .max(frame[1] + LABEL_EDGE);
        push_box(
            &self.shape,
            [
                middle - half - 3.0,
                top - LABEL_EDGE,
                self.width + 6.0,
                self.height + LABEL_EDGE * 2.0,
            ],
            format!("{id}-box"),
            "chart-data-label-box",
            nodes,
        );
        let mut baseline = top;
        if let Some(key) = key.filter(|_| self.legend_key) {
            // The key stands before the first line, which makes way for it.
            let size = self.lines[0].first().map_or(10.0, |run| run.font_size);
            let (width, gap) = key.size(self.above[0] + self.below[0], 1.0);
            key.push(
                format!("{id}-key"),
                (middle - half - gap, top + self.above[0]),
                size,
                [width, (self.above[0] + self.below[0]) * 0.45],
                nodes,
            );
            middle += width / 2.0 + gap;
        }
        for (index, runs) in self.lines.iter().enumerate() {
            baseline += self.above[index];
            nodes.push(words_node(
                if index == 0 {
                    id.to_owned()
                } else {
                    format!("{id}-{index}")
                },
                (middle, baseline),
                runs.clone(),
                TextAnchor::Middle,
                0.0,
                "chart-data-label",
            ));
            baseline += self.below[index];
        }
    }
}

/// What a legend shows before a name.
#[derive(Clone, Debug)]
pub(super) struct Key {
    pub fill: Paint,
    pub line: Stroke,
    /// A line, with its marker, in place of a box.
    pub drawn: bool,
    pub mark: Option<Mark>,
}

/// The length of the line that stands for a line series.
const LINE_KEY: f64 = 19.2;
const DASHED_KEY: f64 = 25.2;

impl Key {
    /// How wide the key is beside lines of text `line` high, and how far
    /// from it.
    pub fn size(&self, line: f64, share: f64) -> (f64, f64) {
        if !self.drawn || !is_drawn(&self.line) {
            // A marker by itself takes no more room than a box.
            (line * 0.45, line * 0.2)
        } else if self.line.dash_array.is_empty() {
            (LINE_KEY * share, 2.1)
        } else {
            (DASHED_KEY * share, 2.8)
        }
    }

    /// Draws the key `width` wide, for text of `size` on `baseline`.
    pub fn push(
        &self,
        id: String,
        (left, baseline): (f64, f64),
        size: f64,
        [width, tall]: [f64; 2],
        nodes: &mut Vec<Node>,
    ) {
        if !self.drawn {
            push_box(
                &Shape {
                    fill: Some(self.fill.clone()),
                    line: Some(self.line.clone()),
                    line_width: None,
                },
                [left, baseline - tall, width, tall],
                id,
                "chart-legend-swatch",
                nodes,
            );
            return;
        }
        let middle = baseline - size * 0.3;
        if is_drawn(&self.line) {
            nodes.push(path_node(
                id.clone(),
                format!(
                    "M {} {} H {}",
                    number(left),
                    number(middle),
                    number(left + width)
                ),
                Paint::None,
                self.line.clone(),
                "chart-legend-swatch",
            ));
        }
        if let Some(mark) = &self.mark {
            let mark = Mark {
                size: mark.size.min(size * 0.49),
                ..mark.clone()
            };
            nodes.push(mark.node(
                format!("{id}-marker"),
                (left + width / 2.0, middle),
                "chart-legend-swatch",
            ));
        }
    }
}
