//! Turning placements into frames, text into lines, and connectors into
//! routes, all in page points.
//!
//! Text is measured with fixed per-character widths rather than real fonts,
//! so the layout is the same on every machine and in the browser. The
//! native export measures the drawn text again with the fonts it has and
//! reports what still runs over.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::assets::{LoadedAsset, pointer_token};
use super::model::{
    Align, Arrow, Direction, Element, ElementKind, FontWeight, Overflow, Routing, ShapeKind, Side,
    VerticalAlign, VisualSpec,
};
use super::theme::ResolvedTheme;
use super::validate::{Diagnostic, Severity, diagnostic};

/// An axis-aligned box.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Frame {
    fn right(&self) -> f64 {
        self.x + self.width
    }

    fn bottom(&self) -> f64 {
        self.y + self.height
    }

    fn center(&self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    fn inset(&self, horizontal: f64, vertical: f64) -> Frame {
        Frame {
            x: self.x + horizontal,
            y: self.y + vertical,
            width: (self.width - 2.0 * horizontal).max(1.0),
            height: (self.height - 2.0 * vertical).max(1.0),
        }
    }

    /// This frame divided by `unit`, rounded to 1/1000 so the sidecar reads
    /// the same on every machine.
    #[must_use]
    pub fn in_units(&self, unit: f64) -> Frame {
        let round = |value: f64| (value / unit * 1000.0).round() / 1000.0;
        Frame {
            x: round(self.x),
            y: round(self.y),
            width: round(self.width),
            height: round(self.height),
        }
    }
}

/// Text broken into lines and placed in its box.
#[derive(Clone, Debug)]
pub(crate) struct TextLayout {
    pub lines: Vec<String>,
    pub font_size: f64,
    /// Distance between baselines.
    pub line_gap: f64,
    pub bold: bool,
    pub italic: bool,
    pub align: Align,
    /// The x the lines are anchored at.
    pub x: f64,
    pub first_baseline: f64,
    /// Where the text is meant to stay.
    pub area: Frame,
    pub clip: bool,
}

/// A connector's drawn line.
#[derive(Clone, Debug)]
pub(crate) struct Route {
    /// The line, shortened where an arrowhead takes over.
    pub line: Vec<(f64, f64)>,
    /// The full route from end to end, as the sidecar records it.
    pub full: Vec<(f64, f64)>,
    /// Arrowheads: tip and the two base corners.
    pub heads: Vec<[(f64, f64); 3]>,
    pub from: String,
    pub to: String,
    pub relation: Option<String>,
}

