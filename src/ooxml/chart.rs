use std::collections::HashMap;

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::error::{Error, Result};
use crate::ir::{IDENTITY, Node, Paint, SourceMeta, Stroke, TextAnchor, TextRun};
use crate::ooxml::pptx::transformed_drawingml_color;
use crate::ooxml::{attribute, decode_xml_reference, local_name};

mod axes;
mod labels;
mod radar;
mod solid;

use solid::{BarShape, ChartView};

const MAX_CHART_CACHE_SLOTS: usize = 1_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ChartKind {
    #[default]
    Bar,
    Line,
    Pie,
    Doughnut,
    Area,
    Scatter,
    Bubble,
    Radar,
    Stock,
    Surface,
    Unsupported,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ChartSeries {
    pub name: String,
    pub categories: Vec<Option<String>>,
    /// The number format of categories that are numbers, most often dates.
    pub category_format: Option<String>,
    pub x_values: Vec<Option<f64>>,
    pub values: Vec<Option<f64>>,
    /// `c:bubbleSize` of a bubble chart.
    pub sizes: Vec<Option<f64>>,
    /// The colours of single points (`c:dPt`): slices, or bars.
    pub point_colors: HashMap<usize, String>,
    /// The cell ranges the series was drawn from (`c:f`), kept so a reader
    /// can fill a series whose file carries no cached values.
    pub references: SeriesReferences,
    /// Which of the chart's groups (`c:barChart`, `c:lineChart`, ...) the
    /// series belongs to, as an index into [`ChartData::groups`].
    pub group: usize,
    /// The series' own colour from its `c:spPr`, as `#RRGGBB`.
    pub color: Option<String>,
    /// `<c:smooth val="1"/>`: the line is drawn as a smooth curve.
    pub smooth: bool,
    /// The marker symbol of a line series, when the file names one other
    /// than `none`.
    pub markers: bool,
    pub labels: DataLabels,
    /// `c:shape` of a 3-D column, where the series has its own.
    pub shape: Option<BarShape>,
    /// `c:explosion`: how far the slices, or single ones, are pulled out, as
    /// a share of the radius.
    pub explosion: f64,
    pub point_explosion: HashMap<usize, f64>,
}

/// Which parts of each point a data label shows (`c:dLbls`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DataLabels {
    pub value: bool,
    pub percent: bool,
    pub category: bool,
    pub series_name: bool,
    /// The element was present, so these settings replace the group's.
    pub set: bool,
}

impl DataLabels {
    pub fn any(&self) -> bool {
        self.value || self.percent || self.category || self.series_name
    }
}

/// One plot type inside a chart's plot area. A combination chart has more
/// than one, each with its own axes.
#[derive(Clone, Debug)]
pub(crate) struct ChartGroup {
    pub kind: ChartKind,
    pub horizontal_bars: bool,
    pub grouping: BarGrouping,
    pub scatter_style: ScatterStyle,
    /// `<c:radarStyle val="filled"/>`.
    pub filled: bool,
    /// `<c:varyColors val="1"/>`: each point has a colour of its own when the
    /// group has one series.
    pub vary_colors: bool,
    /// `c:axId` in order: the category (or X) axis, then the value axis.
    pub axis_ids: Vec<String>,
    pub labels: DataLabels,
    /// The chart has depth: `bar3DChart` and the like.
    pub solid: bool,
    /// `<c:grouping val="standard"/>`: the series of a 3-D chart stand
    /// behind one another.
    pub in_rows: bool,
    /// `c:gapWidth` and `c:gapDepth`, as shares of a column's own size.
    pub gap_width: f64,
    pub gap_depth: f64,
    pub shape: BarShape,
    /// `<c:wireframe val="1"/>` of a surface.
    pub wireframe: bool,
    /// The colours a surface sets for its bands (`c:bandFmt`).
    pub bands: HashMap<usize, String>,
}

impl Default for ChartGroup {
    fn default() -> Self {
        Self {
            kind: ChartKind::default(),
            horizontal_bars: false,
            grouping: BarGrouping::default(),
            scatter_style: ScatterStyle::default(),
            filled: false,
            vary_colors: false,
            axis_ids: Vec::new(),
            labels: DataLabels::default(),
            solid: false,
            in_rows: false,
            gap_width: 1.5,
            gap_depth: 1.5,
            shape: BarShape::default(),
            wireframe: false,
            bands: HashMap::new(),
        }
    }
}

/// A `c:catAx`, `c:dateAx` or `c:valAx`.
#[derive(Clone, Debug, Default)]
pub(crate) struct ChartAxis {
    pub id: String,
    /// `c:axPos`: `l`, `r`, `t` or `b`.
    pub position: String,
    pub deleted: bool,
    /// `<c:crosses val="max"/>`: the axis sits at the far side of the plot.
    pub crosses_max: bool,
    pub gridlines: bool,
    pub title: String,
    pub format: Option<String>,
    /// `<c:numFmt sourceLinked="1"/>`: the cells' own format is used.
    pub source_linked: bool,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    /// `<c:majorUnit>`: the distance between two ticks.
    pub step: Option<f64>,
    /// `<c:orientation val="maxMin"/>`.
    pub reversed: bool,
    /// `<c:crossBetween val="midCat"/>`: points sit on the category edges
    /// rather than in the middle of each category.
    pub on_edges: Option<bool>,
    /// `<c:tickLblPos val="none"/>` hides the tick labels.
    pub tick_labels: bool,
    pub text_size: Option<f64>,
}

/// Formulas such as `'Q3 sales'!$B$2:$B$9`, one per part of a series.
#[derive(Clone, Debug, Default)]
pub(crate) struct SeriesReferences {
    pub name: Option<String>,
    pub categories: Option<String>,
    pub x_values: Option<String>,
    pub values: Option<String>,
}

/// `<c:legendPos>`. Without one the legend is on the right.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LegendPosition {
    #[default]
    Right,
    TopRight,
    Left,
    Top,
    Bottom,
}

