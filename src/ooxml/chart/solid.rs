//! Charts with depth: 3-D columns, bars, lines and areas, and surfaces, the
//! last also seen from right above as a contour chart.
//!
//! The plot is a box: categories along `x`, values up `y` and series back
//! along `z`, with `z = 0` in front. Its parts are drawn from the farthest to
//! the nearest, so that what is in front covers what is behind.

use std::collections::BTreeMap;

use super::axes::{
    self, Scale, TICK_FONT, TITLE_FONT, find_axis, label_text, push_vertical_title,
    scale_with_depth, stack_lines, tick_labels_shown, tick_text, title_of,
};
use super::labels::CategoryLabels;
use super::{
    BarGrouping, ChartAxis, ChartData, ChartGroup, ChartKind, ChartSeries, number, palette_color,
    path_node, text_node,
};
use crate::ir::{GradientStop, LinearGradient, Node, Paint, Stroke, TextAnchor};

/// Cells of a surface that are drawn; of a finer one every second or third
/// row and column is taken.
const MAX_SURFACE_CELLS: usize = 20_000;
/// The length that the bands of a surface are chosen for, so that the legend
/// and the plot agree on them.
const SURFACE_AXIS: f64 = 120.0;

/// `c:view3D`: where a chart with depth is seen from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ChartView {
    /// `c:rotX`: how far the chart is tipped towards the reader, in degrees.
    pub tip: Option<f64>,
    /// `c:rotY`: how far it is turned.
    pub turn: Option<f64>,
    /// `c:rAngAx`: the front stays a rectangle and the depth goes off at an
    /// angle.
    pub right_angles: bool,
    /// The angle that the view takes in, in degrees.
    pub angle: f64,
    /// `c:hPercent`: the height as a share of the width.
    pub height: Option<f64>,
    pub depth: f64,
}

impl Default for ChartView {
    fn default() -> Self {
        Self {
            tip: None,
            turn: None,
            right_angles: true,
            angle: 15.0,
            height: None,
            depth: 1.0,
        }
    }
}

impl ChartView {
    fn tip(&self) -> f64 {
        self.tip.unwrap_or(15.0).to_radians()
    }

    fn turn(&self) -> f64 {
        self.turn.unwrap_or(20.0).to_radians()
    }
}

/// `c:shape`: what a column is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum BarShape {
    #[default]
    Box,
    Cylinder,
    Cone,
    Pyramid,
}

impl BarShape {
    pub(super) fn parse(value: &str) -> Self {
        match value {
            "cylinder" => Self::Cylinder,
            "cone" | "coneToMax" => Self::Cone,
            "pyramid" | "pyramidToMax" => Self::Pyramid,
            _ => Self::Box,
        }
    }
}

/// Whether this module draws the chart.
pub(super) fn draws(chart: &ChartData) -> bool {
    match chart.groups.as_slice() {
        [group] => {
            group.kind == ChartKind::Surface
                || group.solid
                    && matches!(
                        group.kind,
                        ChartKind::Bar | ChartKind::Line | ChartKind::Area
                    )
        }
        _ => false,
    }
}

type Point = [f64; 3];

fn minus(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Takes the box of the plot to the page.
struct Camera {
    size: Point,
    /// Where the depth goes on the page, for right-angled axes.
    slant: Option<(f64, f64)>,
    turn: (f64, f64),
    tip: (f64, f64),
    /// How far away the eye is from the middle of the box, if not very far.
    distance: Option<f64>,
    /// Where the eye is in the box's own space.
    eye: Point,
    scale: (f64, f64),
    origin: (f64, f64),
}

impl Camera {
    /// Fits a box whose depth is `depth` times its width into `area`.
    fn fit(view: &ChartView, depth: f64, area: [f64; 4]) -> Self {
        let turn = view.turn().sin_cos();
        let tip = view.tip().sin_cos();
        let [left, top, width, height] = area;
        let mut camera = Self {
            size: [1.0, 1.0, depth],
            slant: None,
            turn,
            tip,
            distance: None,
            eye: [0.0; 3],
            scale: (1.0, 1.0),
            origin: (0.0, 0.0),
        };
        if view.right_angles {
            // A turn beyond a quarter would show the back of the rectangle.
            let slant = (turn.0.clamp(-0.75, 0.75), tip.0.clamp(-0.75, 0.75));
            // The front keeps at least half of the room.
            let back = (depth * width / (1.0 + depth * slant.0.abs()))
                .min(width * 0.5 / slant.0.abs().max(1e-6))
                .min(height * 0.5 / slant.1.abs().max(1e-6));
            let front = width - back * slant.0.abs();
            let mut up = height - back * slant.1.abs();
            if let Some(share) = view.height {
                up = up.min(front * share);
            }
            camera.size = [front, up, back];
            camera.slant = Some(slant);
            camera.eye = [
                front / 2.0 + slant.0 * 1e6,
                up / 2.0 + slant.1 * 1e6,
                back / 2.0 - 1e6,
            ];
        } else {
            let flat = tip.1 < 0.05;
            camera.size[1] = view.height.unwrap_or_else(|| {
                // The height that fills the area.
                let across = turn.1.abs() + depth * turn.0.abs();
                let back = (depth * turn.1.abs() + turn.0.abs()) * tip.0.abs();
                ((across * height / width - back) / tip.1.max(0.05)).clamp(0.35, 1.5)
            });
            let [x, y, z] = camera.size;
            let radius = (x * x + y * y + z * z).sqrt() / 2.0;
            let far = if view.angle >= 0.5 && !flat {
                let distance = radius / (view.angle / 2.0).to_radians().tan() + radius;
                camera.distance = Some(distance);
                distance
            } else {
                1e6
            };
            camera.eye = [
                x / 2.0 + far * tip.1 * turn.0,
                y / 2.0 + far * tip.0,
                z / 2.0 - far * tip.1 * turn.1,
            ];
        }
        let corners = camera.corners().map(|corner| camera.flat(corner));
        let bounds = corners.iter().fold(
            (
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
            ),
            |bounds, (x, y)| {
                (
                    bounds.0.min(*x),
                    bounds.1.max(*x),
                    bounds.2.min(*y),
                    bounds.3.max(*y),
                )
            },
        );
        let (across, up) = (
            (bounds.1 - bounds.0).max(1e-9),
            (bounds.3 - bounds.2).max(1e-9),
        );
        let (mut x_scale, mut y_scale) = (width / across, height / up);
        // From right above, a contour fills the plot like any flat chart.
        if tip.1 >= 0.05 || view.right_angles {
            x_scale = x_scale.min(y_scale);
            y_scale = x_scale;
        }
        camera.scale = (x_scale, y_scale);
        camera.origin = (
            left + (width - across * x_scale) / 2.0 - bounds.0 * x_scale,
            top + (height - up * y_scale) / 2.0 + bounds.3 * y_scale,
        );
        camera
    }

    fn corners(&self) -> [Point; 8] {
        let [x, y, z] = self.size;
        std::array::from_fn(|index| {
            [
                if index & 1 == 0 { 0.0 } else { x },
                if index & 2 == 0 { 0.0 } else { y },
                if index & 4 == 0 { 0.0 } else { z },
            ]
        })
    }

    /// A point as the eye sees it, before it is scaled to the page.
    fn flat(&self, [x, y, z]: Point) -> (f64, f64) {
        if let Some((across, up)) = self.slant {
            return (x + z * across, y + z * up);
        }
        let middle = self.size.map(|length| length / 2.0);
        let (x, y, z) = (x - middle[0], y - middle[1], z - middle[2]);
        let across = x * self.turn.1 + z * self.turn.0;
        let back = z * self.turn.1 - x * self.turn.0;
        let up = y * self.tip.1 + back * self.tip.0;
        let away = back * self.tip.1 - y * self.tip.0;
        let nearer = self
            .distance
            .map_or(1.0, |distance| distance / (distance + away).max(1e-3));
        (across * nearer, up * nearer)
    }

    fn place(&self, point: Point) -> (f64, f64) {
        let (x, y) = self.flat(point);
        (
            self.origin.0 + x * self.scale.0,
            self.origin.1 - y * self.scale.1,
        )
    }

    /// Whether a face at `point` that looks towards `normal` shows its front.
    fn sees(&self, point: Point, normal: Point) -> bool {
        dot(minus(self.eye, point), normal) > 0.0
    }

    /// The nearer and the farther of the two sides of the box across `axis`.
    fn sides(&self, axis: usize) -> (f64, f64) {
        if self.eye[axis] > self.size[axis] / 2.0 {
            (self.size[axis], 0.0)
        } else {
            (0.0, self.size[axis])
        }
    }

    fn polygon(&self, points: &[Point]) -> String {
        outline(
            &points
                .iter()
                .map(|point| self.place(*point))
                .collect::<Vec<_>>(),
        )
    }

    fn line(&self, points: &[Point]) -> String {
        let mut d = String::new();
        for (index, point) in points.iter().enumerate() {
            let (x, y) = self.place(*point);
            let command = if index == 0 { "M" } else { " L" };
            d.push_str(&format!("{command} {} {}", number(x), number(y)));
        }
        d
    }
}

fn outline(points: &[(f64, f64)]) -> String {
    let mut d = String::new();
    for (index, (x, y)) in points.iter().enumerate() {
        let command = if index == 0 { "M" } else { " L" };
        d.push_str(&format!("{command} {} {}", number(*x), number(*y)));
    }
    d.push_str(" Z");
    d
}

/// Puts the farthest of the places along one axis first.
fn far_first(places: &mut [(usize, f64)], eye: f64) {
    places.sort_by(|a, b| (b.1 - eye).abs().total_cmp(&(a.1 - eye).abs()));
}

/// The colour of a face that looks towards `normal`: the front has the
/// series' own, the top and the sides are darker.
fn shaded(color: &str, normal: Point) -> String {
    let length = dot(normal, normal).sqrt().max(1e-12);
    let [x, y, z] = normal.map(|part| (part / length).powi(2));
    let side = if normal[0] < 0.0 { 0.92 } else { 0.72 };
    darker(color, x * side + y * 0.86 + z)
}

/// The colour in less light. Taking from its lightness instead would turn the
/// pale colours into bright ones.
pub(super) fn darker(color: &str, share: f64) -> String {
    let part = |from: usize| {
        let value = color.get(from..from + 2)?;
        let value = f64::from(u8::from_str_radix(value, 16).ok()?);
        Some((value * share.clamp(0.0, 1.0)).round() as u8)
    };
    match (part(1), part(3), part(5)) {
        (Some(red), Some(green), Some(blue)) => format!("#{red:02X}{green:02X}{blue:02X}"),
        _ => color.to_owned(),
    }
}

/// A thin line of the face's own colour closes the seams between faces.
fn face(id: String, d: String, color: &str, kind: &str) -> Node {
    path_node(
        id,
        d,
        Paint::solid(color),
        Stroke {
            paint: Paint::solid(color),
            width: 0.25,
            line_join: crate::ir::LineJoin::Round,
            ..Stroke::default()
        },
        kind,
    )
}

fn thin(color: &str, width: f64) -> Stroke {
    Stroke {
        paint: Paint::solid(color),
        width,
        miter_limit: 10.0,
        ..Stroke::default()
    }
}

/// A chart taken apart for drawing.
struct Plot<'a> {
    group: &'a ChartGroup,
    series: Vec<ChartSeries>,
    categories: usize,
    /// How many rows of series stand behind one another.
    rows: usize,
    scale: Scale,
    camera: Camera,
    horizontal: bool,
    categories_reversed: bool,
    series_reversed: bool,
    /// Lines, areas and surfaces have their first and last point at the ends
    /// of the axis.
    on_edges: bool,
}