pub(crate) struct Layout {
    pub frames: HashMap<String, Frame>,
    pub texts: HashMap<String, TextLayout>,
    pub routes: HashMap<String, Route>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Widths of characters in ems, the same everywhere.
pub(crate) fn text_width(text: &str, size: f64, bold: bool) -> f64 {
    let ems = text
        .chars()
        .map(crate::ooxml::text_advance_factor)
        .sum::<f64>();
    ems * size * if bold { 1.06 } else { 1.0 }
}

fn is_wide(character: char) -> bool {
    crate::ooxml::text_advance_factor(character) >= 1.0
}

/// Characters a line should not start with.
fn no_start(character: char) -> bool {
    "、。，．・：；？！ー）」』】〕〉》｝］…‥ゝゞヽヾぁぃぅぇぉっゃゅょァィゥェォッャュョ,.;:!?)]}%"
        .contains(character)
}

/// Characters a line should not end with.
fn no_end(character: char) -> bool {
    "（「『【〔〈《｛［([{".contains(character)
}

/// Breaks `text` into lines no wider than `width`: at spaces, between
/// characters of scripts written without spaces, and inside a word only
/// when the word alone is wider than the line.
pub(crate) fn wrap(text: &str, width: f64, size: f64, bold: bool) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let paragraph = paragraph.trim_end_matches('\r');
        // Units that are not split: a word with its trailing spaces, or one
        // wide character with any punctuation that must stay beside it.
        let mut units: Vec<String> = Vec::new();
        let mut current = String::new();
        for character in paragraph.chars() {
            let joins_previous = no_start(character)
                || current.chars().last().is_some_and(no_end)
                || (current.chars().last().is_some_and(char::is_whitespace)
                    && character.is_whitespace());
            if character.is_whitespace() {
                current.push(character);
                continue;
            }
            let previous_ends_unit = current
                .chars()
                .last()
                .is_some_and(|last| last.is_whitespace() || is_wide(last) || is_wide(character));
            if !current.is_empty() && previous_ends_unit && !joins_previous {
                units.push(std::mem::take(&mut current));
            }
            current.push(character);
        }
        if !current.is_empty() {
            units.push(current);
        }
        let mut line = String::new();
        for unit in units {
            let candidate = format!("{line}{unit}");
            if line.is_empty() || text_width(candidate.trim_end(), size, bold) <= width {
                line = candidate;
            } else {
                lines.push(line.trim_end().to_owned());
                line = unit;
            }
            // A unit wider than the line on its own is cut where it must be.
            while text_width(line.trim_end(), size, bold) > width && line.chars().count() > 1 {
                let mut head = String::new();
                for character in line.chars() {
                    if !head.is_empty()
                        && text_width(&format!("{head}{character}"), size, bold) > width
                    {
                        break;
                    }
                    head.push(character);
                }
                let rest = line[head.len()..].to_owned();
                if rest.is_empty() {
                    break;
                }
                lines.push(head.trim_end().to_owned());
                line = rest;
            }
        }
        lines.push(line.trim_end().to_owned());
    }
    lines
}

struct TextStyle {
    size: f64,
    line_height: f64,
    bold: bool,
    italic: bool,
    align: Align,
    valign: VerticalAlign,
    overflow: Overflow,
    padding: f64,
}

/// The longest default width of a shape, and the widest a free text line
/// grows before it wraps.
const MAX_SHAPE_AUTO_WIDTH: f64 = 200.0;
const MIN_SHAPE_AUTO_WIDTH: f64 = 96.0;
const MIN_SHAPE_AUTO_HEIGHT: f64 = 44.0;
const MAX_TEXT_AUTO_WIDTH: f64 = 360.0;
const MAX_IMAGE_AUTO_SIDE: f64 = 240.0;
const CONNECTOR_LABEL_WIDTH: f64 = 160.0;
/// Room added to a width worked out from the text, because real fonts are
/// often a little wider than the estimate.
const AUTO_WIDTH_SLACK: f64 = 1.08;

pub(crate) struct Arranger<'a> {
    spec: &'a VisualSpec,
    theme: &'a ResolvedTheme,
    assets: &'a std::collections::BTreeMap<String, LoadedAsset>,
    unit: f64,
    sizes: HashMap<String, (f64, f64)>,
    offsets: HashMap<String, (f64, f64)>,
    /// Each element's JSON Pointer, for diagnostics.
    paths: HashMap<String, String>,
    layout: Layout,
}

fn pointers(elements: &[Element], path: &str, out: &mut HashMap<String, String>) {
    for (index, element) in elements.iter().enumerate() {
        let here = format!("{path}/{index}");
        pointers(&element.children, &format!("{here}/children"), out);
        out.entry(element.id.clone()).or_insert(here);
    }
}

impl<'a> Arranger<'a> {
    pub(crate) fn run(
        spec: &'a VisualSpec,
        theme: &'a ResolvedTheme,
        assets: &'a std::collections::BTreeMap<String, LoadedAsset>,
    ) -> Layout {
        let mut arranger = Self {
            spec,
            theme,
            assets,
            unit: spec.units.points(),
            sizes: HashMap::new(),
            offsets: HashMap::new(),
            paths: HashMap::new(),
            layout: Layout {
                frames: HashMap::new(),
                texts: HashMap::new(),
                routes: HashMap::new(),
                diagnostics: Vec::new(),
            },
        };
        pointers(&spec.elements, "/elements", &mut arranger.paths);
        for element in &spec.elements {
            arranger.measure(element);
            let placement = spec.placement.get(&element.id);
            let offset = (
                placement.and_then(|p| p.x).unwrap_or(0.0) * arranger.unit,
                placement.and_then(|p| p.y).unwrap_or(0.0) * arranger.unit,
            );
            arranger.offsets.insert(element.id.clone(), offset);
        }
        arranger.place(&spec.elements, (0.0, 0.0));
        arranger.texts(&spec.elements);
        arranger.routes();
        arranger.check_canvas(&spec.elements, "/elements");
        arranger.layout
    }

