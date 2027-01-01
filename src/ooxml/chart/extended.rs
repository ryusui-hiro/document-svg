//! The charts that came with Office 2016 (`cx:chartSpace`): waterfall,
//! funnel, histogram, Pareto, box and whisker, treemap and sunburst. Their
//! parts stand where they do in the PDF files that Word and Excel write.

mod draw;
mod parts;

use std::collections::HashMap;
use std::io::{Read, Seek};

use super::look::{self, Font, Shape, plain_stroke};
use super::{ChartData, ChartSeries, ChartTheme};
use crate::error::{Error, Result};
use crate::ir::{Paint, Stroke};
use crate::ooxml::element::Element;
use crate::ooxml::{Relationships, ZipPackage};

pub(super) use draw::render;

/// The most points that a series is read with.
const MAX_POINTS: usize = 100_000;
/// The most levels that names nest.
const MAX_LEVELS: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Layout {
    #[default]
    Columns,
    Pareto,
    Waterfall,
    Funnel,
    Box,
    Treemap,
    Sunburst,
}

impl Layout {
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "clusteredColumn" => Self::Columns,
            "paretoLine" => Self::Pareto,
            "waterfall" => Self::Waterfall,
            "funnel" => Self::Funnel,
            "boxWhisker" => Self::Box,
            "treemap" => Self::Treemap,
            "sunburst" => Self::Sunburst,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ParentLabel {
    #[default]
    None,
    Banner,
    Overlapping,
}

/// How a histogram sorts its values into bins.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Binning {
    pub count: Option<usize>,
    pub size: Option<f64>,
    /// A bin holds its lower end instead of its upper one.
    pub closed_left: bool,
    pub underflow: Option<f64>,
    pub overflow: Option<f64>,
}

#[derive(Clone, Debug)]
pub(super) struct Labels {
    pub font: Font,
    pub value: bool,
    pub category: bool,
    pub series: bool,
    pub separator: String,
    pub format: Option<String>,
    pub hidden: Vec<usize>,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, Default)]
pub(super) struct Series {
    pub layout: Layout,
    pub shape: Shape,
    pub points: HashMap<usize, Shape>,
    pub labels: Option<Labels>,
    /// The value axis, by its `id`.
    pub axis: Option<String>,
    pub owner: Option<usize>,
    pub hidden: bool,
    pub subtotals: Vec<usize>,
    pub connectors: bool,
    pub parents: ParentLabel,
    pub binning: Option<Binning>,
    pub mean_line: bool,
    pub mean_marker: bool,
    pub inner_points: bool,
    pub outliers: bool,
    pub inclusive: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Axis {
    pub id: String,
    pub category: bool,
    pub hidden: bool,
    pub gap: Option<f64>,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub step: Option<f64>,
    pub percent: bool,
    pub labels: bool,
    pub grid: Option<Stroke>,
    pub line: Option<Stroke>,
    pub font: Option<Font>,
    pub format: Option<String>,
    pub title: Option<Vec<Vec<(Font, String)>>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Clone, Debug)]
pub(super) struct Legend {
    pub side: Side,
    pub overlay: bool,
    pub font: Font,
}

/// What `cx:chartSpace` says of the looks and the kind of a chart. The names
/// and values are in the series of the same index of the [`ChartData`].
#[derive(Clone, Debug)]
pub(crate) struct Extended {
    pub(super) area: Shape,
    pub(super) plot: Shape,
    /// The lines of the title; one without words keeps its room.
    pub(super) title: Option<Vec<Vec<(Font, String)>>>,
    pub(super) title_font: Font,
    pub(super) series: Vec<Series>,
    pub(super) axes: Vec<Axis>,
    pub(super) legend: Option<Legend>,
    /// The line of a series whose look is a line, without its colour.
    pub(super) series_line: Stroke,
    pub(super) connector: Stroke,
    pub(super) value_font: Font,
}

/// What the style part of a chart says of its elements.
struct Style {
    root: Element,
    /// How the standard sizes are to be taken, where there is no style.
    scale: f64,
}

impl Style {
    fn part(&self, name: &str) -> Option<&Element> {
        self.root.child("chartStyle")?.child(name)
    }