impl LegendPosition {
    fn parse(value: Option<&str>) -> Self {
        match value {
            Some("l") => Self::Left,
            Some("t") => Self::Top,
            Some("b") => Self::Bottom,
            Some("tr") => Self::TopRight,
            _ => Self::Right,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ChartData {
    pub kind: ChartKind,
    pub title: String,
    pub series: Vec<ChartSeries>,
    /// `<c:barDir val="bar"/>`: categories run down the left and the bars grow
    /// to the right. The default, `col`, is the familiar column chart.
    pub horizontal_bars: bool,
    pub grouping: BarGrouping,
    pub scatter_style: ScatterStyle,
    pub legend_visible: bool,
    /// `<c:legendPos>`: where the legend sits around the plot area.
    pub legend_position: LegendPosition,
    pub doughnut_hole_percent: Option<u8>,
    /// `<c:firstSliceAng>`, in degrees clockwise from the top.
    pub first_slice_angle: f64,
    /// The plot types that are not drawn, for the report.
    pub not_drawn: String,
    /// The accent colours of the document's theme.
    pub palette: Vec<String>,
    /// `<c:plotVisOnly>`: hidden rows and columns are left out of the series.
    /// Excel's default is on.
    pub plot_visible_only: bool,
    /// The plot types, in the order the plot area lists them. Empty for a
    /// chart built in code, which then has the one group its fields describe.
    pub groups: Vec<ChartGroup>,
    pub axes: Vec<ChartAxis>,
    pub text: ChartTextSizes,
    /// `c:view3D`, for the plot types with depth.
    pub view: ChartView,
    /// Settings a combination chart passes to the renderer of each group.
    pub(crate) hints: RenderHints,
}

/// The sizes of a chart's text in points, where the file gives them.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ChartTextSizes {
    /// `c:txPr` of the whole chart. What an application takes when there is
    /// none is up to it: 10 points in Word and Excel, 18 in PowerPoint.
    pub all: Option<f64>,
    pub title: Option<f64>,
    /// A title is bold unless it says otherwise.
    pub title_plain: bool,
    /// The first axis that is shown and gives a size.
    pub axis: Option<f64>,
}

/// How one group of a chart is drawn inside the shared plot area.
#[derive(Clone, Debug, Default)]
pub(crate) struct RenderHints {
    /// The value range the group's axis shows, already rounded to its ticks.
    pub value_domain: Option<(f64, f64)>,
    /// The X range of a scatter chart's axis.
    pub x_domain: Option<(f64, f64)>,
    /// Another group of the same chart names the categories.
    pub hide_category_labels: bool,
    /// Line points sit in the middle of each category, as Excel puts them
    /// when the axis crosses between categories.
    pub centred_points: bool,
    /// The first category is drawn at the top of a horizontal bar chart,
    /// which Excel does only when the axis is reversed.
    pub categories_top_down: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ScatterStyle {
    Marker,
    Line,
    #[default]
    LineMarker,
    Smooth,
    SmoothMarker,
}

/// How a category chart combines its series at each category.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum BarGrouping {
    /// Series sit side by side; each is measured from the axis.
    #[default]
    Clustered,
    /// Series sit on top of one another and the category total is what shows.
    Stacked,
    /// Stacked, with every category normalised to the same full length.
    PercentStacked,
}

/// Reads a chart. `theme` has the document's colours under their names,
/// `accent1` and so on.
pub(crate) fn parse_chart(
    xml: &[u8],
    theme: &HashMap<String, String>,
    max_events: usize,
) -> Result<ChartData> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut stack = Vec::<String>::new();
    let mut chart = ChartData {
        plot_visible_only: true,
        palette: (1..=6)
            .map(|index| theme.get(&format!("accent{index}")).cloned())
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default(),
        ..ChartData::default()
    };
    // The colour being read, with the number of open elements around it.
    let mut color = None::<(usize, String)>;
    let mut point = None::<usize>;
    let mut band = None::<usize>;
    let mut formula = None::<Capture>;
    let mut axis = None::<ChartAxis>;
    let mut series = None::<ChartSeries>;
    let mut capture = None::<(Capture, Option<usize>)>;
    let mut point_index = None::<usize>;
    let mut next_cache_index = 0usize;
    let mut cache_slots = 0usize;
    let mut text = String::new();
    let mut events = 0usize;
    let mut date_1904 = false;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "chart XML exceeds {max_events} events"
            )));
        }
        let event = reader.read_event_into(&mut buffer)?;
        if let Event::Start(start) | Event::Empty(start) = &event {
            read_text_size(&mut chart.text, axis.as_mut(), start, &stack);
            if local_name(start.name().as_ref()) == b"date1904" {
                date_1904 = attribute(start, b"val").as_deref().is_none_or(xml_true);
            }
        }
        match event {
            Event::Start(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                match name.as_str() {
                    other if other.ends_with("Chart") => register_chart_group(&mut chart, other),
                    "catAx" | "dateAx" | "serAx" | "valAx" => {
                        axis = Some(ChartAxis {
                            tick_labels: true,
                            ..ChartAxis::default()
                        });
                    }
                    "majorGridlines" if stack.last().is_some_and(|parent| is_axis(parent)) => {
                        if let Some(axis) = axis.as_mut() {
                            axis.gridlines = true;
                        }
                    }
                    "srgbClr" | "schemeClr" => {
                        color = color_value(&start, theme).map(|value| (stack.len(), value));
                    }
                    "dPt" => point = None,
                    "numCache" | "strCache" | "multiLvlStrCache" => next_cache_index = 0,
                    "pt" => {
                        let index = attribute(&start, b"idx")
                            .and_then(|value| value.parse::<usize>().ok())
                            .unwrap_or(next_cache_index);
                        if index >= max_events {
                            return Err(Error::LimitExceeded(format!(
                                "chart point index {index} exceeds chart event limit {max_events}"
                            )));
                        }
                        point_index = Some(index);
                        next_cache_index = index.saturating_add(1);
                    }
                    "ptCount" => {
                        let count = attribute(&start, b"val")
                            .and_then(|value| value.parse::<usize>().ok())
                            .unwrap_or(0);
                        if count > max_events {
                            return Err(Error::LimitExceeded(format!(
                                "chart point count {count} exceeds chart event limit {max_events}"
                            )));
                        }
                        if let Some(target) = capture_target(&stack, series.is_some()) {
                            ensure_capture_length(
                                series.as_mut(),
                                target,
                                count,
                                &mut cache_slots,
                            )?;
                        }
                    }
                    "ser" => {
                        series = Some(ChartSeries {
                            group: chart.groups.len().saturating_sub(1),
                            ..ChartSeries::default()
                        });
                    }
                    "legend" => chart.legend_visible = true,
                    "delete" if stack.iter().any(|item| item == "legend") => {
                        if attribute(&start, b"val").as_deref().is_some_and(xml_true) {
                            chart.legend_visible = false;
                        }
                    }
                    "formatCode"
                        if series.is_some()
                            && stack.iter().any(|item| item == "cat")
                            && stack.last().is_some_and(|parent| parent == "numCache") =>
                    {
                        capture = Some((Capture::CategoryFormat, None));
                        text.clear();
                    }
                    "v" | "t" => {
                        capture = capture_target(&stack, series.is_some())
                            .map(|target| (target, point_index));
                        text.clear();
                    }
                    "f" if series.is_some() => {
                        formula = capture_target(&stack, true);
                        text.clear();
                    }
                    _ => {}
                }
                stack.push(name);
            }
            Event::Empty(start) if local_name(start.name().as_ref()).ends_with(b"Chart") => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                register_chart_group(&mut chart, &name);
            }
            // `<c:barDir val="bar"/>` is self-closing, so it never arrives as a
            // start event.
            Event::Empty(start) if local_name(start.name().as_ref()) == b"barDir" => {
                let horizontal = attribute(&start, b"val").as_deref() == Some("bar");
                if chart.groups.len() <= 1 {
                    chart.horizontal_bars = horizontal;
                }
                if let Some(group) = chart.groups.last_mut() {
                    group.horizontal_bars = horizontal;
                }
            }
            Event::Empty(start) if local_name(start.name().as_ref()) == b"grouping" => {
                let grouping = match attribute(&start, b"val").as_deref() {
                    Some("stacked") => BarGrouping::Stacked,
                    Some("percentStacked") => BarGrouping::PercentStacked,
                    _ => BarGrouping::Clustered,
                };
                if chart.groups.len() <= 1 {
                    chart.grouping = grouping;
                }
                if let Some(group) = chart.groups.last_mut() {
                    group.grouping = grouping;
                    group.in_rows = attribute(&start, b"val").as_deref() == Some("standard");
                }
            }
            Event::Empty(start) if local_name(start.name().as_ref()) == b"scatterStyle" => {
                let style = match attribute(&start, b"val").as_deref() {
                    Some("marker") => ScatterStyle::Marker,
                    Some("line") => ScatterStyle::Line,
                    Some("smooth") => ScatterStyle::Smooth,
                    Some("smoothMarker") => ScatterStyle::SmoothMarker,
                    _ => ScatterStyle::LineMarker,
                };
                if chart.groups.len() <= 1 {
                    chart.scatter_style = style;
                }
                if let Some(group) = chart.groups.last_mut() {
                    group.scatter_style = style;
                }
            }
            Event::Empty(start)
                if axis.is_some()
                    && stack
                        .last()
                        .is_some_and(|parent| is_axis(parent) || parent == "scaling") =>
            {
                if let Some(axis) = axis.as_mut() {
                    read_axis_setting(axis, &start);
                }
            }
            Event::Empty(start)
                if local_name(start.name().as_ref()) == b"axId"
                    && stack.last().is_some_and(|parent| parent.ends_with("Chart")) =>
            {
                if let (Some(group), Some(id)) =
                    (chart.groups.last_mut(), attribute(&start, b"val"))
                {
                    group.axis_ids.push(id);
                }
            }
            Event::Empty(start)
                if stack.last().is_some_and(|parent| parent == "dLbls")
                    && local_name(start.name().as_ref()).starts_with(b"show") =>
            {
                let shown = attribute(&start, b"val").as_deref().is_none_or(xml_true);
                let mut outside_any_group = DataLabels::default();
                let labels = match series.as_mut() {
                    Some(series) => &mut series.labels,
                    None => match chart.groups.last_mut() {
                        Some(group) => &mut group.labels,
                        None => &mut outside_any_group,
                    },
                };
                labels.set = true;
                match local_name(start.name().as_ref()) {
                    b"showVal" => labels.value = shown,
                    b"showPercent" => labels.percent = shown,
                    b"showCatName" => labels.category = shown,
                    b"showSerName" => labels.series_name = shown,
                    _ => {}
                }
            }
            Event::Empty(start)
                if local_name(start.name().as_ref()) == b"idx"
                    && stack.last().is_some_and(|parent| parent == "bandFmt") =>
            {
                band = attribute(&start, b"val")
                    .and_then(|value| value.parse::<usize>().ok())
                    .filter(|index| *index < max_events);
            }
            Event::Empty(start)
                if series.is_none()
                    && band.is_some()
                    && matches!(local_name(start.name().as_ref()), b"srgbClr" | b"schemeClr") =>
            {
                if let Some(color) = color_value(&start, theme) {
                    apply_band_color(&mut chart, &stack, band, color);
                }
            }
            Event::Empty(start)
                if series.is_some()
                    && matches!(local_name(start.name().as_ref()), b"srgbClr" | b"schemeClr") =>
            {
                if let (Some(series), Some(color)) = (series.as_mut(), color_value(&start, theme)) {
                    apply_series_color(series, &stack, point, color);
                }
            }
            Event::Empty(start) if color.is_some() => {
                if let (Some((_, color)), Some(value)) = (
                    color.as_mut(),
                    attribute(&start, b"val").and_then(|value| value.parse::<f64>().ok()),
                ) {
                    let name =
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                    *color = transformed_drawingml_color(color, &name, value);
                }
            }
            Event::Empty(start)
                if local_name(start.name().as_ref()) == b"idx"
                    && stack.last().is_some_and(|parent| parent == "dPt") =>
            {
                point = attribute(&start, b"val")
                    .and_then(|value| value.parse::<usize>().ok())
                    .filter(|index| *index < max_events);
            }
            Event::Empty(start) if local_name(start.name().as_ref()) == b"explosion" => {
                let share = attribute(&start, b"val")
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|value| value.is_finite())
                    .map_or(0.0, |value| (value / 100.0).clamp(0.0, 4.0));
                if let Some(series) = series.as_mut() {
                    if stack.last().is_some_and(|parent| parent == "dPt") {
                        if let Some(point) = point {
                            series.point_explosion.insert(point, share);
                        }
                    } else {
                        series.explosion = share;
                    }
                }
            }
            Event::Empty(start) if stack.last().is_some_and(|parent| parent == "view3D") => {
                read_view(&mut chart.view, &start);
            }
            Event::Empty(start)
                if matches!(
                    local_name(start.name().as_ref()),
                    b"gapWidth" | b"gapDepth" | b"shape" | b"wireframe"
                ) && stack
                    .last()
                    .is_some_and(|parent| parent.ends_with("Chart") || parent == "ser") =>
            {
                read_solid_setting(chart.groups.last_mut(), series.as_mut(), &start);
            }
            Event::Empty(start) if local_name(start.name().as_ref()) == b"varyColors" => {
                if let Some(group) = chart.groups.last_mut() {
                    group.vary_colors = attribute(&start, b"val").as_deref().is_none_or(xml_true);
                }
            }
            Event::Empty(start) if local_name(start.name().as_ref()) == b"radarStyle" => {
                if let Some(group) = chart.groups.last_mut() {
                    group.filled = attribute(&start, b"val").as_deref() == Some("filled");
                }
            }
            Event::Empty(start) if local_name(start.name().as_ref()) == b"firstSliceAng" => {
                chart.first_slice_angle = attribute(&start, b"val")
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|value| (0.0..=360.0).contains(value))
                    .unwrap_or(0.0);
            }
            Event::Empty(start)
                if local_name(start.name().as_ref()) == b"smooth"
                    && stack.last().is_some_and(|parent| parent == "ser") =>
            {
                if let Some(series) = series.as_mut() {
                    series.smooth = attribute(&start, b"val").as_deref().is_none_or(xml_true);
                }
            }
            Event::Empty(start)
                if local_name(start.name().as_ref()) == b"symbol"
                    && stack.last().is_some_and(|parent| parent == "marker") =>
            {
                if let Some(series) = series.as_mut() {
                    series.markers = attribute(&start, b"val").as_deref() != Some("none");
                }
            }
            Event::Empty(start) if local_name(start.name().as_ref()) == b"holeSize" => {
                chart.doughnut_hole_percent = attribute(&start, b"val")
                    .and_then(|value| value.parse::<u8>().ok())
                    .filter(|value| (10..=90).contains(value));
            }
            Event::Empty(start) if local_name(start.name().as_ref()) == b"legend" => {
                chart.legend_visible = true;
            }
            Event::Empty(start)
                if local_name(start.name().as_ref()) == b"legendPos"
                    && stack.last().is_some_and(|item| item == "legend") =>
            {
                chart.legend_position = LegendPosition::parse(attribute(&start, b"val").as_deref());
            }
            Event::Empty(start)
                if local_name(start.name().as_ref()) == b"delete"
                    && stack.iter().any(|item| item == "legend") =>
            {
                if attribute(&start, b"val").as_deref().is_some_and(xml_true) {
                    chart.legend_visible = false;
                }
            }
            Event::Empty(start) if local_name(start.name().as_ref()) == b"pt" => {
                let index = attribute(&start, b"idx")
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(next_cache_index);
                if index >= max_events {
                    return Err(Error::LimitExceeded(format!(
                        "chart point index {index} exceeds chart event limit {max_events}"
                    )));
                }
                next_cache_index = index.saturating_add(1);
            }
            Event::Empty(start) if local_name(start.name().as_ref()) == b"ptCount" => {
                let count = attribute(&start, b"val")
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(0);
                if count > max_events {
                    return Err(Error::LimitExceeded(format!(
                        "chart point count {count} exceeds chart event limit {max_events}"
                    )));
                }
                if let Some(target) = capture_target(&stack, series.is_some()) {
                    ensure_capture_length(series.as_mut(), target, count, &mut cache_slots)?;
                }
            }
            Event::Empty(start) if local_name(start.name().as_ref()) == b"plotVisOnly" => {
                chart.plot_visible_only = attribute(&start, b"val").as_deref().is_none_or(xml_true);
            }
            Event::Text(value) if capture.is_some() || formula.is_some() => {
                text.push_str(&value.decode().map_err(|error| {
                    Error::InvalidInput(format!("invalid chart text: {error}"))
                })?);
            }
            Event::GeneralRef(reference) if capture.is_some() || formula.is_some() => {
                text.push_str(&decode_xml_reference(&reference, "chart text")?);
            }
            Event::End(end) => {
                let qualified_name = end.name();
                let name = local_name(qualified_name.as_ref());
                if name == b"f" {
                    if let Some(target) = formula.take()
                        && let Some(series) = series.as_mut()
                    {
                        let reference =
                            Some(text.trim().to_string()).filter(|value| !value.is_empty());
                        match target {
                            Capture::SeriesName => series.references.name = reference,
                            Capture::Category => series.references.categories = reference,
                            Capture::XValue => series.references.x_values = reference,
                            Capture::Value => series.references.values = reference,
                            Capture::Title
                            | Capture::AxisTitle
                            | Capture::Size
                            | Capture::CategoryFormat => {}
                        }
                    }
                } else if matches!(name, b"v" | b"t" | b"formatCode") {
                    if let Some((target, index)) = capture.take() {
                        apply_capture(
                            &mut chart,
                            series.as_mut(),
                            axis.as_mut(),
                            target,
                            index,
                            &text,
                            &mut cache_slots,
                        )?;
                    }
                } else if name == b"pt" {
                    point_index = None;
                } else if name == b"dPt" {
                    point = None;
                } else if name == b"bandFmt" {
                    band = None;
                } else if let Some((_, color)) =
                    color.take_if(|(depth, _)| *depth + 1 == stack.len())
                {
                    let path = &stack[..stack.len() - 1];
                    if let Some(series) = series.as_mut() {
                        apply_series_color(series, path, point, color);
                    } else {
                        apply_band_color(&mut chart, path, band, color);
                    }
                } else if name == b"ser"
                    && let Some(series) = series.take()
                {
                    chart.series.push(series);
                } else if matches!(name, b"catAx" | b"dateAx" | b"serAx" | b"valAx")
                    && let Some(axis) = axis.take()
                {
                    if chart.text.axis.is_none() && !axis.deleted {
                        chart.text.axis = axis.text_size;
                    }
                    chart.axes.push(axis);
                }
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    if chart.kind == ChartKind::Pie && chart.groups.iter().any(|group| group.solid) {
        // A 3-D pie is turned by its view.
        chart.first_slice_angle = chart.view.turn.unwrap_or(0.0);
    }
    show_numbered_categories(&mut chart, date_1904);
    Ok(chart)
}

/// Categories that are numbers are written as their axis or their cells
/// format them, so that a date is not its serial number.
fn show_numbered_categories(chart: &mut ChartData, date_1904: bool) {
    let own_format = |group: usize| {
        let ids = &chart.groups.get(group)?.axis_ids;
        let axis = chart
            .axes
            .iter()
            .find(|axis| ids.first() == Some(&axis.id))?;
        axis.format.clone().filter(|_| !axis.source_linked)
    };
    let formats = chart
        .series
        .iter()
        .map(|series| {
            let source = series.category_format.as_ref()?;
            Some(own_format(series.group).unwrap_or_else(|| source.clone()))
        })
        .collect::<Vec<_>>();
    for (series, format) in chart.series.iter_mut().zip(formats) {
        let Some(format) = format.filter(|format| !format.eq_ignore_ascii_case("general")) else {
            continue;
        };
        for name in series.categories.iter_mut().flatten() {
            if let Ok(value) = name.trim().parse::<f64>()
                && value.is_finite()
            {
                *name = super::xlsx::format_number_as(value, &format, date_1904);
            }
        }
    }
}