    fn style(&self, element: &Element) -> TextStyle {
        let style = &element.style;
        let (align, valign, bold, size_factor, padding) = match element.kind {
            ElementKind::Text => (Align::Start, VerticalAlign::Top, false, 1.0, 0.0),
            ElementKind::Shape | ElementKind::Image => (
                Align::Center,
                VerticalAlign::Middle,
                false,
                1.0,
                self.theme.padding,
            ),
            ElementKind::Group => (
                Align::Start,
                VerticalAlign::Top,
                true,
                1.0,
                self.theme.padding,
            ),
            ElementKind::Connector => (Align::Center, VerticalAlign::Middle, false, 0.9, 2.0),
        };
        TextStyle {
            size: style
                .font_size
                .map_or(self.theme.font_size * size_factor, |size| size * self.unit),
            line_height: self.theme.line_height,
            bold: style
                .font_weight
                .map_or(bold, |weight| weight == FontWeight::Bold),
            italic: style.italic.unwrap_or(false),
            align: style.align.unwrap_or(align),
            valign: style.valign.unwrap_or(valign),
            overflow: style.overflow.unwrap_or(Overflow::Shrink),
            padding: style.padding.map_or(padding, |padding| padding * self.unit),
        }
    }

    fn explicit_size(&self, element: &Element) -> (Option<f64>, Option<f64>) {
        let placement = self.spec.placement.get(&element.id);
        (
            placement
                .and_then(|p| p.width)
                .map(|value| value * self.unit),
            placement
                .and_then(|p| p.height)
                .map(|value| value * self.unit),
        )
    }

    fn group_padding(&self, element: &Element) -> (f64, f64) {
        let layout = self
            .spec
            .placement
            .get(&element.id)
            .and_then(|placement| placement.layout.as_ref());
        let padding = layout
            .and_then(|layout| layout.padding)
            .map_or(self.theme.padding * 2.0, |value| value * self.unit);
        let gap = layout
            .and_then(|layout| layout.gap)
            .map_or(self.theme.padding * 2.0, |value| value * self.unit);
        (padding, gap)
    }

    /// Height of a group's label band, 0 without a label.
    fn label_band(&self, element: &Element) -> f64 {
        match element.text.as_deref() {
            Some(text) if !text.trim().is_empty() => {
                let style = self.style(element);
                let lines = text.split('\n').count() as f64;
                lines * style.size * style.line_height + style.padding
            }
            _ => 0.0,
        }
    }