    fn font(&self, reader: &look::Reader<'_>, name: &str, size: f64, shade: f64) -> Font {
        let part = self.part(name);
        let color = match part {
            Some(part) => part
                .child("fontRef")
                .and_then(|reference| reader.color(reference))
                .map_or_else(|| reader.faded(1.0), |(color, _)| color),
            None => reader.faded(shade),
        };
        let base = Font {
            size: size * self.scale,
            bold: false,
            fill: Paint::solid(color),
            ..reader.text.clone()
        };
        reader.run_font(part.and_then(|part| part.child("defRPr")), &base)
    }

    fn line(&self, reader: &look::Reader<'_>, name: &str) -> Option<Stroke> {
        reader
            .shape(self.part(name).and_then(|part| part.child("spPr")))
            .line
    }
}

/// Whether the chart part `xml` is one that is drawn.
fn is_drawn(xml: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(xml) else {
        return false;
    };
    let mut layouts = text
        .split("layoutId=")
        .skip(1)
        .filter_map(|rest| {
            let quote = rest.chars().next()?;
            rest[1..].split(quote).next()
        })
        .peekable();
    layouts.peek().is_some() && layouts.all(|name| Layout::of(name).is_some())
}

/// Whether the `mc:Choice` that starts at `from` holds a chart of this kind
/// that is drawn, so that it is to be taken instead of the fallback.
pub(crate) fn choice_is_drawn(
    xml: &[u8],
    from: usize,
    relationships: &Relationships,
    owner: &str,
    package: &mut ZipPackage<impl Read + Seek>,
) -> bool {
    let rest = xml.get(from..).unwrap_or_default();
    let end = rest
        .windows(8)
        .position(|bytes| bytes == b":Choice>")
        .unwrap_or(rest.len());
    let choice = String::from_utf8_lossy(&rest[..end]);
    let Some(chart) = choice
        .match_indices(":chart ")
        .map(|(at, _)| &choice[at..])
        .find_map(|element| {
            let element = element.split('>').next()?;
            let id = element.split(":id=").nth(1)?;
            let quote = id.chars().next()?;
            id[1..].split(quote).next().map(str::to_owned)
        })
        .and_then(|id| relationships.target(&id, owner))
    else {
        return false;
    };
    matches!(package.read_optional(&chart), Ok(Some(xml)) if is_drawn(&xml))
}

/// What is said of a chart of Office 2016 that is not drawn: a map, or one
/// that a later Office brings.
pub(crate) fn not_drawn(xml: &[u8]) -> Option<&'static str> {
    let text = std::str::from_utf8(xml).ok()?;
    (text.contains("drawing/2014/chartex") && !is_drawn(xml)).then_some(
        "uses an Office 2016 chart type (chartex) that needs map data or is not known, and is not rendered",
    )
}

/// Reads the chart part `part`, of the kind that came with Office 2016 or of
/// an older one.
pub(crate) fn read_chart(
    part: &str,
    xml: &[u8],
    theme: &ChartTheme<'_>,
    package: &mut ZipPackage<impl Read + Seek>,
    max_events: usize,
) -> Result<ChartData> {
    if !is_drawn(xml) {
        return super::parse_chart(xml, theme, max_events);
    }
    let style = package
        .relationships(part, max_events)
        .ok()
        .and_then(|relationships| {
            let (id, _) = relationships.ids_of_type("/chartStyle").next()?;
            relationships.target(id, part)
        })
        .and_then(|style| package.read_optional(&style).ok().flatten());
    parse(xml, style.as_deref(), theme, max_events)
}