impl Plot<'_> {
    /// How far along the category axis the middle of a category is, from 0
    /// to 1.
    fn category(&self, index: usize) -> f64 {
        let share = if self.on_edges {
            index as f64 / (self.categories - 1).max(1) as f64
        } else {
            (index as f64 + 0.5) / self.categories as f64
        };
        if self.categories_reversed {
            1.0 - share
        } else {
            share
        }
    }

    /// How far back the middle of a row is.
    fn row(&self, index: usize) -> f64 {
        let index = if self.series_reversed {
            self.rows - 1 - index
        } else {
            index
        };
        let depth = self.camera.size[2];
        if self.group.kind == ChartKind::Surface {
            index as f64 / (self.rows - 1).max(1) as f64 * depth
        } else {
            (index as f64 + 0.5) / self.rows as f64 * depth
        }
    }

    fn value(&self, value: f64) -> f64 {
        let range = (self.scale.maximum - self.scale.minimum).max(1e-12);
        let length = self.camera.size[usize::from(!self.horizontal)];
        ((value - self.scale.minimum) / range).clamp(0.0, 1.0) * length
    }

    fn length(&self) -> f64 {
        self.camera.size[usize::from(self.horizontal)]
    }

    /// The point `along` the categories, `up` the values and `back`.
    fn point(&self, along: f64, up: f64, back: f64) -> Point {
        if self.horizontal {
            [up, along, back]
        } else {
            [along, up, back]
        }
    }
}

fn values_of(chart: &ChartData, group: &ChartGroup) -> (Vec<ChartSeries>, usize) {
    let mut series = chart.series.clone();
    for (index, series) in series.iter_mut().enumerate() {
        if series.color.is_none() {
            series.color = Some(palette_color(&chart.palette, index));
        }
        if !series.labels.set {
            series.labels = group.labels;
        }
    }
    if group.vary_colors
        && let [only] = series.as_mut_slice()
    {
        for index in 0..only.values.len() {
            only.point_colors
                .entry(index)
                .or_insert_with(|| palette_color(&chart.palette, index));
        }
    }
    let categories = series
        .iter()
        .map(|series| series.values.len())
        .max()
        .unwrap_or(0);
    (series, categories)
}

/// Turns values into shares of their category, as `percentStacked` does.
fn to_shares(series: &mut [ChartSeries], categories: usize) {
    for index in 0..categories {
        for positive in [true, false] {
            let part = |value: f64| (value >= 0.0) == positive;
            let total = series
                .iter()
                .filter_map(|series| series.values.get(index).copied().flatten())
                .filter(|value| part(*value))
                .map(f64::abs)
                .sum::<f64>();
            for series in series.iter_mut() {
                if let Some(Some(value)) = series.values.get_mut(index)
                    && part(*value)
                    && total > 0.0
                {
                    *value /= total;
                }
            }
        }
    }
}

/// The lowest and highest value that a chart shows.
fn domain(series: &[ChartSeries], categories: usize, stacked: bool) -> (f64, f64) {
    let empty = (f64::INFINITY, f64::NEG_INFINITY);
    let wider = |(low, high): (f64, f64), value: f64| (low.min(value), high.max(value));
    if !stacked {
        return series
            .iter()
            .flat_map(|series| series.values.iter().flatten())
            .copied()
            .fold(empty, wider);
    }
    (0..categories)
        .flat_map(|index| {
            let (mut low, mut high) = (0.0, 0.0);
            for series in series {
                match series.values.get(index).copied().flatten() {
                    Some(value) if value < 0.0 => low += value,
                    Some(value) => high += value,
                    None => {}
                }
            }
            [low, high]
        })
        .fold(empty, wider)
}

/// The scale of a surface's values: each step of it is a band of one colour.
fn surface_scale(chart: &ChartData) -> Scale {
    let axis = chart
        .groups
        .first()
        .and_then(|group| find_axis(chart, group.axis_ids.get(1)));
    let categories = 0;
    let (low, high) = domain(&chart.series, categories, false);
    scale_with_depth(low, high, axis, SURFACE_AXIS, 16.0)
}

fn band_color(chart: &ChartData, band: usize) -> String {
    chart
        .groups
        .first()
        .and_then(|group| group.bands.get(&band).cloned())
        .unwrap_or_else(|| palette_color(&chart.palette, band))
}

/// The legend of a surface: the colour and the values of each band.
pub(super) fn band_labels(chart: &ChartData) -> Vec<(String, String)> {
    let scale = surface_scale(chart);
    let axis = chart
        .groups
        .first()
        .and_then(|group| find_axis(chart, group.axis_ids.get(1)));
    let format = axis.and_then(|axis| axis.format.as_deref());
    let ticks = scale.ticks();
    ticks
        .windows(2)
        .enumerate()
        .map(|(band, ends)| {
            (
                band_color(chart, band),
                format!(
                    "{}-{}",
                    tick_text(ends[0], scale.step, format),
                    tick_text(ends[1], scale.step, format)
                ),
            )
        })
        .collect()
}