    /// Works out the size of `element` and, for a group, where its children
    /// sit relative to it.
    fn measure(&mut self, element: &Element) -> (f64, f64) {
        let (width, height) = self.explicit_size(element);
        let size = match element.kind {
            ElementKind::Connector => (0.0, 0.0),
            ElementKind::Text => {
                let style = self.style(element);
                let text = element.text.as_deref().unwrap_or("");
                let width = width.unwrap_or_else(|| {
                    text.split('\n')
                        .map(|line| text_width(line, style.size, style.bold))
                        .fold(0.0, f64::max)
                        .min(MAX_TEXT_AUTO_WIDTH)
                        .max(style.size)
                        * AUTO_WIDTH_SLACK
                        + 2.0 * style.padding
                });
                let height = height.unwrap_or_else(|| {
                    let lines = wrap(text, width - 2.0 * style.padding, style.size, style.bold);
                    lines.len() as f64 * style.size * style.line_height + 2.0 * style.padding
                });
                (width, height)
            }
            ElementKind::Shape => {
                let style = self.style(element);
                let text = element.text.as_deref().unwrap_or("");
                let width = width.unwrap_or_else(|| {
                    let longest = text
                        .split('\n')
                        .map(|line| text_width(line, style.size, style.bold))
                        .fold(0.0, f64::max);
                    (longest * AUTO_WIDTH_SLACK / shape_text_share(element.shape)
                        + 2.0 * style.padding)
                        .clamp(MIN_SHAPE_AUTO_WIDTH, MAX_SHAPE_AUTO_WIDTH)
                });
                let height = height.unwrap_or_else(|| {
                    let share = shape_text_share(element.shape);
                    let lines = if text.is_empty() {
                        0
                    } else {
                        wrap(
                            text,
                            width * share - 2.0 * style.padding,
                            style.size,
                            style.bold,
                        )
                        .len()
                    };
                    ((lines as f64 * style.size * style.line_height) / share + 2.0 * style.padding)
                        .max(MIN_SHAPE_AUTO_HEIGHT)
                });
                (width, height)
            }
            ElementKind::Image => {
                let natural = element
                    .asset
                    .as_deref()
                    .and_then(|asset| self.assets.get(asset))
                    .map_or((96.0, 72.0), |asset| {
                        (asset.width * 0.75, asset.height * 0.75)
                    });
                match (width, height) {
                    (Some(width), Some(height)) => (width, height),
                    (Some(width), None) => (width, width * natural.1 / natural.0),
                    (None, Some(height)) => (height * natural.0 / natural.1, height),
                    (None, None) => {
                        let scale = (MAX_IMAGE_AUTO_SIDE / natural.0.max(natural.1)).min(1.0);
                        (natural.0 * scale, natural.1 * scale)
                    }
                }
            }
            ElementKind::Group => self.measure_group(element, width, height),
        };
        self.sizes.insert(element.id.clone(), size);
        size
    }

    fn measure_group(
        &mut self,
        element: &Element,
        width: Option<f64>,
        height: Option<f64>,
    ) -> (f64, f64) {
        let (padding, gap) = self.group_padding(element);
        let top = padding + self.label_band(element);
        let layout = self
            .spec
            .placement
            .get(&element.id)
            .and_then(|placement| placement.layout.clone());
        let mut flowed = Vec::new();
        let mut right: f64 = 0.0;
        let mut bottom: f64 = 0.0;
        for child in &element.children {
            if child.kind == ElementKind::Connector {
                continue;
            }
            let size = self.measure(child);
            let placement = self.spec.placement.get(&child.id);
            match placement.and_then(|p| Some((p.x?, p.y?))) {
                Some((x, y)) => {
                    let offset = (x * self.unit, y * self.unit);
                    self.offsets.insert(child.id.clone(), offset);
                    right = right.max(offset.0 + size.0);
                    bottom = bottom.max(offset.1 + size.1);
                }
                None => flowed.push((child.id.clone(), size)),
            }
        }
        if let Some(layout) = layout {
            let columns = match layout.direction {
                Direction::Row => flowed.len().max(1),
                Direction::Column => 1,
                Direction::Grid => layout.columns.map_or_else(
                    || (flowed.len() as f64).sqrt().ceil().max(1.0) as usize,
                    |columns| columns.max(1) as usize,
                ),
            };
            let rows = flowed.len().div_ceil(columns);
            let mut column_widths = vec![0.0f64; columns];
            let mut row_heights = vec![0.0f64; rows];
            for (index, (_, size)) in flowed.iter().enumerate() {
                column_widths[index % columns] = column_widths[index % columns].max(size.0);
                row_heights[index / columns] = row_heights[index / columns].max(size.1);
            }
            for (index, (id, size)) in flowed.iter().enumerate() {
                let (column, row) = (index % columns, index / columns);
                let x = padding + column_widths[..column].iter().sum::<f64>() + gap * column as f64;
                let y = top + row_heights[..row].iter().sum::<f64>() + gap * row as f64;
                // Children in a row share a centre line; in a column or
                // grid they share a left edge.
                let y = if layout.direction == Direction::Row {
                    y + (row_heights[row] - size.1) / 2.0
                } else {
                    y
                };
                self.offsets.insert(id.clone(), (x, y));
                right = right.max(x + size.0);
                bottom = bottom.max(y + size.1);
            }
        }
        let label_width = element.text.as_deref().map_or(0.0, |text| {
            let style = self.style(element);
            text.split('\n')
                .map(|line| text_width(line, style.size, style.bold))
                .fold(0.0, f64::max)
                + 2.0 * style.padding
        });
        (
            width.unwrap_or((right + padding).max(label_width).max(1.0)),
            height.unwrap_or((bottom + padding).max(top + padding).max(1.0)),
        )
    }

