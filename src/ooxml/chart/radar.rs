//! Radar charts.

use super::axes::{find_axis, scale_for};
use super::frame::{Room, point_shape, series_line, series_mark};
use super::look::ChartLook;
use super::marks::{Box4, Toward, is_drawn, paint_over, text};
use super::plot::{labelled, middle_of, names, side_gap, tick};
use super::{ChartData, number, path_node};
use crate::ir::{Node, Paint, TextAnchor};

/// From the edge of the chart to the name of the first category, and from
/// there to the web.
const NAME_EDGE: f64 = 5.0;
const NAME_GAP: f64 = 3.9;
/// How many lines of text the ticks are apart at least.
const TICK_LINES: f64 = 1.25;

fn outline(points: &[(f64, f64)], closed: bool) -> String {
    let mut d = String::new();
    for (index, (x, y)) in points.iter().enumerate() {
        d.push_str(if index == 0 { "M " } else { " L " });
        d.push_str(&format!("{} {}", number(*x), number(*y)));
    }
    if closed {
        d.push_str(" Z");
    }
    d
}

/// A radar chart: a spoke for each category, the first upright and the rest
/// clockwise, with the values measured from the middle.
#[allow(clippy::too_many_lines)]
pub(super) fn render(
    chart: &ChartData,
    look: &ChartLook,
    frame: Box4,
    room: Room,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    let spokes = chart
        .series
        .iter()
        .map(|series| series.values.len())
        .max()
        .unwrap_or(0);
    if spokes == 0 {
        return;
    }
    let axis_of = |place: usize| {
        let axis = find_axis(chart, chart.groups.first()?.axis_ids.get(place))?;
        Some((axis, look.axes.get(&axis.id)?))
    };
    let (names_axis, value_axis) = (axis_of(0), axis_of(1));
    let name_font = names_axis.map_or(&look.font, |(_, look)| &look.font);
    let shown = names(chart).filter(|_| names_axis.is_none_or(|(axis, _)| !axis.deleted));
    let name = |spoke: usize| {
        shown?
            .get(spoke)?
            .as_deref()
            .filter(|name| !name.trim().is_empty())
    };
    let direction = |spoke: usize| {
        let (sin, cos) = (spoke as f64 / spokes as f64 * std::f64::consts::TAU).sin_cos();
        (sin, -cos)
    };
    let around = |spoke: usize| {
        name(spoke).map_or((0.0, 0.0), |name| {
            (name_font.width(name), name_font.line(name))
        })
    };

    // The web is as large as the names leave it.
    let across = (0..spokes)
        .map(|spoke| {
            let (dx, _) = direction(spoke);
            if dx.abs() < 0.1 {
                f64::INFINITY
            } else {
                let free = (room.right - room.left) / 2.0 - NAME_EDGE - NAME_GAP;
                (free - around(spoke).0) / dx.abs()
            }
        })
        .fold(f64::INFINITY, f64::min);
    let line = (0..spokes).map(|spoke| around(spoke).1).fold(0.0, f64::max);
    let up = (room.bottom - room.top) / 2.0 - NAME_EDGE - NAME_GAP - line;
    let mut radius = across.min(up).max(6.0);
    let mut center = (
        (room.left + room.right) / 2.0,
        (room.top + room.bottom) / 2.0,
    );
    if let Some(place) = look.plot_place
        && let (Some(x), Some(y), Some(width), Some(height)) =
            (place.x, place.y, place.width, place.height)
    {
        let names = if place.inner { 0.0 } else { line + NAME_GAP };
        radius = ((width * frame[2]).min(height * frame[3]) / 2.0 - names).max(6.0);
        center = (
            frame[0] + (x + width / 2.0) * frame[2],
            frame[1] + (y + height / 2.0) * frame[3],
        );
    }

    let value_font = value_axis.map_or(&look.font, |(_, look)| &look.font);
    let (low, high) = chart
        .series
        .iter()
        .flat_map(|series| series.values.iter().flatten())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), value| {
            (low.min(*value), high.max(*value))
        });
    let scale = scale_for(
        low,
        high,
        value_axis.map(|(axis, _)| axis),
        radius,
        value_font.line("0") * TICK_LINES,
    );
    let range = (scale.maximum - scale.minimum).max(1e-12);
    let at = |spoke: usize, value: f64| {
        let (dx, dy) = direction(spoke);
        let distance = ((value - scale.minimum) / range).clamp(0.0, 1.0) * radius;
        (center.0 + distance * dx, center.1 + distance * dy)
    };
    if let Some(grid) = value_axis
        .and_then(|(_, look)| look.grid.as_ref())
        .filter(|line| is_drawn(line))
    {
        let web = scale
            .ticks()
            .iter()
            .skip(1)
            .map(|value| {
                let points = (0..spokes).map(|spoke| at(spoke, *value));
                outline(&points.collect::<Vec<_>>(), true)
            })
            .collect::<Vec<_>>();
        nodes.push(path_node(
            format!("{id_prefix}-radar-grid"),
            web.join(" "),
            Paint::None,
            grid.clone(),
            "chart-gridline",
        ));
    }
    if let Some((axis, axis_look)) = value_axis
        && !axis.deleted
        && is_drawn(&axis_look.line)
    {
        let lines = (0..spokes)
            .map(|spoke| outline(&[center, at(spoke, scale.maximum)], false))
            .collect::<Vec<_>>();
        nodes.push(path_node(
            format!("{id_prefix}-axes"),
            lines.join(" "),
            Paint::None,
            axis_look.line.clone(),
            "chart-axis",
        ));
    }

    let filled = chart.groups.first().is_some_and(|group| group.filled);
    let mut labels = Vec::new();
    for (position, series) in chart.series.iter().enumerate() {
        // A point with no value breaks the line.
        let complete = series.values.len() == spokes && series.values.iter().all(Option::is_some);
        let mut runs = vec![Vec::new()];
        for (spoke, value) in series.values.iter().enumerate() {
            match (value, runs.last_mut()) {
                (Some(value), Some(run)) => run.push(at(spoke, *value)),
                _ => runs.push(Vec::new()),
            }
        }
        let d = runs
            .iter()
            .filter(|run| !run.is_empty())
            .map(|run| outline(run, complete || filled))
            .collect::<Vec<_>>()
            .join(" ");
        if d.is_empty() {
            continue;
        }
        let (fill, line) = if filled {
            let shape = point_shape(chart, look, position, 0, None);
            let area = [
                center.0 - radius,
                center.1 - radius,
                radius * 2.0,
                radius * 2.0,
            ];
            (
                paint_over(&shape.fill.unwrap_or_default(), area),
                shape.line.unwrap_or_default(),
            )
        } else {
            (Paint::None, series_line(chart, look, position))
        };
        nodes.push(path_node(
            format!("{id_prefix}-radar-{position}"),
            d,
            fill,
            line,
            "chart-radar",
        ));
        let settings = labelled(chart, look, position);
        for (spoke, value) in series.values.iter().enumerate() {
            let Some(value) = value else { continue };
            let point = at(spoke, *value);
            let mut reach = 0.0;
            if !filled && let Some(mark) = series_mark(chart, look, position, Some(spoke)) {
                reach = mark.size / 2.0;
                nodes.push(mark.node(
                    format!("{id_prefix}-radar-point-{position}-{spoke}"),
                    point,
                    "chart-line-point",
                ));
            }
            if let Some(label) = settings.settings.label(series, spoke, *value, None) {
                label.push(
                    &format!("{id_prefix}-label-{position}-{spoke}"),
                    point,
                    Toward::Up,
                    reach,
                    frame,
                    settings.key.as_ref(),
                    &mut labels,
                );
            }
        }
    }
    nodes.append(&mut labels);

    if let Some((axis, axis_look)) = value_axis
        && !axis.deleted
        && axis.tick_labels
    {
        let format = axis
            .format
            .as_deref()
            .filter(|_| !axis.source_linked)
            .or(chart
                .series
                .iter()
                .find_map(|series| series.value_format.as_deref()));
        for (index, value) in scale.ticks().iter().enumerate() {
            let (x, y) = at(0, *value);
            nodes.push(text(
                format!("{id_prefix}-value-tick-{index}"),
                (
                    x - side_gap(&axis_look.font) - 2.0,
                    y + middle_of(&axis_look.font),
                ),
                tick(*value / axis_look.unit, scale.step / axis_look.unit, format),
                &axis_look.font,
                TextAnchor::End,
                "chart-value-label",
            ));
        }
    }
    for spoke in 0..spokes {
        let Some(name) = name(spoke) else { continue };
        let (dx, dy) = direction(spoke);
        let (x, y) = at(spoke, scale.maximum);
        let (up, down) = name_font.reach(name);
        let baseline = (up - down) / 2.0;
        let (at, anchor) = if dx.abs() < 0.1 {
            let away = NAME_GAP + (up + down) / 2.0;
            ((x, y + away * dy.signum() + baseline), TextAnchor::Middle)
        } else {
            let away = NAME_GAP * 0.8;
            (
                (x + away * dx, y + away * dy + baseline),
                if dx > 0.0 {
                    TextAnchor::Start
                } else {
                    TextAnchor::End
                },
            )
        };
        nodes.push(text(
            format!("{id_prefix}-category-{spoke}"),
            at,
            name,
            name_font,
            anchor,
            "chart-category-label",
        ));
    }
}