fn read_text_size(
    sizes: &mut ChartTextSizes,
    axis: Option<&mut ChartAxis>,
    start: &quick_xml::events::BytesStart<'_>,
    stack: &[String],
) {
    if !matches!(local_name(start.name().as_ref()), b"defRPr" | b"rPr") {
        return;
    }
    let within = |name: &str| stack.iter().any(|item| item == name);
    if axis.is_none()
        && within("title")
        && attribute(start, b"b").is_some_and(|value| !xml_true(&value))
    {
        sizes.title_plain = true;
    }
    let Some(size) = attribute(start, b"sz")
        .and_then(|value| value.parse::<f64>().ok())
        .map(|value| value / 100.0)
        .filter(|size| (1.0..=400.0).contains(size))
    else {
        return;
    };
    if let Some(axis) = axis {
        if within("txPr") && !within("title") {
            axis.text_size.get_or_insert(size);
        }
    } else if within("title") {
        sizes.title.get_or_insert(size);
    } else if stack.get(1).is_some_and(|item| item == "txPr") {
        sizes.all.get_or_insert(size);
    }
}

impl ChartData {
    /// What the report says of a chart of which only a note is drawn.
    pub(crate) fn warning(&self) -> Option<String> {
        (self.kind == ChartKind::Unsupported).then(|| {
            if self.not_drawn.is_empty() {
                "a chart of plot types that do not combine is not drawn".into()
            } else {
                format!("a chart of type {} is not drawn", self.not_drawn)
            }
        })
    }
}

fn chart_kind(name: &str) -> Option<ChartKind> {
    match name {
        "barChart" | "bar3DChart" => Some(ChartKind::Bar),
        "lineChart" | "line3DChart" => Some(ChartKind::Line),
        "pieChart" | "pie3DChart" => Some(ChartKind::Pie),
        "doughnutChart" => Some(ChartKind::Doughnut),
        "areaChart" | "area3DChart" => Some(ChartKind::Area),
        "scatterChart" => Some(ChartKind::Scatter),
        "ofPieChart" => Some(ChartKind::Pie),
        "bubbleChart" => Some(ChartKind::Bubble),
        "radarChart" => Some(ChartKind::Radar),
        "stockChart" => Some(ChartKind::Stock),
        "surfaceChart" | "surface3DChart" => Some(ChartKind::Surface),
        _ => None,
    }
}

fn xml_true(value: &str) -> bool {
    matches!(value, "1" | "true")
}

fn register_chart_group(chart: &mut ChartData, name: &str) {
    let kind = chart_kind(name).unwrap_or(ChartKind::Unsupported);
    if kind == ChartKind::Unsupported {
        chart.not_drawn = name.into();
    }
    let solid = name.ends_with("3DChart");
    chart.groups.push(ChartGroup {
        kind,
        solid,
        in_rows: solid && kind != ChartKind::Bar,
        ..ChartGroup::default()
    });
    let first = chart.groups[0].kind;
    let combinable =
        |kind: ChartKind| matches!(kind, ChartKind::Bar | ChartKind::Line | ChartKind::Area);
    chart.kind = if chart.groups.len() == 1 {
        kind
    } else if chart.groups.iter().all(|group| combinable(group.kind))
        || chart
            .groups
            .iter()
            .all(|group| group.kind == ChartKind::Scatter)
        || chart
            .groups
            .iter()
            .all(|group| group.kind == ChartKind::Radar)
        || chart
            .groups
            .iter()
            .all(|group| combinable(group.kind) || group.kind == ChartKind::Stock)
    {
        // A combination chart: bars, lines and areas share the category
        // axis, each on its own value axis.
        first
    } else {
        ChartKind::Unsupported
    };
}

fn is_axis(name: &str) -> bool {
    matches!(name, "catAx" | "dateAx" | "serAx" | "valAx")
}

fn read_axis_setting(axis: &mut ChartAxis, start: &quick_xml::events::BytesStart<'_>) {
    let value = attribute(start, b"val");
    let number = || {
        value
            .as_deref()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite())
    };
    match local_name(start.name().as_ref()) {
        b"axId" => axis.id = value.unwrap_or_default(),
        b"axPos" => axis.position = value.unwrap_or_default(),
        b"delete" => axis.deleted = value.as_deref().is_none_or(xml_true),
        b"crosses" => axis.crosses_max = value.as_deref() == Some("max"),
        b"majorGridlines" => axis.gridlines = true,
        b"orientation" => axis.reversed = value.as_deref() == Some("maxMin"),
        b"min" => axis.minimum = number(),
        b"max" => axis.maximum = number(),
        b"majorUnit" => axis.step = number().filter(|step| *step > 0.0),
        b"numFmt" => {
            axis.format = attribute(start, b"formatCode").filter(|code| !code.is_empty());
            axis.source_linked = attribute(start, b"sourceLinked")
                .as_deref()
                .is_some_and(xml_true);
        }
        b"crossBetween" => axis.on_edges = Some(value.as_deref() == Some("midCat")),
        b"tickLblPos" => axis.tick_labels = value.as_deref() != Some("none"),
        _ => {}
    }
}

/// A colour in a series' own shape properties: the fill for bars and
/// areas, the line for a line series with no fill.
fn apply_series_color(
    series: &mut ChartSeries,
    stack: &[String],
    point: Option<usize>,
    color: String,
) {
    let Some(position) = stack.iter().rposition(|item| item == "ser") else {
        return;
    };
    let path = stack[position + 1..]
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    if path.last() != Some(&"solidFill") {
        return;
    }
    match path.first() {
        Some(&"spPr") if series.color.is_none() => series.color = Some(color),
        // The fill of the point; its line is most often the white gap
        // between slices.
        Some(&"dPt") if path[1..] == ["spPr", "solidFill"] => {
            if let Some(point) = point {
                series.point_colors.insert(point, color);
            }
        }
        _ => {}
    }
}

/// The colour of a surface's band: its fill, or its line in a net.
fn apply_band_color(chart: &mut ChartData, stack: &[String], band: Option<usize>, color: String) {
    let Some(position) = stack.iter().rposition(|item| item == "bandFmt") else {
        return;
    };
    let path = stack[position + 1..]
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let (Some(group), Some(band)) = (chart.groups.last_mut(), band) else {
        return;
    };
    match path.as_slice() {
        ["spPr", "solidFill"] => {
            group.bands.insert(band, color);
        }
        ["spPr", "ln", "solidFill"] if group.wireframe => {
            group.bands.entry(band).or_insert(color);
        }
        _ => {}
    }
}

fn read_view(view: &mut ChartView, start: &quick_xml::events::BytesStart<'_>) {
    let value = attribute(start, b"val");
    let number = value
        .as_deref()
        .and_then(|value| value.trim_end_matches('%').parse::<f64>().ok())
        .filter(|value| value.is_finite());
    match (local_name(start.name().as_ref()), number) {
        (b"rotX", Some(value)) => view.tip = Some(value.clamp(-90.0, 90.0)),
        (b"rotY", Some(value)) => view.turn = Some(value.rem_euclid(360.0)),
        (b"perspective", Some(value)) => view.angle = (value / 2.0).clamp(0.0, 120.0),
        (b"hPercent", Some(value)) => view.height = Some((value / 100.0).clamp(0.05, 5.0)),
        (b"depthPercent", Some(value)) => view.depth = (value / 100.0).clamp(0.2, 20.0),
        (b"rAngAx", _) => view.right_angles = value.as_deref().is_none_or(xml_true),
        _ => {}
    }
}

/// The settings of a 3-D column chart or a surface.
fn read_solid_setting(
    group: Option<&mut ChartGroup>,
    series: Option<&mut ChartSeries>,
    start: &quick_xml::events::BytesStart<'_>,
) {
    let value = attribute(start, b"val");
    let gap = value
        .as_deref()
        .and_then(|value| value.trim_end_matches('%').parse::<f64>().ok())
        .filter(|value| (0.0..=500.0).contains(value))
        .map_or(1.5, |value| value / 100.0);
    let name = start.name();
    let name = local_name(name.as_ref());
    if let Some(series) = series {
        if name == b"shape" {
            series.shape = value.as_deref().map(BarShape::parse);
        }
    } else if let Some(group) = group {
        match name {
            b"gapWidth" => group.gap_width = gap,
            b"gapDepth" => group.gap_depth = gap,
            b"shape" => group.shape = BarShape::parse(value.as_deref().unwrap_or_default()),
            b"wireframe" => group.wireframe = value.as_deref().is_none_or(xml_true),
            _ => {}
        }
    }
}