    fn place(&mut self, elements: &[Element], origin: (f64, f64)) {
        for element in elements {
            if element.kind == ElementKind::Connector {
                continue;
            }
            let offset = self.offsets.get(&element.id).copied().unwrap_or((0.0, 0.0));
            let size = self.sizes.get(&element.id).copied().unwrap_or((1.0, 1.0));
            let frame = Frame {
                x: origin.0 + offset.0,
                y: origin.1 + offset.1,
                width: size.0,
                height: size.1,
            };
            self.layout.frames.insert(element.id.clone(), frame);
            self.place(&element.children, (frame.x, frame.y));
        }
    }

    fn texts(&mut self, elements: &[Element]) {
        for element in elements {
            self.texts(&element.children);
            let Some(text) = element
                .text
                .as_deref()
                .filter(|text| !text.trim().is_empty())
            else {
                continue;
            };
            let frame = match element.kind {
                ElementKind::Connector | ElementKind::Image => continue,
                _ => match self.layout.frames.get(&element.id) {
                    Some(frame) => *frame,
                    None => continue,
                },
            };
            let style = self.style(element);
            let area = match element.kind {
                ElementKind::Shape => {
                    let share = shape_text_share(element.shape);
                    let inner = frame.inset(
                        frame.width * (1.0 - share) / 2.0,
                        frame.height * (1.0 - share) / 2.0,
                    );
                    inner.inset(style.padding, style.padding)
                }
                ElementKind::Group => {
                    let band = self.label_band(element);
                    Frame {
                        x: frame.x + style.padding,
                        y: frame.y + style.padding / 2.0,
                        width: (frame.width - 2.0 * style.padding).max(1.0),
                        height: band.max(1.0),
                    }
                }
                _ => frame.inset(style.padding, style.padding),
            };
            let layout = self.fit(&element.id, text, area, &style);
            self.layout.texts.insert(element.id.clone(), layout);
        }
    }

