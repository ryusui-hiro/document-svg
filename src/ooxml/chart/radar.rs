//! Radar charts.

use super::axes::{Scale, TICK_FONT, label_text, scale_for, tick_text};
use super::{
    ChartData, DataLabels, circle, number, palette_color, path_node, text_node,
};
use crate::ir::{Node, Paint, Stroke, TextAnchor};

const GRID_COLOR: &str = "#D9D9D9";
const LINE_COLOR: &str = "#404040";

fn line(color: &str, width: f64) -> Stroke {
    Stroke {
        paint: Paint::solid(color),
        width,
        miter_limit: 10.0,
        ..Stroke::default()
    }
}

/// A radar chart: a spoke for each category, the first upright and the rest
/// clockwise, with the values measured from the middle.
pub(super) fn render_radar(
    chart: &ChartData,
    [x, y, width, height]: [f64; 4],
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
    let values = || {
        chart
            .series
            .iter()
            .flat_map(|series| series.values.iter().flatten())
            .copied()
    };
    let axis = chart.axes.iter().find(|axis| {
        chart
            .groups
            .first()
            .and_then(|group| group.axis_ids.get(1))
            .is_some_and(|id| *id == axis.id)
    });
    let (center_x, center_y) = (x + width / 2.0, y + height / 2.0);
    let radius = (width.min(height) / 2.0 - 16.0).max(6.0);
    let scale = scale_for(
        values().fold(f64::INFINITY, f64::min),
        values().fold(f64::NEG_INFINITY, f64::max),
        axis,
        radius,
        14.0,
    );
    let range = (scale.maximum - scale.minimum).max(1e-12);
    let at = |index: usize, value: f64| {
        let angle = index as f64 / spokes as f64 * std::f64::consts::TAU;
        let distance = ((value - scale.minimum) / range).clamp(0.0, 1.0) * radius;
        (
            center_x + distance * angle.sin(),
            center_y - distance * angle.cos(),
        )
    };
    let outline = |points: &[(f64, f64)], closed: bool| {
        let mut d = String::new();
        for (index, (px, py)) in points.iter().enumerate() {
            d.push_str(if index == 0 { "M " } else { " L " });
            d.push_str(&format!("{} {}", number(*px), number(*py)));
        }
        if closed {
            d.push_str(" Z");
        }
        d
    };
    let web = scale
        .ticks()
        .iter()
        .skip(1)
        .map(|value| {
            let points = (0..spokes).map(|spoke| at(spoke, *value));
            outline(&points.collect::<Vec<_>>(), true)
        })
        .chain(
            (0..spokes)
                .map(|spoke| outline(&[(center_x, center_y), at(spoke, scale.maximum)], false)),
        )
        .collect::<Vec<_>>()
        .join(" ");
    nodes.push(path_node(
        format!("{id_prefix}-radar-grid"),
        web,
        Paint::None,
        line(GRID_COLOR, 0.5),
        "chart-gridline",
    ));
    let filled = chart.groups.first().is_some_and(|group| group.filled);
    let group_labels = chart
        .groups
        .first()
        .map_or_else(DataLabels::default, |group| group.labels);
    for (index, series) in chart.series.iter().enumerate() {
        let color = series
            .color
            .clone()
            .unwrap_or_else(|| palette_color(&chart.palette, index));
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
        nodes.push(path_node(
            format!("{id_prefix}-radar-{index}"),
            d,
            if filled {
                Paint::solid(&color)
            } else {
                Paint::None
            },
            line(&color, if filled { 0.75 } else { 1.75 }),
            "chart-radar",
        ));
        let labels = if series.labels.set {
            series.labels
        } else {
            group_labels
        };
        for (spoke, value) in series.values.iter().enumerate() {
            let Some(value) = value else { continue };
            let (px, py) = at(spoke, *value);
            if series.markers && !filled {
                nodes.push(path_node(
                    format!("{id_prefix}-radar-point-{index}-{spoke}"),
                    circle(px, py, 2.0),
                    Paint::solid(&color),
                    Stroke::default(),
                    "chart-line-point",
                ));
            }
            if let Some(text) = label_text(&labels, series, spoke, *value, None) {
                nodes.push(text_node(
                    format!("{id_prefix}-label-{index}-{spoke}"),
                    px + 3.0,
                    py - 3.0,
                    text,
                    7.0,
                    TextAnchor::Start,
                    "chart-data-label",
                ));
            }
        }
    }
    if axis.is_none_or(|axis| !axis.deleted && axis.tick_labels) {
        tick_labels(
            &scale,
            axis.and_then(|axis| axis.format.as_deref()),
            id_prefix,
            nodes,
            |value| at(0, value),
        );
    }
    let names = chart
        .series
        .iter()
        .map(|series| &series.categories)
        .find(|names| names.iter().any(Option::is_some));
    for (spoke, name) in names.into_iter().flatten().take(spokes).enumerate() {
        let Some(name) = name else { continue };
        let angle = spoke as f64 / spokes as f64 * std::f64::consts::TAU;
        let (dx, dy) = (angle.sin(), -angle.cos());
        nodes.push(text_node(
            format!("{id_prefix}-category-{spoke}"),
            center_x + (radius + 5.0) * dx,
            center_y + (radius + 5.0) * dy + 3.0 + 3.0 * dy,
            name.clone(),
            TICK_FONT,
            if dx.abs() < 0.1 {
                TextAnchor::Middle
            } else if dx > 0.0 {
                TextAnchor::Start
            } else {
                TextAnchor::End
            },
            "chart-category-label",
        ));
    }
}

fn tick_labels(
    scale: &Scale,
    format: Option<&str>,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
    at: impl Fn(f64) -> (f64, f64),
) {
    for (index, value) in scale.ticks().iter().enumerate() {
        let (x, y) = at(*value);
        nodes.push(text_node(
            format!("{id_prefix}-value-tick-{index}"),
            x - 3.0,
            y + TICK_FONT * 0.35,
            tick_text(*value, scale.step, format),
            TICK_FONT,
            TextAnchor::End,
            "chart-value-label",
        ));
    }
}
