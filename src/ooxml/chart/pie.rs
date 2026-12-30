//! Pies and doughnuts.

use super::frame::{Room, point_shape, varied};
use super::look::{ChartLook, plain_stroke};
use super::marks::{Box4, LabelSettings, Toward, paint_over};
use super::plot::names;
use super::{ChartData, ChartKind, ChartSeries, number, path_node, solid};
use crate::ir::{GradientStop, LinearGradient, Node, Paint, Stroke};

/// From the edge of the room to the disc, as to a plot.
const EDGE: f64 = 11.0;
/// What a pie with depth leaves free of its room on each side.
const DISC_MARGIN: f64 = 1.9;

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

/// How thick a pie with depth is, as a share of its width.
const THICKNESS: f64 = 0.119;

/// The disc of a pie as it lies on the page. One with depth is tipped back,
/// and seen from near by where the chart has a perspective.
struct Disc {
    /// Sine and cosine of how far it is tipped; a flat one faces the reader.
    tip: (f64, f64),
    /// Half of its thickness.
    half: f64,
    /// How far away the eye is.
    distance: Option<f64>,
    scale: f64,
    center: (f64, f64),
}

impl Disc {
    fn flat(center: (f64, f64)) -> Self {
        Self {
            tip: (1.0, 0.0),
            half: 0.0,
            distance: None,
            scale: 1.0,
            center,
        }
    }

    /// Fits a disc of radius 1 into `area`, with slices pulled out to
    /// `reach`.
    fn tipped(view: &solid::ChartView, reach: f64, area: Box4) -> Self {
        let near = !view.right_angles && view.angle >= 0.5;
        let degrees = view.tip.unwrap_or(30.0).clamp(10.0, 90.0) - if near { 1.0 } else { 0.0 };
        let tip = degrees.to_radians().sin_cos();
        let half = THICKNESS * view.height.unwrap_or(1.0).min(2.0);
        let mut disc = Self {
            tip,
            half,
            distance: near.then(|| {
                let tall = 2.0 * (tip.0 + half * tip.1);
                (tall / (2.0 * (view.angle.min(120.0) / 2.0).to_radians().tan())).max(2.5 * reach)
            }),
            scale: 1.0,
            center: (0.0, 0.0),
        };
        let (mut top, mut bottom) = (f64::INFINITY, f64::NEG_INFINITY);
        for level in [half, -half] {
            for z in [reach, -reach] {
                let y = disc.place(0.0, level, z).1;
                (top, bottom) = (top.min(y), bottom.max(y));
            }
        }
        let wide = disc.radii(reach, half).0.max(disc.radii(reach, -half).0) * 2.0;
        let margin = DISC_MARGIN * 2.0;
        let scale = ((area[2] - margin) / wide)
            .min((area[3] - margin) / (bottom - top).max(1e-9))
            .max(1.0);
        disc.scale = scale;
        disc.center = (
            area[0] + area[2] / 2.0,
            area[1] + area[3] / 2.0 - (top + bottom) / 2.0 * scale,
        );
        disc
    }

    /// `x` is to the right, `up` the thickness and `back` away from the eye.
    fn place(&self, x: f64, up: f64, back: f64) -> (f64, f64) {
        let rise = up * self.tip.1 + back * self.tip.0;
        let away = back * self.tip.1 - up * self.tip.0;
        let nearer = self
            .distance
            .map_or(1.0, |distance| distance / (distance + away).max(1e-3))
            * self.scale;
        (self.center.0 + x * nearer, self.center.1 - rise * nearer)
    }

    /// The radii of the ellipse that a circle in the disc is on the page.
    fn radii(&self, radius: f64, up: f64) -> (f64, f64) {
        let tall = (self.place(0.0, up, -radius).1 - self.place(0.0, up, radius).1) / 2.0;
        let wide = self.distance.map_or(radius, |distance| {
            let away = distance - up * self.tip.0;
            let depth = radius * self.tip.1;
            radius * distance / (away * away - depth * depth).max(1e-6).sqrt()
        });
        (wide * self.scale, tall)
    }