/// Draws the chart inside `area` and returns the plot's rectangle.
pub(super) fn render(
    chart: &ChartData,
    area: [f64; 4],
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) -> [f64; 4] {
    let group = &chart.groups[0];
    let (mut series, categories) = values_of(chart, group);
    if categories == 0 || series.is_empty() {
        return area;
    }
    let surface = group.kind == ChartKind::Surface;
    let percent = group.grouping == BarGrouping::PercentStacked;
    let stacked = group.grouping != BarGrouping::Clustered && group.kind != ChartKind::Line;
    if group.kind == ChartKind::Line {
        if group.grouping != BarGrouping::Clustered {
            stack_lines(&mut series, group.grouping);
        }
    } else if percent {
        to_shares(&mut series, categories);
    }
    let rows = if surface || group.kind == ChartKind::Line || (!stacked && group.in_rows) {
        series.len()
    } else {
        1
    };
    let horizontal = group.kind == ChartKind::Bar && group.horizontal_bars;
    let category_axis = find_axis(chart, group.axis_ids.first());
    let value_axis = find_axis(chart, group.axis_ids.get(1));
    let series_axis = find_axis(chart, group.axis_ids.get(2));
    let format = value_axis
        .and_then(|axis| axis.format.as_deref())
        .or(percent.then_some("0%"));

    let [x, y, width, height] = area;
    let (mut low, mut high) = domain(&series, categories, stacked);
    if !matches!(group.kind, ChartKind::Line | ChartKind::Surface) {
        (low, high) = (low.min(0.0), high.max(0.0));
    }
    let scale = if surface {
        surface_scale(chart)
    } else if percent {
        percent_scale(low, high, value_axis)
    } else if horizontal {
        scale_with_depth(low, high, value_axis, width * 0.7, 30.0)
    } else {
        scale_with_depth(low, high, value_axis, height * 0.75, 16.0)
    };

    // The room for the names and the numbers around the box.
    let names = chart
        .series
        .iter()
        .map(|series| &series.categories)
        .find(|names| names.iter().any(Option::is_some));
    let title_space = |axis: Option<&ChartAxis>| {
        if title_of(axis).is_empty() {
            0.0
        } else {
            TITLE_FONT + 4.0
        }
    };
    let contour = !chart.view.right_angles && chart.view.tip().cos() < 0.05;
    let numbers = scale
        .ticks()
        .iter()
        .map(|value| axes::text_width(&tick_text(*value, scale.step, format), TICK_FONT))
        .fold(0.0, f64::max);
    let widest_name = names.map_or(0.0, |names| {
        names
            .iter()
            .flatten()
            .map(|name| axes::text_width(name, TICK_FONT))
            .fold(0.0, f64::max)
    });
    let names_rows = rows > 1 && series_axis.is_some_and(|axis| tick_labels_shown(Some(axis)));
    let rows_width = if names_rows {
        series
            .iter()
            .map(|series| axes::text_width(&series.name, TICK_FONT))
            .fold(0.0, f64::max)
            .min(width * 0.35)
            + 6.0
    } else {
        0.0
    };
    let mut left = x + 6.0;
    let mut right = x + width - 6.0 - rows_width - title_space(series_axis.filter(|_| names_rows));
    let mut bottom = y + height - 4.0;
    if horizontal {
        left += title_space(category_axis);
        if tick_labels_shown(category_axis) {
            left += widest_name.min(width * 0.4) + 4.0;
        }
        if tick_labels_shown(value_axis) {
            bottom -= TICK_FONT + 5.0;
        }
        bottom -= title_space(value_axis);
    } else {
        if !contour {
            left += title_space(value_axis);
            if tick_labels_shown(value_axis) {
                left += numbers + 4.0;
            }
        }
        bottom -= title_space(category_axis);
    }
    right = right.max(left + 12.0);
    let on_edges = match group.kind {
        ChartKind::Bar => false,
        ChartKind::Surface => true,
        kind => {
            value_axis
                .and_then(|axis| axis.on_edges)
                .unwrap_or(kind == ChartKind::Area)
                && categories > 1
        }
    };
    let mut labels = None;
    if !horizontal
        && tick_labels_shown(category_axis)
        && let Some(names) = names
    {
        let slot = (right - left) * 0.85 / categories as f64;
        let settled = CategoryLabels::along(chart, names, slot);
        bottom -= settled.height.min(height * 0.4);
        left = left.max(x + 2.0 + settled.reach - slot / 2.0);
        labels = Some(settled);
    }
    let top = y + 4.0;
    let inner = [
        left,
        top,
        (right - left).max(12.0),
        (bottom - top).max(12.0),
    ];
    let camera = Camera::fit(
        &chart.view,
        box_depth(group, &chart.view, rows, categories, series.len()),
        inner,
    );
    let reversed = |axis: Option<&ChartAxis>| axis.is_some_and(|axis| axis.reversed);
    let plot = Plot {
        group,
        series,
        categories,
        rows,
        scale,
        camera,
        horizontal,
        categories_reversed: reversed(category_axis),
        series_reversed: reversed(series_axis),
        on_edges,
    };

    walls(&plot, chart, value_axis, id_prefix, nodes);
    let mut data_labels = Vec::new();
    match group.kind {
        ChartKind::Bar => columns(&plot, id_prefix, nodes, &mut data_labels),
        ChartKind::Line => ribbons(&plot, id_prefix, nodes, &mut data_labels),
        ChartKind::Area => slabs(&plot, id_prefix, nodes, &mut data_labels),
        _ => surface_bands(chart, &plot, contour, id_prefix, nodes),
    }
    nodes.append(&mut data_labels);

    // The axes and their names go over the data, in front of the box.
    if !contour && tick_labels_shown(value_axis) {
        value_ticks(&plot, format, id_prefix, nodes);
    }
    let (near_x, _) = plot.camera.sides(0);
    let near_z = front_edge(&plot.camera);
    if let Some(names) = names
        && tick_labels_shown(category_axis)
    {
        let step = labels.as_ref().map_or_else(
            || {
                CategoryLabels::down_the_side(
                    plot.length() * plot.camera.scale.1 / categories as f64,
                )
                .step
            },
            |labels| labels.step,
        );
        let edge = leftmost_edge(&plot.camera);
        for (index, name) in names.iter().enumerate().take(categories).step_by(step) {
            let Some(name) = name.as_ref().filter(|name| !name.trim().is_empty()) else {
                continue;
            };
            let along = plot.category(index) * plot.length();
            let id = format!("{id_prefix}-category-{index}");
            if let Some(labels) = &labels {
                let (at_x, at_y) = plot.camera.place([along, 0.0, near_z]);
                labels.push(name, id, at_x, at_y, nodes);
            } else {
                let (at_x, at_y) = plot.camera.place([edge.0, along, edge.1]);
                nodes.push(text_node(
                    id,
                    at_x - 4.0,
                    at_y + TICK_FONT * 0.35,
                    name.clone(),
                    TICK_FONT,
                    TextAnchor::End,
                    "chart-category-label",
                ));
            }
        }
    }
    if names_rows {
        let limit = rows_width - 6.0;
        for (index, series) in plot.series.iter().enumerate().take(rows) {
            let (at_x, at_y) = plot.camera.place([near_x, 0.0, plot.row(index)]);
            let to_the_right = near_x > 0.0 || contour;
            let (at_x, anchor) = if contour {
                let edge = plot.camera.place([plot.camera.size[0], 0.0, 0.0]).0;
                (edge + 4.0, TextAnchor::Start)
            } else if to_the_right {
                (at_x + 4.0, TextAnchor::Start)
            } else {
                (at_x - 4.0, TextAnchor::End)
            };
            nodes.push(text_node(
                format!("{id_prefix}-series-{index}"),
                at_x,
                at_y + TICK_FONT * 0.6,
                super::legend_label(&series.name, limit),
                TICK_FONT,
                anchor,
                "chart-category-label",
            ));
        }
    }
    let across = |text: &str, id: &str, nodes: &mut Vec<Node>| {
        if !text.is_empty() {
            nodes.push(text_node(
                format!("{id_prefix}-{id}"),
                (left + right) / 2.0,
                y + height - 6.0,
                text.to_owned(),
                TITLE_FONT,
                TextAnchor::Middle,
                "chart-axis-title",
            ));
        }
    };
    let up = |text: &str, id: &str, nodes: &mut Vec<Node>| {
        if !text.is_empty() {
            push_vertical_title(
                nodes,
                format!("{id_prefix}-{id}"),
                x + 6.0 + TITLE_FONT * 0.8,
                (top + bottom) / 2.0,
                text,
                -90.0,
            );
        }
    };
    if horizontal {
        up(title_of(category_axis), "category-title", nodes);
        across(title_of(value_axis), "value-title", nodes);
    } else {
        across(title_of(category_axis), "category-title", nodes);
        if !contour {
            up(title_of(value_axis), "value-title", nodes);
        }
    }
    if names_rows && !title_of(series_axis).is_empty() {
        nodes.push(text_node(
            format!("{id_prefix}-series-title"),
            x + width - 4.0,
            y + height - 6.0,
            title_of(series_axis).to_owned(),
            TITLE_FONT,
            TextAnchor::End,
            "chart-axis-title",
        ));
    }
    inner
}

