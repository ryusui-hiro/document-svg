//! The plot area of a bar, line, area or scatter chart: its value scales,
//! gridlines, tick labels and axis titles, and the groups of a combination
//! chart drawn over one another on a primary and a secondary value axis.

use super::labels::CategoryLabels;
use super::{
    BarGrouping, ChartAxis, ChartData, ChartGroup, ChartKind, ChartSeries, DataLabels, RenderHints,
    category_value_domain, number, palette_color, path_node, radar, render_area, render_bars,
    render_category_labels, render_lines, render_scatter, text_node,
};
use crate::ir::{Node, Paint, Stroke, TextAnchor};

pub(super) const TICK_FONT: f64 = 7.0;
pub(super) const TITLE_FONT: f64 = 8.0;
pub(super) const GRID_COLOR: &str = "#D9D9D9";
pub(super) const AXIS_COLOR: &str = "#666666";

/// A value axis's range and the distance between its ticks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Scale {
    pub minimum: f64,
    pub maximum: f64,
    pub step: f64,
}

impl Scale {
    pub fn ticks(&self) -> Vec<f64> {
        let count = ((self.maximum - self.minimum) / self.step)
            .round()
            .clamp(0.0, 200.0) as usize;
        (0..=count)
            .map(|index| clean(self.minimum + index as f64 * self.step))
            .collect()
    }
}