    fn fit(&mut self, id: &str, text: &str, area: Frame, style: &TextStyle) -> TextLayout {
        let path = self.paths.get(id).map_or_else(
            || format!("/elements/{}", pointer_token(id)),
            |path| format!("{path}/text"),
        );
        let mut size = style.size;
        let smallest = (style.size * 0.6).max(4.0).min(style.size);
        let mut lines;
        let mut shrunk = false;
        loop {
            lines = wrap(text, area.width, size, style.bold);
            let height = lines.len() as f64 * size * style.line_height;
            let widest = lines
                .iter()
                .map(|line| text_width(line, size, style.bold))
                .fold(0.0, f64::max);
            let fits = height <= area.height + 0.01 && widest <= area.width + 0.01;
            if fits || style.overflow != Overflow::Shrink || size <= smallest {
                break;
            }
            size = (size - style.size * 0.05).max(smallest);
            shrunk = true;
        }
        let line_gap = size * style.line_height;
        let block = lines.len() as f64 * line_gap;
        let widest = lines
            .iter()
            .map(|line| text_width(line, size, style.bold))
            .fold(0.0, f64::max);
        let overflows = block > area.height + 0.01 || widest > area.width + 0.01;
        if shrunk {
            self.layout.diagnostics.push(diagnostic(
                Severity::Warning,
                "text-shrunk",
                path.clone(),
                Some(id),
                format!(
                    "the text of {id:?} was made {:.0} % of its size to fit its frame",
                    size / style.size * 100.0
                ),
                Some("make the frame larger or the text shorter to keep the size"),
            ));
        }
        if overflows {
            let (code, what) = if style.overflow == Overflow::Clip {
                ("text-clipped", "is cut off at its frame")
            } else {
                ("text-overflow", "runs out of its frame")
            };
            self.layout.diagnostics.push(diagnostic(
                Severity::Warning,
                code,
                path,
                Some(id),
                format!(
                    "the text of {id:?} needs about {:.0} x {:.0} pt and has {:.0} x {:.0} pt; it {what}",
                    widest,
                    block,
                    area.width,
                    area.height
                ),
                Some("make the frame larger, the text shorter, or the font smaller"),
            ));
        }
        // Text cut at its frame keeps its beginning in view.
        let valign = if overflows && style.overflow == Overflow::Clip {
            VerticalAlign::Top
        } else {
            style.valign
        };
        let first_top = match valign {
            VerticalAlign::Top => area.y,
            VerticalAlign::Middle => area.y + (area.height - block) / 2.0,
            VerticalAlign::Bottom => area.bottom() - block,
        };
        // The baseline sits about 80 % of the way down the em box, which
        // is itself centred in the line.
        let first_baseline = first_top + (line_gap - size) / 2.0 + size * 0.86;
        let x = match style.align {
            Align::Start => area.x,
            Align::Center => area.x + area.width / 2.0,
            Align::End => area.right(),
        };
        TextLayout {
            lines,
            font_size: size,
            line_gap,
            bold: style.bold,
            italic: style.italic,
            align: style.align,
            x,
            first_baseline,
            area,
            clip: style.overflow == Overflow::Clip,
        }
    }

    fn routes(&mut self) {
        let spec = self.spec;
        for (element, _) in spec.walk() {
            if element.kind != ElementKind::Connector {
                continue;
            }
            let relation = element
                .relation
                .as_deref()
                .and_then(|id| spec.relations.iter().find(|relation| relation.id == id));
            let from_id = element
                .from
                .as_ref()
                .map(|endpoint| endpoint.element().to_owned())
                .or_else(|| relation.map(|relation| relation.from.clone()));
            let to_id = element
                .to
                .as_ref()
                .map(|endpoint| endpoint.element().to_owned())
                .or_else(|| relation.map(|relation| relation.to.clone()));
            let (Some(from_id), Some(to_id)) = (from_id, to_id) else {
                continue;
            };
            let (Some(a), Some(b)) = (
                self.layout.frames.get(&from_id).copied(),
                self.layout.frames.get(&to_id).copied(),
            ) else {
                continue;
            };
            let (auto_a, auto_b) = facing_sides(a, b);
            let side_a = match element.from.as_ref().map(super::model::Endpoint::side) {
                Some(Side::Auto) | None => auto_a,
                Some(side) => side,
            };
            let side_b = match element.to.as_ref().map(super::model::Endpoint::side) {
                Some(Side::Auto) | None => auto_b,
                Some(side) => side,
            };
            let start = side_point(a, side_a);
            let end = side_point(b, side_b);
            let full = match element.routing.unwrap_or_default() {
                Routing::Straight => vec![start, end],
                Routing::Elbow => elbow(start, side_a, end, side_b),
            };
            let stroke = element
                .style
                .stroke_width
                .map_or(self.theme.stroke_width, |width| width * self.unit);
            let length = 4.0 + 3.0 * stroke;
            let mut line = full.clone();
            let mut heads = Vec::new();
            let arrow = element.arrow.unwrap_or_default();
            if matches!(arrow, Arrow::End | Arrow::Both)
                && let Some(head) = arrowhead(&mut line, length, true)
            {
                heads.push(head);
            }
            if matches!(arrow, Arrow::Start | Arrow::Both)
                && let Some(head) = arrowhead(&mut line, length, false)
            {
                heads.push(head);
            }
            if let Some(text) = element
                .text
                .as_deref()
                .filter(|text| !text.trim().is_empty())
            {
                let style = self.style(element);
                let (mx, my) = midpoint(&full);
                let lines = wrap(text, CONNECTOR_LABEL_WIDTH, style.size, style.bold);
                let width = lines
                    .iter()
                    .map(|line| text_width(line, style.size, style.bold))
                    .fold(0.0, f64::max)
                    * AUTO_WIDTH_SLACK
                    + 2.0 * style.padding;
                let height =
                    lines.len() as f64 * style.size * style.line_height + 2.0 * style.padding;
                let area = Frame {
                    x: mx - width / 2.0,
                    y: my - height / 2.0,
                    width,
                    height,
                };
                let layout = self.fit(
                    &element.id,
                    text,
                    area.inset(style.padding, style.padding),
                    &style,
                );
                self.layout.frames.insert(element.id.clone(), area);
                self.layout.texts.insert(element.id.clone(), layout);
            } else {
                let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
                for (x, y) in &full {
                    x0 = x0.min(*x);
                    y0 = y0.min(*y);
                    x1 = x1.max(*x);
                    y1 = y1.max(*y);
                }
                self.layout.frames.insert(
                    element.id.clone(),
                    Frame {
                        x: x0,
                        y: y0,
                        width: x1 - x0,
                        height: y1 - y0,
                    },
                );
            }
            self.layout.routes.insert(
                element.id.clone(),
                Route {
                    line,
                    full,
                    heads,
                    from: from_id,
                    to: to_id,
                    relation: element.relation.clone(),
                },
            );
        }
    }

