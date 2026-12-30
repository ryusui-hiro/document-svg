//! Pies and doughnuts.

use super::frame::{Room, point_shape, varied};
use super::look::{ChartLook, plain_stroke};
use super::marks::{Box4, LabelSettings, Toward, paint_over};
use super::plot::names;
use super::{ChartData, ChartKind, ChartSeries, number, path_node, solid};
use crate::ir::{Node, Paint, Stroke};

/// From the edge of the room to the disc, as to a plot.
const EDGE: f64 = 11.0;
fn pulled(series: &ChartSeries, index: usize) -> f64 {
    series
        .point_explosion
        .get(&index)
        .copied()
        .unwrap_or(series.explosion)
}

/// How far the middle of a label is from the point of the rim beside which it
/// stands, looking from the centre along (`cos`, `sin`). The label turns its
/// near corner to the rim, and slides along it near the top and the sides.
fn beside(width: f64, height: f64, radius: f64, (cos, sin): (f64, f64)) -> (f64, f64) {
    let (across, down) = (cos.abs(), sin.abs());
    let level = if across >= down {
        1.0
    } else {
        (3.0 * across / down).min(1.0)
    };
    let upright = if down >= across { 1.0 } else { down / across };
    (
        cos.signum() * (level * (width / 2.0 + 3.2) + 0.054 * radius * across),
        sin.signum() * (upright * (height / 2.0 + 1.55) + 0.038 * radius * down),
    )
}

#[allow(clippy::too_many_lines)]
pub(super) fn render(
    chart: &ChartData,
    look: &ChartLook,
    frame: Box4,
    room: Room,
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
    // The outermost slices still end inside the chart.
    let reach = 1.0
        + chart
            .series
            .iter()
            .skip(rings.saturating_sub(1))
            .take(1)
            .flat_map(|series| (0..series.values.len()).map(|index| pulled(series, index)))
            .fold(0.0, f64::max);
    let settings = |position: usize| {
        let series = &chart.series[position];
        let own = look
            .series
            .get(position)
            .and_then(|series| series.labels.as_ref());
        LabelSettings {
            shown: if series.labels.set || own.is_some_and(|own| own.all_deleted) {
                series.labels
            } else {
                chart
                    .groups
                    .first()
                    .map(|group| group.labels)
                    .unwrap_or_default()
            },
            look: own.or_else(|| look.groups.first().and_then(|group| group.labels.as_ref())),
            font: &look.font,
            value_format: series.value_format.as_deref(),
            names: names(chart),
            date_1904: chart.date_1904,
        }
    };
    let total_of = |series: &ChartSeries| {
        series
            .values
            .iter()
            .flatten()
            .map(|value| value.abs())
            .sum::<f64>()
    };
    let mut area = [
        room.left + EDGE,
        room.top + EDGE,
        (room.right - room.left - EDGE * 2.0).max(4.0),
        (room.bottom - room.top - EDGE * 2.0).max(4.0),
    ];
    if let Some(place) = look.plot_place
        && let (Some(x), Some(y), Some(width), Some(height)) =
            (place.x, place.y, place.width, place.height)
    {
        area = [
            frame[0] + x * frame[2],
            frame[1] + y * frame[3],
            (width * frame[2]).max(4.0),
            (height * frame[3]).max(4.0),
        ];
    }
    // Labels outside the disc make it smaller, by about as much whatever
    // their size.
    let outside = !doughnut
        && chart.series.first().is_some_and(|series| {
            let settings = settings(0);
            (0..series.values.len()).any(|index| {
                settings
                    .label(series, index, 1.0, Some(1.0))
                    .is_some_and(|label| label.position == Some("outEnd"))
            })
        });
    let mut outer = (area[2] / 2.0).min(area[3] / (2.0 * flat + edge)) / reach;
    if outside {
        outer = ((outer - 1.5) * 0.877).max(outer * 0.5);
    }
    let edge = edge * outer;
    let (middle_x, middle_y) = (
        area[0] + area[2] / 2.0,
        area[1] + (area[3] - edge) / 2.0,
    );
    let hole = if doughnut {
        outer * f64::from(chart.doughnut_hole_percent.unwrap_or(75)) / 100.0
    } else {
        0.0
    };
    let ring_width = (outer - hole) / rings.max(1) as f64;
    let mut label_nodes = Vec::new();
    for (ring, series) in chart.series.iter().take(rings).enumerate() {
        let total = total_of(series);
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
        let settings = settings(ring);
        let mut start_angle = chart.first_slice_angle.to_radians() - std::f64::consts::FRAC_PI_2;
        let mut slices = Vec::new();
        for (index, value) in series.values.iter().enumerate() {
            let Some(value) = value else { continue };
            let sweep = value.abs() / total * std::f64::consts::TAU;
            slices.push((index, value.abs(), start_angle, start_angle + sweep));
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
            let shape = point_shape(chart, look, ring, index, varied(chart, ring));
            let fill = shape.fill.clone().unwrap_or_default();
            if edge > 0.0 && end_angle > start_angle {
                let color = match &fill {
                    Paint::Solid { color, .. } => color.clone(),
                    Paint::LinearGradient(gradient) => gradient.stops[0].color.clone(),
                    _ => "#FFFFFF".into(),
                };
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
            if let Some(label) = settings.label(series, index, value, Some(value / total)) {
                // The best fit is just inside the rim, or outside it where
                // the slice is too narrow.
                let half = (label.width.powi(2) + label.height.powi(2)).sqrt() / 2.0;
                let fits = {
                    let from = radius - half - 2.0;
                    from > 0.0
                        && (end_angle - start_angle).min(std::f64::consts::PI) * from
                            > label.width.max(label.height) * 1.05
                };
                let (cos, sin) = (middle.cos(), middle.sin());
                // How far the middle of the label is from the point of the
                // rim that it touches.
                let touch = (label.width / 2.0 * cos.abs()).max(label.height / 2.0 * sin.abs())
                    .max((label.width / 2.0 * cos).hypot(label.height / 2.0 * sin));
                let distance = if inner > 0.0 {
                    (inner + radius) / 2.0
                } else {
                    match label.position {
                        Some("ctr") => radius / 2.0,
                        Some("inEnd") => radius - touch - 2.0,
                        Some("outEnd") => f64::INFINITY,
                        _ if fits => radius - touch - 2.0,
                        _ => f64::INFINITY,
                    }
                };
                let at = if distance.is_finite() {
                    (center_x + distance * cos, center_y + distance * sin * flat)
                } else {
                    let (dx, dy) = beside(label.width, label.height, radius, (cos, sin));
                    (
                        center_x + radius * cos + dx,
                        center_y + radius * sin * flat + dy + if sin > 0.0 { edge } else { 0.0 },
                    )
                };
                label.push(
                    &format!("{prefix}-slice-label-{index}"),
                    at,
                    Toward::Middle,
                    0.0,
                    frame,
                    None,
                    &mut label_nodes,
                );
            }
            let top = path_node(
                format!("{prefix}-slice-{index}"),
                path,
                paint_over(
                    &fill,
                    [
                        middle_x - outer,
                        middle_y - outer * flat,
                        outer * 2.0,
                        outer * 2.0 * flat,
                    ],
                ),
                shape.line.clone().unwrap_or_else(|| {
                    if look.style == 2 && shape.line_width.is_none() {
                        Stroke::default()
                    } else {
                        plain_stroke("#FFFFFF", shape.line_width.unwrap_or(0.75))
                    }
                }),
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