/// Round away the noise that repeated addition leaves on a tick value.
fn clean(value: f64) -> f64 {
    let rounded = (value * 1e9).round() / 1e9;
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// Excel's automatic axis: it starts at zero unless the values sit far from
/// it, leaves a twentieth of the range as headroom, and rounds the ends out to
/// a step of 1, 2 or 5 times a power of ten.
pub(super) fn scale_for(
    low: f64,
    high: f64,
    axis: Option<&ChartAxis>,
    length: f64,
    spacing: f64,
) -> Scale {
    scale_with(low, high, axis, length, spacing, 0.05)
}

/// The axis of a chart with depth ends at the first tick that takes in the
/// values, without the headroom of a flat one.
pub(super) fn scale_with_depth(
    low: f64,
    high: f64,
    axis: Option<&ChartAxis>,
    length: f64,
    spacing: f64,
) -> Scale {
    scale_with(low, high, axis, length, spacing, 0.0)
}

fn scale_with(
    low: f64,
    high: f64,
    axis: Option<&ChartAxis>,
    length: f64,
    spacing: f64,
    headroom: f64,
) -> Scale {
    let fixed_minimum = axis.and_then(|axis| axis.minimum);
    let fixed_maximum = axis.and_then(|axis| axis.maximum);
    let (mut low, mut high) = (low.min(high), low.max(high));
    if !low.is_finite() || !high.is_finite() {
        (low, high) = (0.0, 1.0);
    }
    if low >= 0.0 && (high - low) > high / 6.0 {
        low = 0.0;
    }
    if high <= 0.0 && (high - low) > -low / 6.0 {
        high = 0.0;
    }
    if (high - low).abs() < 1e-12 {
        if high == 0.0 {
            high = 1.0;
        } else if high > 0.0 {
            low = 0.0;
        } else {
            high = 0.0;
        }
    }
    let range = high - low;
    if high > 0.0 && fixed_maximum.is_none() {
        high += range * headroom;
    }
    if low < 0.0 && fixed_minimum.is_none() {
        low -= range * headroom;
    }
    let low = fixed_minimum.unwrap_or(low);
    let high = fixed_maximum.unwrap_or(high).max(low + 1e-9);
    let intervals = (length / spacing).clamp(2.0, 10.0);
    // One that would draw thousands of ticks is not what the file meant.
    let step = axis
        .and_then(|axis| axis.step)
        .filter(|step| (high - low) / step <= 200.0)
        .unwrap_or_else(|| nice_step((high - low) / intervals));
    Scale {
        minimum: fixed_minimum.unwrap_or_else(|| clean((low / step).floor() * step)),
        maximum: fixed_maximum.unwrap_or_else(|| clean((high / step).ceil() * step)),
        step,
    }
}

fn nice_step(raw: f64) -> f64 {
    if !raw.is_finite() || raw <= 0.0 {
        return 1.0;
    }
    let magnitude = 10f64.powf(raw.log10().floor());
    let normal = raw / magnitude;
    let factor = [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .find(|factor| normal <= factor + 1e-9)
        .unwrap_or(10.0);
    clean(factor * magnitude)
}

/// A tick value written the way Excel's General format, or the axis's own
/// percent or thousands format, shows it.
pub(super) fn tick_text(value: f64, step: f64, format: Option<&str>) -> String {
    let format = format.unwrap_or("General");
    if format.contains('%') {
        let decimals = decimals_for(step * 100.0);
        return format!("{:.*}%", decimals, value * 100.0);
    }
    if format.contains("#,##0") {
        let decimals = format.split_once('.').map_or(0, |(_, rest)| {
            rest.chars().take_while(|c| *c == '0').count()
        });
        return group_thousands(&format!("{value:.decimals$}"));
    }
    if let Some(decimals) = format
        .strip_prefix("0.")
        .filter(|rest| !rest.is_empty() && rest.chars().all(|c| c == '0'))
        .map(str::len)
    {
        return format!("{value:.decimals$}");
    }
    // General: as few digits as the value needs, so 0, 0.05, 0.1.
    number(value)
}

fn decimals_for(step: f64) -> usize {
    (0..9)
        .find(|decimals| {
            let scaled = step * 10f64.powi(*decimals as i32);
            (scaled - scaled.round()).abs() < 1e-6
        })
        .unwrap_or(9)
}

fn group_thousands(text: &str) -> String {
    let (sign, rest) = text
        .strip_prefix('-')
        .map_or(("", text), |rest| ("-", rest));
    let (whole, fraction) = rest
        .split_once('.')
        .map_or((rest, None), |(whole, fraction)| (whole, Some(fraction)));
    let mut grouped = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    match fraction {
        Some(fraction) => format!("{sign}{grouped}.{fraction}"),
        None => format!("{sign}{grouped}"),
    }
}

/// A data value as a label shows it: whole numbers plainly, others to the
/// precision the file stores, up to four places.
pub(super) fn value_text(value: f64) -> String {
    number(value)
}

/// The text of one point's data label.
pub(super) fn label_text(
    labels: &DataLabels,
    series: &ChartSeries,
    index: usize,
    value: f64,
    share: Option<f64>,
) -> Option<String> {
    if !labels.any() {
        return None;
    }
    let mut parts = Vec::new();
    if labels.series_name && !series.name.is_empty() {
        parts.push(series.name.clone());
    }
    if labels.category
        && let Some(Some(category)) = series.categories.get(index)
    {
        parts.push(category.clone());
    }
    if labels.value {
        parts.push(value_text(value));
    }
    if labels.percent
        && let Some(share) = share
    {
        parts.push(format!("{:.0}%", share * 100.0));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

pub(super) fn text_width(text: &str, size: f64) -> f64 {
    text.chars()
        .map(|character| {
            let wide = matches!(character, '\u{1100}'..='\u{11ff}' | '\u{2e80}'..='\u{ff60}' | '\u{ffe0}'..='\u{ffe6}');
            if wide { size } else { size * 0.55 }
        })
        .sum()
}

/// The groups a chart is drawn from. A chart built in code has none listed
/// and is the one group its own fields describe.
fn groups_of(chart: &ChartData) -> Vec<ChartGroup> {
    if chart.groups.is_empty() {
        vec![ChartGroup {
            kind: chart.kind,
            horizontal_bars: chart.horizontal_bars,
            grouping: chart.grouping,
            scatter_style: chart.scatter_style,
            ..ChartGroup::default()
        }]
    } else {
        chart.groups.clone()
    }
}

pub(super) fn find_axis<'a>(chart: &'a ChartData, id: Option<&String>) -> Option<&'a ChartAxis> {
    id.and_then(|id| chart.axes.iter().find(|axis| &axis.id == id))
}

fn shown(axis: Option<&ChartAxis>) -> bool {
    axis.is_none_or(|axis| !axis.deleted)
}

pub(super) fn tick_labels_shown(axis: Option<&ChartAxis>) -> bool {
    axis.is_none_or(|axis| !axis.deleted && axis.tick_labels)
}

pub(super) fn title_of(axis: Option<&ChartAxis>) -> &str {
    axis.filter(|axis| !axis.deleted)
        .map_or("", |axis| axis.title.trim())
}

/// One group ready to draw: its series with their colours and labels
/// settled, and which value axis it is measured on.
struct Layer {
    chart: ChartData,
    secondary: bool,
}

fn raw_domain(layer: &ChartData) -> (f64, f64) {
    match layer.kind {
        ChartKind::Scatter | ChartKind::Bubble => layer
            .series
            .iter()
            .flat_map(|series| {
                series
                    .x_values
                    .iter()
                    .zip(&series.values)
                    .filter_map(|(x, y)| x.and(*y))
            })
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), value| {
                (low.min(value), high.max(value))
            }),
        ChartKind::Line | ChartKind::Stock | ChartKind::Surface => layer
            .series
            .iter()
            .flat_map(|series| series.values.iter().flatten())
            .copied()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), value| {
                (low.min(value), high.max(value))
            }),
        _ => {
            let categories = layer
                .series
                .iter()
                .map(|series| series.values.len())
                .max()
                .unwrap_or(0);
            category_value_domain(layer, categories)
        }
    }
}

