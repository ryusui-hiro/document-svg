//! Draws the charts of Office 2016. The distances are those of the PDF files
//! that Word and Excel write.

use super::parts::{Branch, Spread, bins, levels, name, sums, tiles};
use super::{Axis, Extended, Labels, Layout, Legend, ParentLabel, Series, Side};
use crate::ir::{Node, Paint, Stroke, TextAnchor};
use crate::ooxml::chart::axes::{Scale, scale_for, value_text};
use crate::ooxml::chart::frame::Room;
use crate::ooxml::chart::look::{Font, SERIES_COLOR, Shape, style_color};
use crate::ooxml::chart::marks::{
    Box4, formatted, is_drawn, paint_over, push_box, text, words_node, wrapped,
};
use crate::ooxml::chart::{ChartAxis, ChartData, ChartSeries, number, path_node};

/// Around what is in the chart.
const EDGE: f64 = 6.0;
/// From the edge of the chart to the first line of its title, and from the
/// last one to what is below it.
const TITLE_TOP: f64 = 5.45;
const TITLE_GAP: f64 = 4.1;
/// From a legend to the edge, and to the plot.
const LEGEND_OUTER: f64 = 6.72;
const LEGEND_INNER: f64 = 11.5;
const LEGEND_SIDE: f64 = 13.25;
/// Between the rows of a legend, and between its entries.
const LEGEND_ROW: f64 = 7.45;
const LEGEND_ENTRY: f64 = 7.4;
/// Between the swatch of a legend and its name.
const SWATCH_GAP: f64 = 3.8;
/// The side of a swatch, as a share of the size of the text.
const SWATCH: f64 = 0.78;
/// Between the numbers of an axis and its line, and between the names below
/// it and its line.
const NUMBER_GAP: f64 = 6.46;
const NAME_GAP: f64 = 6.63;
/// How near the numbers of an axis come to the edge.
const NUMBER_EDGE: f64 = 5.43;
/// How far inside its tile the words of a treemap or sunburst stand.
const TILE_EDGE: f64 = 3.75;
/// How high the strip of a group's name is beside its text.
const BANNER: f64 = 12.5;
/// The most numbers on an axis.
const MAX_TICKS: usize = 400;

/// What is drawn, and where the next thing goes.
struct Pen<'a> {
    chart: &'a ChartData,
    look: &'a Extended,
    prefix: &'a str,
    nodes: &'a mut Vec<Node>,
}

/// A plot with a value axis.
struct Plot {
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
    scale: Scale,
}

impl Plot {
    fn y(&self, value: f64) -> f64 {
        let range = (self.scale.maximum - self.scale.minimum).max(1e-12);
        let share = ((value - self.scale.minimum) / range).clamp(0.0, 1.0);
        self.bottom - share * (self.bottom - self.top)
    }

    #[allow(clippy::cast_precision_loss)]
    fn middle(&self, index: usize, count: usize) -> f64 {
        self.left + (self.right - self.left) * (index as f64 + 0.5) / count.max(1) as f64
    }

    #[allow(clippy::cast_precision_loss)]
    fn pitch(&self, count: usize) -> f64 {
        (self.right - self.left) / count.max(1) as f64
    }
}

pub(in crate::ooxml::chart) fn render(
    chart: &ChartData,
    look: &Extended,
    frame: Box4,
    prefix: &str,
    nodes: &mut Vec<Node>,
) {
    let [x, y, width, height] = frame;
    let mut pen = Pen {
        chart,
        look,
        prefix,
        nodes,
    };
    push_box(
        &look.area,
        frame,
        format!("{prefix}-box"),
        "chart-box",
        pen.nodes,
    );
    let mut room = Room {
        left: x + EDGE,
        top: y + EDGE,
        right: x + width - EDGE,
        bottom: y + height - EDGE,
    };
    pen.title(frame, &mut room);
    let Some((place, series)) = look
        .series
        .iter()
        .enumerate()
        .find(|(_, series)| !series.hidden && series.layout != Layout::Pareto)
    else {
        return;
    };
    let Some(data) = chart.series.get(place) else {
        return;
    };
    let mut tree = Branch::default();
    if matches!(series.layout, Layout::Treemap | Layout::Sunburst) {
        tree = Branch::of(data);
    }
    if let Some(legend) = &look.legend {
        let entries = pen.entries(place, series, &tree);
        pen.legend(legend, &entries, frame, &mut room);
    }
    if room.right - room.left < 1.0 || room.bottom - room.top < 1.0 {
        return;
    }
    push_box(
        &look.plot,
        [
            room.left,
            room.top,
            room.right - room.left,
            room.bottom - room.top,
        ],
        format!("{prefix}-plot"),
        "chart-plot",
        pen.nodes,
    );
    match series.layout {
        Layout::Columns | Layout::Pareto => pen.columns(place, series, data, frame, room),
        Layout::Waterfall => pen.waterfall(place, series, data, frame, room),
        Layout::Funnel => pen.funnel(place, series, data, frame, room),
        Layout::Box => pen.boxes(frame, room),
        Layout::Treemap => pen.treemap(place, series, data, tree, room),
        Layout::Sunburst => pen.sunburst(place, series, data, tree, room),
    }
}