fn parse(
    xml: &[u8],
    style: Option<&[u8]>,
    theme: &ChartTheme<'_>,
    max_events: usize,
) -> Result<ChartData> {
    let root = Element::parse(xml, max_events)?;
    let space = root.child("chartSpace").unwrap_or(&root);
    let empty = Element::default();
    let chart = space.child("chart").unwrap_or(&empty);
    let area = chart.child("plotArea").unwrap_or(&empty);
    let region = area.child("plotAreaRegion").unwrap_or(&empty);
    let mut reader = look::Reader::of(theme, space);
    let style = Style {
        root: style
            .and_then(|style| Element::parse(style, max_events).ok())
            .unwrap_or_default(),
        // A chart on a slide is laid out for reading from afar.
        scale: if theme.text_size > 12.0 { 1.33 } else { 1.0 },
    };
    let own = space.child("txPr");
    let title_font = style.font(&reader, "title", 14.0, 0.65);
    // Office takes the size and the colour from `cx:txPr`, and the typeface
    // from the theme whatever it says. What the chart says of all its text
    // does not hold for the legend.
    let axis_font = plain(&reader, own, &style.font(&reader, "valueAxis", 9.0, 0.65));
    let category_font = plain(
        &reader,
        own,
        &style.font(&reader, "categoryAxis", 9.0, 0.65),
    );
    let label_font = plain(&reader, own, &style.font(&reader, "dataLabel", 9.0, 0.75));
    let legend_font = style.font(&reader, "legend", 9.0, 0.65);
    let pale = reader.faded(0.15);
    let axis_line = match style.part("categoryAxis") {
        Some(_) => style.line(&reader, "categoryAxis"),
        None => Some(plain_stroke(&pale, 0.75)),
    };
    let grid_line = style
        .line(&reader, "gridlineMajor")
        .unwrap_or_else(|| plain_stroke(&pale, 0.75));
    let axes = area
        .children
        .iter()
        .filter(|child| child.name == "axis")
        .map(|axis| {
            let category = axis.child("catScaling").is_some();
            let scaling = axis.child("valScaling");
            let given = |name: &str| {
                scaling
                    .and_then(|scaling| scaling.number(name))
                    .filter(|value| value.is_finite())
            };
            let number_format = axis.child("numFmt");
            Axis {
                id: axis.attribute("id").unwrap_or_default().to_owned(),
                category,
                hidden: matches!(axis.attribute("hidden"), Some("1" | "true")),
                gap: axis
                    .child("catScaling")
                    .and_then(|scaling| scaling.number("gapWidth"))
                    .filter(|gap| (0.0..=100.0).contains(gap)),
                minimum: given("min"),
                maximum: given("max"),
                step: given("majorUnit").filter(|step| *step > 0.0),
                percent: axis
                    .child("units")
                    .and_then(|units| units.attribute("unit"))
                    == Some("percentage"),
                labels: axis.child("tickLabels").is_some(),
                grid: axis
                    .child("majorGridlines")
                    .map(|grid| reader.stroke(grid.child("spPr"), &grid_line)),
                line: match axis.child("spPr").and_then(|shape| shape.child("ln")) {
                    Some(line) => reader.line(line, 0.75),
                    None => axis_line.clone(),
                },
                font: Some(plain(
                    &reader,
                    axis.child("txPr"),
                    if category { &category_font } else { &axis_font },
                )),
                format: number_format
                    .filter(|format| {
                        !matches!(format.attribute("sourceLinked"), Some("1" | "true"))
                    })
                    .and_then(|format| format.attribute("formatCode"))
                    .map(str::to_owned),
                title: axis.child("title").map(|title| {
                    words(&reader, title, &style.font(&reader, "axisTitle", 9.0, 0.65))
                }),
            }
        })
        .collect::<Vec<_>>();

    let mut output = ChartData {
        plot_visible_only: true,
        palette: (1..=6)
            .map(|index| theme.colors.get(&format!("accent{index}")).cloned())
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default(),
        ..ChartData::default()
    };
    let mut looks = Vec::new();
    for element in region
        .children
        .iter()
        .filter(|child| child.name == "series")
    {
        let Some(layout) = element.attribute("layoutId").and_then(Layout::of) else {
            continue;
        };
        output.series.push(data(space, element)?);
        looks.push(series(&reader, element, layout, &label_font));
    }
    let title = chart
        .child("title")
        .map(|title| words(&reader, title, &title_font));
    let legend = chart.child("legend").map(|legend| Legend {
        side: match legend.attribute("pos") {
            Some("t") => Side::Top,
            Some("b") => Side::Bottom,
            Some("l") => Side::Left,
            _ => Side::Right,
        },
        overlay: matches!(legend.attribute("overlay"), Some("1" | "true")),
        font: plain(&reader, legend.child("txPr"), &legend_font),
    });
    // The line of `phClr` is that of the series.
    reader
        .colors
        .insert("phClr".into(), look::SERIES_COLOR.to_owned());
    output.extended = Some(Box::new(Extended {
        area: match space.child("spPr") {
            Some(shape) => reader.shape(Some(shape)),
            None if theme.framed => match style.part("chartArea") {
                Some(part) => reader.shape(part.child("spPr")),
                None => Shape {
                    fill: Some(Paint::solid(
                        reader.scheme("bg1").unwrap_or_else(|| "#FFFFFF".into()),
                    )),
                    line: Some(plain_stroke(&pale, 0.75)),
                    line_width: None,
                },
            },
            None => Shape::default(),
        },
        plot: reader.shape(
            region
                .child("plotSurface")
                .and_then(|plot| plot.child("spPr")),
        ),
        title,
        title_font,
        series: looks,
        axes,
        legend,
        series_line: style
            .line(&reader, "dataPointLine")
            .unwrap_or_else(|| plain_stroke(look::SERIES_COLOR, 2.25)),
        connector: style
            .line(&reader, "seriesLine")
            .unwrap_or_else(|| plain_stroke(&reader.faded(0.35), 0.75)),
        value_font: label_font,
    }));
    Ok(output)
}