fn x_domain(layer: &ChartData) -> (f64, f64) {
    layer
        .series
        .iter()
        .flat_map(|series| {
            series
                .x_values
                .iter()
                .zip(&series.values)
                .filter_map(|(x, y)| y.and(*x))
        })
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), value| {
            (low.min(value), high.max(value))
        })
}

fn merge(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    (a.0.min(b.0), a.1.max(b.1))
}

fn stroke(color: &str, width: f64) -> Stroke {
    Stroke {
        paint: Paint::solid(color),
        width,
        miter_limit: 10.0,
        ..Stroke::default()
    }
}

/// Puts each line of a stacked line chart on top of the one before.
pub(super) fn stack_lines(series: &mut [ChartSeries], grouping: BarGrouping) {
    let points = series
        .iter()
        .map(|series| series.values.len())
        .max()
        .unwrap_or(0);
    for point in 0..points {
        let total = series
            .iter()
            .filter_map(|series| series.values.get(point).copied().flatten())
            .map(f64::abs)
            .sum::<f64>();
        let mut below = 0.0;
        for series in series.iter_mut() {
            if let Some(Some(value)) = series.values.get_mut(point) {
                below += *value;
                *value = if grouping == BarGrouping::PercentStacked && total > 0.0 {
                    below / total
                } else {
                    below
                };
            }
        }
    }
}

