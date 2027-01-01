//! How a chart's parts look: their fills, lines and fonts, and the places
//! that the file gives them. The figures are read in `parse_chart`.

use std::collections::{HashMap, HashSet};

use super::super::element::Element;
use super::super::font_metrics::{FontMetrics, reach_of, with_fallback};
use super::super::gradient::blended_stops;
use super::super::pptx::{
    Theme, drawingml_preset_color, line_cap, preset_dash, shorten_dashes,
    transformed_drawingml_color,
};
use super::{CHART_COLORS, palette_color};
use crate::error::Result;
use crate::ir::{GradientStop, LineCap, LineJoin, LinearGradient, Paint, Stroke, TextRun};

const EMU: f64 = 12_700.0;

/// The colours and fonts that a chart takes from its document.
pub(crate) struct ChartTheme<'a> {
    pub colors: &'a HashMap<String, String>,
    pub latin: &'a str,
    pub east_asian: &'a str,
    /// The application gives a chart a white box with a line around it.
    pub framed: bool,
    /// The size of text that has none of its own.
    pub text_size: f64,
}

impl<'a> ChartTheme<'a> {
    pub(crate) fn of(theme: &'a Theme, framed: bool, text_size: f64) -> Self {
        Self {
            colors: theme.colors(),
            latin: &theme.minor_font,
            east_asian: &theme.minor_east_asian_font,
            framed,
            text_size,
        }
    }
}

/// A fill and an outline. `None` leaves it to the chart's style.
#[derive(Clone, Debug, Default)]
pub(super) struct Shape {
    pub fill: Option<Paint>,
    pub line: Option<Stroke>,
    /// `a:ln` gives a width of its own.
    pub line_width: Option<f64>,
}