/// The colour a `srgbClr` or `schemeClr` names.
fn color_value(
    start: &quick_xml::events::BytesStart<'_>,
    theme: &HashMap<String, String>,
) -> Option<String> {
    let value = attribute(start, b"val")?;
    match local_name(start.name().as_ref()) {
        b"srgbClr" if value.len() == 6 => Some(format!("#{}", value.to_ascii_uppercase())),
        b"schemeClr" => {
            let name = match value.as_str() {
                "tx1" => "dk1",
                "bg1" => "lt1",
                "tx2" => "dk2",
                "bg2" => "lt2",
                name => name,
            };
            theme.get(name).cloned().or_else(|| {
                name.strip_prefix("accent")
                    .and_then(|index| index.parse::<usize>().ok())
                    .filter(|index| (1..=6).contains(index))
                    .map(|index| CHART_COLORS[index - 1].to_string())
            })
        }
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum Capture {
    Size,
    Title,
    AxisTitle,
    SeriesName,
    Category,
    CategoryFormat,
    XValue,
    Value,
}

fn capture_target(stack: &[String], in_series: bool) -> Option<Capture> {
    if !in_series && stack.iter().any(|item| item == "title") {
        return Some(if stack.iter().any(|item| is_axis(item)) {
            Capture::AxisTitle
        } else {
            Capture::Title
        });
    }
    if !in_series {
        return None;
    }
    if stack.iter().any(|item| item == "tx") {
        Some(Capture::SeriesName)
    } else if stack.iter().any(|item| item == "xVal") {
        Some(Capture::XValue)
    } else if stack.iter().any(|item| item == "cat") {
        Some(Capture::Category)
    } else if stack.iter().any(|item| item == "bubbleSize") {
        Some(Capture::Size)
    } else if stack
        .iter()
        .any(|item| matches!(item.as_str(), "val" | "yVal"))
    {
        Some(Capture::Value)
    } else {
        None
    }
}

fn apply_capture(
    chart: &mut ChartData,
    series: Option<&mut ChartSeries>,
    axis: Option<&mut ChartAxis>,
    target: Capture,
    index: Option<usize>,
    text: &str,
    cache_slots: &mut usize,
) -> Result<()> {
    match target {
        Capture::AxisTitle => {
            if let Some(axis) = axis
                && !text.is_empty()
            {
                if !axis.title.is_empty() {
                    axis.title.push(' ');
                }
                axis.title.push_str(text);
            }
        }
        Capture::Title => {
            if !text.is_empty() {
                if !chart.title.is_empty() {
                    chart.title.push(' ');
                }
                chart.title.push_str(text);
            }
        }
        Capture::SeriesName => {
            if let Some(series) = series
                && series.name.is_empty()
            {
                series.name = text.into();
            }
        }
        Capture::Category => {
            if let Some(series) = series {
                set_indexed(
                    &mut series.categories,
                    index,
                    Some(text.into()),
                    cache_slots,
                )?;
            }
        }
        Capture::CategoryFormat => {
            if let Some(series) = series {
                series.category_format = Some(text.into());
            }
        }
        Capture::XValue => {
            if let Some(series) = series {
                let value = text.parse::<f64>().ok().filter(|value| value.is_finite());
                set_indexed(&mut series.x_values, index, value, cache_slots)?;
            }
        }
        Capture::Value => {
            if let Some(series) = series {
                let value = text.parse::<f64>().ok().filter(|value| value.is_finite());
                set_indexed(&mut series.values, index, value, cache_slots)?;
            }
        }
        Capture::Size => {
            if let Some(series) = series {
                let value = text.parse::<f64>().ok().filter(|value| value.is_finite());
                set_indexed(&mut series.sizes, index, value, cache_slots)?;
            }
        }
    }
    Ok(())
}

fn set_indexed<T>(
    values: &mut Vec<Option<T>>,
    index: Option<usize>,
    value: Option<T>,
    cache_slots: &mut usize,
) -> Result<()> {
    let new_len = index.map_or(values.len().saturating_add(1), |index| {
        values.len().max(index.saturating_add(1))
    });
    let added = new_len.saturating_sub(values.len());
    let total = cache_slots.saturating_add(added);
    if total > MAX_CHART_CACHE_SLOTS {
        return Err(Error::LimitExceeded(format!(
            "chart cache arrays exceed {MAX_CHART_CACHE_SLOTS} slots"
        )));
    }
    if new_len > values.len() {
        values.resize_with(new_len, || None);
        *cache_slots = total;
    }
    if let Some(index) = index {
        values[index] = value;
    } else if let Some(last) = values.last_mut() {
        *last = value;
    }
    Ok(())
}

fn ensure_capture_length(
    series: Option<&mut ChartSeries>,
    target: Capture,
    count: usize,
    cache_slots: &mut usize,
) -> Result<()> {
    let Some(series) = series else {
        return Ok(());
    };
    match target {
        Capture::Category => ensure_slots(&mut series.categories, count, cache_slots),
        Capture::XValue => ensure_slots(&mut series.x_values, count, cache_slots),
        Capture::Size => ensure_slots(&mut series.sizes, count, cache_slots),
        Capture::Value => ensure_slots(&mut series.values, count, cache_slots),
        Capture::CategoryFormat | Capture::Title | Capture::AxisTitle | Capture::SeriesName => {
            Ok(())
        }
    }
}

fn ensure_slots<T>(
    values: &mut Vec<Option<T>>,
    count: usize,
    cache_slots: &mut usize,
) -> Result<()> {
    let added = count.saturating_sub(values.len());
    let total = cache_slots.saturating_add(added);
    if total > MAX_CHART_CACHE_SLOTS {
        return Err(Error::LimitExceeded(format!(
            "chart cache arrays exceed {MAX_CHART_CACHE_SLOTS} slots"
        )));
    }
    if count > values.len() {
        values.resize_with(count, || None);
        *cache_slots = total;
    }
    Ok(())
}

/// The text of a chart whose file and application give no size.
const DEFAULT_TEXT_SIZE: f64 = 10.0;

pub(crate) fn render_chart(
    chart: &ChartData,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    id_prefix: &str,
) -> Vec<Node> {
    // A chart is laid out for labels of `TICK_FONT` and enlarged to the size
    // its labels have. In a small box the text gives way before the plot.
    let all = chart.text.all.unwrap_or(DEFAULT_TEXT_SIZE);
    let size = chart.text.axis.unwrap_or(all);
    let scale = (size / axes::TICK_FONT)
        .min(width / 110.0)
        .min(height / 80.0)
        .max(0.25);
    let title_size = chart.text.title.unwrap_or(all * 1.2);
    let mut nodes = lay_out_chart(
        chart,
        [x / scale, y / scale, width / scale, height / scale],
        title_size / size * axes::TICK_FONT,
        id_prefix,
    );
    for node in &mut nodes {
        enlarge(node, scale);
    }
    nodes
}

fn enlarge(node: &mut Node, scale: f64) {
    match node {
        // Lines keep the width they were given.
        Node::Path { d, fill, .. } => {
            *d = enlarged_path(d, scale);
            if let Paint::LinearGradient(gradient) = fill {
                for place in [
                    &mut gradient.x1,
                    &mut gradient.y1,
                    &mut gradient.x2,
                    &mut gradient.y2,
                ] {
                    *place *= scale;
                }
            }
        }
        Node::Text {
            x,
            y,
            runs,
            transform,
            ..
        } => {
            *x *= scale;
            *y *= scale;
            transform[4] *= scale;
            transform[5] *= scale;
            for run in runs {
                run.font_size *= scale;
            }
        }
        Node::Image { .. } | Node::Group { .. } => {}
    }
}

/// Path data of absolute commands, as this module writes it, at `scale`.
fn enlarged_path(d: &str, scale: f64) -> String {
    let mut command = "";
    let mut place = 0;
    d.split_ascii_whitespace()
        .map(|part| {
            let Ok(value) = part.parse::<f64>() else {
                command = part;
                place = 0;
                return part.to_owned();
            };
            place += 1;
            // The angle and the two flags of an arc are no lengths.
            if command == "A" && matches!((place - 1) % 7, 2..=4) {
                return part.to_owned();
            }
            number(value * scale)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn lay_out_chart(
    chart: &ChartData,
    [x, y, width, height]: [f64; 4],
    title_size: f64,
    id_prefix: &str,
) -> Vec<Node> {
    let mut nodes = Vec::new();
    let mut title_height = 8.0;
    if !chart.title.is_empty() {
        let widest = axes::text_width(&chart.title, title_size);
        let title_size = title_size
            .min(title_size * (width - 8.0) / widest.max(1.0))
            .max(title_size / 2.0);
        title_height = title_size * 2.0;
        nodes.push(text_node(
            format!("{id_prefix}-title"),
            x + width / 2.0,
            y + title_size * 4.0 / 3.0,
            chart.title.clone(),
            title_size,
            TextAnchor::Middle,
            "chart-title",
        ));
        if let Some(Node::Text { runs, .. }) = nodes.last_mut()
            && !chart.text.title_plain
        {
            runs[0].bold = true;
        }
    }
    let show_legend = chart.legend_visible && chart.kind != ChartKind::Unsupported;
    let position = chart.legend_position;
    let beside = matches!(
        position,
        LegendPosition::Right | LegendPosition::TopRight | LegendPosition::Left
    );
    let legend_width = if show_legend && beside {
        // As wide as its widest name, up to about half of the chart.
        let widest = legend_labels(chart)
            .iter()
            .take(MAX_LEGEND_ITEMS)
            .map(|(_, label)| axes::text_width(label, axes::TICK_FONT))
            .fold(0.0, f64::max);
        (widest + LEGEND_MARGINS).min(width * 0.55)
    } else {
        0.0
    };
    // A legend above or below the plot is a centred row of items, wrapped
    // onto more rows when they do not fit across.
    let rows = if show_legend && !beside {
        legend_rows(&legend_labels(chart), width - 16.0)
    } else {
        Vec::new()
    };
    let legend_height = if rows.is_empty() {
        0.0
    } else {
        rows.len() as f64 * 11.0 + 4.0
    };
    // The box left for the plot once the title and the legend have theirs.
    let mut inner = [x, y + title_height, width, height - title_height];
    match position {
        LegendPosition::Left => inner[0] += legend_width,
        LegendPosition::Top => inner[1] += legend_height,
        _ => {}
    }
    inner[2] -= legend_width;
    inner[3] -= legend_height;
    let plot_y = inner[1];
    let plot_height = (inner[3] - 28.0).max(12.0);
    if !rows.is_empty() {
        let row_y = if position == LegendPosition::Top {
            y + title_height
        } else {
            y + height - legend_height + 2.0
        };
        render_legend_rows(&rows, x + width / 2.0, row_y, id_prefix, &mut nodes);
    }
    let legend_x = if position == LegendPosition::Left {
        x + 4.0
    } else {
        x + width - legend_width + 4.0
    };
    if matches!(chart.kind, ChartKind::Pie | ChartKind::Doughnut) {
        render_pie(
            chart,
            inner[0] + 4.0,
            inner[1],
            (inner[2] - 8.0).max(12.0),
            (inner[3] - 6.0).max(12.0),
            id_prefix,
            &mut nodes,
        );
        if show_legend && beside {
            render_legend_items(
                &legend_labels(chart),
                if position == LegendPosition::Left {
                    legend_x
                } else {
                    inner[0] + inner[2] + 4.0
                },
                plot_y + 8.0,
                id_prefix,
                legend_item_limit(plot_height),
                legend_width - LEGEND_MARGINS,
                &mut nodes,
            );
        }
        return nodes;
    }
    if chart.kind == ChartKind::Unsupported {
        nodes.push(text_node(
            format!("{id_prefix}-unsupported"),
            x + width / 2.0,
            y + height / 2.0,
            "This chart type or combination is not supported".into(),
            10.0,
            TextAnchor::Middle,
            "chart-unsupported",
        ));
        return nodes;
    }
    let plot = if chart.kind == ChartKind::Radar {
        radar::render_radar(chart, inner, id_prefix, &mut nodes);
        inner
    } else if solid::draws(chart) {
        solid::render(chart, inner, id_prefix, &mut nodes)
    } else {
        axes::render_cartesian(chart, inner, id_prefix, &mut nodes)
    };
    if show_legend && beside {
        render_legend_items(
            &legend_labels(chart),
            legend_x,
            plot[1] + 8.0,
            id_prefix,
            legend_item_limit(plot[3]),
            legend_width - LEGEND_MARGINS,
            &mut nodes,
        );
    }
    nodes
}

const CHART_COLORS: [&str; 8] = [
    "#4472C4", "#ED7D31", "#A5A5A5", "#FFC000", "#5B9BD5", "#70AD47", "#264478", "#9E480E",
];
/// Beside the plot: a gap, the swatch with its gap, and a gap after the name.
const LEGEND_MARGINS: f64 = 17.0;
const MAX_LEGEND_ITEMS: usize = 16;
const MAX_LEGEND_LABEL_CHARS: usize = 40;

fn category_value_domain(chart: &ChartData, categories: usize) -> (f64, f64) {
    let positive_total = |index: usize| {
        chart
            .series
            .iter()
            .filter_map(|series| series.values.get(index).copied().flatten())
            .filter(|value| *value > 0.0)
            .sum::<f64>()
    };
    let negative_total = |index: usize| {
        chart
            .series
            .iter()
            .filter_map(|series| series.values.get(index).copied().flatten())
            .filter(|value| *value < 0.0)
            .map(f64::abs)
            .sum::<f64>()
    };
    let has_negative = chart
        .series
        .iter()
        .flat_map(|series| series.values.iter().flatten())
        .any(|value| *value < 0.0);
    if chart.grouping == BarGrouping::PercentStacked {
        (if has_negative { -1.0 } else { 0.0 }, 1.0)
    } else if matches!(chart.grouping, BarGrouping::Stacked) {
        (
            -(0..categories).map(negative_total).fold(0.0_f64, f64::max),
            (0..categories).map(positive_total).fold(0.0_f64, f64::max),
        )
    } else {
        let values = chart
            .series
            .iter()
            .flat_map(|series| series.values.iter().flatten())
            .copied();
        values.fold((0.0_f64, 0.0_f64), |(min, max), value| {
            (min.min(value), max.max(value))
        })
    }
}

/// The legend's entries as (colour, label): one per series, or one per
/// category for a pie or doughnut.
fn legend_labels(chart: &ChartData) -> Vec<(String, String)> {
    if matches!(chart.kind, ChartKind::Pie | ChartKind::Doughnut) {
        return chart
            .series
            .first()
            .map(|series| {
                series
                    .categories
                    .iter()
                    .enumerate()
                    .filter_map(|(index, label)| {
                        label
                            .as_ref()
                            .map(|label| (point_color(chart, series, index), label.clone()))
                    })
                    .collect()
            })
            .unwrap_or_default();
    }
    if chart.kind == ChartKind::Surface {
        let mut bands = solid::band_labels(chart);
        // Down the side the highest band is on top.
        if matches!(
            chart.legend_position,
            LegendPosition::Right | LegendPosition::TopRight | LegendPosition::Left
        ) {
            bands.reverse();
        }
        return bands;
    }
    chart
        .series
        .iter()
        .enumerate()
        .map(|(index, series)| {
            let name = if series.name.trim().is_empty() {
                format!("Series {}", index + 1)
            } else {
                series.name.clone()
            };
            (
                series
                    .color
                    .clone()
                    .unwrap_or_else(|| palette_color(&chart.palette, index)),
                name,
            )
        })
        .collect()
}

/// A legend entry's width in a row: the swatch, the gap and the label.
fn legend_entry_width(label: &str) -> f64 {
    11.0 + axes::text_width(
        &label
            .chars()
            .take(MAX_LEGEND_LABEL_CHARS)
            .collect::<String>(),
        axes::TICK_FONT,
    )
}

/// Split the entries into rows no wider than `width`, at most
/// `MAX_LEGEND_ITEMS` entries in all.
fn legend_rows(labels: &[(String, String)], width: f64) -> Vec<Vec<(String, String)>> {
    let mut rows = Vec::<Vec<(String, String)>>::new();
    let mut used = 0.0;
    for entry in labels.iter().take(MAX_LEGEND_ITEMS) {
        let entry_width = legend_entry_width(&entry.1) + 8.0;
        match rows.last_mut() {
            Some(row) if used + entry_width <= width => {
                row.push(entry.clone());
                used += entry_width;
            }
            _ => {
                rows.push(vec![entry.clone()]);
                used = entry_width;
            }
        }
    }
    rows
}

fn render_legend_rows(
    rows: &[Vec<(String, String)>],
    centre_x: f64,
    top: f64,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    let mut index = 0usize;
    for (row_index, row) in rows.iter().enumerate() {
        let row_width = row
            .iter()
            .map(|(_, label)| legend_entry_width(label) + 8.0)
            .sum::<f64>()
            - 8.0;
        let mut entry_x = centre_x - row_width / 2.0;
        let row_y = top + row_index as f64 * 11.0 + 2.0;
        for (color, label) in row {
            nodes.push(path_node(
                format!("{id_prefix}-legend-swatch-{index}"),
                rectangle(entry_x, row_y, 7.0, 7.0),
                Paint::solid(color.as_str()),
                Stroke::default(),
                "chart-legend-swatch",
            ));
            let mut text = label
                .chars()
                .take(MAX_LEGEND_LABEL_CHARS)
                .collect::<String>();
            if label.chars().nth(MAX_LEGEND_LABEL_CHARS).is_some() {
                text.push('…');
            }
            nodes.push(text_node(
                format!("{id_prefix}-legend-label-{index}"),
                entry_x + 11.0,
                row_y + 6.5,
                text,
                7.0,
                TextAnchor::Start,
                "chart-legend-label",
            ));
            entry_x += legend_entry_width(label) + 8.0;
            index += 1;
        }
    }
}

fn render_legend_items(
    labels: &[(String, String)],
    x: f64,
    y: f64,
    id_prefix: &str,
    max_items: usize,
    label_room: f64,
    nodes: &mut Vec<Node>,
) {
    for (row_index, (color, label)) in labels.iter().take(max_items).enumerate() {
        let row_y = y + row_index as f64 * 11.0;
        nodes.push(path_node(
            format!("{id_prefix}-legend-swatch-{row_index}"),
            rectangle(x, row_y, 7.0, 7.0),
            Paint::solid(color.as_str()),
            Stroke::default(),
            "chart-legend-swatch",
        ));
        let text = legend_label(label, label_room);
        nodes.push(text_node(
            format!("{id_prefix}-legend-label-{row_index}"),
            x + 11.0,
            row_y + 6.5,
            text,
            7.0,
            TextAnchor::Start,
            "chart-legend-label",
        ));
    }
    if labels.len() > max_items {
        nodes.push(text_node(
            format!("{id_prefix}-legend-overflow"),
            x + 11.0,
            y + max_items as f64 * 11.0 + 6.5,
            format!("+ {} more", labels.len() - max_items),
            7.0,
            TextAnchor::Start,
            "chart-legend-overflow",
        ));
    }
}

fn legend_item_limit(plot_height: f64) -> usize {
    (plot_height / 11.0)
        .floor()
        .max(1.0)
        .min(MAX_LEGEND_ITEMS as f64) as usize
}

/// The label, cut to `room` with an ellipsis where it is wider.
fn legend_label(label: &str, room: f64) -> String {
    if axes::text_width(label, axes::TICK_FONT) <= room + 0.5 {
        return label.to_owned();
    }
    let mut text = String::new();
    for character in label.chars() {
        text.push(character);
        if axes::text_width(&text, axes::TICK_FONT) + 4.0 > room && text.chars().count() > 4 {
            text.pop();
            break;
        }
    }
    text.push('…');
    text
}

#[allow(clippy::too_many_arguments)]
fn render_bars(
    chart: &ChartData,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    let categories = chart
        .series
        .iter()
        .map(|series| series.values.len())
        .max()
        .unwrap_or(0);
    if categories == 0 || chart.series.is_empty() {
        return;
    }
    let stacked = matches!(
        chart.grouping,
        BarGrouping::Stacked | BarGrouping::PercentStacked
    );
    let (negative_min, positive_max) = chart
        .hints
        .value_domain
        .unwrap_or_else(|| category_value_domain(chart, categories));
    let positive_total = |index: usize| {
        chart
            .series
            .iter()
            .filter_map(|series| series.values.get(index).copied().flatten())
            .filter(|value| *value > 0.0)
            .sum::<f64>()
    };
    let negative_total = |index: usize| {
        chart
            .series
            .iter()
            .filter_map(|series| series.values.get(index).copied().flatten())
            .filter(|value| *value < 0.0)
            .map(f64::abs)
            .sum::<f64>()
    };
    let positive_max = positive_max.max(if negative_min == 0.0 { 1e-9 } else { 0.0 });
    let range = (positive_max - negative_min).max(1e-9);
    // `barDir="bar"` lays categories down the left edge and grows the bars to
    // the right; the default `col` is the usual column chart.
    let span = if chart.horizontal_bars { height } else { width };
    let plot_length = if chart.horizontal_bars { width } else { height };
    let category_span = span / categories as f64;
    let bar_span = if stacked {
        category_span * 0.75
    } else {
        category_span * 0.75 / chart.series.len() as f64
    };
    let mut positive_base = vec![0.0_f64; categories];
    let mut negative_base = vec![0.0_f64; categories];
    for (series_index, series) in chart.series.iter().enumerate() {
        for (value_index, value) in series.values.iter().enumerate() {
            let Some(value) = value else { continue };
            let plotted_value = if chart.grouping == BarGrouping::PercentStacked {
                let total = if *value >= 0.0 {
                    positive_total(value_index)
                } else {
                    negative_total(value_index)
                };
                if total <= 0.0 { 0.0 } else { *value / total }
            } else {
                *value
            };
            let base = if stacked {
                if plotted_value >= 0.0 {
                    positive_base.get(value_index).copied().unwrap_or(0.0)
                } else {
                    negative_base.get(value_index).copied().unwrap_or(0.0)
                }
            } else {
                0.0
            };
            let end = base + plotted_value;
            // A bar is cut where the axis ends: an axis that does not start
            // at zero shows only the part of each bar above its minimum.
            let low = base.min(end).clamp(negative_min, positive_max);
            let high = base.max(end).clamp(negative_min, positive_max);
            let low_offset = (low - negative_min) * plot_length / range;
            let high_offset = (high - negative_min) * plot_length / range;
            let length = high_offset - low_offset;
            let slot = axes::category_slot(chart, value_index, categories);
            let series_slot = if chart.horizontal_bars && !chart.hints.categories_top_down {
                chart.series.len() - 1 - series_index
            } else {
                series_index
            };
            let offset = if stacked {
                slot as f64 * category_span + category_span * 0.125
            } else {
                slot as f64 * category_span + category_span * 0.125 + series_slot as f64 * bar_span
            };
            let [bar_x, bar_y, bar_width, bar_height] = if chart.horizontal_bars {
                [x + low_offset, y + offset, length, bar_span * 0.9]
            } else {
                [x + offset, y + height - high_offset, bar_span * 0.9, length]
            };
            nodes.push(path_node(
                format!("{id_prefix}-bar-{series_index}-{value_index}"),
                rectangle(bar_x, bar_y, bar_width, bar_height),
                Paint::solid(
                    series
                        .point_colors
                        .get(&value_index)
                        .cloned()
                        .unwrap_or_else(|| series_color(series, series_index)),
                ),
                Stroke::default(),
                "chart-bar",
            ));
            if let Some(text) = axes::label_text(&series.labels, series, value_index, *value, None)
            {
                // Excel puts a clustered bar's label just past its end and a
                // stacked bar's in its middle.
                let (label_x, label_y, anchor) = match (chart.horizontal_bars, stacked) {
                    (true, false) if plotted_value < 0.0 => {
                        (bar_x - 3.0, bar_y + bar_height / 2.0 + 2.5, TextAnchor::End)
                    }
                    (true, false) => (
                        bar_x + bar_width + 3.0,
                        bar_y + bar_height / 2.0 + 2.5,
                        TextAnchor::Start,
                    ),
                    (false, false) if plotted_value < 0.0 => (
                        bar_x + bar_width / 2.0,
                        bar_y + bar_height + 8.0,
                        TextAnchor::Middle,
                    ),
                    (false, false) => (bar_x + bar_width / 2.0, bar_y - 2.5, TextAnchor::Middle),
                    _ => (
                        bar_x + bar_width / 2.0,
                        bar_y + bar_height / 2.0 + 2.5,
                        TextAnchor::Middle,
                    ),
                };
                nodes.push(text_node(
                    format!("{id_prefix}-label-{series_index}-{value_index}"),
                    label_x,
                    label_y,
                    text,
                    7.0,
                    anchor,
                    "chart-data-label",
                ));
            }
            if stacked {
                let base = if plotted_value >= 0.0 {
                    &mut positive_base
                } else {
                    &mut negative_base
                };
                if let Some(slot) = base.get_mut(value_index) {
                    *slot += plotted_value;
                }
            }
        }
    }
    render_category_labels(chart, x, y, width, height, categories, id_prefix, nodes);
}

/// Name each category next to its slot on the category axis.
///
/// The names are read out of the chart part already; without them on the page a
/// reader sees bars with nothing to identify them.
#[allow(clippy::too_many_arguments)]
fn render_category_labels(
    chart: &ChartData,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    categories: usize,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    if chart.hints.hide_category_labels {
        return;
    }
    let Some(names) = chart
        .series
        .iter()
        .map(|series| &series.categories)
        .find(|names| names.iter().any(Option::is_some))
    else {
        return;
    };
    let span = if chart.horizontal_bars { height } else { width };
    // Bars occupy a slot and are labelled at its centre; a line's points sit on
    // the plot edges, so its labels belong under the points themselves.
    let plots_points = !chart.hints.centred_points
        && matches!(
            chart.kind,
            ChartKind::Line | ChartKind::Area | ChartKind::Scatter
        );
    let category_span = span / categories as f64;
    let last = categories.saturating_sub(1).max(1) as f64;
    let labels = if chart.horizontal_bars {
        labels::CategoryLabels::down_the_side(category_span)
    } else {
        labels::CategoryLabels::along(chart, names, category_span)
    };
    for (index, name) in names
        .iter()
        .enumerate()
        .take(categories)
        .step_by(labels.step)
    {
        let Some(name) = name else { continue };
        if name.trim().is_empty() {
            continue;
        }
        let slot = axes::category_slot(chart, index, categories);
        let middle = if plots_points {
            slot as f64 / last * span
        } else {
            slot as f64 * category_span + category_span / 2.0
        };
        let id = format!("{id_prefix}-category-{index}");
        if chart.horizontal_bars {
            nodes.push(text_node(
                id,
                x - 4.0,
                y + middle + axes::TICK_FONT * 0.35,
                name.clone(),
                axes::TICK_FONT,
                TextAnchor::End,
                "chart-category-label",
            ));
        } else {
            labels.push(name, id, x + middle, y + height, nodes);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_lines(
    chart: &ChartData,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    let categories = chart
        .series
        .iter()
        .map(|series| series.values.len())
        .max()
        .unwrap_or(0);
    if categories > 0 {
        render_category_labels(chart, x, y, width, height, categories, id_prefix, nodes);
    }
    let (minimum, maximum) = chart.hints.value_domain.unwrap_or_else(|| {
        chart
            .series
            .iter()
            .flat_map(|series| series.values.iter().flatten())
            .copied()
            .fold((0.0_f64, 0.0_f64), |(minimum, maximum), value| {
                (minimum.min(value), maximum.max(value))
            })
    });
    let range = (maximum - minimum).max(1e-9);
    let point_x = |index: usize| {
        if chart.hints.centred_points {
            x + (index as f64 + 0.5) / categories.max(1) as f64 * width
        } else {
            x + index as f64 / categories.saturating_sub(1).max(1) as f64 * width
        }
    };
    for (series_index, series) in chart.series.iter().enumerate() {
        if series.values.is_empty() {
            continue;
        }
        let color = series_color(series, series_index);
        let mut runs = Vec::<Vec<(f64, f64)>>::new();
        let mut run = Vec::new();
        for (index, value) in series.values.iter().enumerate() {
            match value {
                Some(value) => run.push((
                    point_x(index),
                    y + height - (value - minimum) / range * height,
                )),
                None if !run.is_empty() => runs.push(std::mem::take(&mut run)),
                None => {}
            }
        }
        if !run.is_empty() {
            runs.push(run);
        }
        let path = runs
            .iter()
            .map(|run| polyline(run, series.smooth))
            .collect::<Vec<_>>()
            .join(" ");
        if path.is_empty() {
            continue;
        }
        nodes.push(path_node(
            format!("{id_prefix}-line-{series_index}"),
            path,
            Paint::None,
            Stroke {
                paint: Paint::solid(color.as_str()),
                width: 1.5,
                miter_limit: 10.0,
                ..Stroke::default()
            },
            "chart-line",
        ));
        for (index, value) in series.values.iter().enumerate() {
            let Some(value) = value else { continue };
            let (cx, cy) = (
                point_x(index),
                y + height - (value - minimum) / range * height,
            );
            if series.markers {
                nodes.push(path_node(
                    format!("{id_prefix}-line-point-{series_index}-{index}"),
                    circle(cx, cy, 2.0),
                    Paint::solid(color.as_str()),
                    Stroke::default(),
                    "chart-line-point",
                ));
            }
            if let Some(text) = axes::label_text(&series.labels, series, index, *value, None) {
                nodes.push(text_node(
                    format!("{id_prefix}-label-{series_index}-{index}"),
                    cx + 3.0,
                    cy - 3.0,
                    text,
                    7.0,
                    TextAnchor::Start,
                    "chart-data-label",
                ));
            }
        }
    }
}

/// A path through the points: straight segments, or a smooth curve through
/// every point as Excel draws a smoothed line.
fn polyline(points: &[(f64, f64)], smooth: bool) -> String {
    let Some(first) = points.first() else {
        return String::new();
    };
    let mut path = format!("M {} {}", number(first.0), number(first.1));
    if !smooth || points.len() < 3 {
        for point in &points[1..] {
            path.push_str(&format!(" L {} {}", number(point.0), number(point.1)));
        }
        return path;
    }
    // Catmull-Rom through the points, as cubic Bezier segments.
    for index in 0..points.len() - 1 {
        let before = points[index.saturating_sub(1)];
        let start = points[index];
        let end = points[index + 1];
        let after = points[(index + 2).min(points.len() - 1)];
        let control_1 = (
            start.0 + (end.0 - before.0) / 6.0,
            start.1 + (end.1 - before.1) / 6.0,
        );
        let control_2 = (
            end.0 - (after.0 - start.0) / 6.0,
            end.1 - (after.1 - start.1) / 6.0,
        );
        path.push_str(&format!(
            " C {} {} {} {} {} {}",
            number(control_1.0),
            number(control_1.1),
            number(control_2.0),
            number(control_2.1),
            number(end.0),
            number(end.1)
        ));
    }
    path
}

fn circle(cx: f64, cy: f64, radius: f64) -> String {
    format!(
        "M {} {} A {r} {r} 0 1 0 {} {} A {r} {r} 0 1 0 {} {} Z",
        number(cx - radius),
        number(cy),
        number(cx + radius),
        number(cy),
        number(cx - radius),
        number(cy),
        r = number(radius)
    )
}

/// A series' colour: its own, or the theme's accent colour for its place.
/// The colour Office gives the series or point `index` that names none: the
/// theme's accents in turn, darker the second time round.
fn palette_color(palette: &[String], index: usize) -> String {
    if palette.is_empty() {
        return CHART_COLORS[index % CHART_COLORS.len()].to_string();
    }
    let color = &palette[index % palette.len()];
    match index / palette.len() % 3 {
        0 => color.clone(),
        1 => transformed_drawingml_color(color, "lumMod", 60_000.0),
        _ => {
            let darker = transformed_drawingml_color(color, "lumMod", 80_000.0);
            transformed_drawingml_color(&darker, "lumOff", 20_000.0)
        }
    }
}

/// The colour of a slice.
fn point_color(chart: &ChartData, series: &ChartSeries, index: usize) -> String {
    series
        .point_colors
        .get(&index)
        .cloned()
        .unwrap_or_else(|| palette_color(&chart.palette, index))
}

fn series_color(series: &ChartSeries, index: usize) -> String {
    series
        .color
        .clone()
        .unwrap_or_else(|| CHART_COLORS[index % CHART_COLORS.len()].to_string())
}

#[allow(clippy::too_many_arguments)]
fn render_scatter(
    chart: &ChartData,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    let mut points = Vec::<Vec<(f64, f64)>>::new();
    let mut bounds = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for series in &chart.series {
        let series_points = series
            .x_values
            .iter()
            .zip(&series.values)
            .filter_map(|(x_value, y_value)| {
                x_value.as_ref().copied().zip(y_value.as_ref().copied())
            })
            .collect::<Vec<_>>();
        for (x_value, y_value) in &series_points {
            bounds.0 = bounds.0.min(*x_value);
            bounds.1 = bounds.1.max(*x_value);
            bounds.2 = bounds.2.min(*y_value);
            bounds.3 = bounds.3.max(*y_value);
        }
        points.push(series_points);
    }
    if !bounds.0.is_finite() {
        return;
    }
    if let Some((low, high)) = chart.hints.x_domain {
        (bounds.0, bounds.1) = (low, high);
    }
    if let Some((low, high)) = chart.hints.value_domain {
        (bounds.2, bounds.3) = (low, high);
    }
    let map_x = |value: f64| {
        if (bounds.1 - bounds.0).abs() < f64::EPSILON {
            x + width / 2.0
        } else {
            x + (value - bounds.0) / (bounds.1 - bounds.0) * width
        }
    };
    let map_y = |value: f64| {
        if (bounds.3 - bounds.2).abs() < f64::EPSILON {
            y + height / 2.0
        } else {
            y + height - (value - bounds.2) / (bounds.3 - bounds.2) * height
        }
    };
    let show_line = matches!(
        chart.scatter_style,
        ScatterStyle::Line
            | ScatterStyle::LineMarker
            | ScatterStyle::Smooth
            | ScatterStyle::SmoothMarker
    );
    let show_markers = matches!(
        chart.scatter_style,
        ScatterStyle::Marker | ScatterStyle::LineMarker | ScatterStyle::SmoothMarker
    );
    let smooth_style = matches!(
        chart.scatter_style,
        ScatterStyle::Smooth | ScatterStyle::SmoothMarker
    );
    for (series_index, series_points) in points.iter().enumerate() {
        if series_points.is_empty() {
            continue;
        }
        let series = &chart.series[series_index];
        let color = series_color(series, series_index);
        if show_line && series_points.len() > 1 {
            let mapped = series_points
                .iter()
                .map(|(x_value, y_value)| (map_x(*x_value), map_y(*y_value)))
                .collect::<Vec<_>>();
            nodes.push(path_node(
                format!("{id_prefix}-scatter-line-{series_index}"),
                polyline(&mapped, smooth_style || series.smooth),
                Paint::None,
                Stroke {
                    paint: Paint::solid(color.as_str()),
                    width: 1.25,
                    miter_limit: 10.0,
                    ..Stroke::default()
                },
                "chart-scatter-line",
            ));
        }
        for (point_index, (x_value, y_value)) in series_points.iter().enumerate() {
            let cx = map_x(*x_value);
            let cy = map_y(*y_value);
            if show_markers {
                nodes.push(path_node(
                    format!("{id_prefix}-scatter-point-{series_index}-{point_index}"),
                    circle(cx, cy, 2.0),
                    Paint::solid(color.as_str()),
                    Stroke::default(),
                    "chart-scatter-point",
                ));
            }
            if let Some(text) =
                axes::label_text(&series.labels, series, point_index, *y_value, None)
            {
                nodes.push(text_node(
                    format!("{id_prefix}-label-{series_index}-{point_index}"),
                    cx + 3.0,
                    cy - 3.0,
                    text,
                    7.0,
                    TextAnchor::Start,
                    "chart-data-label",
                ));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_area(
    chart: &ChartData,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    let count = chart
        .series
        .iter()
        .map(|series| series.values.len())
        .max()
        .unwrap_or(0);
    if count == 0 {
        return;
    }
    let stacked = matches!(
        chart.grouping,
        BarGrouping::Stacked | BarGrouping::PercentStacked
    );
    let percent = chart.grouping == BarGrouping::PercentStacked;
    let positive_total = |index: usize| {
        chart
            .series
            .iter()
            .filter_map(|series| series.values.get(index).copied().flatten())
            .filter(|value| *value > 0.0)
            .sum::<f64>()
    };
    let negative_total = |index: usize| {
        chart
            .series
            .iter()
            .filter_map(|series| series.values.get(index).copied().flatten())
            .filter(|value| *value < 0.0)
            .map(f64::abs)
            .sum::<f64>()
    };
    let (minimum, maximum) = chart
        .hints
        .value_domain
        .unwrap_or_else(|| category_value_domain(chart, count));
    let range = (maximum - minimum).max(1e-9);
    let map_y =
        |value: f64| y + height - (value.clamp(minimum, maximum) - minimum) / range * height;
    let category_count = count.saturating_sub(1).max(1) as f64;
    for (series_index, series) in chart.series.iter().enumerate() {
        let mut path = String::new();
        let mut start = 0usize;
        while start < series.values.len() {
            while start < series.values.len() && series.values[start].is_none() {
                start += 1;
            }
            if start == series.values.len() {
                break;
            }
            let mut end = start;
            while end + 1 < series.values.len() && series.values[end + 1].is_some() {
                end += 1;
            }
            for index in start..=end {
                let x_value = x + index as f64 / category_count * width;
                let raw_value = series.values[index].unwrap_or_default();
                let side_total = if raw_value >= 0.0 {
                    positive_total(index)
                } else {
                    negative_total(index)
                };
                let value = if percent && side_total > 0.0 {
                    raw_value / side_total
                } else {
                    raw_value
                };
                let base = if stacked && raw_value >= 0.0 {
                    chart
                        .series
                        .iter()
                        .take(series_index)
                        .filter_map(|prior| prior.values.get(index).copied().flatten())
                        .filter(|prior| *prior > 0.0)
                        .map(|prior| {
                            if percent && side_total > 0.0 {
                                prior / side_total
                            } else {
                                prior
                            }
                        })
                        .sum::<f64>()
                } else if stacked {
                    chart
                        .series
                        .iter()
                        .take(series_index)
                        .filter_map(|prior| prior.values.get(index).copied().flatten())
                        .filter(|prior| *prior < 0.0)
                        .map(|prior| {
                            if percent && side_total > 0.0 {
                                prior / side_total
                            } else {
                                prior
                            }
                        })
                        .sum::<f64>()
                } else {
                    0.0
                };
                let end_value = base + value;
                let upper_value = base.max(end_value);
                path.push_str(&format!(
                    "{} {} {} ",
                    if index == start { "M" } else { "L" },
                    number(x_value),
                    number(map_y(upper_value))
                ));
            }
            for index in (start..=end).rev() {
                let x_value = x + index as f64 / category_count * width;
                let raw_value = series.values[index].unwrap_or_default();
                let side_total = if raw_value >= 0.0 {
                    positive_total(index)
                } else {
                    negative_total(index)
                };
                let value = if percent && side_total > 0.0 {
                    raw_value / side_total
                } else {
                    raw_value
                };
                let base = if stacked && raw_value >= 0.0 {
                    chart
                        .series
                        .iter()
                        .take(series_index)
                        .filter_map(|prior| prior.values.get(index).copied().flatten())
                        .filter(|prior| *prior > 0.0)
                        .map(|prior| {
                            if percent && side_total > 0.0 {
                                prior / side_total
                            } else {
                                prior
                            }
                        })
                        .sum::<f64>()
                } else if stacked {
                    chart
                        .series
                        .iter()
                        .take(series_index)
                        .filter_map(|prior| prior.values.get(index).copied().flatten())
                        .filter(|prior| *prior < 0.0)
                        .map(|prior| {
                            if percent && side_total > 0.0 {
                                prior / side_total
                            } else {
                                prior
                            }
                        })
                        .sum::<f64>()
                } else {
                    0.0
                };
                let end_value = base + value;
                let lower_value = base.min(end_value);
                path.push_str(&format!(
                    "L {} {} ",
                    number(x_value),
                    number(map_y(lower_value))
                ));
            }
            path.push_str("Z ");
            start = end + 1;
        }
        if path.is_empty() {
            continue;
        }
        nodes.push(path_node(
            format!("{id_prefix}-area-{series_index}"),
            path,
            Paint::Solid {
                color: series_color(series, series_index),
                // Areas that stand on one another hide nothing.
                opacity: if chart.grouping == BarGrouping::Clustered {
                    0.28
                } else {
                    1.0
                },
            },
            Stroke {
                paint: Paint::solid(series_color(series, series_index)),
                width: 1.25,
                miter_limit: 10.0,
                ..Stroke::default()
            },
            "chart-area",
        ));
    }
    render_category_labels(chart, x, y, width, height, count, id_prefix, nodes);
}

#[allow(clippy::too_many_arguments)]
fn render_pie(
    chart: &ChartData,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    let doughnut = chart.kind == ChartKind::Doughnut;
    // A doughnut has a ring for each series, the first one inside.
    let rings = if doughnut { chart.series.len() } else { 1 };
    // A 3-D pie is a disc seen from the front: lower than it is wide, and
    // with an edge below it.
    let solid = !doughnut && chart.groups.first().is_some_and(|group| group.solid);
    let (flat, edge) = if solid {
        let (sin, cos) = chart
            .view
            .tip
            .unwrap_or(30.0)
            .clamp(10.0, 90.0)
            .to_radians()
            .sin_cos();
        let height = chart.view.height.unwrap_or(1.0).min(2.0);
        (sin, cos * 0.3 * height)
    } else {
        (1.0, 0.0)
    };
    let pulled = |series: &ChartSeries, index: usize| {
        series
            .point_explosion
            .get(&index)
            .copied()
            .unwrap_or(series.explosion)
    };
    // The outermost slices still end inside the chart.
    let reach = 1.0
        + chart
            .series
            .iter()
            .skip(rings.saturating_sub(1))
            .take(1)
            .flat_map(|series| (0..series.values.len()).map(|index| pulled(series, index)))
            .fold(0.0, f64::max);
    let outer = (width * 0.45).min(height * 0.9 / (2.0 * flat + edge)) / reach;
    let edge = edge * outer;
    let (middle_x, middle_y) = (x + width / 2.0, y + (height - edge) / 2.0);
    let hole = if doughnut {
        outer * f64::from(chart.doughnut_hole_percent.unwrap_or(75)) / 100.0
    } else {
        0.0
    };
    let ring_width = (outer - hole) / rings.max(1) as f64;
    let mut label_nodes = Vec::new();
    for (ring, series) in chart.series.iter().take(rings).enumerate() {
        let total = series
            .values
            .iter()
            .flatten()
            .map(|value| value.max(0.0))
            .sum::<f64>();
        if total <= 0.0 {
            continue;
        }
        let inner = hole + ring_width * ring as f64;
        let radius = inner + ring_width;
        let prefix = if ring == 0 {
            id_prefix.to_owned()
        } else {
            format!("{id_prefix}-ring-{ring}")
        };
        let labels = if series.labels.set {
            series.labels
        } else {
            chart
                .groups
                .first()
                .map(|group| group.labels)
                .unwrap_or_default()
        };
        let mut start_angle = chart.first_slice_angle.to_radians() - std::f64::consts::FRAC_PI_2;
        let mut slices = Vec::new();
        for (index, value) in series.values.iter().enumerate() {
            let Some(value) = value else { continue };
            let sweep = value.max(0.0) / total * std::f64::consts::TAU;
            slices.push((index, value.max(0.0), start_angle, start_angle + sweep));
            start_angle += sweep;
        }
        if solid {
            // The slices behind are drawn before those in front of them.
            slices.sort_by(|a, b| {
                let down =
                    |(_, _, start, end): &(usize, f64, f64, f64)| ((start + end) / 2.0).sin();
                down(a).total_cmp(&down(b))
            });
        }
        // Unless they are pulled apart, slices hide each other's cut sides.
        let mut tops = Vec::new();
        for (index, value, start_angle, end_angle) in slices {
            let middle = (start_angle + end_angle) / 2.0;
            let out = match ring + 1 == rings {
                true => pulled(series, index) * outer,
                false => 0.0,
            };
            let center_x = middle_x + out * middle.cos();
            let center_y = middle_y + out * middle.sin() * flat;
            let at_level = |radius: f64, angle: f64, down: f64| {
                format!(
                    "{} {}",
                    number(center_x + radius * angle.cos()),
                    number(center_y + radius * angle.sin() * flat + down)
                )
            };
            let at = |radius: f64, angle: f64| at_level(radius, angle, 0.0);
            // Two arcs, since one cannot come back to where it starts, as
            // that of a slice of 100% does.
            let arc = |radius: f64, from: f64, middle: f64, to: f64| {
                let radii = format!("{} {}", number(radius), number(radius * flat));
                let sweep = usize::from(to >= from);
                format!(
                    "A {radii} 0 0 {sweep} {} A {radii} 0 0 {sweep} {}",
                    at(radius, middle),
                    at(radius, to)
                )
            };
            let path = if inner > 0.0 {
                format!(
                    "M {} {} L {} {} Z",
                    at(radius, start_angle),
                    arc(radius, start_angle, middle, end_angle),
                    at(inner, end_angle),
                    arc(inner, end_angle, middle, start_angle)
                )
            } else {
                format!(
                    "M {} {} L {} {} Z",
                    number(center_x),
                    number(center_y),
                    at(radius, start_angle),
                    arc(radius, start_angle, middle, end_angle)
                )
            };
            let color = point_color(chart, series, index);
            if edge > 0.0 && end_angle > start_angle {
                let dark = solid::darker(&color, 0.7);
                let mut sides = Vec::new();
                // The cut sides that look to the front.
                if out > 0.0 {
                    for (angle, seen) in [
                        (start_angle, start_angle.cos() < 0.0),
                        (end_angle, end_angle.cos() > 0.0),
                    ] {
                        if seen {
                            sides.push(format!(
                                "M {} L {} L {} L {} Z",
                                at_level(0.0, angle, 0.0),
                                at_level(radius, angle, 0.0),
                                at_level(radius, angle, edge),
                                at_level(0.0, angle, edge)
                            ));
                        }
                    }
                }
                // The rim, where it is on the lower half of the disc.
                for turn in [-1.0, 0.0, 1.0] {
                    let from = start_angle.max(turn * std::f64::consts::TAU);
                    let to = end_angle.min(turn * std::f64::consts::TAU + std::f64::consts::PI);
                    if from < to {
                        let radii = format!("{} {}", number(radius), number(radius * flat));
                        sides.push(format!(
                            "M {} A {radii} 0 0 1 {} L {} A {radii} 0 0 0 {} Z",
                            at_level(radius, from, 0.0),
                            at_level(radius, to, 0.0),
                            at_level(radius, to, edge),
                            at_level(radius, from, edge)
                        ));
                    }
                }
                if !sides.is_empty() {
                    nodes.push(path_node(
                        format!("{prefix}-slice-{index}-side"),
                        sides.join(" "),
                        Paint::solid(dark),
                        Stroke::default(),
                        "chart-slice-side",
                    ));
                }
            }
            if let Some(text) = axes::label_text(&labels, series, index, value, Some(value / total))
            {
                // Inside the slice, two thirds of the way out, where Excel's
                // best fit puts the label of a slice large enough to hold it,
                // or in the middle of a ring.
                let distance = if inner > 0.0 {
                    (inner + radius) / 2.0
                } else {
                    radius * 0.66
                };
                label_nodes.push(text_node(
                    format!("{prefix}-slice-label-{index}"),
                    center_x + distance * middle.cos(),
                    center_y + distance * middle.sin() * flat + 2.5,
                    text,
                    7.0,
                    TextAnchor::Middle,
                    "chart-data-label",
                ));
            }
            let top = path_node(
                format!("{prefix}-slice-{index}"),
                path,
                Paint::solid(color),
                Stroke {
                    paint: Paint::solid("#FFFFFF"),
                    width: 0.5,
                    miter_limit: 10.0,
                    ..Stroke::default()
                },
                "chart-slice",
            );
            if solid && out == 0.0 {
                tops.push(top);
            } else {
                nodes.push(top);
            }
        }
        nodes.append(&mut tops);
    }
    nodes.append(&mut label_nodes);
}

fn path_node(id: String, d: String, fill: Paint, stroke: Stroke, kind: &str) -> Node {
    Node::Path {
        id,
        d,
        fill_rule: "nonzero".into(),
        fill,
        stroke,
        transform: IDENTITY,
        clip_id: None,
        meta: SourceMeta {
            kind: kind.into(),
            ..SourceMeta::default()
        },
    }
}

fn text_node(
    id: String,
    x: f64,
    y: f64,
    text: String,
    size: f64,
    anchor: TextAnchor,
    kind: &str,
) -> Node {
    Node::Text {
        id,
        x,
        y,
        runs: vec![TextRun {
            text,
            font_size: size,
            ..TextRun::default()
        }],
        anchor,
        transform: IDENTITY,
        opacity: 1.0,
        stroke: Stroke::default(),
        clip_id: None,
        meta: SourceMeta {
            kind: kind.into(),
            ..SourceMeta::default()
        },
    }
}

fn rectangle(x: f64, y: f64, width: f64, height: f64) -> String {
    format!(
        "M {} {} H {} V {} H {} Z",
        number(x),
        number(y),
        number(x + width),
        number(y + height),
        number(x)
    )
}

fn number(value: f64) -> String {
    crate::svg::number(value, 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scatter_uses_numeric_x_y_and_keeps_sparse_point_indices() {
        let xml = br#"<c:chartSpace xmlns:c="c"><c:chart><c:plotArea><c:scatterChart><c:scatterStyle val="marker"/><c:ser><c:xVal><c:numRef><c:numCache><c:ptCount val="4"/><c:pt idx="0"><c:v>2</c:v></c:pt><c:pt idx="2"><c:v>10</c:v></c:pt></c:numCache></c:numRef></c:xVal><c:yVal><c:numRef><c:numCache><c:ptCount val="4"/><c:pt idx="0"><c:v>4</c:v></c:pt><c:pt idx="2"><c:v>8</c:v></c:pt></c:numCache></c:numRef></c:yVal></c:ser></c:scatterChart></c:plotArea></c:chart></c:chartSpace>"#;
        let chart = parse_chart(xml, &HashMap::new(), 10_000).unwrap();
        assert_eq!(chart.kind, ChartKind::Scatter);
        assert_eq!(
            chart.series[0].x_values,
            [Some(2.0), None, Some(10.0), None]
        );
        assert_eq!(chart.series[0].values, [Some(4.0), None, Some(8.0), None]);

        let nodes = render_chart(&chart, 0.0, 0.0, 286.0, 172.0, "scatter");
        assert_eq!(nodes.iter().filter(|node| matches!(node, Node::Path { meta, .. } if meta.kind == "chart-scatter-point")).count(), 2);
        let point_paths = nodes
            .iter()
            .filter_map(|node| match node {
                Node::Path { d, meta, .. } if meta.kind == "chart-scatter-point" => Some(d),
                _ => None,
            })
            .collect::<Vec<_>>();
        // The X axis runs 0 to 12 in steps of 2: x = 2 sits a sixth of the
        // way along the plot and x = 10 five sixths.
        let axes = nodes
            .iter()
            .find_map(|node| match node {
                Node::Path { d, meta, .. } if meta.kind == "chart-axis" => Some(d.clone()),
                _ => None,
            })
            .unwrap();
        let numbers =
            |d: &str| -> Vec<f64> { d.split(' ').filter_map(|part| part.parse().ok()).collect() };
        let axis = numbers(&axes);
        let (left, right) = (axis[0], axis[3]);
        // The markers are 2 units wide each way in a chart enlarged from 7 to 10.
        let centre = |d: &str| numbers(d)[0] + 2.0 * 10.0 / 7.0;
        let share = |value: f64| (value - left) / (right - left);
        assert!((share(centre(point_paths[0])) - 2.0 / 12.0).abs() < 1e-3);
        assert!((share(centre(point_paths[1])) - 10.0 / 12.0).abs() < 1e-3);
    }

    #[test]
    fn dates_and_text_sizes_are_those_of_the_file() {
        let xml = br#"<c:chartSpace xmlns:c="c" xmlns:a="a"><c:chart><c:title><c:tx><c:rich><a:p><a:pPr><a:defRPr sz="1400" b="0"/></a:pPr><a:r><a:t>T</a:t></a:r></a:p></c:rich></c:tx></c:title><c:plotArea><c:lineChart><c:ser><c:cat><c:numRef><c:numCache><c:formatCode>yyyy/m/d</c:formatCode><c:ptCount val="2"/><c:pt idx="0"><c:v>45292</c:v></c:pt><c:pt idx="1"><c:v>45323</c:v></c:pt></c:numCache></c:numRef></c:cat><c:val><c:numRef><c:numCache><c:formatCode>General</c:formatCode><c:pt idx="0"><c:v>2</c:v></c:pt><c:pt idx="1"><c:v>4</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser><c:axId val="1"/><c:axId val="2"/></c:lineChart><c:catAx><c:axId val="1"/><c:numFmt formatCode="General" sourceLinked="1"/><c:txPr><a:p><a:pPr><a:defRPr sz="900"/></a:pPr></a:p></c:txPr></c:catAx><c:valAx><c:axId val="2"/></c:valAx></c:plotArea></c:chart><c:txPr><a:p><a:pPr><a:defRPr sz="1200"/></a:pPr></a:p></c:txPr></c:chartSpace>"#;
        let chart = parse_chart(xml, &HashMap::new(), 10_000).unwrap();
        assert_eq!(
            chart.series[0].categories,
            [Some("2024/1/1".to_owned()), Some("2024/2/1".to_owned())]
        );
        assert_eq!(chart.text.all, Some(12.0));
        let nodes = render_chart(&chart, 10.0, 20.0, 400.0, 300.0, "c");
        let run = |wanted: &str| {
            nodes
                .iter()
                .find_map(|node| match node {
                    Node::Text { runs, meta, .. } if meta.kind == wanted => Some(&runs[0]),
                    _ => None,
                })
                .unwrap()
        };
        let title = run("chart-title");
        assert!((title.font_size - 14.0).abs() < 1e-9 && !title.bold);
        assert!((run("chart-category-label").font_size - 9.0).abs() < 1e-9);
        assert!((run("chart-value-label").font_size - 9.0).abs() < 1e-9);
    }

    #[test]
    fn area_chart_is_filled_and_bubble_chart_has_bubbles() {
        let area = parse_chart(
            br#"<c:chartSpace xmlns:c="c"><c:chart><c:plotArea><c:areaChart><c:ser><c:cat><c:strRef><c:strCache><c:pt idx="0"><c:v>A</c:v></c:pt><c:pt idx="1"><c:v>B</c:v></c:pt></c:strCache></c:strRef></c:cat><c:val><c:numRef><c:numCache><c:pt idx="0"><c:v>2</c:v></c:pt><c:pt idx="1"><c:v>4</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser></c:areaChart></c:plotArea></c:chart></c:chartSpace>"#,
            &HashMap::new(),
            10_000,
        )
        .unwrap();
        let nodes = render_chart(&area, 0.0, 0.0, 200.0, 120.0, "area");
        assert!(nodes.iter().any(|node| matches!(node, Node::Path { fill: Paint::Solid { opacity, .. }, d, meta, .. } if meta.kind == "chart-area" && *opacity == 0.28 && d.contains("Z"))));

        let bubble = parse_chart(
            br#"<c:chartSpace xmlns:c="c"><c:chart><c:plotArea><c:bubbleChart><c:ser><c:xVal><c:numRef><c:numCache><c:pt idx="0"><c:v>1</c:v></c:pt></c:numCache></c:numRef></c:xVal><c:yVal><c:numRef><c:numCache><c:pt idx="0"><c:v>2</c:v></c:pt></c:numCache></c:numRef></c:yVal><c:bubbleSize><c:numRef><c:numCache><c:pt idx="0"><c:v>100</c:v></c:pt></c:numCache></c:numRef></c:bubbleSize></c:ser></c:bubbleChart></c:plotArea></c:chart></c:chartSpace>"#,
            &HashMap::new(),
            10_000,
        )
        .unwrap();
        let nodes = render_chart(&bubble, 0.0, 0.0, 200.0, 120.0, "bubble");
        assert_eq!(bubble.kind, ChartKind::Bubble);
        assert_eq!(bubble.series[0].sizes, [Some(100.0)]);
        assert!(
            nodes
                .iter()
                .any(|node| matches!(node, Node::Path { meta, .. } if meta.kind == "chart-bubble"))
        );

        let doughnut = parse_chart(
            br#"<c:chartSpace xmlns:c="c"><c:chart><c:plotArea><c:doughnutChart><c:holeSize val="60"/><c:ser><c:val><c:numRef><c:numCache><c:pt idx="0"><c:v>3</c:v></c:pt><c:pt idx="1"><c:v>2</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser></c:doughnutChart></c:plotArea></c:chart></c:chartSpace>"#,
            &HashMap::new(),
            10_000,
        )
        .unwrap();
        let nodes = render_chart(&doughnut, 0.0, 0.0, 200.0, 120.0, "doughnut");
        assert_eq!(doughnut.kind, ChartKind::Doughnut);
        assert_eq!(doughnut.doughnut_hole_percent, Some(60));
        // The slices are parts of a ring, so what is behind shows in the hole.
        assert!(nodes.iter().any(
            |node| matches!(node, Node::Path { d, meta, .. } if meta.kind == "chart-slice" && d.matches('A').count() == 4)
        ));

        // Bars and a line combine; a pie does not combine with anything.
        let combo = parse_chart(
            br#"<c:chartSpace xmlns:c="c"><c:chart><c:plotArea><c:barChart/><c:lineChart/></c:plotArea></c:chart></c:chartSpace>"#,
            &HashMap::new(),
            100,
        )
        .unwrap();
        assert_eq!(combo.kind, ChartKind::Bar);
        assert_eq!(combo.groups.len(), 2);
        let pie_combo = parse_chart(
            br#"<c:chartSpace xmlns:c="c"><c:chart><c:plotArea><c:barChart/><c:pieChart/></c:plotArea></c:chart></c:chartSpace>"#,
            &HashMap::new(),
            100,
        )
        .unwrap();
        assert_eq!(pie_combo.kind, ChartKind::Unsupported);

        let hidden_legend = parse_chart(
            br#"<c:chartSpace xmlns:c="c"><c:chart><c:plotArea><c:barChart/></c:plotArea><c:legend><c:delete val="true"/></c:legend></c:chart></c:chartSpace>"#,
            &HashMap::new(),
            100,
        )
        .unwrap();
        assert!(!hidden_legend.legend_visible);
    }

    #[test]
    fn indexed_cache_expansion_is_bounded() {
        let xml = br#"<c:chartSpace xmlns:c="c"><c:chart><c:plotArea><c:lineChart><c:ser><c:val><c:numRef><c:numCache><c:pt idx="1000000"><c:v>1</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser></c:lineChart></c:plotArea></c:chart></c:chartSpace>"#;
        let error = parse_chart(xml, &HashMap::new(), 2_000_000).unwrap_err();
        assert!(error.to_string().contains("chart cache arrays exceed"));
    }

    #[test]
    fn negative_bar_line_and_area_values_cross_the_zero_axis() {
        let xml = br#"<c:chartSpace xmlns:c="c"><c:chart><c:plotArea><c:barChart><c:ser><c:cat><c:strRef><c:strCache><c:pt idx="0"><c:v>Loss</c:v></c:pt><c:pt idx="1"><c:v>Gain</c:v></c:pt></c:strCache></c:strRef></c:cat><c:val><c:numRef><c:numCache><c:pt idx="0"><c:v>-5</c:v></c:pt><c:pt idx="1"><c:v>10</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
        let bars = parse_chart(xml, &HashMap::new(), 10_000).unwrap();
        let bar_nodes = render_chart(&bars, 0.0, 0.0, 200.0, 120.0, "negative-bars");
        let bar_paths = bar_nodes
            .iter()
            .filter_map(|node| match node {
                Node::Path { d, meta, .. } if meta.kind == "chart-bar" => Some(d),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(bar_paths.len(), 2);
        let numbers =
            |d: &str| -> Vec<f64> { d.split(' ').filter_map(|part| part.parse().ok()).collect() };
        let axis_of = |nodes: &[Node]| {
            nodes
                .iter()
                .find_map(|node| match node {
                    Node::Path { d, meta, .. } if meta.kind == "chart-axis" => Some(numbers(d)),
                    _ => None,
                })
                .unwrap()
        };
        // `M left top V bottom M left zero H right`: the loss hangs from the
        // zero line and the gain stands on it.
        let axis = axis_of(&bar_nodes);
        let zero = axis[4];
        let loss = numbers(bar_paths[0]);
        let gain = numbers(bar_paths[1]);
        assert!(
            (loss[1] - zero).abs() < 1e-3 && loss[3] > zero,
            "{loss:?} / {zero}"
        );
        assert!(
            (gain[3] - zero).abs() < 1e-3 && gain[1] < zero,
            "{gain:?} / {zero}"
        );
        // Ten is twice as far from zero as minus five.
        assert!(((zero - gain[1]) - 2.0 * (loss[3] - zero)).abs() < 1e-3);
        // The axis has tick labels either side of zero.
        assert!(bar_nodes.iter().any(|node| matches!(node, Node::Text { runs, meta, .. } if meta.kind == "chart-value-label" && runs[0].text == "0")));
        assert!(bar_nodes.iter().any(|node| matches!(node, Node::Text { runs, meta, .. } if meta.kind == "chart-value-label" && runs[0].text.starts_with('-'))));

        let horizontal = parse_chart(
            br#"<c:chartSpace xmlns:c="c"><c:chart><c:plotArea><c:barChart><c:barDir val="bar"/><c:ser><c:cat><c:strRef><c:strCache><c:pt idx="0"><c:v>Loss</c:v></c:pt><c:pt idx="1"><c:v>Gain</c:v></c:pt></c:strCache></c:strRef></c:cat><c:val><c:numRef><c:numCache><c:pt idx="0"><c:v>-5</c:v></c:pt><c:pt idx="1"><c:v>10</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#,
            &HashMap::new(),
            10_000,
        )
        .unwrap();
        let horizontal_nodes =
            render_chart(&horizontal, 0.0, 0.0, 200.0, 120.0, "negative-horizontal");
        // `M left bottom H right M zero top V bottom`.
        let zero = axis_of(&horizontal_nodes)[3];
        let bars = horizontal_nodes
            .iter()
            .filter_map(|node| match node {
                Node::Path { d, meta, .. } if meta.kind == "chart-bar" => Some(numbers(d)),
                _ => None,
            })
            .collect::<Vec<_>>();
        // The loss ends at zero, and Excel lists the first category at the
        // bottom of a horizontal bar chart.
        assert!((bars[0][2] - zero).abs() < 1e-3, "{bars:?} / {zero}");
        assert!((bars[1][0] - zero).abs() < 1e-3);
        assert!(bars[0][1] > bars[1][1]);

        let line = parse_chart(
            br#"<c:chartSpace xmlns:c="c"><c:chart><c:plotArea><c:lineChart><c:ser><c:val><c:numRef><c:numCache><c:pt idx="0"><c:v>-10</c:v></c:pt><c:pt idx="1"><c:v>10</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser></c:lineChart></c:plotArea></c:chart></c:chartSpace>"#,
            &HashMap::new(),
            10_000,
        )
        .unwrap();
        let line_nodes = render_chart(&line, 0.0, 0.0, 200.0, 120.0, "negative-line");
        let axis = axis_of(&line_nodes);
        let (left, right) = (axis[0], axis[5]);
        let points = line_nodes
            .iter()
            .find_map(|node| match node {
                Node::Path { d, meta, .. } if meta.kind == "chart-line" => Some(numbers(d)),
                _ => None,
            })
            .unwrap();
        // Each point sits in the middle of its category, a quarter of the way
        // in from either edge, the first below zero and the second above.
        assert!(
            (points[0] - (left + (right - left) / 4.0)).abs() < 1e-3,
            "{points:?}"
        );
        assert!((points[2] - (left + 3.0 * (right - left) / 4.0)).abs() < 1e-3);
        assert!(points[1] > axis[4] && points[3] < axis[4]);

        let area = parse_chart(
            br#"<c:chartSpace xmlns:c="c"><c:chart><c:plotArea><c:areaChart><c:ser><c:val><c:numRef><c:numCache><c:pt idx="0"><c:v>-5</c:v></c:pt><c:pt idx="1"><c:v>10</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser></c:areaChart></c:plotArea></c:chart></c:chartSpace>"#,
            &HashMap::new(),
            10_000,
        )
        .unwrap();
        let area_nodes = render_chart(&area, 0.0, 0.0, 200.0, 120.0, "negative-area");
        let axis = axis_of(&area_nodes);
        let outline = area_nodes
            .iter()
            .find_map(|node| match node {
                Node::Path { d, meta, .. } if meta.kind == "chart-area" => Some(d.clone()),
                _ => None,
            })
            .unwrap();
        // An area runs edge to edge and closes along the zero line.
        let corners = numbers(&outline);
        assert!((corners[0] - axis[0]).abs() < 1e-3 && (corners[2] - axis[5]).abs() < 1e-3);
        assert!(outline.trim_end().ends_with('Z'), "{outline}");
    }

    fn kinds(nodes: &[Node], wanted: &str) -> Vec<(String, String)> {
        nodes
            .iter()
            .filter_map(|node| match node {
                Node::Path { d, fill, meta, .. } if meta.kind == wanted => Some((
                    d.clone(),
                    match fill {
                        Paint::Solid { color, .. } => color.clone(),
                        _ => String::new(),
                    },
                )),
                _ => None,
            })
            .collect()
    }

    fn values(values: &[f64]) -> String {
        let points: String = values
            .iter()
            .enumerate()
            .map(|(index, value)| format!(r#"<c:pt idx="{index}"><c:v>{value}</c:v></c:pt>"#))
            .collect();
        format!("<c:val><c:numRef><c:numCache>{points}</c:numCache></c:numRef></c:val>")
    }

    fn chart(plot: &str, theme: &HashMap<String, String>) -> ChartData {
        let xml = format!(
            r#"<c:chartSpace xmlns:c="c"><c:chart><c:plotArea>{plot}</c:plotArea></c:chart></c:chartSpace>"#
        );
        parse_chart(xml.as_bytes(), theme, 10_000).unwrap()
    }

    #[test]
    fn radar_chart_has_a_closed_line_for_each_series() {
        let radar = chart(
            &format!(
                "<c:radarChart><c:radarStyle val=\"marker\"/><c:ser>{}</c:ser><c:ser>{}</c:ser></c:radarChart>",
                values(&[4.0, 2.0, 3.0, 5.0]),
                values(&[1.0, 1.0, 1.0, 1.0])
            ),
            &HashMap::new(),
        );
        let nodes = render_chart(&radar, 0.0, 0.0, 200.0, 200.0, "radar");
        let lines = kinds(&nodes, "chart-radar");
        assert_eq!(lines.len(), 2);
        assert!(
            lines
                .iter()
                .all(|(d, _)| d.ends_with('Z') && d.matches('L').count() == 3)
        );
        assert!(radar.warning().is_none());
    }

    #[test]
    fn doughnut_chart_has_a_ring_for_each_series() {
        let doughnut = chart(
            &format!(
                "<c:doughnutChart><c:ser>{}</c:ser><c:ser>{}</c:ser><c:holeSize val=\"50\"/></c:doughnutChart>",
                values(&[1.0, 3.0]),
                values(&[2.0, 2.0])
            ),
            &HashMap::new(),
        );
        let nodes = render_chart(&doughnut, 0.0, 0.0, 200.0, 200.0, "d");
        assert_eq!(kinds(&nodes, "chart-slice").len(), 4);
    }

    #[test]
    fn slices_take_their_own_colour_or_that_of_the_theme() {
        let theme = (1..=6)
            .map(|index| (format!("accent{index}"), format!("#0000{index}0")))
            .collect::<HashMap<_, _>>();
        let pie = chart(
            &format!(
                r#"<c:pieChart><c:ser><c:dPt><c:idx val="1"/><c:spPr><a:solidFill><a:srgbClr val="AA5500"/></a:solidFill><a:ln><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill></a:ln></c:spPr></c:dPt>{}</c:ser></c:pieChart>"#,
                values(&[1.0, 3.0, 0.0])
            ),
            &theme,
        );
        let nodes = render_chart(&pie, 0.0, 0.0, 200.0, 200.0, "p");
        let slices = kinds(&nodes, "chart-slice");
        assert_eq!(slices[0].1, "#000010");
        assert_eq!(slices[1].1, "#AA5500");
    }

    #[test]
    fn a_slice_of_the_whole_pie_is_a_circle() {
        let pie = chart(
            &format!("<c:pieChart><c:ser>{}</c:ser></c:pieChart>", values(&[5.0])),
            &HashMap::new(),
        );
        let nodes = render_chart(&pie, 0.0, 0.0, 200.0, 200.0, "p");
        // Down one side and up the other.
        assert_eq!(kinds(&nodes, "chart-slice")[0].0.matches('A').count(), 2);
        let ends = kinds(&nodes, "chart-slice")[0]
            .0
            .split('A')
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert_ne!(ends[1].split(' ').next_back(), ends[2].split(' ').nth(7));
    }

    #[test]
    fn stock_chart_shows_the_range_and_the_box_of_each_day() {
        let series = [[10.0, 12.0], [15.0, 14.0], [8.0, 9.0], [12.0, 10.0]]
            .iter()
            .map(|day| format!("<c:ser>{}</c:ser>", values(day)))
            .collect::<String>();
        let stock = chart(
            &format!("<c:stockChart>{series}</c:stockChart>"),
            &HashMap::new(),
        );
        let nodes = render_chart(&stock, 0.0, 0.0, 200.0, 200.0, "s");
        assert_eq!(kinds(&nodes, "chart-stock-range").len(), 2);
        let boxes = kinds(&nodes, "chart-stock-box");
        assert_eq!(boxes[0].1, "#FFFFFF");
        assert_eq!(boxes[1].1, "#404040");
    }

    #[test]
    fn a_chart_that_cannot_be_drawn_is_reported() {
        let unknown = chart("<c:laterChart/>", &HashMap::new());
        assert!(unknown.warning().unwrap().contains("laterChart"));
    }
}