impl Pen<'_> {
    fn id(&self, name: &str) -> String {
        format!("{}-{name}", self.prefix)
    }

    fn words(
        &mut self,
        name: &str,
        at: (f64, f64),
        words: &str,
        font: &Font,
        anchor: TextAnchor,
        kind: &str,
    ) {
        if !words.trim().is_empty() {
            let id = self.id(name);
            self.nodes.push(text(id, at, words, font, anchor, kind));
        }
    }

    fn rule(&mut self, name: &str, points: &str, stroke: &Stroke, kind: &str) {
        if is_drawn(stroke) {
            let id = self.id(name);
            self.nodes.push(path_node(
                id,
                points.to_owned(),
                Paint::None,
                stroke.clone(),
                kind,
            ));
        }
    }

    fn title(&mut self, [x, y, width, _]: Box4, room: &mut Room) {
        let Some(title) = &self.look.title else {
            return;
        };
        let given;
        let lines = if title.is_empty() {
            let words = if self.look.speaks_japanese(self.chart) {
                "グラフ タイトル"
            } else {
                "Chart Title"
            };
            given = vec![vec![(self.look.title_font.clone(), words.to_owned())]];
            &given
        } else {
            title
        };
        let mut baseline = y + TITLE_TOP;
        let mut count = 0;
        for line in lines {
            let rows = match line.as_slice() {
                [(font, words)] if font.width(words) > width - 2.0 * EDGE => {
                    wrapped(words, width - 2.0 * EDGE, font)
                        .0
                        .into_iter()
                        .map(|words| vec![(font.clone(), words)])
                        .collect()
                }
                _ => vec![line.clone()],
            };
            for row in rows {
                let (up, down) = row
                    .iter()
                    .map(|(font, words)| font.reach(words))
                    .reduce(|one, other| (one.0.max(other.0), one.1.max(other.1)))
                    .unwrap_or_else(|| self.look.title_font.reach(""));
                baseline += up;
                let runs = row
                    .into_iter()
                    .filter(|(_, words)| !words.is_empty())
                    .map(|(font, words)| font.run(words))
                    .collect::<Vec<_>>();
                if !runs.is_empty() {
                    let id = if count == 0 {
                        self.id("title")
                    } else {
                        self.id(&format!("title-{count}"))
                    };
                    self.nodes.push(words_node(
                        id,
                        (x + width / 2.0, baseline),
                        runs,
                        TextAnchor::Middle,
                        0.0,
                        "chart-title",
                    ));
                }
                baseline += down;
                count += 1;
            }
        }
        room.top = baseline + TITLE_GAP;
    }

    /// The colour of entry `index` of `count`, where the file gives none.
    fn color(&self, index: usize, count: usize) -> Paint {
        Paint::solid(style_color(&self.chart.palette, 2, index, count))
    }

    /// The looks of a point of series `place`: its own, its series', or the
    /// colour `index` of `count`.
    fn shape(&self, series: &Series, point: usize, index: usize, count: usize) -> Shape {
        let own = series.points.get(&point).cloned().unwrap_or_default();
        own.over(&series.shape).over(&Shape {
            fill: Some(self.color(index, count)),
            line: None,
            line_width: None,
        })
    }

    /// The names of the legend with their looks.
    fn entries(&self, place: usize, series: &Series, tree: &Branch) -> Vec<(String, Shape)> {
        match series.layout {
            Layout::Waterfall => {
                let names = if self.look.speaks_japanese(self.chart) {
                    ["増加", "減少", "合計"]
                } else {
                    ["Increase", "Decrease", "Total"]
                };
                names
                    .iter()
                    .enumerate()
                    .map(|(index, name)| {
                        let shape = Series {
                            shape: series.shape.clone(),
                            ..Series::default()
                        };
                        ((*name).to_owned(), self.shape(&shape, 0, index, 3))
                    })
                    .collect()
            }
            Layout::Treemap | Layout::Sunburst => tree
                .children
                .iter()
                .enumerate()
                .map(|(index, branch)| {
                    (
                        branch.name.clone(),
                        self.shape(series, branch.index, index, tree.children.len()),
                    )
                })
                .collect(),
            _ => self
                .look
                .series
                .iter()
                .zip(&self.chart.series)
                .enumerate()
                .filter(|(index, (other, _))| {
                    !other.hidden
                        && other.layout == series.layout
                        && (series.layout == Layout::Box || *index == place)
                })
                .map(|(index, (other, data))| {
                    let plain = Series {
                        shape: other.shape.clone(),
                        ..Series::default()
                    };
                    (
                        data.name.clone(),
                        self.shape(&plain, 0, index, self.chart.series.len()),
                    )
                })
                .collect(),
        }
    }

    fn legend(
        &mut self,
        legend: &Legend,
        entries: &[(String, Shape)],
        [x, _, width, _]: Box4,
        room: &mut Room,
    ) {
        if entries.is_empty() {
            return;
        }
        let font = &legend.font;
        let line = entries
            .iter()
            .map(|(name, _)| font.line(name))
            .fold(font.line(""), f64::max);
        let swatch = SWATCH * font.size;
        let wide = |name: &str| swatch + SWATCH_GAP + font.width(name);
        let mut rows = Vec::<Vec<usize>>::new();
        let beside = matches!(legend.side, Side::Left | Side::Right);
        let most = width - 2.0 * EDGE;
        let mut used = 0.0;
        for (index, (name, _)) in entries.iter().enumerate() {
            let more = wide(name) + LEGEND_ENTRY;
            match rows.last_mut() {
                Some(row) if !beside && used + more - LEGEND_ENTRY <= most => {
                    row.push(index);
                    used += more;
                }
                _ => {
                    rows.push(vec![index]);
                    used = more;
                }
            }
        }
        let pitch = line + LEGEND_ROW;
        #[allow(clippy::cast_precision_loss)]
        let tall = line + pitch * (rows.len() - 1) as f64;
        let widest = entries
            .iter()
            .map(|(name, _)| wide(name))
            .fold(0.0, f64::max)
            .min(most / 2.0);
        // The middle of the first row, and the left of what stands beside.
        let (mut middle, left) = match legend.side {
            Side::Top => (room.top + LEGEND_OUTER + line / 2.0, 0.0),
            Side::Bottom => (room.bottom - LEGEND_OUTER - tall + line / 2.0, 0.0),
            Side::Left | Side::Right => (
                (room.top + room.bottom - tall + line) / 2.0,
                if legend.side == Side::Left {
                    x + EDGE + 4.73
                } else {
                    x + width - EDGE - 4.73 - widest
                },
            ),
        };
        if !legend.overlay {
            let strip = LEGEND_OUTER + tall + LEGEND_INNER;
            match legend.side {
                Side::Top => room.top += strip,
                Side::Bottom => room.bottom -= strip,
                Side::Left => room.left = left + widest + LEGEND_SIDE,
                Side::Right => room.right = left - LEGEND_SIDE,
            }
        }
        for row in rows {
            let long = row
                .iter()
                .map(|index| wide(&entries[*index].0) + LEGEND_ENTRY)
                .sum::<f64>()
                - LEGEND_ENTRY;
            let mut at = if beside {
                left
            } else {
                x + width / 2.0 + 1.75 - long / 2.0
            };
            for index in row {
                let (name, shape) = &entries[index];
                push_box(
                    shape,
                    [at, middle - swatch / 2.0, swatch, swatch],
                    self.id(&format!("legend-swatch-{index}")),
                    "chart-legend-swatch",
                    self.nodes,
                );
                let (up, down) = font.reach(name);
                self.words(
                    &format!("legend-{index}"),
                    (at + swatch + SWATCH_GAP, middle + (up - down) / 2.0),
                    name,
                    font,
                    TextAnchor::Start,
                    "chart-legend-label",
                );
                at += wide(name) + LEGEND_ENTRY;
            }
            middle += pitch;
        }
    }

    fn value_axis(&self, series: &Series) -> Option<&Axis> {
        let values = || self.look.axes.iter().filter(|axis| !axis.category);
        series
            .axis
            .as_deref()
            .and_then(|id| values().find(|axis| axis.id == id))
            .or_else(|| values().next())
    }

    fn category_axis(&self) -> Option<&Axis> {
        self.look.axes.iter().find(|axis| axis.category)
    }

    /// The text of a number of a value axis.
    fn tick(axis: &Axis, value: f64, data: &ChartSeries) -> String {
        let value = if axis.percent { value * 100.0 } else { value };
        match &axis.format {
            Some(format) => formatted(value, Some(format), false),
            None if axis.percent => format!("{}%", value_text(value)),
            None => formatted(value, data.value_format.as_deref(), false),
        }
    }

    /// Lays out the plot of a chart with columns and draws its gridlines. The
    /// axes are drawn by [`Self::axes`], over the columns.
    #[allow(clippy::too_many_arguments)]
    fn plot(
        &mut self,
        (low, high): (f64, f64),
        axis: Option<&Axis>,
        second: Option<&Axis>,
        names: &[String],
        data: &ChartSeries,
        [x, _, width, _]: Box4,
        room: Room,
        above: f64,
    ) -> Plot {
        let mut plot = Plot {
            left: room.left + 0.6,
            right: room.right - 0.6,
            top: room.top + above,
            bottom: room.bottom,
            scale: Scale {
                minimum: 0.0,
                maximum: 1.0,
                step: 1.0,
            },
        };
        let category = self.category_axis().cloned();
        let shown = |axis: &&Axis| !axis.hidden && axis.labels;
        let line =
            |axis: &Axis, words: &str| axis.font.as_ref().map_or(0.0, |font| font.line(words));
        if let Some(axis) = axis.filter(shown) {
            plot.top += line(axis, "0") / 2.0 - 0.4;
        }
        let title = |axis: Option<&Axis>| {
            axis.filter(|axis| !axis.hidden)
                .and_then(|axis| axis.title.as_ref()?.first()?.first())
                .map_or(0.0, |(font, words)| font.line(words) + EDGE)
        };
        plot.bottom -= title(category.as_ref());
        let named = category.as_ref().filter(shown);
        // The widths of the two sides depend on the numbers, and these on
        // the height, which the names below take from.
        let numbers = |plot: &Plot, axis: &Axis| {
            plot.scale
                .ticks()
                .into_iter()
                .take(MAX_TICKS)
                .map(|value| {
                    let words = Self::tick(axis, value, data);
                    axis.font.as_ref().map_or(0.0, |font| font.width(&words))
                })
                .fold(0.0, f64::max)
        };
        let base = plot.bottom;
        let mut rows = 1.0;
        for _ in 0..2 {
            if let Some(named) = named {
                let tall = names
                    .iter()
                    .map(|name| line(named, name))
                    .fold(line(named, ""), f64::max);
                plot.bottom = base - tall * rows - NAME_GAP + 0.5;
            }
            plot.bottom = plot.bottom.max(plot.top + 1.0);
            plot.scale = axis_scale(axis, low, high, plot.bottom - plot.top);
            if let Some(axis) = axis.filter(shown) {
                plot.left = x + NUMBER_EDGE + numbers(&plot, axis) + NUMBER_GAP;
            }
            plot.left += title(axis);
            if let Some(second) = second {
                let other = Plot {
                    scale: axis_scale(Some(second), 0.0, 1.0, plot.bottom - plot.top),
                    ..plot
                };
                plot.right = room.right - 0.6 - title(Some(second));
                if shown(&second) {
                    plot.right = x + width
                        - EDGE
                        - NUMBER_EDGE
                        - 0.4
                        - numbers(&other, second)
                        - NUMBER_GAP
                        - 0.3
                        - title(Some(second));
                }
            }
            plot.right = plot.right.max(plot.left + 1.0);
            let widest = named
                .and_then(|named| named.font.as_ref())
                .map_or(0.0, |font| {
                    names
                        .iter()
                        .map(|name| font.width(name))
                        .fold(0.0, f64::max)
                });
            rows = if widest > plot.pitch(names.len()) {
                2.0
            } else {
                1.0
            };
        }
        if let Some(grid) = axis.and_then(|axis| axis.grid.clone()) {
            for (index, value) in plot.scale.ticks().into_iter().take(MAX_TICKS).enumerate() {
                let y = plot.y(value);
                // The axis itself is drawn over the lowest one.
                if (y - plot.bottom).abs() > 0.01 || named.is_none() {
                    self.rule(
                        &format!("grid-{index}"),
                        &format!(
                            "M {} {} L {} {}",
                            number(plot.left),
                            number(y),
                            number(plot.right),
                            number(y)
                        ),
                        &grid,
                        "chart-gridline",
                    );
                }
            }
        }
        plot
    }

    /// Draws the axes of `plot` with their names and numbers.
    fn axes(
        &mut self,
        plot: &Plot,
        axis: Option<&Axis>,
        second: Option<(&Axis, &Plot)>,
        names: &[String],
        data: &ChartSeries,
        room: Room,
    ) {
        let upright = |x: f64| {
            format!(
                "M {} {} L {} {}",
                number(x),
                number(plot.top),
                number(x),
                number(plot.bottom)
            )
        };
        if let Some(category) = self.category_axis().filter(|axis| !axis.hidden).cloned() {
            if let Some(line) = &category.line {
                let zero = plot.y(plot.scale.minimum.max(0.0).min(plot.scale.maximum));
                self.rule(
                    "category-axis",
                    &format!(
                        "M {} {} L {} {}",
                        number(plot.left),
                        number(zero),
                        number(plot.right),
                        number(zero)
                    ),
                    line,
                    "chart-axis",
                );
            }
            if let Some(font) = category.font.as_ref().filter(|_| category.labels) {
                let widest = names
                    .iter()
                    .map(|name| font.width(name))
                    .fold(0.0, f64::max);
                let turns = widest > plot.pitch(names.len());
                for (index, name) in names.iter().enumerate() {
                    let (up, down) = font.reach(name);
                    // Names that are too wide stand in two rows by turns.
                    let row = if turns && index % 2 == 0 {
                        up + down
                    } else {
                        0.0
                    };
                    self.words(
                        &format!("category-{index}"),
                        (
                            plot.middle(index, names.len()),
                            plot.bottom + NAME_GAP + up + row,
                        ),
                        name,
                        font,
                        TextAnchor::Middle,
                        "chart-category-label",
                    );
                }
            }
            if let Some((font, words)) = category.title.iter().flatten().flatten().next() {
                let (_, down) = font.reach(words);
                self.words(
                    "category-title",
                    ((plot.left + plot.right) / 2.0, room.bottom - down),
                    words,
                    font,
                    TextAnchor::Middle,
                    "chart-axis-title",
                );
            }
        }
        let sides = [
            axis.map(|axis| (axis, plot, plot.left, true)),
            second.map(|(axis, other)| (axis, other, plot.right, false)),
        ];
        for (side, (axis, scale, x, left)) in sides.into_iter().flatten().enumerate() {
            if axis.hidden {
                continue;
            }
            if let Some(line) = &axis.line {
                self.rule(
                    &format!("value-axis-{side}"),
                    &upright(x),
                    line,
                    "chart-axis",
                );
            }
            let Some(font) = axis.font.as_ref() else {
                continue;
            };
            let (up, down) = font.reach("0");
            if axis.labels {
                for (index, value) in scale.scale.ticks().into_iter().take(MAX_TICKS).enumerate() {
                    self.words(
                        &format!("value-{side}-{index}"),
                        (
                            if left {
                                x - NUMBER_GAP
                            } else {
                                x + NUMBER_GAP + 0.3
                            },
                            scale.y(value) + (up - down) / 2.0,
                        ),
                        &Self::tick(axis, value, data),
                        font,
                        if left {
                            TextAnchor::End
                        } else {
                            TextAnchor::Start
                        },
                        "chart-value-label",
                    );
                }
            }
            if let Some((font, words)) = axis.title.iter().flatten().flatten().next() {
                let (up, _) = font.reach(words);
                let id = self.id(&format!("value-title-{side}"));
                let (at, turn) = if left {
                    (room.left + up, -90.0)
                } else {
                    (room.right - up, 90.0)
                };
                self.nodes.push(words_node(
                    id,
                    (at, (plot.top + plot.bottom) / 2.0),
                    vec![font.run(words.clone())],
                    TextAnchor::Middle,
                    turn,
                    "chart-axis-title",
                ));
            }
        }
    }

    /// The words of the label of a point.
    fn label(labels: &Labels, data: &ChartSeries, name: &str, value: f64) -> String {
        let mut parts = Vec::new();
        if labels.series && !data.name.is_empty() {
            parts.push(data.name.clone());
        }
        if labels.category && !name.is_empty() {
            parts.push(name.to_owned());
        }
        if labels.value {
            let format = labels.format.as_deref().or(data.value_format.as_deref());
            parts.push(formatted(value, format, false));
        }
        parts.join(&labels.separator)
    }

    #[allow(clippy::too_many_arguments)]
    fn column_label(
        &mut self,
        series: &Series,
        data: &ChartSeries,
        index: usize,
        name: &str,
        value: f64,
        x: f64,
        (top, bottom): (f64, f64),
    ) {
        let Some(labels) = series
            .labels
            .as_ref()
            .filter(|labels| !labels.hidden.contains(&index))
        else {
            return;
        };
        let words = Self::label(labels, data, name, value);
        let (up, down) = labels.font.reach(&words);
        let y = if value < 0.0 {
            bottom + 0.2 + up
        } else {
            top - 0.2 - down
        };
        let font = labels.font.clone();
        self.words(
            &format!("label-{index}"),
            (x, y),
            &words,
            &font,
            TextAnchor::Middle,
            "chart-data-label",
        );
    }

    /// Columns by name, or a histogram; with a Pareto line over them where
    /// there is one.
    fn columns(
        &mut self,
        place: usize,
        series: &Series,
        data: &ChartSeries,
        frame: Box4,
        room: Room,
    ) {
        let unnamed = data.categories.iter().all(Option::is_none);
        let binned = unnamed
            || series
                .binning
                .is_some_and(|binning| binning.count.is_some() || binning.size.is_some());
        // A histogram counts, whatever the format of what it counts.
        let counted = ChartSeries {
            value_format: data.value_format.clone().filter(|_| !binned),
            name: data.name.clone(),
            ..ChartSeries::default()
        };
        let mut held = if binned {
            let values = data.values.iter().copied().flatten().collect::<Vec<_>>();
            bins(
                &values,
                series.binning.unwrap_or_default(),
                data.value_format.as_deref(),
            )
        } else {
            sums(data)
        };
        let data = &counted;
        let pareto = self
            .look
            .series
            .iter()
            .enumerate()
            .find(|(_, other)| {
                other.layout == Layout::Pareto
                    && !other.hidden
                    && other.owner.is_none_or(|owner| owner == place)
            })
            .map(|(index, other)| (index, other.clone()));
        let names;
        if pareto.is_some() {
            held.sort_by(|one, other| other.1.total_cmp(&one.1));
        }
        (names, held) = {
            let names = held
                .iter()
                .map(|(name, _)| name.clone())
                .collect::<Vec<_>>();
            (names, held)
        };
        if held.is_empty() {
            return;
        }
        let axis = self.value_axis(series).cloned();
        let second = pareto
            .as_ref()
            .and_then(|(_, pareto)| {
                let id = pareto.axis.as_deref()?;
                self.look.axes.iter().find(|axis| axis.id == id)
            })
            .filter(|second| axis.as_ref().is_none_or(|axis| axis.id != second.id))
            .cloned();
        let line = pareto.as_ref().map(|(index, pareto)| {
            let mut line = pareto
                .shape
                .line
                .clone()
                .unwrap_or_else(|| self.look.series_line.clone());
            if line.paint == Paint::solid(SERIES_COLOR) {
                line.paint = self.color(*index, self.chart.series.len());
            }
            line
        });
        let (low, high) = held
            .iter()
            .fold((0.0f64, 0.0f64), |(low, high), (_, value)| {
                (low.min(*value), high.max(*value))
            });
        let plot = self.plot(
            (low, high),
            axis.as_ref(),
            second.as_ref(),
            &names,
            data,
            frame,
            room,
            line.as_ref().map_or(0.0, |line| line.width / 2.0),
        );
        let count = held.len();
        let gap = self
            .category_axis()
            .and_then(|axis| axis.gap)
            .unwrap_or(0.5);
        let wide = plot.pitch(count) / (1.0 + gap);
        let zero = plot.y(0.0);
        for (index, (_, value)) in held.iter().enumerate() {
            let y = plot.y(*value);
            let shape = self.shape(series, index, place, self.chart.series.len());
            push_box(
                &shape,
                [
                    plot.middle(index, count) - wide / 2.0,
                    y.min(zero),
                    wide,
                    (zero - y).abs(),
                ],
                self.id(&format!("bar-{index}")),
                "chart-bar",
                self.nodes,
            );
        }
        let other = second.as_ref().map(|second| Plot {
            scale: axis_scale(Some(second), 0.0, 1.0, plot.bottom - plot.top),
            ..plot
        });
        if let Some(line) = line {
            let total = held.iter().map(|(_, value)| value.max(0.0)).sum::<f64>();
            let mut sum = 0.0;
            let whole = Plot {
                scale: Scale {
                    minimum: 0.0,
                    maximum: 1.0,
                    step: 0.1,
                },
                ..plot
            };
            let points = held
                .iter()
                .enumerate()
                .map(|(index, (_, value))| {
                    sum += value.max(0.0) / total.max(1e-300);
                    let y = other.as_ref().unwrap_or(&whole).y(sum);
                    format!(
                        "{} {} {}",
                        if index == 0 { "M" } else { "L" },
                        number(plot.middle(index, count)),
                        number(y)
                    )
                })
                .collect::<Vec<_>>();
            self.rule("line", &points.join(" "), &line, "chart-line");
        }
        self.axes(
            &plot,
            axis.as_ref(),
            second.as_ref().zip(other.as_ref()),
            &names,
            data,
            room,
        );
        for (index, (name, value)) in held.iter().enumerate() {
            let y = plot.y(*value);
            self.column_label(
                series,
                data,
                index,
                name,
                *value,
                plot.middle(index, count),
                (y.min(zero), y.max(zero)),
            );
        }
    }

    fn waterfall(
        &mut self,
        _: usize,
        series: &Series,
        data: &ChartSeries,
        frame: Box4,
        room: Room,
    ) {
        let mut level = 0.0;
        let bars = data
            .values
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let value = value.unwrap_or(0.0);
                if series.subtotals.contains(&index) {
                    level = value;
                    (0.0, value, 2)
                } else {
                    let from = level;
                    level += value;
                    (from, level, usize::from(value < 0.0))
                }
            })
            .collect::<Vec<_>>();
        if bars.is_empty() {
            return;
        }
        let names = (0..bars.len())
            .map(|index| name(data, index))
            .collect::<Vec<_>>();
        let axis = self.value_axis(series).cloned();
        let range = bars.iter().fold((0.0f64, 0.0f64), |(low, high), bar| {
            (low.min(bar.0).min(bar.1), high.max(bar.0).max(bar.1))
        });
        let plot = self.plot(range, axis.as_ref(), None, &names, data, frame, room, 0.0);
        let count = bars.len();
        let gap = self
            .category_axis()
            .and_then(|axis| axis.gap)
            .unwrap_or(0.5);
        let wide = plot.pitch(count) / (1.0 + gap);
        for (index, (from, to, kind)) in bars.iter().enumerate() {
            let (one, other) = (plot.y(*from), plot.y(*to));
            push_box(
                &self.shape(series, index, *kind, 3),
                [
                    plot.middle(index, count) - wide / 2.0,
                    one.min(other),
                    wide,
                    (one - other).abs(),
                ],
                self.id(&format!("bar-{index}")),
                "chart-bar",
                self.nodes,
            );
        }
        if series.connectors {
            let stroke = self.look.connector.clone();
            for (index, (_, to, _)) in bars.iter().enumerate().take(count - 1) {
                let y = number(plot.y(*to));
                self.rule(
                    &format!("connector-{index}"),
                    &format!(
                        "M {} {y} L {} {y}",
                        number(plot.middle(index, count) + wide / 2.0),
                        number(plot.middle(index + 1, count) - wide / 2.0),
                    ),
                    &stroke,
                    "chart-series-line",
                );
            }
        }
        self.axes(&plot, axis.as_ref(), None, &names, data, room);
        for (index, (from, to, _)) in bars.iter().enumerate() {
            let (one, other) = (plot.y(*from), plot.y(*to));
            self.column_label(
                series,
                data,
                index,
                &names[index],
                data.values[index].unwrap_or(0.0),
                plot.middle(index, count),
                (one.min(other), one.max(other)),
            );
        }
    }

    fn funnel(
        &mut self,
        place: usize,
        series: &Series,
        data: &ChartSeries,
        [x, _, _, _]: Box4,
        room: Room,
    ) {
        let count = data.values.len();
        let most = data.values.iter().flatten().copied().fold(0.0, f64::max);
        if count == 0 || most <= 0.0 {
            return;
        }
        let axis = self.category_axis().filter(|axis| !axis.hidden).cloned();
        let names = (0..count)
            .map(|index| name(data, index))
            .collect::<Vec<_>>();
        let font = axis
            .as_ref()
            .filter(|axis| axis.labels)
            .and_then(|axis| axis.font.clone());
        let left = font.as_ref().map_or(room.left + 0.6, |font| {
            let widest = names
                .iter()
                .map(|name| font.width(name))
                .fold(0.0, f64::max);
            x + NUMBER_EDGE + widest.min((room.right - room.left) / 2.0) + NUMBER_GAP
        });
        let (top, bottom, right) = (room.top + 0.65, room.bottom - 0.6, room.right - 0.75);
        #[allow(clippy::cast_precision_loss)]
        let pitch = (bottom - top) / count as f64;
        let gap = axis.as_ref().and_then(|axis| axis.gap).unwrap_or(0.06);
        let tall = pitch / (1.0 + gap);
        #[allow(clippy::cast_precision_loss)]
        let middle = |index: usize| top + pitch * (index as f64 + 0.5);
        for (index, value) in data.values.iter().enumerate() {
            let wide = (right - left) * value.unwrap_or(0.0).max(0.0) / most;
            push_box(
                &self.shape(series, index, place, self.chart.series.len()),
                [
                    (left + right - wide) / 2.0,
                    middle(index) - tall / 2.0,
                    wide,
                    tall,
                ],
                self.id(&format!("bar-{index}")),
                "chart-bar",
                self.nodes,
            );
        }
        if let Some(line) = axis.as_ref().and_then(|axis| axis.line.as_ref()) {
            self.rule(
                "category-axis",
                &format!(
                    "M {} {} L {} {}",
                    number(left),
                    number(top),
                    number(left),
                    number(bottom)
                ),
                line,
                "chart-axis",
            );
        }
        // Where the bars are too low, only every second name or fewer stand
        // beside them.
        let step = font.as_ref().map_or(1, |font| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let step = (font.line("") / pitch.max(0.01)).ceil().clamp(1.0, 1e6) as usize;
            step
        });
        for (index, name) in names.iter().enumerate() {
            if let Some(font) = font.as_ref().filter(|_| index % step == 0) {
                let (up, down) = font.reach(name);
                self.words(
                    &format!("category-{index}"),
                    (left - NUMBER_GAP, middle(index) + (up - down) / 2.0),
                    name,
                    font,
                    TextAnchor::End,
                    "chart-category-label",
                );
            }
            if let Some(labels) = series
                .labels
                .as_ref()
                .filter(|labels| !labels.hidden.contains(&index) && labels.font.line("") <= tall)
                && let Some(value) = data.values[index]
            {
                let words = Self::label(labels, data, name, value);
                let font = on_color(labels);
                if font.width(&words) > (right - left) * value.max(0.0) / most {
                    continue;
                }
                let (up, down) = font.reach(&words);
                self.words(
                    &format!("label-{index}"),
                    ((left + right) / 2.0, middle(index) + (up - down) / 2.0),
                    &words,
                    &font,
                    TextAnchor::Middle,
                    "chart-data-label",
                );
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn boxes(&mut self, frame: Box4, room: Room) {
        let drawn = self
            .look
            .series
            .iter()
            .zip(&self.chart.series)
            .enumerate()
            .filter(|(_, (series, _))| series.layout == Layout::Box && !series.hidden)
            .map(|(index, (series, data))| (index, series.clone(), data))
            .collect::<Vec<_>>();
        let Some((_, first, data)) = drawn.first() else {
            return;
        };
        let (first, data) = (first.clone(), *data);
        // One group of boxes for each name; without names there is one.
        let mut names = Vec::<String>::new();
        let mut groups = Vec::new();
        for (index, series, data) in &drawn {
            let named = data.categories.iter().any(Option::is_some);
            let mut held = Vec::<Vec<f64>>::new();
            for (point, value) in data.values.iter().enumerate() {
                let Some(value) = value else { continue };
                let name = if named {
                    name(data, point)
                } else {
                    "1".to_owned()
                };
                let at = names
                    .iter()
                    .position(|known| *known == name)
                    .unwrap_or_else(|| {
                        names.push(name);
                        names.len() - 1
                    });
                if held.len() <= at {
                    held.resize(at + 1, Vec::new());
                }
                held[at].push(*value);
            }
            let spreads = held
                .into_iter()
                .map(|values| Spread::of(values.into_iter(), series.inclusive))
                .collect::<Vec<_>>();
            groups.push((*index, series.clone(), spreads));
        }
        let all = drawn
            .iter()
            .flat_map(|(_, _, data)| data.values.iter().flatten().copied());
        let (low, high) = all.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), value| {
            (low.min(value), high.max(value))
        });
        if names.is_empty() || !low.is_finite() {
            return;
        }
        let axis = self.value_axis(&first).cloned();
        let plot = self.plot(
            (low, high),
            axis.as_ref(),
            None,
            &names,
            data,
            frame,
            room,
            0.0,
        );
        let count = names.len();
        let gap = self
            .category_axis()
            .and_then(|axis| axis.gap)
            .unwrap_or(0.5);
        #[allow(clippy::cast_precision_loss)]
        let side = groups.len() as f64;
        let wide = plot.pitch(count) / (1.0 + gap) / (side + 0.11 * (side - 1.0));
        let mut labels = Vec::new();
        for (order, (index, series, spreads)) in groups.iter().enumerate() {
            let shape = self.shape(series, 0, *index, self.chart.series.len());
            let line = series.shape.line.clone().unwrap_or_else(|| {
                let mut line = self.look.series_line.clone();
                if line.paint == Paint::solid(SERIES_COLOR) {
                    line.paint = self.color(*index, self.chart.series.len());
                }
                line
            });
            #[allow(clippy::cast_precision_loss)]
            let shift = (order as f64 - (side - 1.0) / 2.0) * wide * 1.11;
            let mut means = Vec::new();
            for (at, spread) in spreads.iter().enumerate() {
                let Some(spread) = spread else { continue };
                let x = plot.middle(at, count) + shift;
                let id = |part: &str| format!("box-{index}-{at}-{part}");
                let across = |y: f64, half: f64| {
                    format!(
                        "M {} {} L {} {}",
                        number(x - half),
                        number(y),
                        number(x + half),
                        number(y)
                    )
                };
                let [lower, middle, upper] = spread.quartiles.map(|value| plot.y(value));
                let (bottom, top) = (plot.y(spread.low), plot.y(spread.high));
                let whiskers = format!(
                    "{} M {} {} L {} {} {} M {} {} L {} {}",
                    across(bottom, wide * 0.15),
                    number(x),
                    number(lower),
                    number(x),
                    number(bottom),
                    across(top, wide * 0.15),
                    number(x),
                    number(upper),
                    number(x),
                    number(top),
                );
                self.rule(&id("whiskers"), &whiskers, &line, "chart-stock-range");
                push_box(
                    &Shape {
                        line: series.shape.line.clone(),
                        ..shape.clone()
                    },
                    [x - wide / 2.0, upper, wide, lower - upper],
                    self.id(&id("box")),
                    "chart-stock-box",
                    self.nodes,
                );
                let rules = [upper, lower, middle]
                    .map(|y| across(y, wide / 2.0))
                    .join(" ");
                self.rule(&id("rules"), &rules, &line, "chart-stock-box");
                let dots = spread
                    .inside
                    .iter()
                    .filter(|_| series.inner_points)
                    .chain(spread.outside.iter().filter(|_| series.outliers));
                for (dot, value) in dots.enumerate() {
                    let fill = shape.fill.clone().unwrap_or_default();
                    let y = plot.y(*value);
                    let area = [x - 1.5, y - 1.5, 3.0, 3.0];
                    let node = path_node(
                        self.id(&id(&format!("point-{dot}"))),
                        ring(x, y, 1.5),
                        paint_over(&fill, area),
                        series.shape.line.clone().unwrap_or_default(),
                        "chart-line-point",
                    );
                    self.nodes.push(node);
                }
                let mean = plot.y(spread.mean);
                if series.mean_marker {
                    let cross = format!(
                        "M {} {} L {} {} M {} {} L {} {}",
                        number(x - 3.0),
                        number(mean - 3.0),
                        number(x + 3.0),
                        number(mean + 3.0),
                        number(x + 3.0),
                        number(mean - 3.0),
                        number(x - 3.0),
                        number(mean + 3.0),
                    );
                    self.rule(&id("mean"), &cross, &line, "chart-line-point");
                }
                means.push(format!("{} {}", number(x), number(mean)));
                if let Some(shown) = &series.labels {
                    let mut values = vec![spread.low, spread.high];
                    values.extend(spread.outside.iter().filter(|_| series.outliers));
                    values.extend(spread.quartiles);
                    values.extend(series.mean_marker.then_some(spread.mean));
                    labels.extend(
                        values
                            .into_iter()
                            .map(|value| (shown.clone(), x, value, names[at].clone())),
                    );
                }
            }
            if series.mean_line && means.len() > 1 {
                let path = format!("M {}", means.join(" L "));
                self.rule(&format!("means-{index}"), &path, &line, "chart-line");
            }
        }
        self.axes(&plot, axis.as_ref(), None, &names, data, room);
        for (index, (shown, x, value, name)) in labels.into_iter().enumerate() {
            let words = Self::label(&shown, data, &name, value);
            let (up, down) = shown.font.reach(&words);
            self.words(
                &format!("label-{index}"),
                (x, plot.y(value) + (up - down) / 2.0),
                &words,
                &shown.font,
                TextAnchor::Middle,
                "chart-data-label",
            );
        }
    }

    fn treemap(&mut self, _: usize, series: &Series, data: &ChartSeries, tree: Branch, room: Room) {
        // The colours go by the order of the file, the places by the size.
        let count = tree.children.len();
        let mut tops = tree.children.into_iter().enumerate().collect::<Vec<_>>();
        tops.sort_by(|one, other| other.1.value.total_cmp(&one.1.value));
        let values = tops.iter().map(|(_, top)| top.value).collect::<Vec<_>>();
        let area = [
            room.left,
            room.top,
            room.right - room.left,
            room.bottom - room.top,
        ];
        let nested = levels(data) > 1;
        for ((color, mut top), tile) in tops.into_iter().zip(tiles(&values, area)) {
            top.sort(false);
            let mut inner = tile;
            if nested && series.parents != ParentLabel::None {
                let font = series.labels.as_ref().map_or_else(
                    || self.look.value_font.clone(),
                    |labels| labels.font.clone(),
                );
                let (up, down) = font.reach(&top.name);
                let strip = (up + down + BANNER).min(tile[3]);
                if series.parents == ParentLabel::Banner {
                    push_box(
                        &self.shape(series, top.index, color, count),
                        [tile[0], tile[1], tile[2], strip],
                        self.id(&format!("group-{color}")),
                        "chart-slice",
                        self.nodes,
                    );
                    inner[1] += strip;
                    inner[3] -= strip;
                }
                self.leaves(series, data, &top, (color, count), inner);
                if tile[3] >= up + down {
                    let words = fitting(&top.name, tile[2] - 2.0 * TILE_EDGE, &font);
                    self.words(
                        &format!("group-name-{color}"),
                        (tile[0] + TILE_EDGE, tile[1] + (strip + up - down) / 2.0),
                        &words,
                        &font,
                        TextAnchor::Start,
                        "chart-data-label",
                    );
                }
            } else {
                self.leaves(series, data, &top, (color, count), inner);
            }
        }
    }

    /// Draws the tiles of `branch`, which stand in `area`.
    fn leaves(
        &mut self,
        series: &Series,
        data: &ChartSeries,
        branch: &Branch,
        (color, count): (usize, usize),
        area: Box4,
    ) {
        if !branch.children.is_empty() {
            let values = branch
                .children
                .iter()
                .map(|child| child.value)
                .collect::<Vec<_>>();
            for (child, tile) in branch.children.iter().zip(tiles(&values, area)) {
                self.leaves(series, data, child, (color, count), tile);
            }
            return;
        }
        let shape = self.shape(series, branch.index, color, count);
        // Tiles without a line leave a hair between them.
        let hair = if shape.line.as_ref().is_some_and(is_drawn) {
            0.0
        } else {
            0.25
        };
        push_box(
            &shape,
            [
                area[0],
                area[1],
                (area[2] - hair).max(0.0),
                (area[3] - hair).max(0.0),
            ],
            self.id(&format!("tile-{}", branch.index)),
            "chart-slice",
            self.nodes,
        );
        let Some(labels) = series
            .labels
            .as_ref()
            .filter(|labels| !labels.hidden.contains(&branch.index))
        else {
            return;
        };
        let words = Self::label(labels, data, &branch.name, branch.value);
        let font = labels.font.clone();
        let (up, down) = font.reach(&words);
        let lines = broken(&words, area[2] - 2.0 * TILE_EDGE, &font);
        #[allow(clippy::cast_precision_loss)]
        let tall = (up + down) * lines.len() as f64;
        if area[3] < up + down || area[2] < font.size {
            return;
        }
        let widest = lines
            .iter()
            .map(|line| font.width(line))
            .fold(0.0, f64::max);
        let middle = area[0] + TILE_EDGE + widest / 2.0;
        let mut baseline = (area[1] + area[3] - TILE_EDGE - tall).max(area[1]) + up;
        for (index, line) in lines.iter().enumerate() {
            if baseline + down > area[1] + area[3] + 0.01 {
                break;
            }
            self.words(
                &format!("label-{}-{index}", branch.index),
                (middle, baseline),
                line,
                &font,
                TextAnchor::Middle,
                "chart-data-label",
            );
            baseline += up + down;
        }
    }

    fn sunburst(
        &mut self,
        _: usize,
        series: &Series,
        data: &ChartSeries,
        mut tree: Branch,
        room: Room,
    ) {
        let count = tree.children.len();
        let rings = tree.depth();
        if rings == 0 || tree.value <= 0.0 {
            return;
        }
        let colors = tree
            .children
            .iter()
            .enumerate()
            .map(|(color, child)| (child.index, color))
            .collect::<std::collections::HashMap<_, _>>();
        tree.sort(true);
        let radius = (room.right - room.left).min(room.bottom - room.top) * SUNBURST / 2.0;
        let center = ((room.left + room.right) / 2.0, room.top + radius);
        #[allow(clippy::cast_precision_loss)]
        let ring = radius / (rings + 1) as f64;
        let mut labels = Vec::new();
        let mut angle = 0.0;
        for child in &tree.children {
            let color = colors.get(&child.index).copied().unwrap_or(0);
            self.slices(
                series,
                data,
                child,
                (color, count),
                (center, ring, 1),
                (angle, 360.0 / tree.value),
                &mut labels,
            );
            angle += child.value * 360.0 / tree.value;
        }
        self.nodes.append(&mut labels);
    }

    /// Draws the slice of `branch` in ring `level` and those outside of it.
    #[allow(clippy::too_many_arguments)]
    fn slices(
        &mut self,
        series: &Series,
        data: &ChartSeries,
        branch: &Branch,
        colors: (usize, usize),
        (center, ring, level): ((f64, f64), f64, usize),
        (from, scale): (f64, f64),
        labels: &mut Vec<Node>,
    ) {
        let turn = (branch.value * scale).min(360.0);
        #[allow(clippy::cast_precision_loss)]
        let (inner, outer) = (ring * level as f64, ring * (level + 1) as f64);
        let order = self.nodes.len();
        let shape = self.shape(series, branch.index, colors.0, colors.1);
        let hair = Stroke {
            paint: Paint::solid("#FFFFFF"),
            width: 0.12,
            ..Stroke::default()
        };
        self.nodes.push(path_node(
            format!("{}-slice-{level}-{}", self.prefix, branch.index),
            slice(center, (inner, outer), (from, turn)),
            paint_over(
                &shape.fill.clone().unwrap_or_default(),
                [center.0 - outer, center.1 - outer, 2.0 * outer, 2.0 * outer],
            ),
            shape.line.clone().unwrap_or(hair),
            "chart-slice",
        ));
        let leaf = branch.children.is_empty();
        if let Some(shown) = series
            .labels
            .as_ref()
            .filter(|shown| (leaf || shown.category) && !shown.hidden.contains(&branch.index))
        {
            let shown = Labels {
                value: shown.value && leaf,
                ..shown.clone()
            };
            let words = Self::label(&shown, data, &branch.name, branch.value);
            let font = on_color(&shown);
            let (up, down) = font.reach(&words);
            let lines = broken(&words, ring - 2.0 * TILE_EDGE, &font);
            #[allow(clippy::cast_precision_loss)]
            let tall = (up + down) * lines.len() as f64;
            let middle = f64::midpoint(inner, outer);
            let angle = from + turn / 2.0;
            // The words run along the radius, and are never upside down.
            let lean = if angle <= 180.0 {
                angle - 90.0
            } else {
                angle - 270.0
            };
            let (sin, cos) = angle.to_radians().sin_cos();
            let at = (center.0 + middle * sin, center.1 - middle * cos);
            let (lean_sin, lean_cos) = lean.to_radians().sin_cos();
            if tall <= middle * turn.to_radians() || turn >= 180.0 {
                let mut below = up - tall / 2.0;
                for (index, line) in lines.iter().enumerate() {
                    if !line.is_empty() {
                        labels.push(words_node(
                            format!("{}-label-{order}-{index}", self.prefix),
                            (at.0 - below * lean_sin, at.1 + below * lean_cos),
                            vec![font.run(line.clone())],
                            TextAnchor::Middle,
                            lean,
                            "chart-data-label",
                        ));
                    }
                    below += up + down;
                }
            }
        }
        let mut angle = from;
        for child in &branch.children {
            self.slices(
                series,
                data,
                child,
                colors,
                (center, ring, level + 1),
                (angle, scale),
                labels,
            );
            angle += child.value * scale;
        }
    }
}