/// Draw the axes and every group of a cartesian chart inside `area`
/// (`[x, y, width, height]`), and return the plot rectangle.
pub(super) fn render_cartesian(
    chart: &ChartData,
    area: [f64; 4],
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) -> [f64; 4] {
    let [x, y, width, height] = area;
    let groups = groups_of(chart);
    let scatter = matches!(chart.kind, ChartKind::Scatter | ChartKind::Bubble);
    let horizontal = !scatter && groups[0].kind == ChartKind::Bar && groups[0].horizontal_bars;
    let category_axis = find_axis(chart, groups[0].axis_ids.first());
    let primary_id = groups[0].axis_ids.get(1).cloned();
    let primary_axis = find_axis(chart, primary_id.as_ref());
    let secondary_id = groups
        .iter()
        .skip(1)
        .filter_map(|group| group.axis_ids.get(1))
        .find(|id| Some(*id) != primary_id.as_ref())
        .cloned();
    let secondary_axis = find_axis(chart, secondary_id.as_ref());
    let categories_top_down = category_axis.is_some_and(|axis| axis.reversed);
    let centred_points = !primary_axis.and_then(|axis| axis.on_edges).unwrap_or(false);

    let mut layers = Vec::new();
    for (group_index, group) in groups.iter().enumerate() {
        let series = chart
            .series
            .iter()
            .enumerate()
            .filter(|(_, series)| series.group == group_index)
            .map(|(index, series)| {
                let mut series = series.clone();
                if series.color.is_none() {
                    series.color = Some(palette_color(&chart.palette, index));
                }
                if !series.labels.set {
                    series.labels = group.labels;
                }
                series
            })
            .collect::<Vec<_>>();
        if series.is_empty() {
            continue;
        }
        let mut series = series;
        if group.vary_colors
            && let [only] = series.as_mut_slice()
        {
            for index in 0..only.values.len() {
                only.point_colors
                    .entry(index)
                    .or_insert_with(|| palette_color(&chart.palette, index));
            }
        }
        if group.kind == ChartKind::Line && group.grouping != BarGrouping::Clustered {
            stack_lines(&mut series, group.grouping);
        }
        let secondary = secondary_id.is_some() && group.axis_ids.get(1) == secondary_id.as_ref();
        layers.push(Layer {
            chart: ChartData {
                kind: group.kind,
                horizontal_bars: group.horizontal_bars,
                grouping: group.grouping,
                scatter_style: group.scatter_style,
                series,
                hints: RenderHints {
                    hide_category_labels: !layers.is_empty(),
                    centred_points: group.kind == ChartKind::Line && centred_points,
                    categories_top_down,
                    ..RenderHints::default()
                },
                ..ChartData::default()
            },
            secondary,
        });
    }

    let empty = (f64::INFINITY, f64::NEG_INFINITY);
    let bubbles = chart.kind == ChartKind::Bubble;
    // Room for the bubbles at the ends.
    let widened = |(low, high): (f64, f64)| {
        if bubbles && low.is_finite() {
            let more = ((high - low) * 0.15).max(high.abs() * 0.05);
            // Below zero only when a value is.
            let bottom = if low >= 0.0 {
                (low - more).max(0.0)
            } else {
                low - more
            };
            (bottom, high + more)
        } else {
            (low, high)
        }
    };
    let primary_raw = layers
        .iter()
        .filter(|layer| !layer.secondary)
        .map(|layer| widened(raw_domain(&layer.chart)))
        .fold(empty, merge);
    let secondary_raw = layers
        .iter()
        .filter(|layer| layer.secondary)
        .map(|layer| raw_domain(&layer.chart))
        .fold(empty, merge);
    let has_secondary = secondary_raw.0.is_finite();
    let percent = layers.iter().any(|layer| {
        !layer.secondary
            && layer.chart.grouping == BarGrouping::PercentStacked
            && matches!(
                layer.chart.kind,
                ChartKind::Bar | ChartKind::Area | ChartKind::Line
            )
    });
    let primary_format = primary_axis
        .and_then(|axis| axis.format.as_deref())
        .or(percent.then_some("0%"));
    let secondary_format = secondary_axis.and_then(|axis| axis.format.as_deref());

    // Measure the margins with a first guess at the scale, then settle the
    // scale on the plot length that is left.
    let value_length = if horizontal { width } else { height };
    let spacing = if horizontal { 30.0 } else { 16.0 };
    let guess = scale_for(
        primary_raw.0,
        primary_raw.1,
        primary_axis,
        value_length,
        spacing,
    );
    let guess_secondary = has_secondary.then(|| {
        scale_for(
            secondary_raw.0,
            secondary_raw.1,
            secondary_axis,
            value_length,
            spacing,
        )
    });
    let labels_width = |scale: &Scale, format: Option<&str>| {
        scale
            .ticks()
            .iter()
            .map(|value| text_width(&tick_text(*value, scale.step, format), TICK_FONT))
            .fold(0.0, f64::max)
    };
    let category_names = chart
        .series
        .iter()
        .map(|series| &series.categories)
        .find(|names| names.iter().any(Option::is_some));
    let category_width = category_names.map_or(0.0, |names| {
        names
            .iter()
            .flatten()
            .map(|name| text_width(name, TICK_FONT))
            .fold(0.0, f64::max)
            .min(width * 0.5)
    });
    let title_space = |axis: Option<&ChartAxis>| {
        if title_of(axis).is_empty() {
            0.0
        } else {
            TITLE_FONT + 4.0
        }
    };
    let x_axis = if scatter { category_axis } else { None };
    let mut left = x + 6.0;
    let mut right = x + width - 6.0;
    let top = y + 4.0;
    let mut bottom = y + height - 4.0;
    if horizontal {
        left += title_space(category_axis) + category_width + 4.0;
        if tick_labels_shown(primary_axis) {
            bottom -= TICK_FONT + 5.0;
        }
        bottom -= title_space(primary_axis);
    } else {
        left += title_space(primary_axis);
        if tick_labels_shown(primary_axis) {
            left += labels_width(&guess, primary_format) + 4.0;
        }
        if let Some(scale) = guess_secondary.as_ref() {
            right -= title_space(secondary_axis);
            if tick_labels_shown(secondary_axis) {
                right -= labels_width(scale, secondary_format) + 4.0;
            }
        }
        let shows_categories = if scatter {
            tick_labels_shown(x_axis)
        } else {
            category_names.is_some() && tick_labels_shown(category_axis)
        };
        if shows_categories {
            bottom -= match category_names {
                Some(names) if !scatter => {
                    let slot = (right - left).max(12.0) / names.len().max(1) as f64;
                    let labels = CategoryLabels::along(chart, names, slot);
                    // The first name may reach out to the left of the axis.
                    left = left.max(x + 2.0 + labels.reach - slot / 2.0);
                    labels.height.min(height * 0.4)
                }
                _ => TICK_FONT + 7.0,
            };
        }
        bottom -= title_space(category_axis);
    }
    let plot_x = left;
    let plot_y = top;
    let plot_width = (right - left).max(12.0);
    let plot_height = (bottom - top).max(12.0);
    let value_length = if horizontal { plot_width } else { plot_height };
    let primary = if horizontal {
        spaced_scale(primary_raw, primary_axis, value_length, primary_format)
    } else {
        scale_for(
            primary_raw.0,
            primary_raw.1,
            primary_axis,
            value_length,
            spacing,
        )
    };
    let secondary = has_secondary.then(|| {
        scale_for(
            secondary_raw.0,
            secondary_raw.1,
            secondary_axis,
            value_length,
            spacing,
        )
    });
    let x_scale = scatter.then(|| {
        let raw = layers
            .iter()
            .map(|layer| widened(x_domain(&layer.chart)))
            .fold(empty, merge);
        spaced_scale(
            raw,
            x_axis,
            plot_width,
            x_axis.and_then(|axis| axis.format.as_deref()),
        )
    });

    let to_value = |scale: &Scale, value: f64| {
        let range = (scale.maximum - scale.minimum).max(1e-12);
        if horizontal {
            plot_x + (value - scale.minimum) / range * plot_width
        } else {
            plot_y + plot_height - (value - scale.minimum) / range * plot_height
        }
    };
    let to_x = |scale: &Scale, value: f64| {
        let range = (scale.maximum - scale.minimum).max(1e-12);
        plot_x + (value - scale.minimum) / range * plot_width
    };

    // Gridlines go under the data.
    let gridlines = |scale: &Scale, id: String, nodes: &mut Vec<Node>| {
        let d = scale
            .ticks()
            .iter()
            .map(|value| {
                let at = to_value(scale, *value);
                if horizontal {
                    format!(
                        "M {} {} V {}",
                        number(at),
                        number(plot_y),
                        number(plot_y + plot_height)
                    )
                } else {
                    format!(
                        "M {} {} H {}",
                        number(plot_x),
                        number(at),
                        number(plot_x + plot_width)
                    )
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        nodes.push(path_node(
            id,
            d,
            Paint::None,
            stroke(GRID_COLOR, 0.5),
            "chart-gridline",
        ));
    };
    if primary_axis.is_some_and(|axis| axis.gridlines && !axis.deleted) {
        gridlines(&primary, format!("{id_prefix}-gridlines"), nodes);
    }
    if let (Some(scale), Some(axis)) = (secondary.as_ref(), secondary_axis)
        && axis.gridlines
        && !axis.deleted
    {
        gridlines(scale, format!("{id_prefix}-gridlines-2"), nodes);
    }
    if let (Some(scale), Some(axis)) = (x_scale.as_ref(), x_axis)
        && axis.gridlines
        && !axis.deleted
    {
        let d = scale
            .ticks()
            .iter()
            .map(|value| {
                let at = to_x(scale, *value);
                format!(
                    "M {} {} V {}",
                    number(at),
                    number(plot_y),
                    number(plot_y + plot_height)
                )
            })
            .collect::<Vec<_>>()
            .join(" ");
        nodes.push(path_node(
            format!("{id_prefix}-x-gridlines"),
            d,
            Paint::None,
            stroke(GRID_COLOR, 0.5),
            "chart-gridline",
        ));
    }

    for (index, layer) in layers.iter_mut().enumerate() {
        let scale = if layer.secondary {
            secondary.unwrap_or(primary)
        } else {
            primary
        };
        layer.chart.hints.value_domain = Some((scale.minimum, scale.maximum));
        layer.chart.hints.x_domain = x_scale.map(|scale| (scale.minimum, scale.maximum));
        let prefix = if index == 0 {
            id_prefix.to_string()
        } else {
            format!("{id_prefix}-g{}", index + 1)
        };
        let chart = &layer.chart;
        match chart.kind {
            ChartKind::Scatter => {
                render_scatter(
                    chart,
                    plot_x,
                    plot_y,
                    plot_width,
                    plot_height,
                    &prefix,
                    nodes,
                );
            }
            ChartKind::Bubble => radar::render_bubbles(
                chart,
                [plot_x, plot_y, plot_width, plot_height],
                &prefix,
                nodes,
            ),
            ChartKind::Stock => {
                radar::render_stock(
                    chart,
                    [plot_x, plot_y, plot_width, plot_height],
                    &prefix,
                    nodes,
                );
                if index == 0 {
                    let categories = chart
                        .series
                        .iter()
                        .map(|series| series.values.len())
                        .max()
                        .unwrap_or(0);
                    render_category_labels(
                        chart,
                        plot_x,
                        plot_y,
                        plot_width,
                        plot_height,
                        categories,
                        &prefix,
                        nodes,
                    );
                }
            }
            ChartKind::Area => {
                render_area(
                    chart,
                    plot_x,
                    plot_y,
                    plot_width,
                    plot_height,
                    &prefix,
                    nodes,
                );
            }
            ChartKind::Line => {
                render_lines(
                    chart,
                    plot_x,
                    plot_y,
                    plot_width,
                    plot_height,
                    &prefix,
                    nodes,
                );
            }
            _ => render_bars(
                chart,
                plot_x,
                plot_y,
                plot_width,
                plot_height,
                &prefix,
                nodes,
            ),
        }
    }

    // The axis lines: the category axis at zero, the value axis at the edge.
    let zero = to_value(&primary, 0.0_f64.clamp(primary.minimum, primary.maximum));
    let axes = if horizontal {
        format!(
            "M {} {} H {} M {} {} V {}",
            number(plot_x),
            number(plot_y + plot_height),
            number(plot_x + plot_width),
            number(zero),
            number(plot_y),
            number(plot_y + plot_height)
        )
    } else if scatter {
        format!(
            "M {} {} V {} H {}",
            number(plot_x),
            number(plot_y),
            number(plot_y + plot_height),
            number(plot_x + plot_width)
        )
    } else {
        format!(
            "M {} {} V {} M {} {} H {}",
            number(plot_x),
            number(plot_y),
            number(plot_y + plot_height),
            number(plot_x),
            number(zero),
            number(plot_x + plot_width)
        )
    };
    nodes.push(path_node(
        format!("{id_prefix}-axes"),
        axes,
        Paint::None,
        stroke(AXIS_COLOR, 0.75),
        "chart-axis",
    ));
    if secondary.is_some() && shown(secondary_axis) {
        nodes.push(path_node(
            format!("{id_prefix}-axis-2"),
            format!(
                "M {} {} V {}",
                number(plot_x + plot_width),
                number(plot_y),
                number(plot_y + plot_height)
            ),
            Paint::None,
            stroke(AXIS_COLOR, 0.75),
            "chart-axis",
        ));
    }

    // Tick labels.
    if tick_labels_shown(primary_axis) {
        for (index, value) in primary.ticks().iter().enumerate() {
            let text = tick_text(*value, primary.step, primary_format);
            let at = to_value(&primary, *value);
            let (label_x, label_y, anchor) = if horizontal {
                (
                    at,
                    plot_y + plot_height + TICK_FONT + 3.0,
                    TextAnchor::Middle,
                )
            } else {
                (plot_x - 4.0, at + TICK_FONT * 0.35, TextAnchor::End)
            };
            nodes.push(text_node(
                format!("{id_prefix}-value-tick-{index}"),
                label_x,
                label_y,
                text,
                TICK_FONT,
                anchor,
                "chart-value-label",
            ));
        }
    }
    if let Some(scale) = secondary.as_ref()
        && tick_labels_shown(secondary_axis)
    {
        for (index, value) in scale.ticks().iter().enumerate() {
            nodes.push(text_node(
                format!("{id_prefix}-value2-tick-{index}"),
                plot_x + plot_width + 4.0,
                to_value(scale, *value) + TICK_FONT * 0.35,
                tick_text(*value, scale.step, secondary_format),
                TICK_FONT,
                TextAnchor::Start,
                "chart-value-label",
            ));
        }
    }
    if let Some(scale) = x_scale.as_ref()
        && tick_labels_shown(x_axis)
    {
        let format = x_axis.and_then(|axis| axis.format.as_deref());
        for (index, value) in scale.ticks().iter().enumerate() {
            nodes.push(text_node(
                format!("{id_prefix}-x-tick-{index}"),
                to_x(scale, *value),
                plot_y + plot_height + TICK_FONT + 3.0,
                tick_text(*value, scale.step, format),
                TICK_FONT,
                TextAnchor::Middle,
                "chart-value-label",
            ));
        }
    }

    // Axis titles: the category (or X) title under the plot, value titles
    // turned up the sides.
    let category_title = title_of(category_axis);
    if !category_title.is_empty() {
        if horizontal {
            push_vertical_title(
                nodes,
                format!("{id_prefix}-category-title"),
                x + 6.0 + TITLE_FONT * 0.8,
                plot_y + plot_height / 2.0,
                category_title,
                -90.0,
            );
        } else {
            nodes.push(text_node(
                format!("{id_prefix}-category-title"),
                plot_x + plot_width / 2.0,
                y + height - 6.0,
                category_title.to_string(),
                TITLE_FONT,
                TextAnchor::Middle,
                "chart-axis-title",
            ));
        }
    }
    let value_title = title_of(primary_axis);
    if !value_title.is_empty() {
        if horizontal {
            nodes.push(text_node(
                format!("{id_prefix}-value-title"),
                plot_x + plot_width / 2.0,
                y + height - 6.0,
                value_title.to_string(),
                TITLE_FONT,
                TextAnchor::Middle,
                "chart-axis-title",
            ));
        } else {
            push_vertical_title(
                nodes,
                format!("{id_prefix}-value-title"),
                x + 6.0 + TITLE_FONT * 0.8,
                plot_y + plot_height / 2.0,
                value_title,
                -90.0,
            );
        }
    }
    let secondary_title = title_of(secondary_axis);
    if secondary.is_some() && !secondary_title.is_empty() {
        push_vertical_title(
            nodes,
            format!("{id_prefix}-value2-title"),
            x + width - 6.0 - TITLE_FONT * 0.3,
            plot_y + plot_height / 2.0,
            secondary_title,
            -90.0,
        );
    }
    [plot_x, plot_y, plot_width, plot_height]
}

/// A scale for an axis whose labels sit side by side: the ticks are spread
/// out until the widest label fits between them.
fn spaced_scale(
    raw: (f64, f64),
    axis: Option<&ChartAxis>,
    length: f64,
    format: Option<&str>,
) -> Scale {
    let mut spacing = 30.0;
    let mut scale = scale_for(raw.0, raw.1, axis, length, spacing);
    for _ in 0..4 {
        let widest = scale
            .ticks()
            .iter()
            .map(|value| text_width(&tick_text(*value, scale.step, format), TICK_FONT))
            .fold(0.0, f64::max);
        let intervals = ((scale.maximum - scale.minimum) / scale.step).max(1.0);
        if length / intervals >= widest + 8.0 {
            break;
        }
        spacing = spacing.max(widest + 8.0) * 1.25;
        scale = scale_for(raw.0, raw.1, axis, length, spacing);
    }
    scale
}

/// A title turned by `angle` degrees (negative is counter-clockwise) about
/// the point it is centred on.
pub(super) fn push_vertical_title(
    nodes: &mut Vec<Node>,
    id: String,
    cx: f64,
    cy: f64,
    text: &str,
    angle: f64,
) {
    let mut node = text_node(
        id,
        cx,
        cy,
        text.to_string(),
        TITLE_FONT,
        TextAnchor::Middle,
        "chart-axis-title",
    );
    if let Node::Text { transform, .. } = &mut node {
        let (sin, cos) = angle.to_radians().sin_cos();
        *transform = [
            cos,
            sin,
            -sin,
            cos,
            cx - cx * cos + cy * sin,
            cy - cx * sin - cy * cos,
        ];
    }
    nodes.push(node);
}

/// Where the category in slot `index` of `count` sits along `span`, as an
/// offset from the axis start. Excel lists a horizontal bar chart's
/// categories from the bottom up unless the axis is reversed.
pub(super) fn category_slot(chart: &ChartData, index: usize, count: usize) -> usize {
    if chart.horizontal_bars && !chart.hints.categories_top_down {
        count.saturating_sub(1).saturating_sub(index)
    } else {
        index
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_scales_start_at_zero_and_round_out_with_headroom() {
        let scale = scale_for(0.0, 115.0, None, 150.0, 22.0);
        assert_eq!(
            (scale.minimum, scale.maximum, scale.step),
            (0.0, 140.0, 20.0)
        );
        let scale = scale_for(0.0, 0.31, None, 150.0, 22.0);
        assert_eq!(
            (scale.minimum, scale.maximum, scale.step),
            (0.0, 0.35, 0.05)
        );
        // Values far from zero do not drag the axis down to it.
        let scale = scale_for(96.0, 104.0, None, 150.0, 22.0);
        assert!(scale.minimum > 90.0, "{scale:?}");
        // The file's own distance between ticks goes before any other.
        let axis = ChartAxis {
            step: Some(300.0),
            maximum: Some(900.0),
            ..ChartAxis::default()
        };
        let scale = scale_for(0.0, 841.0, Some(&axis), 50.0, 22.0);
        assert_eq!(scale.ticks(), [0.0, 300.0, 600.0, 900.0]);
        // Negative values get room below as well.
        let scale = scale_for(-5.0, 10.0, None, 150.0, 22.0);
        assert!(scale.minimum < -5.0 && scale.maximum > 10.0, "{scale:?}");
    }

    #[test]
    fn tick_labels_follow_the_axis_format() {
        assert_eq!(tick_text(0.25, 0.05, Some("0%")), "25%");
        assert_eq!(tick_text(0.15, 0.05, None), "0.15");
        assert_eq!(tick_text(0.1, 0.05, None), "0.1");
        assert_eq!(tick_text(1.0, 0.5, Some("0.00")), "1.00");
        assert_eq!(tick_text(12000.0, 2000.0, Some("#,##0")), "12,000");
        assert_eq!(tick_text(40.0, 20.0, None), "40");
    }
}