    fn check_canvas(&mut self, elements: &[Element], path: &str) {
        let width = self.spec.canvas.width * self.unit;
        let height = self.spec.canvas.height * self.unit;
        for (index, element) in elements.iter().enumerate() {
            let here = format!("{path}/{index}");
            let Some(frame) = self.layout.frames.get(&element.id).copied() else {
                continue;
            };
            let tolerance = 0.5;
            if frame.x < -tolerance
                || frame.y < -tolerance
                || frame.right() > width + tolerance
                || frame.bottom() > height + tolerance
            {
                self.layout.diagnostics.push(diagnostic(
                    Severity::Warning,
                    "outside-canvas",
                    here,
                    Some(&element.id),
                    format!(
                        "{:?} reaches past the canvas ({:.0}, {:.0} to {:.0}, {:.0} pt on a {:.0} x {:.0} pt page) and is cut off in every output",
                        element.id,
                        frame.x,
                        frame.y,
                        frame.right(),
                        frame.bottom(),
                        width,
                        height
                    ),
                    Some("move it, make it smaller, or enlarge the canvas"),
                ));
                // Its children are cut with it; one finding is enough.
                continue;
            }
            self.check_canvas(&element.children, &format!("{here}/children"));
        }
    }
}

/// The share of a shape's width and height that text may use.
fn shape_text_share(shape: Option<ShapeKind>) -> f64 {
    match shape.unwrap_or_default() {
        ShapeKind::Diamond => 0.55,
        ShapeKind::Ellipse => 0.72,
        _ => 1.0,
    }
}

fn facing_sides(a: Frame, b: Frame) -> (Side, Side) {
    let (ax, ay) = a.center();
    let (bx, by) = b.center();
    let (dx, dy) = (bx - ax, by - ay);
    let horizontal =
        dx.abs() / (a.width + b.width).max(1.0) >= dy.abs() / (a.height + b.height).max(1.0);
    match (horizontal, dx >= 0.0, dy >= 0.0) {
        (true, true, _) => (Side::Right, Side::Left),
        (true, false, _) => (Side::Left, Side::Right),
        (false, _, true) => (Side::Bottom, Side::Top),
        (false, _, false) => (Side::Top, Side::Bottom),
    }
}

fn side_point(frame: Frame, side: Side) -> (f64, f64) {
    let (cx, cy) = frame.center();
    match side {
        Side::Top => (cx, frame.y),
        Side::Bottom => (cx, frame.bottom()),
        Side::Left => (frame.x, cy),
        Side::Right => (frame.right(), cy),
        Side::Auto => (cx, cy),
    }
}