/// How much wider than its room a sunburst is.
const SUNBURST: f64 = 1.0142;

/// The labels on bars and rings are white, whatever the file says.
fn on_color(labels: &Labels) -> Font {
    Font {
        fill: Paint::solid("#FFFFFF"),
        ..labels.font.clone()
    }
}

fn axis_scale(axis: Option<&Axis>, low: f64, high: f64, length: f64) -> Scale {
    let given = axis.map(|axis| ChartAxis {
        minimum: axis.minimum,
        maximum: axis.maximum,
        step: axis.step,
        ..ChartAxis::default()
    });
    scale_for(low, high, given.as_ref(), length, 16.0)
}

fn ring(x: f64, y: f64, radius: f64) -> String {
    let radius_text = number(radius);
    format!(
        "M {} {y} A {radius_text} {radius_text} 0 1 1 {} {y} A {radius_text} {radius_text} 0 1 1 {} {y} Z",
        number(x - radius),
        number(x + radius),
        number(x - radius),
        y = number(y),
    )
}

/// A piece of a ring, `turn` degrees from the angle `from`, both clockwise
/// from the top.
fn slice(center: (f64, f64), (inner, outer): (f64, f64), (from, turn): (f64, f64)) -> String {
    let at = |radius: f64, angle: f64| {
        let (sin, cos) = angle.to_radians().sin_cos();
        format!(
            "{} {}",
            number(center.0 + radius * sin),
            number(center.1 - radius * cos)
        )
    };
    if turn >= 359.999 {
        return format!(
            "{} {}",
            ring(center.0, center.1, outer),
            // The other way round, so that it is a hole.
            format_args!(
                "M {} A {r} {r} 0 1 0 {} A {r} {r} 0 1 0 {} Z",
                at(inner, 270.0),
                at(inner, 90.0),
                at(inner, 270.0),
                r = number(inner),
            )
        );
    }
    let large = u8::from(turn > 180.0);
    let to = from + turn;
    format!(
        "M {} A {o} {o} 0 {large} 1 {} L {} A {i} {i} 0 {large} 0 {} Z",
        at(outer, from),
        at(outer, to),
        at(inner, to),
        at(inner, from),
        o = number(outer),
        i = number(inner),
    )
}

/// `words` in lines no wider than `room`. A word that does not fit on a line
/// of its own goes on where the line ends.
fn broken(words: &str, room: f64, font: &Font) -> Vec<String> {
    let mut output = Vec::new();
    let mut line = String::new();
    for word in words.split_inclusive(|letter: char| letter.is_whitespace()) {
        if !line.trim().is_empty() && font.width(&format!("{line}{}", word.trim_end())) > room {
            output.push(std::mem::take(&mut line));
        }
        for letter in word.chars() {
            line.push(letter);
            if !letter.is_whitespace() && font.width(&line) > room && line.chars().count() > 1 {
                line.pop();
                output.push(std::mem::replace(&mut line, letter.to_string()));
            }
        }
    }
    output.push(line);
    for line in &mut output {
        *line = line.trim().to_owned();
    }
    output.retain(|line| !line.is_empty());
    output
}

/// As much of `words` as fits into `room`.
fn fitting(words: &str, room: f64, font: &Font) -> String {
    broken(words, room, font)
        .into_iter()
        .next()
        .unwrap_or_default()
}