/// The font of a `cx:txPr`, in the typeface of `base`.
fn plain(reader: &look::Reader<'_>, text: Option<&Element>, base: &Font) -> Font {
    Font {
        family: base.family.clone(),
        ..reader.font(text, base)
    }
}

fn series(
    reader: &look::Reader<'_>,
    element: &Element,
    layout: Layout,
    label_font: &Font,
) -> Series {
    let empty = Element::default();
    let properties = element.child("layoutPr").unwrap_or(&empty);
    let shown = properties.child("visibility").unwrap_or(&empty);
    let shows = |parent: &Element, name: &str, standard: bool| {
        parent
            .attribute(name)
            .map_or(standard, |value| matches!(value, "1" | "true"))
    };
    let index = |element: &Element, name: &str| {
        element
            .number(name)
            .filter(|value| (0.0..1e6).contains(value))
            .map(whole)
    };
    Series {
        layout,
        shape: reader.shape(element.child("spPr")),
        points: element
            .children
            .iter()
            .filter(|child| child.name == "dataPt")
            .filter_map(|point| Some((index(point, "idx")?, reader.shape(point.child("spPr")))))
            .collect(),
        labels: element.child("dataLabels").map(|labels| {
            let visible = labels.child("visibility");
            Labels {
                font: plain(reader, labels.child("txPr"), label_font),
                value: visible.is_none_or(|visible| shows(visible, "value", true)),
                category: visible.is_some_and(|visible| shows(visible, "categoryName", false)),
                series: visible.is_some_and(|visible| shows(visible, "seriesName", false)),
                separator: labels
                    .child("separator")
                    .map_or_else(|| ", ".to_owned(), |separator| separator.text.clone()),
                format: labels
                    .child("numFmt")
                    .filter(|format| {
                        !matches!(format.attribute("sourceLinked"), Some("1" | "true"))
                    })
                    .and_then(|format| format.attribute("formatCode"))
                    .map(str::to_owned),
                hidden: labels
                    .children
                    .iter()
                    .filter(|child| child.name == "dataLabelHidden")
                    .filter_map(|label| index(label, "idx"))
                    .collect(),
            }
        }),
        axis: element
            .child("axisId")
            .and_then(|axis| axis.attribute("val"))
            .map(str::to_owned),
        owner: index(element, "ownerIdx"),
        hidden: shows(element, "hidden", false),
        subtotals: properties
            .child("subtotals")
            .map(|subtotals| {
                subtotals
                    .children
                    .iter()
                    .filter_map(|child| index(child, "val"))
                    .collect()
            })
            .unwrap_or_default(),
        connectors: shows(shown, "connectorLines", true),
        parents: match properties
            .child("parentLabelLayout")
            .and_then(|layout| layout.attribute("val"))
        {
            Some("banner") => ParentLabel::Banner,
            Some("overlapping") => ParentLabel::Overlapping,
            _ => ParentLabel::None,
        },
        binning: properties.child("binning").map(|binning| {
            let end = |name: &str| binning.number(name).filter(|value| value.is_finite());
            Binning {
                count: binning
                    .child("binCount")
                    .and_then(|count| index(count, "val"))
                    .filter(|count| *count > 0),
                size: binning
                    .child("binSize")
                    .and_then(|size| size.number("val"))
                    .filter(|size| *size > 0.0 && size.is_finite()),
                closed_left: binning.attribute("intervalClosed") == Some("l"),
                underflow: end("underflow"),
                overflow: end("overflow"),
            }
        }),
        mean_line: shows(shown, "meanLine", false),
        mean_marker: shows(shown, "meanMarker", true),
        inner_points: shows(shown, "nonoutliers", false),
        outliers: shows(shown, "outliers", true),
        inclusive: properties
            .child("statistics")
            .and_then(|statistics| statistics.attribute("quartileMethod"))
            == Some("inclusive"),
    }
}

