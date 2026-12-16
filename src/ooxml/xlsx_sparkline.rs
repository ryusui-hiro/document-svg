//! Excel 2010 sparklines: the small line, column and win/loss charts drawn
//! inside a cell, stored in a worksheet's `x14:sparklineGroups` extension.

use std::collections::HashMap;

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::error::{Error, Result};
use crate::ir::{IDENTITY, LineCap, LineJoin, Node, Paint, SourceMeta, Stroke};
use crate::ooxml::{attribute, local_name};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SparklineKind {
    #[default]
    Line,
    Column,
    /// `stacked`: every positive point is the same bar up, every negative
    /// one the same bar down.
    WinLoss,
}

/// How a missing value is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum EmptyCells {
    #[default]
    Gap,
    Zero,
    /// A line joins the points either side.
    Span,
}

/// Where a vertical axis bound comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum AxisBound {
    /// Each sparkline's own extreme.
    #[default]
    Individual,
    /// The extreme over the whole group.
    Group,
    Custom(f64),
}

#[derive(Clone, Debug)]
pub(super) struct SparklineGroup {
    pub kind: SparklineKind,
    pub series: String,
    pub negative: String,
    pub axis: String,
    pub markers: String,
    pub first: String,
    pub last: String,
    pub high: String,
    pub low: String,
    pub show_markers: bool,
    pub show_first: bool,
    pub show_last: bool,
    pub show_high: bool,
    pub show_low: bool,
    pub show_negative: bool,
    pub show_axis: bool,
    pub line_weight: f64,
    pub empty_cells: EmptyCells,
    pub minimum: AxisBound,
    pub maximum: AxisBound,
    /// `displayHidden`: values in hidden rows and columns are plotted too.
    pub display_hidden: bool,
    pub right_to_left: bool,
    /// None means ordinal. An empty reference means a requested but missing axis.
    pub date_reference: Option<String>,
    /// Whole-day offsets from the first date, shared across the group.
    pub day_offsets: Vec<f64>,
    pub sparklines: Vec<Sparkline>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Sparkline {
    /// The data, such as `Sales!B2:M2`.
    pub reference: String,
    /// The 1-based row and column of the cell it is drawn in.
    pub target: (usize, usize),
    pub values: Vec<Option<f64>>,
    pub date_aligned: bool,
}

impl Default for SparklineGroup {
    fn default() -> Self {
        Self {
            kind: SparklineKind::Line,
            // Excel's defaults: a dark blue line, red for the rest.
            series: "#376092".into(),
            negative: "#D00000".into(),
            axis: "#000000".into(),
            markers: "#D00000".into(),
            first: "#D00000".into(),
            last: "#D00000".into(),
            high: "#D00000".into(),
            low: "#D00000".into(),
            show_markers: false,
            show_first: false,
            show_last: false,
            show_high: false,
            show_low: false,
            show_negative: false,
            show_axis: false,
            line_weight: 0.75,
            empty_cells: EmptyCells::Gap,
            minimum: AxisBound::Individual,
            maximum: AxisBound::Individual,
            display_hidden: false,
            right_to_left: false,
            date_reference: None,
            day_offsets: Vec::new(),
            sparklines: Vec::new(),
        }
    }
}

fn flag(start: &quick_xml::events::BytesStart<'_>, name: &[u8]) -> bool {
    attribute(start, name).is_some_and(|value| value == "1" || value == "true")
}

/// A colour element (`x14:colorSeries rgb="FF376092"` or `theme="4"
/// tint="-0.5"`) as `#RRGGBB`.
fn color(
    start: &quick_xml::events::BytesStart<'_>,
    theme: &HashMap<String, String>,
) -> Option<String> {
    if let Some(rgb) = attribute(start, b"rgb") {
        let hex = rgb.trim();
        let hex = if hex.len() == 8 { &hex[2..] } else { hex };
        return (hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| format!("#{}", hex.to_ascii_uppercase()));
    }
    let index = attribute(start, b"theme")?.parse::<usize>().ok()?;
    // SpreadsheetML numbers the theme colours with the light and dark pairs
    // swapped relative to the theme part.
    let name = [
        "lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5",
        "accent6", "hlink", "folHlink",
    ]
    .get(index)?;
    let base = theme.get(*name)?;
    let tint = attribute(start, b"tint")
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(0.0);
    Some(apply_tint(base, tint))
}

/// Excel's tint: towards black for a negative value, towards white for a
/// positive one, in lightness.
fn apply_tint(hex: &str, tint: f64) -> String {
    let channel = |index: usize| {
        u8::from_str_radix(hex.get(1 + index * 2..3 + index * 2).unwrap_or("00"), 16).unwrap_or(0)
            as f64
            / 255.0
    };
    let (r, g, b) = (channel(0), channel(1), channel(2));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let mut lightness = (max + min) / 2.0;
    let delta = max - min;
    let saturation = if delta == 0.0 {
        0.0
    } else {
        delta / (1.0 - (2.0 * lightness - 1.0).abs())
    };
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    lightness = if tint < 0.0 {
        lightness * (1.0 + tint)
    } else {
        lightness * (1.0 - tint) + tint
    }
    .clamp(0.0, 1.0);
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let x = chroma * (1.0 - ((hue / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = lightness - chroma / 2.0;
    let (r, g, b) = match hue as u32 / 60 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let byte = |value: f64| ((value + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    format!("#{:02X}{:02X}{:02X}", byte(r), byte(g), byte(b))
}

fn axis_bound(start: &quick_xml::events::BytesStart<'_>, kind: &[u8], manual: &[u8]) -> AxisBound {
    match attribute(start, kind).as_deref() {
        Some("group") => AxisBound::Group,
        Some("custom") => attribute(start, manual)
            .and_then(|value| value.parse::<f64>().ok())
            .map_or(AxisBound::Individual, AxisBound::Custom),
        _ => AxisBound::Individual,
    }
}

/// Every sparkline group of a worksheet.
pub(super) fn parse_sparkline_groups(
    xml: &[u8],
    theme: &HashMap<String, String>,
    max_events: usize,
) -> Result<Vec<SparklineGroup>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut groups = Vec::new();
    let mut group = None::<SparklineGroup>;
    let mut sparkline = None::<Sparkline>;
    let mut capture = None::<&'static str>;
    let mut text = String::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "XLSX sparkline event limit exceeded".into(),
            ));
        }
        let event = reader.read_event_into(&mut buffer)?;
        let (start, empty) = match &event {
            Event::Start(start) => (Some(start.clone()), false),
            Event::Empty(start) => (Some(start.clone()), true),
            _ => (None, false),
        };
        if let Some(start) = start {
            let qualified = start.name();
            match local_name(qualified.as_ref()) {
                b"sparklineGroup" => {
                    let mut new = SparklineGroup {
                        kind: match attribute(&start, b"type").as_deref() {
                            Some("column") => SparklineKind::Column,
                            Some("stacked") => SparklineKind::WinLoss,
                            _ => SparklineKind::Line,
                        },
                        date_reference: flag(&start, b"dateAxis").then(String::new),
                        show_markers: flag(&start, b"markers"),
                        show_first: flag(&start, b"first"),
                        show_last: flag(&start, b"last"),
                        show_high: flag(&start, b"high"),
                        show_low: flag(&start, b"low"),
                        show_negative: flag(&start, b"negative"),
                        show_axis: flag(&start, b"displayXAxis"),
                        display_hidden: flag(&start, b"displayHidden"),
                        right_to_left: flag(&start, b"rightToLeft"),
                        empty_cells: match attribute(&start, b"displayEmptyCellsAs").as_deref() {
                            Some("zero") => EmptyCells::Zero,
                            Some("span") => EmptyCells::Span,
                            _ => EmptyCells::Gap,
                        },
                        minimum: axis_bound(&start, b"minAxisType", b"manualMin"),
                        maximum: axis_bound(&start, b"maxAxisType", b"manualMax"),
                        ..SparklineGroup::default()
                    };
                    if let Some(weight) = attribute(&start, b"lineWeight")
                        .and_then(|value| value.parse::<f64>().ok())
                        .filter(|value| value.is_finite() && *value > 0.0)
                    {
                        new.line_weight = weight.min(20.0);
                    }
                    if empty {
                        groups.push(new);
                    } else {
                        group = Some(new);
                    }
                }
                name @ (b"colorSeries" | b"colorNegative" | b"colorAxis" | b"colorMarkers"
                | b"colorFirst" | b"colorLast" | b"colorHigh" | b"colorLow") => {
                    if let Some(group) = group.as_mut()
                        && let Some(value) = color(&start, theme)
                    {
                        let slot = match name {
                            b"colorSeries" => &mut group.series,
                            b"colorNegative" => &mut group.negative,
                            b"colorAxis" => &mut group.axis,
                            b"colorMarkers" => &mut group.markers,
                            b"colorFirst" => &mut group.first,
                            b"colorLast" => &mut group.last,
                            b"colorHigh" => &mut group.high,
                            _ => &mut group.low,
                        };
                        *slot = value;
                    }
                }
                b"sparkline" if group.is_some() && !empty => sparkline = Some(Sparkline::default()),
                b"f" if sparkline.is_some() && !empty => {
                    capture = Some("f");
                    text.clear();
                }
                b"f" if !empty && group.as_ref().is_some_and(|g| g.date_reference.is_some()) => {
                    capture = Some("dates");
                    text.clear();
                }
                b"sqref" if sparkline.is_some() && !empty => {
                    capture = Some("sqref");
                    text.clear();
                }
                _ => {}
            }
        }
        match event {
            Event::Text(value) if capture.is_some() => {
                text.push_str(&value.decode().map_err(|error| {
                    Error::InvalidInput(format!("invalid sparkline text: {error}"))
                })?);
            }
            Event::End(end) => match local_name(end.name().as_ref()) {
                b"f" if capture == Some("dates") => {
                    if let Some(group) = group.as_mut() {
                        group.date_reference = Some(text.trim().to_string());
                    }
                    capture = None;
                }
                b"f" | b"sqref" if capture.is_some() => {
                    if let Some(sparkline) = sparkline.as_mut() {
                        if capture == Some("f") {
                            sparkline.reference = text.trim().to_string();
                        } else if let Some(target) = parse_cell(text.trim()) {
                            sparkline.target = target;
                        }
                    }
                    capture = None;
                }
                b"sparkline" => {
                    if let (Some(group), Some(sparkline)) = (group.as_mut(), sparkline.take())
                        && sparkline.target != (0, 0)
                        && !sparkline.reference.is_empty()
                    {
                        group.sparklines.push(sparkline);
                    }
                }
                b"sparklineGroup" => {
                    if let Some(group) = group.take() {
                        groups.push(group);
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(groups)
}

fn parse_cell(reference: &str) -> Option<(usize, usize)> {
    let reference = reference.replace('$', "");
    let split = reference.find(|character: char| character.is_ascii_digit())?;
    let (letters, digits) = reference.split_at(split);
    let row = digits.parse::<usize>().ok()?;
    let mut column = 0usize;
    for byte in letters.bytes() {
        let upper = byte.to_ascii_uppercase();
        if !upper.is_ascii_uppercase() {
            return None;
        }
        column = column
            .checked_mul(26)?
            .checked_add((upper - b'A' + 1) as usize)?;
    }
    (row > 0 && column > 0).then_some((row, column))
}

impl SparklineGroup {
    pub fn dates_for(&self, sparkline: &Sparkline) -> Option<&[f64]> {
        (sparkline.date_aligned
            && self.day_offsets.len() >= 2
            && self.day_offsets.len() == sparkline.values.len()
            && sparkline.values.iter().all(Option::is_some)
            && !self.right_to_left
            && self.kind != SparklineKind::WinLoss)
            .then_some(&self.day_offsets)
    }

    /// The lowest and highest value over every sparkline of the group, for
    /// axes shared by the group.
    pub fn extent(&self) -> Option<(f64, f64)> {
        let values = self
            .sparklines
            .iter()
            .flat_map(|sparkline| sparkline.values.iter().flatten().copied());
        extent(values)
    }
}

fn extent(values: impl Iterator<Item = f64>) -> Option<(f64, f64)> {
    values.fold(None, |bounds, value| match bounds {
        None => Some((value, value)),
        Some((low, high)) => Some((low.min(value), high.max(value))),
    })
}

/// The nodes of sparkline `index` of `group`, drawn in the cell rectangle at
/// `x`, `y` of the given size.
pub(super) fn render_sparkline(
    group: &SparklineGroup,
    index: usize,
    [x, y, width, height]: [f64; 4],
    id: &str,
) -> Vec<Node> {
    let Some(sparkline) = group.sparklines.get(index) else {
        return Vec::new();
    };
    let mut values = sparkline.values.clone();
    if group.empty_cells == EmptyCells::Zero {
        for value in &mut values {
            value.get_or_insert(0.0);
        }
    }
    if group.right_to_left {
        values.reverse();
    }
    let Some((own_low, own_high)) = extent(values.iter().flatten().copied()) else {
        return Vec::new();
    };
    let group_extent = group.extent().unwrap_or((own_low, own_high));
    let bound = |axis: AxisBound, own: f64, shared: f64| match axis {
        AxisBound::Individual => own,
        AxisBound::Group => shared,
        AxisBound::Custom(value) => value,
    };
    let mut low = bound(group.minimum, own_low, group_extent.0);
    let mut high = bound(group.maximum, own_high, group_extent.1);
    // Columns grow from zero when the data does not cross it.
    if group.kind == SparklineKind::Column && group.minimum == AxisBound::Individual && low > 0.0 {
        low = 0.0;
    }
    if group.kind == SparklineKind::Column && group.maximum == AxisBound::Individual && high < 0.0 {
        high = 0.0;
    }
    if (high - low).abs() < 1e-12 {
        high = low + 1.0;
        low -= 1.0;
    }
    let padding = (height * 0.12).clamp(1.0, 3.0);
    let (left, top) = (x + 2.0, y + padding);
    let (inner_width, inner_height) = ((width - 4.0).max(1.0), (height - 2.0 * padding).max(1.0));
    let count = values.len().max(1);
    let dates = group.dates_for(sparkline);
    let to_y =
        |value: f64| top + inner_height * (1.0 - (value.clamp(low, high) - low) / (high - low));
    let present = values
        .iter()
        .enumerate()
        .filter_map(|(position, value)| value.map(|value| (position, value)))
        .collect::<Vec<_>>();
    let (first, last) = (
        present.first().map(|item| item.0),
        present.last().map(|item| item.0),
    );
    let highest = present
        .iter()
        .map(|item| item.1)
        .fold(f64::NEG_INFINITY, f64::max);
    let lowest = present
        .iter()
        .map(|item| item.1)
        .fold(f64::INFINITY, f64::min);
    // The colour a point is picked out in, if any; later rules win, as in
    // Excel.
    let accent = |position: usize, value: f64| -> Option<&str> {
        let mut colour = None;
        if group.show_negative && value < 0.0 {
            colour = Some(group.negative.as_str());
        }
        if group.show_low && value == lowest {
            colour = Some(group.low.as_str());
        }
        if group.show_high && value == highest {
            colour = Some(group.high.as_str());
        }
        if group.show_first && Some(position) == first {
            colour = Some(group.first.as_str());
        }
        if group.show_last && Some(position) == last {
            colour = Some(group.last.as_str());
        }
        colour
    };
    let mut nodes = Vec::new();
    let zero_y = to_y(0.0);
    if group.show_axis && low < 0.0 && high > 0.0 {
        nodes.push(stroke_path(
            format!("{id}-axis"),
            format!(
                "M {} {} H {}",
                fmt(left),
                fmt(zero_y),
                fmt(left + inner_width)
            ),
            &group.axis,
            0.75,
        ));
    }
    match group.kind {
        SparklineKind::Line => {
            let step = if count > 1 {
                inner_width / (count - 1) as f64
            } else {
                0.0
            };
            let to_x = |position: usize| {
                if let Some(days) = dates {
                    left + inner_width * days[position] / days[count - 1]
                } else if count > 1 {
                    left + step * position as f64
                } else {
                    left + inner_width / 2.0
                }
            };
            let mut d = String::new();
            let mut pen_down = false;
            for (position, value) in values.iter().enumerate() {
                match value {
                    Some(value) => {
                        d.push_str(if pen_down { " L " } else { " M " });
                        d.push_str(&format!("{} {}", fmt(to_x(position)), fmt(to_y(*value))));
                        pen_down = true;
                    }
                    None if group.empty_cells == EmptyCells::Span => {}
                    None => pen_down = false,
                }
            }
            nodes.push(stroke_path(
                format!("{id}-line"),
                d.trim().to_string(),
                &group.series,
                group.line_weight,
            ));
            let radius = (group.line_weight * 1.6).clamp(1.0, 2.5);
            for (position, value) in &present {
                let colour = accent(*position, *value)
                    .or(group.show_markers.then_some(group.markers.as_str()));
                if let Some(colour) = colour {
                    let (cx, cy) = (to_x(*position), to_y(*value));
                    nodes.push(fill_path(
                        format!("{id}-marker-{position}"),
                        format!(
                            "M {} {} A {r} {r} 0 1 1 {} {} A {r} {r} 0 1 1 {} {} Z",
                            fmt(cx - radius),
                            fmt(cy),
                            fmt(cx + radius),
                            fmt(cy),
                            fmt(cx - radius),
                            fmt(cy),
                            r = fmt(radius)
                        ),
                        colour,
                    ));
                }
            }
        }
        SparklineKind::Column | SparklineKind::WinLoss => {
            // A date axis spans calendar days, not observations. Approximate
            // thin columns with the existing minimum width, inside the cell.
            let slot = if let Some(days) = dates {
                (inner_width / (days[count - 1] + 1.0))
                    .max(0.5)
                    .min(inner_width)
            } else {
                inner_width / count as f64
            };
            let bar = (slot * 0.8).max(0.5);
            let middle = top + inner_height / 2.0;
            for (position, value) in &present {
                let (bar_top, bar_bottom) = if group.kind == SparklineKind::WinLoss {
                    if *value > 0.0 {
                        (top, middle - 0.5)
                    } else if *value < 0.0 {
                        (middle + 0.5, top + inner_height)
                    } else {
                        continue;
                    }
                } else {
                    let base = to_y(0.0_f64.clamp(low, high));
                    let end = to_y(*value);
                    (base.min(end), base.max(end).max(base.min(end) + 0.5))
                };
                let colour = accent(*position, *value).unwrap_or(
                    if *value < 0.0 && group.kind == SparklineKind::WinLoss {
                        group.negative.as_str()
                    } else {
                        group.series.as_str()
                    },
                );
                let bar_left = if let Some(days) = dates {
                    left + (inner_width - slot) * days[*position] / days[count - 1]
                        + (slot - bar) / 2.0
                } else {
                    left + slot * *position as f64 + (slot - bar) / 2.0
                };
                nodes.push(fill_path(
                    format!("{id}-bar-{position}"),
                    format!(
                        "M {} {} H {} V {} H {} Z",
                        fmt(bar_left),
                        fmt(bar_top),
                        fmt(bar_left + bar),
                        fmt(bar_bottom),
                        fmt(bar_left)
                    ),
                    colour,
                ));
            }
        }
    }
    nodes
}

fn meta(id: &str) -> SourceMeta {
    SourceMeta {
        kind: "sparkline".into(),
        source_id: id.into(),
        ..SourceMeta::default()
    }
}

fn stroke_path(id: String, d: String, colour: &str, width: f64) -> Node {
    let meta = meta(&id);
    Node::Path {
        id,
        d,
        fill_rule: "nonzero".into(),
        fill: Paint::None,
        stroke: Stroke {
            paint: Paint::solid(colour),
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            miter_limit: 4.0,
            ..Stroke::default()
        },
        transform: IDENTITY,
        clip_id: None,
        meta,
    }
}

fn fill_path(id: String, d: String, colour: &str) -> Node {
    let meta = meta(&id);
    Node::Path {
        id,
        d,
        fill_rule: "nonzero".into(),
        fill: Paint::solid(colour),
        stroke: Stroke::default(),
        transform: IDENTITY,
        clip_id: None,
        meta,
    }
}

fn fmt(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    if rounded == 0.0 {
        "0".into()
    } else {
        format!("{rounded}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHEET: &str = r#"<worksheet><sheetData><row r="1"><c r="A1"><f>1+1</f><v>2</v></c></row></sheetData><extLst><ext uri="{05C60535-1F16-4fd2-B633-F4F36F0B64E0}" xmlns:x14="x14"><x14:sparklineGroups xmlns:xm="xm"><x14:sparklineGroup type="column" negative="1" minAxisType="group"><x14:colorSeries theme="4" tint="-0.5"/><x14:colorNegative rgb="FFFF0000"/><x14:sparklines><x14:sparkline><xm:f>Data!B2:E2</xm:f><xm:sqref>F2</xm:sqref></x14:sparkline></x14:sparklines></x14:sparklineGroup><x14:sparklineGroup markers="1"><x14:sparklines><x14:sparkline><xm:f>B3:E3</xm:f><xm:sqref>F3</xm:sqref></x14:sparkline></x14:sparklines></x14:sparklineGroup></x14:sparklineGroups></ext></extLst></worksheet>"#;

    #[test]
    fn reads_groups_their_colours_and_sparklines_but_not_cell_formulas() {
        let theme = HashMap::from([("accent1".to_string(), "#4472C4".to_string())]);
        let groups = parse_sparkline_groups(SHEET.as_bytes(), &theme, 10_000).unwrap();
        assert_eq!(groups.len(), 2);
        let columns = &groups[0];
        assert_eq!(columns.kind, SparklineKind::Column);
        assert!(columns.show_negative);
        assert_eq!(columns.minimum, AxisBound::Group);
        assert_eq!(columns.negative, "#FF0000");
        // accent1 darkened by half.
        assert_eq!(columns.series, "#203864");
        assert_eq!(columns.sparklines[0].reference, "Data!B2:E2");
        assert_eq!(columns.sparklines[0].target, (2, 6));
        assert_eq!(groups[1].kind, SparklineKind::Line);
        assert!(groups[1].show_markers);
        assert_eq!(groups[1].sparklines[0].target, (3, 6));
    }

    #[test]
    fn draws_a_line_with_a_gap_and_picks_out_the_high_point() {
        let group = SparklineGroup {
            show_high: true,
            high: "#00B050".into(),
            sparklines: vec![Sparkline {
                reference: "A1:D1".into(),
                target: (1, 5),
                date_aligned: false,
                values: vec![Some(1.0), None, Some(3.0), Some(2.0)],
            }],
            ..SparklineGroup::default()
        };
        let nodes = render_sparkline(&group, 0, [0.0, 0.0, 64.0, 15.0], "s");
        let Node::Path { d, .. } = &nodes[0] else {
            unreachable!()
        };
        // Two pieces: the gap at the second point breaks the line.
        assert_eq!(d.matches('M').count(), 2, "{d}");
        let marker = nodes
            .iter()
            .find_map(|node| match node {
                Node::Path { id, fill, .. } if id.contains("marker") => {
                    Some((id.clone(), fill.clone()))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(marker.0, "s-marker-2");
        assert_eq!(marker.1, Paint::solid("#00B050"));
    }

    #[test]
    fn win_loss_bars_are_all_the_same_height() {
        let group = SparklineGroup {
            kind: SparklineKind::WinLoss,
            sparklines: vec![Sparkline {
                values: vec![Some(5.0), Some(-1.0), Some(100.0)],
                ..Sparkline::default()
            }],
            ..SparklineGroup::default()
        };
        let heights = render_sparkline(&group, 0, [0.0, 0.0, 30.0, 20.0], "w")
            .into_iter()
            .filter_map(|node| match node {
                Node::Path { d, .. } => {
                    let parts = d.split_whitespace().collect::<Vec<_>>();
                    let top = parts[2].parse::<f64>().ok()?;
                    let bottom = parts[6].parse::<f64>().ok()?;
                    Some((bottom - top).abs())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(heights.len(), 3);
        assert!(
            heights
                .iter()
                .all(|height| (height - heights[0]).abs() < 1e-9)
        );
    }
}