fn percent_scale(low: f64, high: f64, axis: Option<&ChartAxis>) -> Scale {
    Scale {
        minimum: axis
            .and_then(|axis| axis.minimum)
            .unwrap_or(if low < 0.0 { -1.0 } else { 0.0 }),
        maximum: axis
            .and_then(|axis| axis.maximum)
            .unwrap_or(if high > 0.0 { 1.0 } else { 0.0 }),
        step: if low < 0.0 && high > 0.0 { 0.2 } else { 0.1 },
    }
}

/// How deep the box is for its width: a column is as deep as it is wide.
fn box_depth(
    group: &ChartGroup,
    view: &ChartView,
    rows: usize,
    categories: usize,
    series: usize,
) -> f64 {
    let category = 1.0 / categories as f64;
    let depth = match group.kind {
        ChartKind::Surface => {
            let share = (rows - 1).max(1) as f64 / (categories - 1).max(1) as f64;
            return (share * view.depth).clamp(0.4, 1.5);
        }
        ChartKind::Bar => {
            let side_by_side = if rows > 1 || group.grouping != BarGrouping::Clustered {
                1
            } else {
                series
            };
            category / (side_by_side as f64 + group.gap_width) * (1.0 + group.gap_depth)
        }
        _ => category * (1.0 + group.gap_depth) / 2.5,
    };
    // A horizontal bar is measured against the height, about half the width.
    let depth = if group.horizontal_bars {
        depth * 0.6
    } else {
        depth
    };
    (depth * rows as f64 * view.depth).clamp(0.03, 2.0)
}

/// The vertical edge of the box that is farthest left on the page.
fn leftmost_edge(camera: &Camera) -> (f64, f64) {
    let [width, _, depth] = camera.size;
    [(0.0, 0.0), (0.0, depth), (width, 0.0), (width, depth)]
        .into_iter()
        .min_by(|a, b| {
            let at = |edge: &(f64, f64)| camera.place([edge.0, 0.0, edge.1]).0;
            at(a).total_cmp(&at(b))
        })
        .unwrap_or((0.0, 0.0))
}

/// How far back the bottom edge is that is lowest on the page.
fn front_edge(camera: &Camera) -> f64 {
    let middle = camera.size[0] / 2.0;
    let front = camera.place([middle, 0.0, 0.0]).1;
    let back = camera.place([middle, 0.0, camera.size[2]]).1;
    if back > front + 1e-6 {
        camera.size[2]
    } else {
        0.0
    }
}