/// The words of a title; empty ones where the file leaves them out.
fn words(reader: &look::Reader<'_>, title: &Element, font: &Font) -> Vec<Vec<(Font, String)>> {
    let font = reader.font(title.child("txPr"), font);
    let Some(text) = title.child("tx") else {
        return Vec::new();
    };
    if let Some(rich) = text.child("rich") {
        let mut lines = reader.lines(rich, &reader.font(Some(rich), &font));
        if lines.is_empty() {
            lines.push(Vec::new());
        }
        return lines;
    }
    text.find("v")
        .map(|value| vec![vec![(font, value.text.clone())]])
        .unwrap_or_default()
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn whole(value: f64) -> usize {
    value.max(0.0) as usize
}

/// The names and values of a series. Names that nest are written point after
/// point, the outermost first, as the cells they come from are read.
fn data(space: &Element, element: &Element) -> Result<ChartSeries> {
    let mut output = ChartSeries::default();
    if let Some(text) = element.child("tx").and_then(|text| text.child("txData")) {
        output.name = text
            .child("v")
            .map(|name| name.text.trim().to_owned())
            .unwrap_or_default();
        output.references.name = formula(text);
    }
    let Some(data) = element
        .child("dataId")
        .and_then(|id| id.attribute("val"))
        .and_then(|id| {
            space
                .child("chartData")?
                .children
                .iter()
                .find(|data| data.name == "data" && data.attribute("id") == Some(id))
        })
    else {
        return Ok(output);
    };
    for dimension in &data.children {
        let levels = dimension
            .children
            .iter()
            .filter(|child| child.name == "lvl")
            .take(MAX_LEVELS)
            .map(points)
            .collect::<Result<Vec<_>>>()?;
        match (dimension.name.as_str(), dimension.attribute("type")) {
            ("strDim", Some("cat")) => {
                output.references.categories = formula(dimension);
                let count = levels.iter().map(Vec::len).max().unwrap_or(0);
                for point in 0..count {
                    for level in levels.iter().rev() {
                        output.categories.push(level.get(point).cloned().flatten());
                    }
                }
            }
            ("numDim", Some("cat")) if output.categories.is_empty() => {
                output.references.categories = formula(dimension);
                output.categories = levels.into_iter().next().unwrap_or_default();
            }
            ("numDim", Some("val" | "size" | "y")) => {
                output.references.values = formula(dimension);
                output.value_format = dimension
                    .child("lvl")
                    .and_then(|level| level.attribute("formatCode"))
                    .map(str::to_owned);
                output.values = levels
                    .into_iter()
                    .next()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|value| {
                        value
                            .and_then(|value| value.trim().parse::<f64>().ok())
                            .filter(|value| value.is_finite())
                    })
                    .collect();
            }
            _ => {}
        }
    }
    Ok(output)
}

fn formula(parent: &Element) -> Option<String> {
    parent
        .child("f")
        .map(|formula| formula.text.trim().to_owned())
        .filter(|formula| !formula.is_empty())
}

/// The points of a `cx:lvl`.
fn points(level: &Element) -> Result<Vec<Option<String>>> {
    let mut output = vec![None; level.number("ptCount").map_or(0, whole).min(MAX_POINTS)];
    let mut next = 0;
    for point in level.children.iter().filter(|child| child.name == "pt") {
        let index = point.number("idx").map_or(next, whole);
        if index >= MAX_POINTS {
            return Err(Error::LimitExceeded(format!(
                "a chart has more than {MAX_POINTS} points"
            )));
        }
        if output.len() <= index {
            output.resize(index + 1, None);
        }
        output[index] = Some(point.text.clone());
        next = index + 1;
    }
    Ok(output)
}

impl Extended {
    /// Whether any word of the chart is written in kana, which only Japanese
    /// is.
    pub(super) fn speaks_japanese(&self, chart: &ChartData) -> bool {
        let kana = |text: &str| {
            text.chars()
                .any(|letter| ('\u{3040}'..='\u{30ff}').contains(&letter))
        };
        self.title
            .iter()
            .flatten()
            .flatten()
            .any(|(_, text)| kana(text))
            || chart.series.iter().any(|series| {
                kana(&series.name) || series.categories.iter().flatten().any(|name| kana(name))
            })
    }
}