fn horizontal(side: Side) -> bool {
    matches!(side, Side::Left | Side::Right)
}

fn elbow(start: (f64, f64), from: Side, end: (f64, f64), to: Side) -> Vec<(f64, f64)> {
    let mut points = vec![start];
    match (horizontal(from), horizontal(to)) {
        (true, true) => {
            let mx = (start.0 + end.0) / 2.0;
            points.push((mx, start.1));
            points.push((mx, end.1));
        }
        (false, false) => {
            let my = (start.1 + end.1) / 2.0;
            points.push((start.0, my));
            points.push((end.0, my));
        }
        (true, false) => points.push((end.0, start.1)),
        (false, true) => points.push((start.0, end.1)),
    }
    points.push(end);
    points.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6);
    points
}

/// Takes `length` off one end of the line for an arrowhead and returns the
/// head, or `None` when the last segment is too short to carry one.
fn arrowhead(line: &mut [(f64, f64)], length: f64, at_end: bool) -> Option<[(f64, f64); 3]> {
    if line.len() < 2 {
        return None;
    }
    let (tip_index, before_index) = if at_end {
        (line.len() - 1, line.len() - 2)
    } else {
        (0, 1)
    };
    let tip = line[tip_index];
    let before = line[before_index];
    let (dx, dy) = (tip.0 - before.0, tip.1 - before.1);
    let distance = (dx * dx + dy * dy).sqrt();
    if distance < length * 1.2 {
        return None;
    }
    let (ux, uy) = (dx / distance, dy / distance);
    let base = (tip.0 - ux * length, tip.1 - uy * length);
    let half = length * 0.45;
    line[tip_index] = base;
    Some([
        tip,
        (base.0 - uy * half, base.1 + ux * half),
        (base.0 + uy * half, base.1 - ux * half),
    ])
}

fn midpoint(points: &[(f64, f64)]) -> (f64, f64) {
    let lengths = points
        .windows(2)
        .map(|pair| ((pair[1].0 - pair[0].0).powi(2) + (pair[1].1 - pair[0].1).powi(2)).sqrt())
        .collect::<Vec<_>>();
    let mut remaining = lengths.iter().sum::<f64>() / 2.0;
    for (pair, length) in points.windows(2).zip(&lengths) {
        if remaining <= *length && *length > 0.0 {
            let t = remaining / length;
            return (
                pair[0].0 + (pair[1].0 - pair[0].0) * t,
                pair[0].1 + (pair[1].1 - pair[0].1) * t,
            );
        }
        remaining -= length;
    }
    points.first().copied().unwrap_or((0.0, 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_words_and_scripts_without_spaces() {
        let lines = wrap(
            "Application load balancer in front of the web tier",
            120.0,
            10.0,
            false,
        );
        assert!(lines.len() > 1, "{lines:?}");
        for line in &lines {
            assert!(text_width(line, 10.0, false) <= 120.0, "{line}");
        }
        let lines = wrap("注文データを読み書きするデータベース。", 60.0, 10.0, false);
        assert!(lines.len() > 1, "{lines:?}");
        assert!(
            lines.iter().all(|line| !line.starts_with('。')),
            "{lines:?}"
        );
        assert_eq!(wrap("one\ntwo", 500.0, 10.0, false), ["one", "two"]);
        let lines = wrap("Supercalifragilisticexpialidocious", 60.0, 10.0, false);
        assert!(lines.len() > 1 && lines.concat() == "Supercalifragilisticexpialidocious");
    }

    #[test]
    fn elbow_routes_are_orthogonal() {
        let points = elbow((0.0, 0.0), Side::Right, (100.0, 50.0), Side::Left);
        assert_eq!(
            points,
            [(0.0, 0.0), (50.0, 0.0), (50.0, 50.0), (100.0, 50.0)]
        );
        for pair in points.windows(2) {
            assert!(pair[0].0 == pair[1].0 || pair[0].1 == pair[1].1);
        }
    }
}