    /// How far a label goes from the middle towards (`cos`, `sin`), as a
    /// share of the radius, until a corner of it is at the rim.
    fn room_for(&self, radius: f64, (cos, sin): (f64, f64), (width, height): (f64, f64)) -> f64 {
        let (wide, tall) = self.radii(radius, self.half);
        let middle =
            (self.place(0.0, self.half, -radius).1 + self.place(0.0, self.half, radius).1) / 2.0;
        let inside = |share: f64| {
            let (x, y) = self.place(radius * share * cos, self.half, -radius * share * sin);
            let across = ((x - self.center.0).abs() + width / 2.0) / wide.max(1e-6);
            let down = ((y - middle).abs() + height / 2.0) / tall.max(1e-6);
            across.hypot(down) <= 0.957
        };
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..24 {
            let share = (low + high) / 2.0;
            if inside(share) {
                low = share;
            } else {
                high = share;
            }
        }
        low
    }
}

/// The light on the rim of a pie with depth, from its left end to its right.
fn rim(color: &str, disc: &Disc, radius: f64) -> Paint {
    // Seen from higher up, less light falls on it.
    let high = ((disc.tip.0 - 0.5) / 0.366).clamp(0.0, 1.0);
    let (wide, _) = disc.radii(radius, disc.half);
    let stop = |offset: f64, low: f64, steep: f64| GradientStop {
        offset,
        color: solid::darker(color, low + (steep - low) * high),
        opacity: 1.0,
    };
    Paint::LinearGradient(Box::new(LinearGradient {
        x1: disc.center.0 - wide,
        y1: 0.0,
        x2: disc.center.0 + wide,
        y2: 0.0,
        stops: vec![
            stop(0.0, 0.88, 0.62),
            stop(0.2, 0.82, 0.55),
            stop(0.5, 0.57, 0.39),
            stop(0.68, 0.39, 0.37),
            stop(1.0, 0.39, 0.37),
        ],
    }))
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
    // Labels that may stand outside the disc make it smaller, by about as
    // much whatever their size.
    let outside = !doughnut
        && chart.series.first().is_some_and(|series| {
            let settings = settings(0);
            (0..series.values.len()).any(|index| {
                settings
                    .label(series, index, 1.0, Some(1.0))
                    .is_some_and(|label| {
                        matches!(label.position, None | Some("outEnd" | "bestFit"))
                    })
            })
        });
    let disc = if solid {
        if outside {
            let shrunk = |length: f64| ((length - 3.0) * 0.877).max(length * 0.5);
            let (width, height) = (shrunk(area[2]), shrunk(area[3]));
            area = [
                area[0] + (area[2] - width) / 2.0,
                area[1] + (area[3] - height) / 2.0,
                width,
                height,
            ];
        }
        Disc::tipped(&chart.view, reach, area)
    } else {
        Disc::flat((area[0] + area[2] / 2.0, area[1] + area[3] / 2.0))
    };
    let mut outer = if solid {
        1.0
    } else {
        area[2].min(area[3]) / 2.0 / reach
    };
    if outside && !solid {
        outer = ((outer - 1.5) * 0.877).max(outer * 0.5);
    }
    // On the page a unit of the disc is this long.
    let unit = disc.scale;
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
            let point = |radius: f64, angle: f64, up: f64| {
                disc.place(
                    out * middle.cos() + radius * angle.cos(),
                    up,
                    -out * middle.sin() - radius * angle.sin(),
                )
            };
            let at_level = |radius: f64, angle: f64, up: f64| {
                let (x, y) = point(radius, angle, up);
                format!("{} {}", number(x), number(y))
            };
            let at = |radius: f64, angle: f64| at_level(radius, angle, disc.half);
            // Two arcs, since one cannot come back to where it starts, as
            // that of a slice of 100% does.
            let arc = |radius: f64, from: f64, middle: f64, to: f64| {
                let (wide, tall) = disc.radii(radius, disc.half);
                let radii = format!("{} {}", number(wide), number(tall));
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
                    "M {} L {} {} Z",
                    at(0.0, middle),
                    at(radius, start_angle),
                    arc(radius, start_angle, middle, end_angle)
                )
            };
            let shape = point_shape(chart, look, ring, index, varied(chart, ring));
            let fill = shape.fill.clone().unwrap_or_default();
            if solid && end_angle > start_angle {
                let color = match &fill {
                    Paint::Solid { color, .. } => color.clone(),
                    Paint::LinearGradient(gradient) => gradient.stops[0].color.clone(),
                    _ => "#FFFFFF".into(),
                };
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
                                at_level(0.0, angle, disc.half),
                                at_level(radius, angle, disc.half),
                                at_level(radius, angle, -disc.half),
                                at_level(0.0, angle, -disc.half)
                            ));
                        }
                    }
                }
                // The rim, where it is on the lower half of the disc.
                for turn in [-1.0, 0.0, 1.0] {
                    let from = start_angle.max(turn * std::f64::consts::TAU);
                    let to = end_angle.min(turn * std::f64::consts::TAU + std::f64::consts::PI);
                    if from < to {
                        let [above, below] = [disc.half, -disc.half].map(|level| {
                            let (wide, tall) = disc.radii(radius, level);
                            format!("{} {}", number(wide), number(tall))
                        });
                        // In two arcs each, since the near half of a disc
                        // is more than half of its outline.
                        let half = (from + to) / 2.0;
                        sides.push(format!(
                            "M {} A {above} 0 0 1 {} A {above} 0 0 1 {} L {} A {below} 0 0 0 {} A {below} 0 0 0 {} Z",
                            at_level(radius, from, disc.half),
                            at_level(radius, half, disc.half),
                            at_level(radius, to, disc.half),
                            at_level(radius, to, -disc.half),
                            at_level(radius, half, -disc.half),
                            at_level(radius, from, -disc.half)
                        ));
                    }
                }
                if !sides.is_empty() {
                    nodes.push(path_node(
                        format!("{prefix}-slice-{index}-side"),
                        sides.join(" "),
                        rim(&color, &disc, outer),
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
                    let radius = radius * unit;
                    let from = radius - half - 2.0;
                    from > 0.0
                        && (end_angle - start_angle).min(std::f64::consts::PI) * from
                            > label.width.max(label.height) * 1.05
                };
                let (cos, sin) = (middle.cos(), middle.sin());
                // How far the middle of the label is from the point of the
                // rim that it touches.
                let touch = (label.width / 2.0 * cos.abs())
                    .max(label.height / 2.0 * sin.abs())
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
                let at = if solid {
                    if distance.is_finite() {
                        let share = if label.position == Some("ctr") {
                            0.5
                        } else {
                            disc.room_for(radius, (cos, sin), (label.width, label.height))
                        };
                        point(radius * share, middle, disc.half)
                    } else {
                        let level = if sin > 0.0 { -disc.half } else { disc.half };
                        let (x, y) = point(radius, middle, level);
                        let (dx, dy) = beside(label.width, label.height, radius * unit, (cos, sin));
                        (x + dx, y + dy)
                    }
                } else if distance.is_finite() {
                    point(distance, middle, 0.0)
                } else {
                    let (x, y) = point(radius, middle, 0.0);
                    let (dx, dy) = beside(label.width, label.height, radius, (cos, sin));
                    (x + dx, y + dy)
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
                paint_over(&fill, {
                    let (wide, tall) = disc.radii(outer, disc.half);
                    let (x, y) = disc.center;
                    [x - wide, y - tall, wide * 2.0, tall * 2.0]
                }),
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