/// The gridlines on the walls behind the data, and the edge of the floor.
fn walls(
    plot: &Plot,
    chart: &ChartData,
    axis: Option<&ChartAxis>,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    let look = chart.look.as_deref();
    let axis_look = axis.and_then(|axis| look?.axes.get(&axis.id));
    let camera = &plot.camera;
    let [width, height, depth] = camera.size;
    let (_, far_x) = camera.sides(0);
    let (_, far_y) = camera.sides(1);
    let (near_z, far_z) = camera.sides(2);
    let near_x = width - far_x;
    if let Some(look) = look {
        let [floor, side, back] = &look.walls;
        for (shape, name, corners) in [
            (
                floor,
                "floor",
                [
                    [0.0, 0.0, 0.0],
                    [width, 0.0, 0.0],
                    [width, 0.0, depth],
                    [0.0, 0.0, depth],
                ],
            ),
            (
                side,
                "side-wall",
                [
                    [far_x, 0.0, 0.0],
                    [far_x, height, 0.0],
                    [far_x, height, depth],
                    [far_x, 0.0, depth],
                ],
            ),
            (
                back,
                "back-wall",
                [
                    [0.0, 0.0, far_z],
                    [width, 0.0, far_z],
                    [width, height, far_z],
                    [0.0, height, far_z],
                ],
            ),
        ] {
            let fill = shape.fill.clone().unwrap_or_default();
            let line = shape.line.clone().unwrap_or_default();
            if fill != Paint::None || line.paint != Paint::None {
                nodes.push(path_node(
                    format!("{id_prefix}-{name}"),
                    camera.polygon(&corners),
                    fill,
                    line,
                    "chart-wall",
                ));
            }
        }
    }
    if axis.is_some_and(|axis| axis.gridlines) {
        let d = plot
            .scale
            .ticks()
            .iter()
            .map(|value| {
                let at = plot.value(*value);
                if plot.horizontal {
                    camera.line(&[[at, far_y, near_z], [at, far_y, far_z], [at, height, far_z]])
                } else {
                    camera.line(&[[far_x, at, near_z], [far_x, at, far_z], [near_x, at, far_z]])
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        nodes.push(path_node(
            format!("{id_prefix}-gridlines"),
            d,
            Paint::None,
            axis_look
                .and_then(|look| look.grid.clone())
                .unwrap_or_else(|| thin(axes::GRID_COLOR, 0.5)),
            "chart-gridline",
        ));
    }
    let edge = leftmost_edge(camera);
    if axis.is_some_and(|axis| axis.deleted) {
        return;
    }
    nodes.push(path_node(
        format!("{id_prefix}-axes"),
        format!(
            "{} {}",
            camera.polygon(&[
                [0.0, 0.0, 0.0],
                [width, 0.0, 0.0],
                [width, 0.0, depth],
                [0.0, 0.0, depth],
            ]),
            camera.line(&[[edge.0, 0.0, edge.1], [edge.0, height, edge.1]]),
        ),
        Paint::None,
        axis_look.map_or_else(|| thin(axes::AXIS_COLOR, 0.5), |look| look.line.clone()),
        "chart-axis",
    ));
}

fn value_ticks(plot: &Plot, format: Option<&str>, id_prefix: &str, nodes: &mut Vec<Node>) {
    let edge = leftmost_edge(&plot.camera);
    let front = front_edge(&plot.camera);
    for (index, value) in plot.scale.ticks().iter().enumerate() {
        let at = plot.value(*value);
        let (label_x, label_y, anchor) = if plot.horizontal {
            let (x, y) = plot.camera.place([at, 0.0, front]);
            (x, y + TICK_FONT + 3.0, TextAnchor::Middle)
        } else {
            let (x, y) = plot.camera.place([edge.0, at, edge.1]);
            (x - 4.0, y + TICK_FONT * 0.35, TextAnchor::End)
        };
        nodes.push(text_node(
            format!("{id_prefix}-value-tick-{index}"),
            label_x,
            label_y,
            tick_text(*value, plot.scale.step, format),
            TICK_FONT,
            anchor,
            "chart-value-label",
        ));
    }
}

/// One column: where it is along the categories, up the values and back.
struct Column {
    along: (f64, f64),
    up: (f64, f64),
    back: (f64, f64),
    /// How wide it is at its lower and its upper end, for a cone or pyramid.
    taper: (f64, f64),
    shape: BarShape,
}

fn columns(plot: &Plot, id_prefix: &str, nodes: &mut Vec<Node>, labels: &mut Vec<Node>) {
    let group = plot.group;
    let stacked = group.grouping != BarGrouping::Clustered;
    let side_by_side = if stacked || plot.rows > 1 {
        1
    } else {
        plot.series.len()
    };
    let slot = plot.length() / plot.categories as f64;
    let thickness = slot / (side_by_side as f64 + group.gap_width);
    let row = plot.camera.size[2] / plot.rows as f64;
    let deep = row / (1.0 + group.gap_depth);
    let zero = plot.value(0.0_f64.clamp(plot.scale.minimum, plot.scale.maximum));

    // Where each column stands, with its stack below it.
    let mut standing = Vec::new();
    for category in 0..plot.categories {
        let middle = plot.category(category) * plot.length();
        let total = |positive: bool| {
            plot.series
                .iter()
                .filter_map(|series| series.values.get(category).copied().flatten())
                .filter(|value| (*value >= 0.0) == positive)
                .sum::<f64>()
        };
        let mut below = [0.0, 0.0];
        for (index, series) in plot.series.iter().enumerate() {
            let Some(value) = series.values.get(category).copied().flatten() else {
                continue;
            };
            let sign = usize::from(value < 0.0);
            let (base, end) = if stacked {
                let base = below[sign];
                below[sign] += value;
                (base, below[sign])
            } else {
                (0.0, value)
            };
            let along = if side_by_side > 1 {
                let place = if plot.categories_reversed {
                    side_by_side - 1 - index
                } else {
                    index
                };
                middle + (place as f64 - side_by_side as f64 / 2.0) * thickness
            } else {
                middle - thickness / 2.0
            };
            let back = plot.row(if plot.rows > 1 { index } else { 0 }) - deep / 2.0;
            let shape = series.shape.unwrap_or(group.shape);
            let taper = |value: f64, tip: f64| {
                if matches!(shape, BarShape::Box | BarShape::Cylinder) || tip.abs() < 1e-12 {
                    1.0
                } else {
                    (1.0 - value / tip).clamp(0.0, 1.0)
                }
            };
            let tip = if stacked { total(value >= 0.0) } else { value };
            let (low, high) = (base.min(end), base.max(end));
            standing.push((
                index,
                category,
                Column {
                    along: (along, along + thickness),
                    up: (plot.value(low), plot.value(high)),
                    back: (back, back + deep),
                    taper: (taper(low, tip), taper(high, tip)),
                    shape,
                },
            ));
            if let Some(text) = label_text(&series.labels, series, category, value, None) {
                let at = if stacked {
                    (plot.value(low) + plot.value(high)) / 2.0
                } else {
                    plot.value(end)
                };
                let (x, y) =
                    plot.camera
                        .place(plot.point(along + thickness / 2.0, at, back + deep / 2.0));
                let (x, y, anchor) = match (plot.horizontal, stacked) {
                    (true, false) if at >= zero => (x + 5.0, y + 2.5, TextAnchor::Start),
                    (true, false) => (x - 5.0, y + 2.5, TextAnchor::End),
                    (false, false) if at >= zero => (x, y - 3.5, TextAnchor::Middle),
                    (false, false) => (x, y + 9.0, TextAnchor::Middle),
                    _ => (x, y + 2.5, TextAnchor::Middle),
                };
                labels.push(text_node(
                    format!("{id_prefix}-label-{index}-{category}"),
                    x,
                    y,
                    text,
                    TICK_FONT,
                    anchor,
                    "chart-data-label",
                ));
            }
        }
    }
    let eye = plot.camera.eye;
    let (along, up) = if plot.horizontal { (1, 0) } else { (0, 1) };
    let away = |range: (f64, f64), axis: usize| ((range.0 + range.1) / 2.0 - eye[axis]).abs();
    standing.sort_by(|(_, _, a), (_, _, b)| {
        away(b.back, 2)
            .total_cmp(&away(a.back, 2))
            .then(away(b.along, along).total_cmp(&away(a.along, along)))
            .then(away(b.up, up).total_cmp(&away(a.up, up)))
    });
    for (index, category, column) in standing {
        let series = &plot.series[index];
        let color = series
            .point_colors
            .get(&category)
            .cloned()
            .or_else(|| series.color.clone())
            .unwrap_or_default();
        let id = format!("{id_prefix}-bar-{index}-{category}");
        if matches!(column.shape, BarShape::Box | BarShape::Pyramid) {
            block(plot, &column, &color, &id, nodes);
        } else {
            round(plot, &column, &color, &id, nodes);
        }
    }
}

/// A box, or a pyramid cut where its taper says.
fn block(plot: &Plot, column: &Column, color: &str, id: &str, nodes: &mut Vec<Node>) {
    let corners = |up: f64, taper: f64| {
        let ends = |(low, high): (f64, f64)| {
            let (middle, half) = ((low + high) / 2.0, (high - low) / 2.0 * taper);
            (middle - half, middle + half)
        };
        let (along, back) = (ends(column.along), ends(column.back));
        [
            plot.point(along.0, up, back.0),
            plot.point(along.1, up, back.0),
            plot.point(along.1, up, back.1),
            plot.point(along.0, up, back.1),
        ]
    };
    let low = corners(column.up.0, column.taper.0);
    let high = corners(column.up.1, column.taper.1);
    let middle = {
        let mut sum = [0.0; 3];
        for point in low.iter().chain(&high) {
            for (sum, part) in sum.iter_mut().zip(point) {
                *sum += part / 8.0;
            }
        }
        sum
    };
    // The front goes last and has the name that a flat bar has.
    let faces = [
        ("-end", low),
        ("-top", high),
        ("-back", [low[2], low[3], high[3], high[2]]),
        ("-left", [low[3], low[0], high[0], high[3]]),
        ("-side", [low[1], low[2], high[2], high[1]]),
        ("", [low[0], low[1], high[1], high[0]]),
    ];
    for (name, corners) in faces {
        let mut normal = cross(minus(corners[2], corners[0]), minus(corners[3], corners[1]));
        if dot(normal, minus(corners[0], middle)) < 0.0 {
            normal = normal.map(|part| -part);
        }
        if dot(normal, normal) < 1e-18 || !plot.camera.sees(corners[0], normal) {
            // A column of no height still has the front it is known by.
            if !name.is_empty() {
                continue;
            }
        }
        nodes.push(face(
            format!("{id}{name}"),
            plot.camera.polygon(&corners),
            &shaded(color, normal),
            if name.is_empty() {
                "chart-bar"
            } else {
                "chart-bar-side"
            },
        ));
    }
}

/// A cylinder or a cone: its outline, and the end that can be seen.
fn round(plot: &Plot, column: &Column, color: &str, id: &str, nodes: &mut Vec<Node>) {
    const STEPS: usize = 32;
    let ring = |up: f64, taper: f64| -> Vec<(f64, f64)> {
        let middle = |(low, high): (f64, f64)| (low + high) / 2.0;
        let half = |(low, high): (f64, f64)| (high - low) / 2.0 * taper;
        (0..STEPS)
            .map(|step| {
                let (sin, cos) = (step as f64 / STEPS as f64 * std::f64::consts::TAU).sin_cos();
                plot.camera.place(plot.point(
                    middle(column.along) + half(column.along) * cos,
                    up,
                    middle(column.back) + half(column.back) * sin,
                ))
            })
            .collect()
    };
    let low = ring(column.up.0, column.taper.0);
    let high = ring(column.up.1, column.taper.1);
    let body = hull(low.iter().chain(&high).copied().collect());
    let across = |place: fn(&(f64, f64)) -> f64| {
        body.iter()
            .map(place)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), value| {
                (low.min(value), high.max(value))
            })
    };
    // The light goes round it from left to right, or from the top down.
    let (start, end) = if plot.horizontal {
        let (top, bottom) = across(|point| point.1);
        ((0.0, top), (0.0, bottom))
    } else {
        let (left, right) = across(|point| point.0);
        ((left, 0.0), (right, 0.0))
    };
    let stop = |offset: f64, share: f64| GradientStop {
        offset,
        color: darker(color, share),
        opacity: 1.0,
    };
    nodes.push(path_node(
        id.to_owned(),
        outline(&body),
        Paint::LinearGradient(Box::new(LinearGradient {
            x1: start.0,
            y1: start.1,
            x2: end.0,
            y2: end.1,
            stops: vec![stop(0.0, 0.85), stop(0.35, 1.0), stop(1.0, 0.65)],
        })),
        Stroke::default(),
        "chart-bar",
    ));
    let axis = usize::from(!plot.horizontal);
    let (end, up, taper, sign) = if plot.camera.eye[axis] > column.up.1 {
        (high, column.up.1, column.taper.1, 1.0)
    } else {
        (low, column.up.0, column.taper.0, -1.0)
    };
    let normal = plot.point(0.0, sign, 0.0);
    if taper > 0.01 && plot.camera.sees(plot.point(0.0, up, 0.0), normal) {
        nodes.push(face(
            format!("{id}-top"),
            outline(&end),
            &shaded(color, normal),
            "chart-bar-side",
        ));
    }
}

/// The smallest convex outline around the points.
fn hull(mut points: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    points.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let half = |points: &mut dyn Iterator<Item = (f64, f64)>| {
        let mut line = Vec::<(f64, f64)>::new();
        for point in points {
            while let [.., a, b] = line.as_slice()
                && (b.0 - a.0) * (point.1 - a.1) - (b.1 - a.1) * (point.0 - a.0) <= 0.0
            {
                line.pop();
            }
            line.push(point);
        }
        line.pop();
        line
    };
    let mut outline = half(&mut points.iter().copied());
    outline.extend(half(&mut points.iter().rev().copied()));
    outline
}

/// The rows of a chart, the farthest first.
fn rows_back_to_front(plot: &Plot) -> Vec<usize> {
    let mut rows = (0..plot.rows)
        .map(|row| (row, plot.row(row)))
        .collect::<Vec<_>>();
    far_first(&mut rows, plot.camera.eye[2]);
    rows.into_iter().map(|(row, _)| row).collect()
}

fn ribbons(plot: &Plot, id_prefix: &str, nodes: &mut Vec<Node>, labels: &mut Vec<Node>) {
    let half = plot.camera.size[2] / plot.rows as f64 / (1.0 + plot.group.gap_depth) / 2.0;
    for row in rows_back_to_front(plot) {
        let series = &plot.series[row];
        let color = series.color.clone().unwrap_or_default();
        let back = plot.row(row);
        let points = (0..plot.categories)
            .map(|index| {
                let value = series.values.get(index).copied().flatten()?;
                Some((plot.category(index) * plot.length(), plot.value(value)))
            })
            .collect::<Vec<_>>();
        let mut parts = points
            .windows(2)
            .enumerate()
            .filter_map(|(index, ends)| Some((index, (ends[0]?.0 + ends[1]?.0) / 2.0)))
            .collect::<Vec<_>>();
        far_first(&mut parts, plot.camera.eye[0]);
        for (index, _) in parts {
            let (Some(a), Some(b)) = (points[index], points[index + 1]) else {
                continue;
            };
            let corners = [
                [a.0, a.1, back - half],
                [b.0, b.1, back - half],
                [b.0, b.1, back + half],
                [a.0, a.1, back + half],
            ];
            let normal = upwards(corners);
            nodes.push(face(
                format!("{id_prefix}-line-{row}-{index}"),
                plot.camera.polygon(&corners),
                &shaded(&color, normal),
                "chart-line",
            ));
        }
        point_labels(plot, row, &points, back - half, id_prefix, labels);
    }
}

fn upwards(corners: [Point; 4]) -> Point {
    let normal = cross(minus(corners[2], corners[0]), minus(corners[3], corners[1]));
    if normal[1] < 0.0 {
        normal.map(|part| -part)
    } else {
        normal
    }
}

fn point_labels(
    plot: &Plot,
    index: usize,
    points: &[Option<(f64, f64)>],
    back: f64,
    id_prefix: &str,
    labels: &mut Vec<Node>,
) {
    let series = &plot.series[index];
    for (category, point) in points.iter().enumerate() {
        let (Some((along, up)), Some(Some(value))) = (point, series.values.get(category)) else {
            continue;
        };
        if let Some(text) = label_text(&series.labels, series, category, *value, None) {
            let (x, y) = plot.camera.place([*along, *up, back]);
            labels.push(text_node(
                format!("{id_prefix}-label-{index}-{category}"),
                x,
                y - 3.0,
                text,
                TICK_FONT,
                TextAnchor::Middle,
                "chart-data-label",
            ));
        }
    }
}

/// The areas of a 3-D area chart, each a slab as deep as its row.
fn slabs(plot: &Plot, id_prefix: &str, nodes: &mut Vec<Node>, labels: &mut Vec<Node>) {
    let half = plot.camera.size[2] / plot.rows as f64 / (1.0 + plot.group.gap_depth) / 2.0;
    let order = if plot.rows > 1 {
        rows_back_to_front(plot)
    } else {
        (0..plot.series.len()).collect()
    };
    let mut below = vec![0.0; plot.categories];
    for index in order {
        let series = &plot.series[index];
        let color = series.color.clone().unwrap_or_default();
        let back = plot.row(if plot.rows > 1 { index } else { 0 });
        let value = |category: usize| series.values.get(category).copied().flatten();
        let mut top = Vec::with_capacity(plot.categories);
        let mut bottom = Vec::with_capacity(plot.categories);
        for (category, below) in below.iter_mut().enumerate() {
            let base = if plot.rows > 1 { 0.0 } else { *below };
            let end = base + value(category).unwrap_or(0.0);
            *below = end;
            let along = plot.category(category) * plot.length();
            top.push((along, plot.value(end)));
            bottom.push((along, plot.value(base)));
        }
        if plot.categories_reversed {
            top.reverse();
            bottom.reverse();
        }
        let id = format!("{id_prefix}-area-{index}");
        let (near, far) = if plot.camera.eye[2] < back {
            (back - half, back + half)
        } else {
            (back + half, back - half)
        };
        let mut parts = top
            .windows(2)
            .enumerate()
            .map(|(part, ends)| (part, (ends[0].0 + ends[1].0) / 2.0))
            .collect::<Vec<_>>();
        far_first(&mut parts, plot.camera.eye[0]);
        for (part, _) in parts {
            let (a, b) = (top[part], top[part + 1]);
            let corners = [
                [a.0, a.1, near],
                [b.0, b.1, near],
                [b.0, b.1, far],
                [a.0, a.1, far],
            ];
            let normal = upwards(corners);
            if plot.camera.sees(corners[0], normal) {
                nodes.push(face(
                    format!("{id}-top-{part}"),
                    plot.camera.polygon(&corners),
                    &shaded(&color, normal),
                    "chart-area-side",
                ));
            }
        }
        for (name, place, normal) in [
            ("left", 0, [-1.0, 0.0, 0.0]),
            ("right", top.len() - 1, [1.0, 0.0, 0.0]),
        ] {
            let (high, low) = (top[place], bottom[place]);
            let corners = [
                [low.0, low.1, near],
                [high.0, high.1, near],
                [high.0, high.1, far],
                [low.0, low.1, far],
            ];
            if (high.1 - low.1).abs() > 1e-9 && plot.camera.sees(corners[0], normal) {
                nodes.push(face(
                    format!("{id}-{name}"),
                    plot.camera.polygon(&corners),
                    &shaded(&color, normal),
                    "chart-area-side",
                ));
            }
        }
        let front = top
            .iter()
            .chain(bottom.iter().rev())
            .map(|(along, up)| [*along, *up, near])
            .collect::<Vec<_>>();
        nodes.push(face(id, plot.camera.polygon(&front), &color, "chart-area"));
        let points = (0..plot.categories)
            .map(|category| {
                let place = if plot.categories_reversed {
                    plot.categories - 1 - category
                } else {
                    category
                };
                value(category).map(|_| top[place])
            })
            .collect::<Vec<_>>();
        point_labels(plot, index, &points, near, id_prefix, labels);
    }
}

/// A corner of a surface with its value.
type Height = (Point, f64);

fn between(a: Height, b: Height, value: f64) -> Height {
    let share = (value - a.1) / (b.1 - a.1);
    let point = std::array::from_fn(|axis| a.0[axis] + (b.0[axis] - a.0[axis]) * share);
    (point, value)
}

/// The part of a polygon whose values are at least (`above`) or at most
/// `limit`.
fn cut(polygon: &[Height], limit: f64, above: bool) -> Vec<Height> {
    let inside = |value: f64| {
        if above {
            value >= limit
        } else {
            value <= limit
        }
    };
    let mut kept = Vec::with_capacity(polygon.len() + 1);
    for (index, current) in polygon.iter().enumerate() {
        let previous = polygon[(index + polygon.len() - 1) % polygon.len()];
        if inside(previous.1) != inside(current.1) {
            kept.push(between(previous, *current, limit));
        }
        if inside(current.1) {
            kept.push(*current);
        }
    }
    kept
}

fn surface_bands(
    chart: &ChartData,
    plot: &Plot,
    contour: bool,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    if plot.rows < 2 || plot.categories < 2 {
        return;
    }
    let ticks = plot.scale.ticks();
    let bands = ticks.len().saturating_sub(1);
    if bands == 0 {
        return;
    }
    let cells = (plot.rows - 1) * (plot.categories - 1);
    let step = (1..)
        .find(|step| cells / (step * step) <= MAX_SURFACE_CELLS)
        .unwrap_or(1);
    let every = |count: usize| {
        let mut taken = (0..count).step_by(step).collect::<Vec<_>>();
        if taken.last() != Some(&(count - 1)) {
            taken.push(count - 1);
        }
        taken
    };
    let corner = |row: usize, category: usize| -> Height {
        let value = plot.series[row]
            .values
            .get(category)
            .copied()
            .flatten()
            .unwrap_or(0.0)
            .clamp(plot.scale.minimum, plot.scale.maximum);
        (
            [
                plot.category(category) * plot.length(),
                plot.value(value),
                plot.row(row),
            ],
            value,
        )
    };
    let band_of = |value: f64| {
        ticks[1..bands]
            .iter()
            .take_while(|tick| value >= **tick)
            .count()
    };
    let rows = every(plot.rows);
    let columns = every(plot.categories);
    if plot.group.wireframe && !contour {
        // The lines of the net, each in the colour of the band it is in.
        let mut lines = BTreeMap::<usize, Vec<String>>::new();
        let mut line = |a: Height, b: Height| {
            let mut stops = ticks
                .iter()
                .copied()
                .filter(|tick| *tick > a.1.min(b.1) && *tick < a.1.max(b.1))
                .map(|tick| between(a, b, tick))
                .collect::<Vec<_>>();
            if a.1 > b.1 {
                stops.reverse();
            }
            stops.insert(0, a);
            stops.push(b);
            for ends in stops.windows(2) {
                lines
                    .entry(band_of((ends[0].1 + ends[1].1) / 2.0))
                    .or_default()
                    .push(plot.camera.line(&[ends[0].0, ends[1].0]));
            }
        };
        for (at, row) in rows.iter().enumerate() {
            for (place, column) in columns.iter().enumerate() {
                if let Some(next) = columns.get(place + 1) {
                    line(corner(*row, *column), corner(*row, *next));
                }
                if let Some(next) = rows.get(at + 1) {
                    line(corner(*row, *column), corner(*next, *column));
                }
            }
        }
        for (band, parts) in lines {
            nodes.push(path_node(
                format!("{id_prefix}-surface-{band}"),
                parts.join(" "),
                Paint::None,
                thin(&band_color(chart, band), 0.75),
                "chart-surface",
            ));
        }
        return;
    }
    let mut cells = Vec::with_capacity((rows.len() - 1) * (columns.len() - 1));
    for row in rows.windows(2) {
        for column in columns.windows(2) {
            cells.push([
                corner(row[0], column[0]),
                corner(row[0], column[1]),
                corner(row[1], column[1]),
                corner(row[1], column[0]),
            ]);
        }
    }
    let eye = plot.camera.eye;
    let away = |cell: &[Height; 4], axis: usize| {
        ((cell[0].0[axis] + cell[2].0[axis]) / 2.0 - eye[axis]).abs()
    };
    cells.sort_by(|a, b| {
        away(b, 2)
            .total_cmp(&away(a, 2))
            .then(away(b, 0).total_cmp(&away(a, 0)))
    });
    // Seen from above every band is one path; otherwise a cell has its own,
    // for its shade and for what it covers.
    let mut whole = BTreeMap::<usize, Vec<String>>::new();
    for (index, cell) in cells.iter().enumerate() {
        let mut middle = ([0.0; 3], 0.0);
        for (point, value) in cell {
            for (sum, part) in middle.0.iter_mut().zip(point) {
                *sum += part / 4.0;
            }
            middle.1 += value / 4.0;
        }
        let mut parts = BTreeMap::<usize, Vec<String>>::new();
        for side in 0..4 {
            let triangle = [cell[side], cell[(side + 1) % 4], middle];
            let values = triangle.map(|(_, value)| value);
            let low = values.iter().copied().fold(f64::INFINITY, f64::min);
            let high = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            for band in band_of(low)..=band_of(high) {
                let mut part = cut(&triangle, ticks[band], true);
                part = cut(&part, ticks[band + 1], false);
                if part.len() > 2 {
                    let points = part.iter().map(|(point, _)| *point).collect::<Vec<_>>();
                    parts
                        .entry(band)
                        .or_default()
                        .push(plot.camera.polygon(&points));
                }
            }
        }
        if contour {
            for (band, mut parts) in parts {
                whole.entry(band).or_default().append(&mut parts);
            }
            continue;
        }
        let normal = upwards(cell.map(|(point, _)| point));
        // The slope that looks to the left or to the front is the lit one.
        let length = dot(normal, normal).sqrt().max(1e-12);
        let light = dot(normal, [-0.45, 0.75, -0.48]) / length;
        for (band, parts) in parts {
            nodes.push(face(
                format!("{id_prefix}-surface-{band}-{index}"),
                parts.join(" "),
                &darker(&band_color(chart, band), 0.62 + 0.38 * light.max(0.0)),
                "chart-surface",
            ));
        }
    }
    for (band, parts) in whole {
        let color = band_color(chart, band);
        let id = format!("{id_prefix}-surface-{band}");
        nodes.push(face(id, parts.join(" "), &color, "chart-surface"));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::super::{parse_chart, render_chart};
    use super::*;

    const AXES: &str = r#"<c:catAx><c:axId val="1"/><c:axPos val="b"/><c:delete val="0"/></c:catAx><c:valAx><c:axId val="2"/><c:axPos val="l"/><c:delete val="0"/><c:majorGridlines/></c:valAx><c:serAx><c:axId val="3"/><c:axPos val="b"/><c:delete val="0"/></c:serAx>"#;
    const AXIS_IDS: &str = r#"<c:axId val="1"/><c:axId val="2"/><c:axId val="3"/>"#;

    fn series(name: &str, values: &[f64]) -> String {
        let points = |values: Vec<String>| {
            values
                .iter()
                .enumerate()
                .map(|(index, value)| format!(r#"<c:pt idx="{index}"><c:v>{value}</c:v></c:pt>"#))
                .collect::<String>()
        };
        format!(
            r#"<c:ser><c:tx><c:strRef><c:strCache>{}</c:strCache></c:strRef></c:tx><c:cat><c:strRef><c:strCache>{}</c:strCache></c:strRef></c:cat><c:val><c:numRef><c:numCache>{}</c:numCache></c:numRef></c:val></c:ser>"#,
            points(vec![name.into()]),
            points(
                (1..=values.len())
                    .map(|index| format!("{index}月"))
                    .collect()
            ),
            points(values.iter().map(f64::to_string).collect()),
        )
    }

    /// Draws a chart that is tipped and turned by so many degrees.
    fn draw(plot: &str, tip: i32, turn: i32, right_angles: u8) -> Vec<Node> {
        let xml = format!(
            r#"<c:chartSpace xmlns:c="c" xmlns:a="a"><c:chart><c:view3D><c:rotX val="{tip}"/><c:rotY val="{turn}"/><c:rAngAx val="{right_angles}"/><c:perspective val="30"/></c:view3D><c:plotArea>{plot}</c:plotArea><c:legend><c:legendPos val="r"/></c:legend></c:chart></c:chartSpace>"#
        );
        let chart = parse_chart(xml.as_bytes(), &HashMap::new(), 100_000).unwrap();
        assert_eq!(chart.warning(), None);
        render_chart(&chart, 0.0, 0.0, 400.0, 250.0, "c")
    }

    fn place(nodes: &[Node], name: &str) -> Option<usize> {
        nodes.iter().position(|node| match node {
            Node::Path { id, .. } | Node::Text { id, .. } => id == name,
            _ => false,
        })
    }

    fn path<'a>(nodes: &'a [Node], name: &str) -> (&'a str, &'a Paint, &'a Stroke) {
        match place(nodes, name).map(|index| &nodes[index]) {
            Some(Node::Path {
                d, fill, stroke, ..
            }) => (d, fill, stroke),
            _ => panic!("no path {name}"),
        }
    }

    fn corners(nodes: &[Node], name: &str) -> Vec<(f64, f64)> {
        let numbers = path(nodes, name)
            .0
            .split(' ')
            .filter_map(|part| part.parse::<f64>().ok())
            .collect::<Vec<_>>();
        numbers
            .chunks_exact(2)
            .map(|pair| (pair[0], pair[1]))
            .collect()
    }

    fn middle(points: &[(f64, f64)]) -> (f64, f64) {
        let count = points.len() as f64;
        (
            points.iter().map(|point| point.0).sum::<f64>() / count,
            points.iter().map(|point| point.1).sum::<f64>() / count,
        )
    }

    fn texts(nodes: &[Node]) -> Vec<&str> {
        nodes
            .iter()
            .filter_map(|node| match node {
                Node::Text { runs, .. } => Some(runs[0].text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn columns(grouping: &str, more: &str) -> String {
        format!(
            r#"<c:bar3DChart><c:barDir val="col"/><c:grouping val="{grouping}"/>{}{}{more}{AXIS_IDS}</c:bar3DChart>{AXES}"#,
            series("東京", &[30.0, 60.0]),
            series("大阪", &[20.0, 40.0]),
        )
    }

    #[test]
    fn columns_have_a_top_and_a_side() {
        let nodes = draw(&columns("clustered", ""), 15, 20, 1);
        let front = corners(&nodes, "c-bar-0-1");
        let (across, down) = middle(&front);
        // The view is turned, so that the right side shows, and tipped.
        assert!(middle(&corners(&nodes, "c-bar-0-1-side")).0 > across);
        assert!(middle(&corners(&nodes, "c-bar-0-1-top")).1 < down);
        assert_ne!(
            path(&nodes, "c-bar-0-1").1,
            path(&nodes, "c-bar-0-1-side").1
        );
        // With right-angled axes the front stays a rectangle.
        assert_eq!((front[0].1, front[1].0), (front[1].1, front[2].0));
        // The axis ends at the highest value, with no headroom.
        assert!(texts(&nodes).contains(&"60") && !texts(&nodes).contains(&"70"));

        // Turned the other way, the left side shows instead.
        let nodes = draw(&columns("clustered", ""), 15, 340, 1);
        assert!(place(&nodes, "c-bar-0-1-left").is_some());
        assert!(place(&nodes, "c-bar-0-1-side").is_none());

        // A cylinder is shaded across; a cone ends in a point.
        let nodes = draw(
            &columns("clustered", r#"<c:shape val="cylinder"/>"#),
            15,
            20,
            1,
        );
        assert!(matches!(
            path(&nodes, "c-bar-0-1").1,
            Paint::LinearGradient(_)
        ));
        assert!(place(&nodes, "c-bar-0-1-top").is_some());
        let nodes = draw(&columns("clustered", r#"<c:shape val="cone"/>"#), 15, 20, 1);
        assert!(place(&nodes, "c-bar-0-1-top").is_none());
    }

    #[test]
    fn series_of_a_standard_chart_stand_behind_one_another() {
        let nodes = draw(&columns("standard", ""), 15, 20, 0);
        // The first is in front: drawn last, and lower on the page.
        assert!(place(&nodes, "c-bar-1-0") < place(&nodes, "c-bar-0-0"));
        let lowest = |name: &str| {
            corners(&nodes, name)
                .iter()
                .map(|point| point.1)
                .fold(0.0, f64::max)
        };
        assert!(lowest("c-bar-0-0") > lowest("c-bar-1-0"));
        assert!(place(&nodes, "c-series-0").is_some() && place(&nodes, "c-series-1").is_some());
        // Side by side they are named by the legend alone.
        let nodes = draw(&columns("clustered", ""), 15, 20, 0);
        assert!(place(&nodes, "c-series-0").is_none());
    }

    #[test]
    fn lines_are_ribbons_and_areas_are_slabs() {
        let plot = |kind: &str| {
            format!(
                r#"<c:{kind}><c:grouping val="standard"/>{}{}{AXIS_IDS}</c:{kind}>{AXES}"#,
                series("東京", &[30.0, 60.0, 45.0]),
                series("大阪", &[20.0, 40.0, 30.0]),
            )
        };
        let nodes = draw(&plot("line3DChart"), 15, 20, 0);
        assert_eq!(corners(&nodes, "c-line-0-1").len(), 4);
        // Values of a standard chart are not added up.
        assert!(!texts(&nodes).contains(&"100"));
        let nodes = draw(&plot("area3DChart"), 15, 20, 0);
        assert_eq!(corners(&nodes, "c-area-0").len(), 6);
        assert!(place(&nodes, "c-area-0-right").is_some());
        assert!(place(&nodes, "c-area-0-left").is_none());
    }

    #[test]
    fn a_face_in_less_light_keeps_its_hue() {
        assert_eq!(darker("#CCFFFF", 0.7), "#8FB3B3");
        assert_eq!(darker("#4472C4", 1.0), "#4472C4");
    }

    #[test]
    fn a_pie_with_depth_is_a_disc_with_a_rim() {
        let pie = |more: &str| {
            format!(
                r#"<c:pie3DChart><c:varyColors val="1"/>{}</c:pie3DChart>"#,
                series("売上", &[40.0, 30.0, 20.0, 10.0])
                    .replace("<c:cat>", &format!("{more}<c:cat>"))
            )
        };
        let nodes = draw(&pie(""), 30, 0, 0);
        // The rim is on the front half only.
        assert!(place(&nodes, "c-slice-1-side").is_some());
        assert!(place(&nodes, "c-slice-3-side").is_none());
        // Tipped by 30 degrees, the disc is half as high as it is wide.
        let d = path(&nodes, "c-slice-0").0;
        let radii = d[d.find("A ").unwrap() + 2..]
            .split(' ')
            .take(2)
            .map(|part| part.parse::<f64>().unwrap())
            .collect::<Vec<_>>();
        assert!((radii[1] / radii[0] - 0.5).abs() < 1e-3, "{radii:?}");
        // Slices that are pulled out show where they were cut.
        let nodes = draw(&pie(r#"<c:explosion val="25"/>"#), 30, 0, 0);
        assert!(place(&nodes, "c-slice-3-side").is_some());
    }

    #[test]
    fn a_surface_has_a_colour_for_each_band_of_values() {
        let plot = |kind: &str, more: &str, look: &str| {
            format!(
                r#"<c:{kind}>{more}{}{}{}<c:bandFmts><c:bandFmt><c:idx val="1"/><c:spPr>{look}</c:spPr></c:bandFmt></c:bandFmts>{AXIS_IDS}</c:{kind}>{AXES}"#,
                series("奥1", &[0.0, 10.0, 0.0]),
                series("奥2", &[10.0, 40.0, 10.0]),
                series("奥3", &[0.0, 10.0, 0.0]),
            )
        };
        let fill = r#"<a:solidFill><a:srgbClr val="123456"/></a:solidFill>"#;
        let line = format!("<a:ln>{fill}</a:ln>");

        // From right above, every band is one shape.
        let nodes = draw(&plot("surfaceChart", "", fill), 90, 0, 0);
        assert_eq!(path(&nodes, "c-surface-1").1, &Paint::solid("#123456"));
        let texts = texts(&nodes);
        let legend = ["0-10", "10-20", "30-40"].map(|band| {
            texts
                .iter()
                .position(|text| *text == band)
                .unwrap_or_else(|| panic!("no {band}: {texts:?}"))
        });
        assert!(legend[2] < legend[1] && legend[1] < legend[0], "{texts:?}");
        assert!(texts.contains(&"奥3") && texts.contains(&"3月"));
        // The peak is in the middle of the plot.
        let floor = corners(&nodes, "c-axes");
        let peak = middle(&corners(&nodes, "c-surface-3"));
        assert!((peak.0 - (floor[0].0 + floor[1].0) / 2.0).abs() < 1.0);
        assert!((peak.1 - (floor[1].1 + floor[2].1) / 2.0).abs() < 1.0);

        // From the side a cell has a shade of its own.
        let nodes = draw(&plot("surface3DChart", "", fill), 15, 20, 0);
        let shades = nodes
            .iter()
            .filter_map(|node| match node {
                Node::Path { id, fill, .. } if id.starts_with("c-surface-1-") => Some(fill),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(shades.len() == 4 && shades.windows(2).any(|pair| pair[0] != pair[1]));

        // A net has lines in the colours of the bands.
        let nodes = draw(
            &plot("surface3DChart", r#"<c:wireframe val="1"/>"#, &line),
            15,
            20,
            0,
        );
        let (_, inside, stroke) = path(&nodes, "c-surface-1");
        assert_eq!(
            (inside, &stroke.paint),
            (&Paint::None, &Paint::solid("#123456"))
        );
    }
}