impl Shape {
    /// What this shape says, and what `under` does where it says nothing.
    pub fn over(&self, under: &Self) -> Self {
        Self {
            fill: self.fill.clone().or_else(|| under.fill.clone()),
            line: self.line.clone().or_else(|| under.line.clone()),
            line_width: self.line_width.or(under.line_width),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Font {
    pub family: String,
    pub size: f64,
    pub bold: bool,
    pub italic: bool,
    pub fill: Paint,
}

impl Font {
    pub fn width(&self, text: &str) -> f64 {
        self.metrics().width(text) * self.size
    }

    pub fn metrics(&self) -> FontMetrics {
        FontMetrics::of(&self.family)
            .bold(self.bold)
            .italic(self.italic)
    }

    /// How far a line of `text` reaches above its baseline and below it.
    pub fn reach(&self, text: &str) -> (f64, f64) {
        let wide = text.chars().any(super::super::font_metrics::is_cjk);
        let family = self
            .family
            .split(',')
            .map(str::trim)
            .find(|name| {
                !wide || !super::super::font_metrics::is_latin_only(name.trim_matches(['\'', '"']))
            })
            .unwrap_or(&self.family);
        let (above, below) = reach_of(family);
        (above * self.size, below * self.size)
    }

    pub fn line(&self, text: &str) -> f64 {
        let (above, below) = self.reach(text);
        above + below
    }

    pub fn run(&self, text: String) -> TextRun {
        let metrics = self.metrics();
        let target_advance = metrics
            .gives_width(&text)
            .then(|| metrics.width(&text) * self.size)
            .filter(|width| *width > 0.0);
        TextRun {
            text,
            font_family: self.family.clone(),
            font_size: self.size,
            bold: self.bold,
            italic: self.italic,
            fill: self.fill.clone(),
            target_advance,
            ..TextRun::default()
        }
    }
}

/// `c:manualLayout`, as shares of the chart.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Place {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    /// The width and height are the right and bottom edges.
    pub edges: [bool; 2],
    /// `x` and `y` are where it is, not how far it is moved.
    pub absolute: [bool; 2],
    /// The place is that of the plot without its tick labels.
    pub inner: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Words {
    /// The lines, each of its runs. Empty where the text is the application's.
    pub lines: Vec<Vec<(Font, String)>>,
    pub font: Font,
    pub place: Option<Place>,
    pub overlay: bool,
    pub shape: Shape,
    /// `a:bodyPr/@rot`, in degrees clockwise.
    pub turn: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Tick {
    #[default]
    None,
    In,
    Out,
    Cross,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum LabelSide {
    #[default]
    NextTo,
    Low,
    High,
    None,
}

/// Where the crossing axis cuts this one's partner.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Crossing {
    #[default]
    Automatic,
    Minimum,
    Maximum,
    At(f64),
}

/// The category axis and the value axis of a chart that has none at all.
/// Office does not open such a file, so they are shown to be read.
pub(super) const MISSING_AXES: [&str; 2] = ["missing-category", "missing-value"];

#[derive(Clone, Debug)]
pub(super) struct AxisLook {
    pub line: Stroke,
    pub grid: Option<Stroke>,
    pub minor_grid: Option<Stroke>,
    pub font: Font,
    /// The turn of the tick labels, where the file sets one.
    pub turn: Option<f64>,
    pub major: Tick,
    pub minor: Tick,
    pub side: LabelSide,
    pub title: Option<Words>,
    /// Where this axis cuts the one it crosses.
    pub crosses: Crossing,
    pub minor_step: Option<f64>,
    pub log_base: Option<f64>,
    /// A `c:catAx` that becomes a date axis over dates.
    pub automatic: bool,
    /// A `c:dateAx`, with its unit and the distance between its labels.
    pub dates: bool,
    pub base_unit: Option<String>,
    pub major_unit: Option<String>,
    /// `c:tickLblSkip` and `c:tickMarkSkip`.
    pub label_step: Option<usize>,
    pub mark_step: Option<usize>,
    /// `c:lblOffset`, as a share.
    pub offset: f64,
    /// `c:dispUnits`: what the labels are divided by.
    pub unit: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Symbol {
    Circle,
    Square,
    Diamond,
    Triangle,
    X,
    Star,
    Plus,
    Dot,
    Dash,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Marker {
    /// `None` leaves it to the application, `Some(None)` has no marker.
    pub symbol: Option<Option<Symbol>>,
    pub size: Option<f64>,
    pub shape: Shape,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Labels {
    pub position: Option<String>,
    pub shape: Shape,
    pub font: Option<Font>,
    pub format: Option<String>,
    pub separator: Option<String>,
    pub legend_key: bool,
    /// Single labels: those taken away, and those with words or settings of
    /// their own.
    pub deleted: HashSet<usize>,
    pub own: HashMap<usize, OwnLabel>,
    pub all_deleted: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct OwnLabel {
    pub lines: Vec<Vec<(Font, String)>>,
    pub position: Option<String>,
    pub place: Option<Place>,
    pub font: Option<Font>,
    pub shape: Shape,
    /// The `c:show…` switches, in the order value, percent, category, series.
    pub shows: Option<[bool; 4]>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct SeriesLook {
    /// `c:idx`, by which a series takes its colour.
    pub index: usize,
    pub shape: Shape,
    pub marker: Marker,
    pub points: HashMap<usize, (Shape, Marker)>,
    pub labels: Option<Labels>,
    pub invert_negative: bool,
    /// The fill of a bar below zero, where the file has one.
    pub inverted: Option<Paint>,
    pub trends: Vec<Trend>,
    pub errors: Vec<Errors>,
}

#[derive(Clone, Debug)]
pub(super) struct Trend {
    pub kind: String,
    pub name: Option<String>,
    pub line: Stroke,
    pub order: usize,
    pub period: usize,
    pub forward: f64,
    pub backward: f64,
    pub intercept: Option<f64>,
}

#[derive(Clone, Debug)]
pub(super) struct Errors {
    pub across: bool,
    pub plus: bool,
    pub minus: bool,
    pub kind: String,
    pub value: f64,
    pub plus_values: Vec<Option<f64>>,
    pub minus_values: Vec<Option<f64>>,
    pub cap: bool,
    pub line: Stroke,
}

#[derive(Clone, Debug, Default)]
pub(super) struct GroupLook {
    /// `c:gapWidth`, as a share of a bar.
    pub gap: Option<f64>,
    /// `c:overlap`, as a share of a bar.
    pub overlap: Option<f64>,
    pub labels: Option<Labels>,
    pub markers: bool,
    pub drop_lines: Option<Stroke>,
    pub high_low: Option<Stroke>,
    pub up_down: Option<(f64, Shape, Shape)>,
    pub series_lines: Option<Stroke>,
}

#[derive(Clone, Debug)]
pub(super) struct LegendLook {
    pub place: Option<Place>,
    pub overlay: bool,
    pub shape: Shape,
    pub font: Font,
    pub deleted: HashSet<usize>,
}

#[derive(Clone, Debug)]
pub(crate) struct ChartLook {
    pub(super) area: Shape,
    pub(super) plot: Shape,
    pub(super) plot_place: Option<Place>,
    pub(super) font: Font,
    /// The text of the title and its place. Its lines are empty where the
    /// title is what the application writes.
    pub(super) title: Option<Words>,
    /// `<c:autoTitleDeleted val="0"/>` without a title: a chart of one series
    /// is headed by its name.
    pub(super) automatic_title: bool,
    pub(super) legend: Option<LegendLook>,
    pub(super) axes: HashMap<String, AxisLook>,
    /// In the order the file lists the series, as `ChartData::series`.
    pub(super) series: Vec<SeriesLook>,
    pub(super) groups: Vec<GroupLook>,
    pub(super) style: usize,
    pub(super) japanese: bool,
    pub(super) gaps: Gaps,
    pub(super) table: Option<TableLook>,
    /// The lines of the theme are those of Office 2007, a little darker than
    /// what they surround.
    pub(super) theme_2007: bool,
    /// The floor, the side wall and the back wall of a chart with depth.
    pub(super) walls: [Shape; 3],
}

/// `c:dTable`: the figures under the plot.
#[derive(Clone, Debug)]
pub(super) struct TableLook {
    pub across: bool,
    pub upright: bool,
    pub outline: bool,
    pub keys: bool,
    pub line: Stroke,
    pub font: Font,
}

/// `c:dispBlanksAs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Gaps {
    #[default]
    Gap,
    Zero,
    Span,
}

impl Words {
    /// The size of the largest words.
    pub fn size(&self) -> f64 {
        self.lines
            .iter()
            .flatten()
            .map(|(font, _)| font.size)
            .fold(None, |most: Option<f64>, size| {
                Some(most.map_or(size, |most| most.max(size)))
            })
            .unwrap_or(self.font.size)
    }
}

impl ChartLook {
    /// The box of a chart whose file says nothing of it.
    /// The thin line of the theme around something of `color`.
    pub(super) fn fine_line(&self, color: &str) -> Stroke {
        if self.theme_2007 {
            let darker = transformed_drawingml_color(color, "shade", 95_000.0);
            plain_stroke(
                &transformed_drawingml_color(&darker, "satMod", 105_000.0),
                0.75,
            )
        } else {
            plain_stroke(color, 0.5)
        }
    }

    pub(super) fn standard_area(&self, theme: &ChartTheme<'_>) -> Shape {
        if !theme.framed || self.style > 40 {
            return Shape::default();
        }
        let color = |name: &str, standard: &str| {
            theme
                .colors
                .get(name)
                .cloned()
                .unwrap_or_else(|| standard.into())
        };
        Shape {
            fill: Some(Paint::solid(color("lt1", "#FFFFFF"))),
            line: Some(plain_stroke(
                &transformed_drawingml_color(&color("dk1", "#000000"), "tint", 75_000.0),
                0.75,
            )),
            line_width: None,
        }
    }
}

pub(super) struct Reader<'a> {
    theme: &'a ChartTheme<'a>,
    /// `c:clrMapOvr` of the chart, and colours of its own.
    pub colors: HashMap<String, String>,
    pub text: Font,
    /// The chart has depth, and is drawn in the full colour of the text.
    depth: bool,
}

pub(super) fn flag(element: Option<&Element>) -> Option<bool> {
    element.map(|element| {
        element
            .attribute("val")
            .is_none_or(|value| matches!(value, "1" | "true"))
    })
}

fn value<'a>(parent: &'a Element, name: &str) -> Option<&'a str> {
    parent.child(name)?.attribute("val")
}

fn number(parent: &Element, name: &str) -> Option<f64> {
    parent.child(name)?.number("val")
}

fn percent(parent: &Element, name: &str) -> Option<f64> {
    value(parent, name)?
        .trim()
        .trim_end_matches('%')
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .map(|value| value / 100.0)
}

/// `c:pt` values of a cache or a literal.
fn figures(parent: Option<&Element>) -> Vec<Option<f64>> {
    let Some(cache) =
        parent.and_then(|parent| parent.find("numCache").or_else(|| parent.find("numLit")))
    else {
        return Vec::new();
    };
    let mut values = Vec::new();
    for point in cache.children.iter().filter(|child| child.name == "pt") {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let index = point.number("idx").unwrap_or(0.0).clamp(0.0, 100_000.0) as usize;
        if values.len() <= index {
            values.resize(index + 1, None);
        }
        values[index] = point
            .child("v")
            .and_then(|value| value.text.trim().parse::<f64>().ok());
    }
    values
}

pub(super) fn plain_stroke(color: &str, width: f64) -> Stroke {
    Stroke {
        paint: Paint::solid(color),
        width,
        miter_limit: 10.0,
        ..Stroke::default()
    }
}

/// Reads the looks of a `c:chartSpace`.
pub(super) fn read(xml: &[u8], theme: &ChartTheme<'_>, max_events: usize) -> Result<ChartLook> {
    let root = Element::parse(xml, max_events)?;
    let space = root.child("chartSpace").unwrap_or(&root);
    let empty = Element::default();
    let chart = space.child("chart").unwrap_or(&empty);
    let area = chart.child("plotArea").unwrap_or(&empty);
    let mut reader = Reader::of(theme, space);
    reader.depth = area
        .children
        .iter()
        .any(|child| child.name.ends_with("3DChart"));
    let font = reader.font(space.child("txPr"), &reader.text);
    reader.text = font.clone();
    let style = space
        .find("style")
        .and_then(|style| style.number("val"))
        .map_or(2.0, |style| style % 100.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let style = style.max(0.0) as usize;

    let title = chart.child("title").map(|title| {
        let font = Font {
            size: font.size * 1.2,
            bold: true,
            ..font.clone()
        };
        reader.words(title, &font)
    });
    let legend = chart
        .child("legend")
        .filter(|legend| flag(legend.child("delete")) != Some(true))
        .map(|legend| LegendLook {
            place: place(legend),
            overlay: flag(legend.child("overlay")).unwrap_or(true),
            shape: reader.shape(legend.child("spPr")),
            font: reader.font(legend.child("txPr"), &font),
            deleted: legend
                .children
                .iter()
                .filter(|entry| {
                    entry.name == "legendEntry" && flag(entry.child("delete")) == Some(true)
                })
                .filter_map(|entry| index(entry, "idx"))
                .collect(),
        });
    let mut axes = HashMap::new();
    let mut groups = Vec::new();
    let mut series = Vec::new();
    for child in &area.children {
        match child.name.as_str() {
            "catAx" | "dateAx" | "valAx" | "serAx" => {
                if let Some(id) = value(child, "axId") {
                    axes.insert(id.to_owned(), reader.axis(child));
                }
            }
            name if name.ends_with("Chart") => {
                groups.push(reader.group(child));
                series.extend(
                    child
                        .children
                        .iter()
                        .filter(|child| child.name == "ser")
                        .map(|child| reader.series(child, name)),
                );
            }
            _ => {}
        }
    }
    if axes.is_empty() {
        let plain = AxisLook {
            major: Tick::Out,
            minor: Tick::None,
            ..reader.axis(&Element::default())
        };
        let level = AxisLook {
            grid: Some(plain.line.clone()),
            ..plain.clone()
        };
        axes.extend(
            MISSING_AXES
                .map(str::to_owned)
                .into_iter()
                .zip([plain, level]),
        );
    }
    Ok(ChartLook {
        area: reader.shape(space.child("spPr")),
        plot: reader.shape(area.child("spPr")),
        plot_place: place(area),
        title,
        automatic_title: chart.child("title").is_none()
            && flag(chart.child("autoTitleDeleted")) == Some(false),
        legend,
        axes,
        series,
        groups,
        style,
        japanese: value(space, "lang").is_some_and(|language| language.starts_with("ja")),
        walls: ["floor", "sideWall", "backWall"]
            .map(|name| reader.shape(chart.child(name).and_then(|wall| wall.child("spPr")))),
        theme_2007: theme
            .colors
            .get("accent1")
            .is_some_and(|color| color.eq_ignore_ascii_case("#4F81BD")),
        table: area.child("dTable").map(|table| {
            let shown = |name: &str| flag(table.child(name)).unwrap_or(true);
            TableLook {
                across: shown("showHorzBorder"),
                upright: shown("showVertBorder"),
                outline: shown("showOutline"),
                keys: shown("showKeys"),
                line: reader.stroke(
                    table.child("spPr"),
                    &Reader {
                        depth: false,
                        theme: reader.theme,
                        colors: reader.colors.clone(),
                        text: reader.text.clone(),
                    }
                    .grey(),
                ),
                font: reader.font(table.child("txPr"), &font),
            }
        }),
        gaps: match value(chart, "dispBlanksAs") {
            Some("span") => Gaps::Span,
            Some("gap") => Gaps::Gap,
            _ => Gaps::Zero,
        },
        font,
    })
}

fn index(parent: &Element, name: &str) -> Option<usize> {
    let value = number(parent, name)?;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    (0.0..1e6).contains(&value).then_some(value as usize)
}

fn stack(latin: &str, east_asian: &str) -> String {
    let latin = latin
        .trim_end_matches(", sans-serif")
        .trim_end_matches(", serif");
    format!("{latin}, {}", with_fallback(east_asian))
}

/// The place that a `c:layout` gives a part.
fn place(parent: &Element) -> Option<Place> {
    let layout = parent.child("layout")?.child("manualLayout")?;
    let is = |name: &str, wanted: &str| value(layout, name) == Some(wanted);
    let place = Place {
        x: number(layout, "x"),
        y: number(layout, "y"),
        width: number(layout, "w"),
        height: number(layout, "h"),
        edges: [is("wMode", "edge"), is("hMode", "edge")],
        absolute: [is("xMode", "edge"), is("yMode", "edge")],
        inner: is("layoutTarget", "inner"),
    };
    (place.x.is_some() || place.y.is_some() || place.width.is_some()).then_some(place)
}

impl<'a> Reader<'a> {
    /// A reader of the `chartSpace` element `space`.
    pub fn of(theme: &'a ChartTheme<'a>, space: &Element) -> Self {
        let family = match (theme.latin.trim(), theme.east_asian.trim()) {
            ("", east_asian) => east_asian.to_owned(),
            (latin, "") => latin.to_owned(),
            (latin, east_asian) => stack(latin, east_asian),
        };
        let mut reader = Self {
            theme,
            depth: false,
            colors: HashMap::new(),
            text: Font {
                family,
                size: theme.text_size,
                bold: false,
                italic: false,
                fill: Paint::solid("#000000"),
            },
        };
        if let Some(map) = space
            .child("clrMapOvr")
            .map(|map| map.child("overrideClrMapping").unwrap_or(map))
        {
            for name in ["bg1", "tx1", "bg2", "tx2"] {
                if let Some(color) = map.attribute(name) {
                    reader.colors.insert(name.into(), color.into());
                }
            }
        }
        let color = reader.scheme("tx1").unwrap_or_else(|| "#000000".into());
        reader.text.fill = Paint::solid(color);
        reader
    }
}

/// Stands for the colour of a series (`phClr`) until it is known.
pub(super) const SERIES_COLOR: &str = "#SERIES";

impl Reader<'_> {
    /// The colour of text with only `share` of it left, as the charts of
    /// Office lighten it.
    pub fn faded(&self, share: f64) -> String {
        let color = self.scheme("tx1").unwrap_or_else(|| "#000000".into());
        let color = transformed_drawingml_color(&color, "lumMod", share * 100_000.0);
        transformed_drawingml_color(&color, "lumOff", (1.0 - share) * 100_000.0)
    }

    pub fn scheme(&self, name: &str) -> Option<String> {
        let name = self.colors.get(name).map_or(name, String::as_str);
        if name == SERIES_COLOR {
            return Some(name.to_owned());
        }
        let name = match name {
            "tx1" => "dk1",
            "bg1" => "lt1",
            "tx2" => "dk2",
            "bg2" => "lt2",
            name => name,
        };
        self.theme.colors.get(name).cloned().or_else(|| match name {
            "dk1" => Some("#000000".into()),
            "lt1" => Some("#FFFFFF".into()),
            _ => name
                .strip_prefix("accent")
                .and_then(|index| index.parse::<usize>().ok())
                .filter(|index| (1..=6).contains(index))
                .map(|index| CHART_COLORS[index - 1].to_owned()),
        })
    }

    /// The colour of a `solidFill` and the like, with its opacity.
    pub fn color(&self, parent: &Element) -> Option<(String, f64)> {
        let element = parent.children.iter().find(|child| {
            matches!(
                child.name.as_str(),
                "srgbClr" | "schemeClr" | "sysClr" | "prstClr" | "scrgbClr"
            )
        })?;
        let given = element.attribute("val");
        let mut color = match element.name.as_str() {
            "srgbClr" => format!(
                "#{}",
                given
                    .filter(|value| value.len() == 6 && value.is_ascii())?
                    .to_ascii_uppercase()
            ),
            "schemeClr" => self.scheme(given?)?,
            "sysClr" => match element.attribute("lastClr") {
                Some(last) if last.len() == 6 => format!("#{}", last.to_ascii_uppercase()),
                _ if given == Some("window") => "#FFFFFF".into(),
                _ => "#000000".into(),
            },
            "prstClr" => drawingml_preset_color(given?),
            _ => {
                let part = |name: &str| {
                    let light = (element.number(name).unwrap_or(0.0) / 100_000.0).clamp(0.0, 1.0);
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let value = (light.powf(1.0 / 2.2) * 255.0).round() as u8;
                    value
                };
                format!("#{:02X}{:02X}{:02X}", part("r"), part("g"), part("b"))
            }
        };
        let mut opacity = 1.0;
        for change in &element.children {
            let Some(amount) = change.number("val") else {
                continue;
            };
            match change.name.as_str() {
                "alpha" => opacity = (amount / 100_000.0).clamp(0.0, 1.0),
                "alphaMod" => opacity = (opacity * amount / 100_000.0).clamp(0.0, 1.0),
                "alphaOff" => opacity = (opacity + amount / 100_000.0).clamp(0.0, 1.0),
                name => color = transformed_drawingml_color(&color, name, amount),
            }
        }
        Some((color, opacity))
    }

    fn fill(&self, parent: &Element) -> Option<Paint> {
        parent
            .children
            .iter()
            .find_map(|child| match child.name.as_str() {
                "noFill" => Some(Paint::None),
                "solidFill" => {
                    let (color, opacity) = self.color(child)?;
                    Some(Paint::Solid { color, opacity })
                }
                "gradFill" => self.gradient(child),
                "pattFill" => {
                    let (color, opacity) = self.color(child.child("fgClr")?)?;
                    Some(Paint::Solid { color, opacity })
                }
                _ => None,
            })
    }

    /// A gradient over a box from (0, 0) to (1, 1), stretched to its shape
    /// when it is drawn.
    fn gradient(&self, element: &Element) -> Option<Paint> {
        let mut stops = element
            .child("gsLst")?
            .children
            .iter()
            .filter_map(|stop| {
                let (color, opacity) = self.color(stop)?;
                Some(GradientStop {
                    offset: (stop.number("pos")? / 100_000.0).clamp(0.0, 1.0),
                    color,
                    opacity,
                })
            })
            .collect::<Vec<_>>();
        stops.sort_by(|one, other| one.offset.total_cmp(&other.offset));
        let first = stops.first()?.clone();
        if stops.len() == 1 {
            return Some(Paint::Solid {
                color: first.color,
                opacity: first.opacity,
            });
        }
        let angle = element
            .child("lin")
            .and_then(|line| line.number("ang"))
            .unwrap_or(0.0)
            / 60_000.0;
        let (sin, cos) = angle.to_radians().sin_cos();
        // The line runs between the corners that the direction points at.
        let reach = (sin.abs() + cos.abs()) / 2.0;
        Some(Paint::LinearGradient(Box::new(LinearGradient {
            x1: 0.5 - cos * reach,
            y1: 0.5 - sin * reach,
            x2: 0.5 + cos * reach,
            y2: 0.5 + sin * reach,
            stops: blended_stops(stops),
        })))
    }

    pub fn shape(&self, element: Option<&Element>) -> Shape {
        self.shape_with(element, 0.75)
    }

    /// A `c:spPr` whose line is `width` wide unless it says so itself.
    fn shape_with(&self, element: Option<&Element>, width: f64) -> Shape {
        let Some(element) = element else {
            return Shape::default();
        };
        let line = element.child("ln");
        Shape {
            fill: self.fill(element),
            line: line.and_then(|line| self.line(line, width)),
            line_width: line
                .and_then(|line| line.number("w"))
                .map(|width| width / EMU),
        }
    }

    /// An `a:ln` that says what its paint is.
    pub fn line(&self, line: &Element, width: f64) -> Option<Stroke> {
        let paint = self.fill(line)?;
        if paint == Paint::None {
            return Some(Stroke::default());
        }
        let paint = match paint {
            Paint::LinearGradient(gradient) => Paint::Solid {
                color: gradient.stops[0].color.clone(),
                opacity: gradient.stops[0].opacity,
            },
            paint => paint,
        };
        let width = line.number("w").map_or(width, |width| width / EMU);
        let mut stroke = Stroke {
            paint,
            width,
            line_cap: line.attribute("cap").map_or(LineCap::Butt, line_cap),
            line_join: if line.child("miter").is_some() {
                LineJoin::Miter
            } else {
                LineJoin::Round
            },
            miter_limit: 10.0,
            dash_array: preset_dash(
                line.child("prstDash")
                    .and_then(|dash| dash.attribute("val")),
                width,
            ),
            ..Stroke::default()
        };
        shorten_dashes(&mut stroke);
        Some(stroke)
    }

    pub fn stroke(&self, shape: Option<&Element>, standard: &Stroke) -> Stroke {
        let Some(line) = shape.and_then(|shape| shape.child("ln")) else {
            return standard.clone();
        };
        self.line(line, standard.width).unwrap_or_else(|| Stroke {
            width: line.number("w").map_or(standard.width, |width| width / EMU),
            dash_array: preset_dash(
                line.child("prstDash")
                    .and_then(|dash| dash.attribute("val")),
                line.number("w").map_or(standard.width, |width| width / EMU),
            ),
            ..standard.clone()
        })
    }

    /// The grey of the lines that a chart's style draws.
    fn grey(&self) -> Stroke {
        let color = self.scheme("tx1").unwrap_or_else(|| "#000000".into());
        if self.depth {
            return plain_stroke(&color, 0.75);
        }
        plain_stroke(&transformed_drawingml_color(&color, "tint", 75_000.0), 0.75)
    }

    fn typeface(&self, properties: &Element, name: &str) -> Option<String> {
        let face = properties.child(name)?.attribute("typeface")?.trim();
        match face {
            "" => None,
            "+mn-lt" | "+mj-lt" => Some(self.theme.latin.to_owned()),
            "+mn-ea" | "+mj-ea" => Some(self.theme.east_asian.to_owned()),
            face if face.starts_with('+') => None,
            face => Some(with_fallback(face)),
        }
    }

    /// The font of an `a:defRPr` or `a:rPr`.
    pub fn run_font(&self, properties: Option<&Element>, base: &Font) -> Font {
        let Some(properties) = properties else {
            return base.clone();
        };
        let is = |name: &str| {
            properties
                .attribute(name)
                .map(|value| matches!(value, "1" | "true"))
        };
        let family = match (
            self.typeface(properties, "latin"),
            self.typeface(properties, "ea"),
        ) {
            (Some(latin), Some(east_asian)) if !east_asian.is_empty() && latin != east_asian => {
                stack(&latin, &east_asian)
            }
            (Some(latin), _) => {
                if self.theme.east_asian.trim().is_empty() || latin == self.theme.east_asian {
                    latin
                } else {
                    stack(&latin, self.theme.east_asian)
                }
            }
            (None, _) => base.family.clone(),
        };
        Font {
            family,
            size: properties
                .number("sz")
                .map(|size| size / 100.0)
                .filter(|size| (0.5..=4000.0).contains(size))
                .unwrap_or(base.size),
            bold: is("b").unwrap_or(base.bold),
            italic: is("i").unwrap_or(base.italic),
            fill: self.fill(properties).unwrap_or_else(|| base.fill.clone()),
        }
    }

    /// The font of a `c:txPr`, or of the first paragraph of a `c:rich`.
    pub fn font(&self, text: Option<&Element>, base: &Font) -> Font {
        self.run_font(
            text.and_then(|text| text.child("p"))
                .and_then(|paragraph| paragraph.child("pPr"))
                .and_then(|paragraph| paragraph.child("defRPr")),
            base,
        )
    }

    pub fn lines(&self, rich: &Element, base: &Font) -> Vec<Vec<(Font, String)>> {
        let mut lines = Vec::new();
        for paragraph in rich.children.iter().filter(|child| child.name == "p") {
            let font = self.run_font(
                paragraph
                    .child("pPr")
                    .and_then(|properties| properties.child("defRPr")),
                base,
            );
            let mut line = Vec::new();
            for child in &paragraph.children {
                match child.name.as_str() {
                    "r" | "fld" => {
                        let text = child.child("t").map_or("", |text| text.text.as_str());
                        if !text.is_empty() {
                            line.push((
                                self.run_font(child.child("rPr"), &font),
                                text.replace(['\n', '\r'], " "),
                            ));
                        }
                    }
                    "br" => lines.push(std::mem::take(&mut line)),
                    _ => {}
                }
            }
            lines.push(line);
        }
        lines
    }

    fn words(&self, element: &Element, base: &Font) -> Words {
        let text = element.child("tx");
        let rich = text.and_then(|text| text.child("rich"));
        // Words without a single setting have those of a plain text box.
        let bare = rich.is_some_and(|rich| {
            rich.children
                .iter()
                .filter(|child| child.name == "p")
                .all(|paragraph| {
                    paragraph.child("pPr").is_none()
                        && paragraph
                            .children
                            .iter()
                            .all(|run| run.child("rPr").is_none())
                })
        });
        let plain;
        let base = if bare {
            plain = Font {
                family: "Arial".into(),
                size: 18.0,
                bold: false,
                ..base.clone()
            };
            &plain
        } else {
            base
        };
        let font = self.font(rich.or_else(|| element.child("txPr")), base);
        let lines = if let Some(rich) = rich {
            self.lines(rich, base)
        } else if let Some(cache) = text.and_then(|text| text.find("strCache")) {
            cache
                .children
                .iter()
                .filter_map(|point| point.child("v"))
                .map(|value| vec![(font.clone(), value.text.clone())])
                .collect()
        } else {
            Vec::new()
        };
        Words {
            lines,
            font,
            place: place(element),
            overlay: flag(element.child("overlay")).unwrap_or(true),
            shape: self.shape(element.child("spPr")),
            turn: rich
                .or_else(|| element.child("txPr"))
                .and_then(|text| text.child("bodyPr"))
                .and_then(|body| body.number("rot"))
                .map(|turn| turn / 60_000.0),
        }
    }

    fn axis(&self, axis: &Element) -> AxisLook {
        let grey = self.grey();
        let grid = |name: &str| {
            axis.child(name)
                .map(|grid| self.stroke(grid.child("spPr"), &grey))
        };
        let tick = |name: &str, standard: Tick| match value(axis, name) {
            Some("in") => Tick::In,
            Some("out") => Tick::Out,
            Some("cross") => Tick::Cross,
            Some("none") => Tick::None,
            _ => standard,
        };
        let step = |name: &str| index(axis, name).filter(|step| *step > 0);
        let title_font = Font {
            bold: true,
            ..self.text.clone()
        };
        AxisLook {
            line: self.stroke(axis.child("spPr"), &grey),
            grid: grid("majorGridlines"),
            minor_grid: grid("minorGridlines"),
            font: self.font(axis.child("txPr"), &self.text),
            turn: axis
                .child("txPr")
                .and_then(|text| text.child("bodyPr"))
                .and_then(|body| body.number("rot"))
                .map(|turn| turn / 60_000.0)
                .filter(|turn| turn.abs() <= 90.0),
            // An axis without the element has the default of the schema.
            major: tick("majorTickMark", Tick::Cross),
            minor: tick("minorTickMark", Tick::Cross),
            side: match value(axis, "tickLblPos") {
                Some("low") => LabelSide::Low,
                Some("high") => LabelSide::High,
                Some("none") => LabelSide::None,
                _ => LabelSide::NextTo,
            },
            title: axis
                .child("title")
                .map(|title| self.words(title, &title_font)),
            crosses: match (value(axis, "crosses"), number(axis, "crossesAt")) {
                (_, Some(at)) => Crossing::At(at),
                (Some("min"), _) => Crossing::Minimum,
                (Some("max"), _) => Crossing::Maximum,
                _ => Crossing::Automatic,
            },
            minor_step: number(axis, "minorUnit").filter(|step| *step > 0.0),
            log_base: axis
                .child("scaling")
                .and_then(|scaling| number(scaling, "logBase"))
                .filter(|base| (1.01..=1000.0).contains(base)),
            automatic: axis.name == "catAx" && flag(axis.child("auto")) == Some(true),
            dates: axis.name == "dateAx",
            base_unit: value(axis, "baseTimeUnit").map(str::to_owned),
            major_unit: value(axis, "majorTimeUnit").map(str::to_owned),
            label_step: step("tickLblSkip"),
            mark_step: step("tickMarkSkip"),
            offset: percent(axis, "lblOffset").unwrap_or(1.0).clamp(0.0, 10.0),
            unit: axis
                .child("dispUnits")
                .and_then(|units| {
                    number(units, "custUnit").or_else(|| {
                        Some(match value(units, "builtInUnit")? {
                            "hundreds" => 1e2,
                            "thousands" => 1e3,
                            "tenThousands" => 1e4,
                            "hundredThousands" => 1e5,
                            "millions" => 1e6,
                            "tenMillions" => 1e7,
                            "hundredMillions" => 1e8,
                            "billions" => 1e9,
                            "trillions" => 1e12,
                            _ => return None,
                        })
                    })
                })
                .filter(|unit| *unit > 0.0)
                .unwrap_or(1.0),
        }
    }

    fn marker(&self, element: Option<&Element>) -> Marker {
        let Some(element) = element else {
            return Marker::default();
        };
        Marker {
            symbol: value(element, "symbol").and_then(|name| {
                Some(match name {
                    "none" => None,
                    "circle" => Some(Symbol::Circle),
                    "square" => Some(Symbol::Square),
                    "diamond" => Some(Symbol::Diamond),
                    "triangle" => Some(Symbol::Triangle),
                    "x" => Some(Symbol::X),
                    "star" => Some(Symbol::Star),
                    "plus" => Some(Symbol::Plus),
                    "dot" => Some(Symbol::Dot),
                    "dash" => Some(Symbol::Dash),
                    _ => return None,
                })
            }),
            size: number(element, "size").filter(|size| (2.0..=72.0).contains(size)),
            shape: self.shape(element.child("spPr")),
        }
    }

    fn labels(&self, element: &Element) -> Labels {
        let mut labels = Labels {
            position: value(element, "dLblPos").map(str::to_owned),
            shape: self.shape(element.child("spPr")),
            font: element
                .child("txPr")
                .map(|text| self.font(Some(text), &self.text)),
            format: element
                .child("numFmt")
                .filter(|format| !matches!(format.attribute("sourceLinked"), Some("1" | "true")))
                .and_then(|format| format.attribute("formatCode"))
                .map(str::to_owned),
            separator: element
                .child("separator")
                .map(|separator| separator.text.clone()),
            legend_key: flag(element.child("showLegendKey"))
                .unwrap_or(element.child("delete").is_none()),
            all_deleted: flag(element.child("delete")) == Some(true),
            ..Labels::default()
        };
        for label in element.children.iter().filter(|child| child.name == "dLbl") {
            let Some(point) = index(label, "idx") else {
                continue;
            };
            if flag(label.child("delete")) == Some(true) {
                labels.deleted.insert(point);
                continue;
            }
            let base = labels.font.clone().unwrap_or_else(|| self.text.clone());
            let shows = ["showVal", "showPercent", "showCatName", "showSerName"]
                .map(|name| flag(label.child(name)));
            labels.own.insert(
                point,
                OwnLabel {
                    lines: label
                        .child("tx")
                        .and_then(|text| text.child("rich"))
                        .map(|rich| self.lines(rich, &base))
                        .unwrap_or_default(),
                    position: value(label, "dLblPos").map(str::to_owned),
                    place: place(label),
                    font: label.child("txPr").map(|text| self.font(Some(text), &base)),
                    shape: self.shape(label.child("spPr")),
                    shows: shows
                        .iter()
                        .any(Option::is_some)
                        .then(|| shows.map(|shown| shown.unwrap_or(true))),
                },
            );
        }
        labels
    }

    fn series(&self, series: &Element, group: &str) -> SeriesLook {
        // A line that only has a colour is as wide as one without.
        let width = if matches!(
            group,
            "lineChart" | "scatterChart" | "radarChart" | "stockChart"
        ) {
            2.25
        } else {
            0.75
        };
        let mut look = SeriesLook {
            index: index(series, "idx").unwrap_or(0),
            shape: self.shape_with(series.child("spPr"), width),
            marker: self.marker(series.child("marker")),
            labels: series.child("dLbls").map(|labels| self.labels(labels)),
            invert_negative: flag(series.child("invertIfNegative")).unwrap_or(true),
            inverted: series
                .find("invertSolidFillFmt")
                .and_then(|format| format.child("spPr"))
                .and_then(|shape| self.fill(shape)),
            ..SeriesLook::default()
        };
        for child in &series.children {
            match child.name.as_str() {
                "dPt" => {
                    if let Some(point) = index(child, "idx") {
                        look.points.insert(
                            point,
                            (
                                self.shape_with(child.child("spPr"), width),
                                self.marker(child.child("marker")),
                            ),
                        );
                    }
                }
                "trendline" => look.trends.push(Trend {
                    kind: value(child, "trendlineType").unwrap_or("linear").to_owned(),
                    name: child.child("name").map(|name| name.text.clone()),
                    line: self.stroke(child.child("spPr"), &plain_stroke("#000000", 0.75)),
                    order: index(child, "order").unwrap_or(2).clamp(2, 6),
                    period: index(child, "period").unwrap_or(2).max(2),
                    forward: number(child, "forward").unwrap_or(0.0),
                    backward: number(child, "backward").unwrap_or(0.0),
                    intercept: number(child, "intercept"),
                }),
                "errBars" => {
                    let side = value(child, "errBarType").unwrap_or("both");
                    look.errors.push(Errors {
                        across: value(child, "errDir") == Some("x"),
                        plus: side != "minus",
                        minus: side != "plus",
                        kind: value(child, "errValType").unwrap_or("fixedVal").to_owned(),
                        value: number(child, "val").unwrap_or(0.0),
                        plus_values: figures(child.child("plus")),
                        minus_values: figures(child.child("minus")),
                        cap: flag(child.child("noEndCap")) != Some(true),
                        line: self.stroke(child.child("spPr"), &plain_stroke("#000000", 0.75)),
                    });
                }
                _ => {}
            }
        }
        look
    }

    fn group(&self, group: &Element) -> GroupLook {
        let line = |name: &str| {
            group
                .child(name)
                .map(|line| self.stroke(line.child("spPr"), &plain_stroke("#000000", 0.75)))
        };
        GroupLook {
            gap: percent(group, "gapWidth").map(|gap| gap.clamp(0.0, 5.0)),
            overlap: percent(group, "overlap").map(|overlap| overlap.clamp(-1.0, 1.0)),
            labels: group.child("dLbls").map(|labels| self.labels(labels)),
            // Excel marks the points of a line chart that does not say.
            markers: flag(group.child("marker")).unwrap_or(group.name == "lineChart")
                || value(group, "radarStyle") == Some("marker"),
            drop_lines: line("dropLines"),
            high_low: line("hiLowLines"),
            up_down: group.child("upDownBars").map(|bars| {
                let shape =
                    |name: &str| self.shape(bars.child(name).and_then(|bar| bar.child("spPr")));
                (
                    percent(bars, "gapWidth").unwrap_or(1.5),
                    shape("upBars"),
                    shape("downBars"),
                )
            }),
            series_lines: line("serLines"),
        }
    }
}

/// The colour that a chart's style gives its entry `index` of `count`: the
/// accents of the theme, and darker and lighter ones where they run out.
pub(super) fn style_color(palette: &[String], style: usize, index: usize, count: usize) -> String {
    // The styles from 3 to 8 take one accent for all.
    let place = (style.max(1) - 1) % 8;
    let (base, cycle, cycles) = if (2..8).contains(&place) {
        (place - 2, index, count.max(index + 1))
    } else {
        (index % 6, index / 6, count.max(index + 1).div_ceil(6))
    };
    let color = palette_color(palette, base);
    if cycles <= 1 {
        return color;
    }
    #[allow(clippy::cast_precision_loss)]
    let amount = -70.0 + 140.0 * (cycle + 1) as f64 / (cycles + 1) as f64;
    let name = if amount < 0.0 { "shade" } else { "tint" };
    transformed_drawingml_color(&color, name, (100.0 - amount.abs()) * 1000.0)
}
