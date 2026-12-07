//! Visio Geometry section rows turned into SVG path data.
//!
//! Rows are read in the shape's local coordinate system (inches, Y up). Every
//! curve is written as cubic Bézier segments, so downstream path tooling only
//! ever sees `M`, `L`, `C` and `Z`. Arcs keep their exact circle or ellipse;
//! NURBS and splines are evaluated and sampled densely.

use std::collections::{BTreeSet, HashMap};
use std::f64::consts::{FRAC_PI_2, TAU};

use super::{MAX_COORD_IN, clean_number};

/// Largest number of values read from one POLYLINE or NURBS formula.
const MAX_FORMULA_VALUES: usize = 200_000;
/// Largest number of points sampled from the curves of one shape.
const MAX_SAMPLED_POINTS: usize = 50_000;
const SAMPLES_PER_SPAN: usize = 48;

pub(super) type Point = (f64, f64);

#[derive(Clone, Debug, Default)]
pub(super) struct GeometryRow {
    pub(super) ix: Option<String>,
    pub(super) kind: String,
    pub(super) values: HashMap<String, f64>,
    pub(super) formulas: HashMap<String, String>,
    pub(super) deleted: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct GeometrySection {
    pub(super) ix: Option<String>,
    pub(super) cells: HashMap<String, f64>,
    pub(super) rows: Vec<GeometryRow>,
    pub(super) deleted: bool,
}

impl GeometrySection {
    fn flag(&self, name: &str) -> bool {
        self.cells.get(name).is_some_and(|value| *value != 0.0)
    }
}

/// The drawable outline of one Geometry section.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SectionPath {
    pub(super) d: String,
    pub(super) no_fill: bool,
    pub(super) no_line: bool,
    /// First point of the outline and the unit direction the path leaves it in.
    pub(super) start: Option<(Point, Point)>,
    /// Last point of the outline and the unit direction the path arrives in.
    pub(super) end: Option<(Point, Point)>,
}

/// What the converter could not draw exactly, collected for the page report.
#[derive(Debug, Default)]
pub(super) struct GeometryNotes {
    pub(super) unsupported: BTreeSet<String>,
    pub(super) approximated: BTreeSet<&'static str>,
    pub(super) invalid_rows: bool,
}

/// The outlines of a shape's Geometry sections. `rounding` is the
/// shape's `Rounding` radius: corners between two straight segments become
/// circular arcs of that radius, or smaller where a segment is too short.
pub(super) fn section_paths(
    sections: &[GeometrySection],
    width: f64,
    height: f64,
    rounding: f64,
    notes: &mut GeometryNotes,
) -> Vec<SectionPath> {
    let mut sampled = 0usize;
    sections
        .iter()
        .filter(|section| !section.deleted && !section.flag("NoShow"))
        .filter_map(|section| {
            let mut builder = PathBuilder {
                rounding: if valid(rounding) && rounding > 0.0 {
                    rounding
                } else {
                    0.0
                },
                ..PathBuilder::default()
            };
            let mut spline: Option<Spline> = None;
            for row in section.rows.iter().filter(|row| !row.deleted) {
                if row.kind != "SplineKnot"
                    && let Some(pending) = spline.take()
                {
                    pending.finish(&mut builder, notes, &mut sampled);
                }
                draw_row(
                    row,
                    width,
                    height,
                    &mut builder,
                    &mut spline,
                    notes,
                    &mut sampled,
                );
            }
            if let Some(pending) = spline.take() {
                pending.finish(&mut builder, notes, &mut sampled);
            }
            builder.finish().map(|(d, start, end)| SectionPath {
                d,
                no_fill: section.flag("NoFill"),
                no_line: section.flag("NoLine"),
                start,
                end,
            })
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn draw_row(
    row: &GeometryRow,
    width: f64,
    height: f64,
    builder: &mut PathBuilder,
    spline: &mut Option<Spline>,
    notes: &mut GeometryNotes,
    sampled: &mut usize,
) {
    let relative = row.kind.starts_with("Rel");
    let scale = |(x, y): Point| {
        if relative {
            (x * width, y * height)
        } else {
            (x, y)
        }
    };
    let value = |name: &str| row.values.get(name).copied().filter(|v| valid(*v));
    let point = |x: &str, y: &str| Some((value(x)?, value(y)?));
    let Some(end) = point("X", "Y").map(scale) else {
        if row.kind == "InfiniteLine" {
            notes.unsupported.insert(row.kind.clone());
        } else {
            notes.invalid_rows = true;
        }
        return;
    };
    match row.kind.as_str() {
        "MoveTo" | "RelMoveTo" => builder.move_to(end),
        "LineTo" | "RelLineTo" => builder.line_to(end),
        "ArcTo" => {
            let Some(current) = builder.current else {
                notes.invalid_rows = true;
                return;
            };
            let bow = value("A").unwrap_or(0.0);
            let chord = (end.0 - current.0, end.1 - current.1);
            let length = chord.0.hypot(chord.1);
            if bow.abs() <= 1e-9 || length <= 1e-12 {
                builder.line_to(end);
                return;
            }
            // A positive bow draws the arc counterclockwise, which puts its
            // midpoint to the right of the chord's direction.
            let middle = (
                (current.0 + end.0) / 2.0 + bow * chord.1 / length,
                (current.1 + end.1) / 2.0 - bow * chord.0 / length,
            );
            builder.arc_through(middle, end, 0.0, 1.0);
        }
        "EllipticalArcTo" | "RelEllipticalArcTo" => {
            let (Some(control), Some(angle), Some(ratio)) =
                (point("A", "B").map(scale), value("C"), value("D"))
            else {
                notes.approximated.insert("elliptical arcs without their control point, angle or axis ratio are drawn as straight lines");
                builder.line_to(end);
                return;
            };
            if ratio <= 1e-9 || builder.current.is_none() {
                notes.approximated.insert("elliptical arcs without their control point, angle or axis ratio are drawn as straight lines");
                builder.line_to(end);
                return;
            }
            builder.arc_through(control, end, angle, ratio);
        }
        "RelCubBezTo" => {
            let (Some(first), Some(second)) =
                (point("A", "B").map(scale), point("C", "D").map(scale))
            else {
                notes.invalid_rows = true;
                builder.line_to(end);
                return;
            };
            builder.cubic_to(first, second, end);
        }
        "RelQuadBezTo" => {
            let (Some(control), Some(current)) = (point("A", "B").map(scale), builder.current)
            else {
                notes.invalid_rows = true;
                builder.line_to(end);
                return;
            };
            builder.cubic_to(
                lerp(current, control, 2.0 / 3.0),
                lerp(end, control, 2.0 / 3.0),
                end,
            );
        }
        "Ellipse" => {
            let (Some(major), Some(minor)) = (point("A", "B"), point("C", "D")) else {
                notes.invalid_rows = true;
                return;
            };
            builder.ellipse(end, major, minor);
        }
        "PolylineTo" => {
            match row
                .formulas
                .get("A")
                .and_then(|text| formula_values(text, "POLYLINE"))
                .filter(|values| values.len() >= 2 && values.len() % 2 == 0)
            {
                Some(values) => {
                    let (x_absolute, y_absolute) = (values[0] != 0.0, values[1] != 0.0);
                    for pair in values[2..].chunks_exact(2) {
                        let x = if x_absolute { pair[0] } else { pair[0] * width };
                        let y = if y_absolute {
                            pair[1]
                        } else {
                            pair[1] * height
                        };
                        if valid(x) && valid(y) {
                            builder.line_to((x, y));
                        }
                    }
                }
                None => {
                    notes.approximated.insert(
                        "polylines without readable POLYLINE data are drawn as one straight line",
                    );
                }
            }
            builder.line_to(end);
        }
        "NURBSTo" => draw_nurbs(row, end, width, height, builder, notes, sampled),
        "SplineStart" => {
            let Some(current) = builder.current else {
                notes.invalid_rows = true;
                return;
            };
            *spline = Some(Spline {
                points: vec![current, end],
                knots: vec![value("B").unwrap_or(0.0), value("A").unwrap_or(0.0)],
                last_knot: value("C"),
                degree: value("D").unwrap_or(3.0),
            });
        }
        "SplineKnot" => match spline.as_mut() {
            Some(pending) => {
                pending.points.push(end);
                pending.knots.push(value("A").unwrap_or(0.0));
            }
            None => {
                notes.invalid_rows = true;
                builder.line_to(end);
            }
        },
        "" => notes.invalid_rows = true,
        _ => {
            notes.unsupported.insert(row.kind.clone());
        }
    }
}

fn draw_nurbs(
    row: &GeometryRow,
    end: Point,
    width: f64,
    height: f64,
    builder: &mut PathBuilder,
    notes: &mut GeometryNotes,
    sampled: &mut usize,
) {
    let Some(current) = builder.current else {
        notes.invalid_rows = true;
        return;
    };
    let value = |name: &str| row.values.get(name).copied().filter(|v| v.is_finite());
    // NURBS(lastKnot, degree, xType, yType, x1, y1, knot1, weight1, ...)
    let data = row
        .formulas
        .get("E")
        .and_then(|text| formula_values(text, "NURBS"))
        .filter(|values| values.len() >= 4 && (values.len() - 4) % 4 == 0);
    let Some(data) = data else {
        notes
            .approximated
            .insert("NURBS curves without readable NURBS data are drawn as straight lines");
        builder.line_to(end);
        return;
    };
    let (x_absolute, y_absolute) = (data[2] != 0.0, data[3] != 0.0);
    let mut points = vec![current];
    let mut weights = vec![value("D").unwrap_or(1.0)];
    let mut knots = vec![value("C").unwrap_or(0.0)];
    for item in data[4..].chunks_exact(4) {
        let x = if x_absolute { item[0] } else { item[0] * width };
        let y = if y_absolute {
            item[1]
        } else {
            item[1] * height
        };
        points.push((x, y));
        knots.push(item[2]);
        weights.push(item[3]);
    }
    points.push(end);
    weights.push(value("B").unwrap_or(1.0));
    knots.push(value("A").unwrap_or(0.0));
    knots.push(data[0]);
    let degree = data[1];
    draw_bspline(&points, &weights, &knots, degree, builder, notes, sampled);
}

struct Spline {
    points: Vec<Point>,
    knots: Vec<f64>,
    last_knot: Option<f64>,
    degree: f64,
}

impl Spline {
    fn finish(mut self, builder: &mut PathBuilder, notes: &mut GeometryNotes, sampled: &mut usize) {
        if let Some(last) = self.last_knot {
            self.knots.push(last);
        }
        let weights = vec![1.0; self.points.len()];
        draw_bspline(
            &self.points,
            &weights,
            &self.knots,
            self.degree,
            builder,
            notes,
            sampled,
        );
    }
}

fn draw_bspline(
    points: &[Point],
    weights: &[f64],
    knots: &[f64],
    degree: f64,
    builder: &mut PathBuilder,
    notes: &mut GeometryNotes,
    sampled: &mut usize,
) {
    let end = *points.last().expect("a spline always has an end point");
    let usable = points.iter().all(|(x, y)| valid(*x) && valid(*y));
    let curve = usable
        .then(|| evaluate_bspline(points, weights, knots, degree, notes))
        .flatten();
    match curve {
        Some(samples) if *sampled + samples.len() <= MAX_SAMPLED_POINTS => {
            *sampled += samples.len();
            for sample in samples.into_iter().skip(1) {
                builder.line_to(sample);
            }
            builder.line_to(end);
        }
        Some(_) => {
            notes
                .approximated
                .insert("curves beyond the sampling limit are drawn through their control points");
            for point in &points[1..] {
                builder.line_to(*point);
            }
        }
        None => {
            notes.approximated.insert(
                "NURBS curves and splines with unusable degree, weights or control points are drawn through their control points",
            );
            for point in points[1..].iter().filter(|(x, y)| valid(*x) && valid(*y)) {
                builder.line_to(*point);
            }
            builder.line_to(end);
        }
    }
}

/// Samples a rational B-spline. Visio stores knot vectors without the repeated
/// end knots of a clamped curve; they are restored here, and a knot vector
/// that still does not fit is replaced by a uniform clamped one.
fn evaluate_bspline(
    points: &[Point],
    weights: &[f64],
    knots: &[f64],
    degree: f64,
    notes: &mut GeometryNotes,
) -> Option<Vec<Point>> {
    let count = points.len();
    if !degree.is_finite() || degree.fract() != 0.0 || !(1.0..=10.0).contains(&degree) {
        return None;
    }
    let degree = degree as usize;
    if count <= degree || weights.len() != count {
        return None;
    }
    if weights
        .iter()
        .any(|weight| !weight.is_finite() || *weight <= 0.0)
    {
        return None;
    }
    let knots = clamped_knots(knots, count, degree).or_else(|| {
        notes
            .approximated
            .insert("NURBS knot vectors that do not match their control points are replaced by uniform knots");
        Some(uniform_knots(count, degree))
    })?;
    let (start, stop) = (knots[degree], knots[count]);
    if stop - start <= 1e-12 {
        return None;
    }
    let spans = count - degree;
    let samples = spans * SAMPLES_PER_SPAN;
    let mut output = Vec::with_capacity(samples + 1);
    for index in 0..=samples {
        let t = start + (stop - start) * index as f64 / samples as f64;
        output.push(de_boor(points, weights, &knots, degree, t)?);
    }
    Some(output)
}

fn clamped_knots(knots: &[f64], count: usize, degree: usize) -> Option<Vec<f64>> {
    if knots.is_empty()
        || knots.iter().any(|knot| !knot.is_finite())
        || knots.windows(2).any(|pair| pair[1] < pair[0])
    {
        return None;
    }
    if knots.len() == count + degree + 1 {
        return Some(knots.to_vec());
    }
    let first = knots[0];
    let last = *knots.last()?;
    let interior = knots
        .iter()
        .copied()
        .filter(|knot| *knot > first && *knot < last)
        .collect::<Vec<_>>();
    if last <= first || interior.len() != count - degree - 1 {
        return None;
    }
    let mut full = vec![first; degree + 1];
    full.extend(interior);
    full.extend(std::iter::repeat_n(last, degree + 1));
    Some(full)
}

fn uniform_knots(count: usize, degree: usize) -> Vec<f64> {
    let interior = count - degree - 1;
    let mut knots = vec![0.0; degree + 1];
    knots.extend((1..=interior).map(|index| index as f64 / (interior + 1) as f64));
    knots.extend(std::iter::repeat_n(1.0, degree + 1));
    knots
}

fn de_boor(
    points: &[Point],
    weights: &[f64],
    knots: &[f64],
    degree: usize,
    t: f64,
) -> Option<Point> {
    let count = points.len();
    let span = (degree..count)
        .rev()
        .find(|index| knots[*index] <= t)
        .unwrap_or(degree);
    let mut work = (0..=degree)
        .map(|offset| {
            let index = span - degree + offset;
            let weight = weights[index];
            (points[index].0 * weight, points[index].1 * weight, weight)
        })
        .collect::<Vec<_>>();
    for level in 1..=degree {
        for offset in (level..=degree).rev() {
            let index = span - degree + offset;
            let denominator = knots[index + degree + 1 - level] - knots[index];
            let alpha = if denominator.abs() <= 1e-12 {
                0.0
            } else {
                (t - knots[index]) / denominator
            };
            let previous = work[offset - 1];
            let current = work[offset];
            work[offset] = (
                (1.0 - alpha) * previous.0 + alpha * current.0,
                (1.0 - alpha) * previous.1 + alpha * current.1,
                (1.0 - alpha) * previous.2 + alpha * current.2,
            );
        }
    }
    let (x, y, weight) = work[degree];
    (weight.abs() > 1e-12).then(|| (x / weight, y / weight))
}

/// Reads the numeric arguments of a ShapeSheet function value such as
/// `POLYLINE(0, 0, 0.5, 1)`.
pub(super) fn formula_values(text: &str, function: &str) -> Option<Vec<f64>> {
    let text = text.trim();
    let open = text.find('(')?;
    if !text[..open].trim().eq_ignore_ascii_case(function) {
        return None;
    }
    let inner = text[open + 1..].trim_end().strip_suffix(')')?;
    let mut values = Vec::new();
    for item in inner.split(',') {
        if values.len() >= MAX_FORMULA_VALUES {
            return None;
        }
        let value = item
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())?;
        values.push(value);
    }
    Some(values)
}

#[derive(Default)]
struct PathBuilder {
    d: String,
    current: Option<Point>,
    subpath_start: Option<Point>,
    start: Option<(Point, Point)>,
    end: Option<(Point, Point)>,
    has_segment: bool,
    /// Corner radius; 0 draws sharp corners.
    rounding: f64,
    /// With rounding, a straight segment whose end is not written yet,
    /// because its corner depends on the next segment: (from, to).
    pending_line: Option<(Point, Point)>,
    /// Where the current subpath's `M` command sits in `d`, and the end of
    /// its first segment when that segment is straight, so that closing the
    /// subpath can round the corner at its start too.
    subpath_move: Option<(usize, usize)>,
    first_line_end: Option<Point>,
    first_segment_drawn: bool,
}

impl PathBuilder {
    fn move_to(&mut self, point: Point) {
        self.flush_line();
        let offset = self.d.len();
        self.push("M", &[point]);
        self.subpath_move = Some((offset, self.d.len()));
        self.first_line_end = None;
        self.first_segment_drawn = false;
        self.current = Some(point);
        self.subpath_start = Some(point);
    }

    fn line_to(&mut self, point: Point) {
        let Some(current) = self.current else {
            self.move_to(point);
            return;
        };
        if same(current, point) {
            return;
        }
        let closes = self.subpath_start.is_some_and(|start| same(start, point)) && self.has_segment;
        if self.rounding > 0.0 {
            self.rounded_line_to(current, point, closes);
        } else if closes {
            self.push("L", &[point]);
            self.d.push_str("Z ");
        } else {
            self.push("L", &[point]);
        }
        self.segment(current, current, point, point);
    }

    /// Draws the straight segment to `point` with its corners rounded: the
    /// corner at its start, against the segment before it, is drawn now;
    /// its end waits for the segment after it.
    fn rounded_line_to(&mut self, current: Point, point: Point, closes: bool) {
        if let Some((from, corner)) = self.pending_line.take() {
            match round_corner(from, corner, point, self.rounding) {
                Some((enter, first, second, leave)) => {
                    self.push("L", &[enter]);
                    self.push("C", &[first, second, leave]);
                }
                None => self.push("L", &[corner]),
            }
        }
        if !self.first_segment_drawn {
            self.first_line_end = Some(point);
            self.first_segment_drawn = true;
        }
        if !closes {
            self.pending_line = Some((current, point));
            return;
        }
        // Back at the start: round the corner there against the first
        // segment, which then starts where the arc ends.
        let rounded = self
            .first_line_end
            .filter(|first| !same(*first, point))
            .and_then(|first| round_corner(current, point, first, self.rounding));
        match (rounded, self.subpath_move) {
            (Some((enter, first, second, leave)), Some((start, end))) => {
                self.push("L", &[enter]);
                self.push("C", &[first, second, leave]);
                let mut command = String::new();
                std::mem::swap(&mut command, &mut self.d);
                let moved = format!(
                    "{}M {} {} {}",
                    &command[..start],
                    clean_number(leave.0),
                    clean_number(leave.1),
                    &command[end..]
                );
                self.d = moved;
            }
            _ => self.push("L", &[point]),
        }
        self.d.push_str("Z ");
        self.subpath_move = None;
    }

    /// Writes the end of a straight segment held back for its corner.
    fn flush_line(&mut self) {
        if let Some((_, corner)) = self.pending_line.take() {
            self.push("L", &[corner]);
        }
    }

    fn cubic_to(&mut self, first: Point, second: Point, point: Point) {
        let Some(current) = self.current else {
            self.move_to(point);
            return;
        };
        self.flush_line();
        self.first_segment_drawn = true;
        self.push("C", &[first, second, point]);
        self.segment(current, first, second, point);
    }

    /// Draws the arc of the ellipse through the current point, `through` and
    /// `end`, whose major axis is at `angle` radians and is `ratio` times its
    /// minor axis. Three collinear points become a straight line.
    fn arc_through(&mut self, through: Point, end: Point, angle: f64, ratio: f64) {
        let Some(current) = self.current else {
            self.move_to(end);
            return;
        };
        match arc_segments(current, through, end, angle, ratio) {
            Some(segments) => {
                for (first, second, point) in segments {
                    self.cubic_to(first, second, point);
                }
            }
            None => self.line_to(end),
        }
    }

    fn ellipse(&mut self, center: Point, major: Point, minor: Point) {
        let rx = (major.0 - center.0).hypot(major.1 - center.1);
        let ry = (minor.0 - center.0).hypot(minor.1 - center.1);
        if rx <= 1e-12 || ry <= 1e-12 {
            return;
        }
        let rotation = (major.1 - center.1).atan2(major.0 - center.0);
        let at = |t: f64| ellipse_point(center, rx, ry, rotation, t);
        self.move_to(at(0.0));
        self.first_segment_drawn = true;
        for (first, second, point) in ellipse_segments(center, rx, ry, rotation, 0.0, TAU) {
            self.cubic_to(first, second, point);
        }
        self.d.push_str("Z ");
    }

    fn segment(&mut self, from: Point, first: Point, second: Point, to: Point) {
        let leaving = direction(from, if same(from, first) { second } else { first })
            .or_else(|| direction(from, to));
        let arriving = direction(if same(to, second) { first } else { second }, to)
            .or_else(|| direction(from, to));
        if self.start.is_none()
            && let Some(leaving) = leaving
        {
            self.start = Some((from, leaving));
        }
        if let Some(arriving) = arriving {
            self.end = Some((to, arriving));
        }
        self.has_segment = true;
        self.current = Some(to);
    }

    fn push(&mut self, command: &str, points: &[Point]) {
        self.d.push_str(command);
        for (x, y) in points {
            self.d.push(' ');
            self.d.push_str(&clean_number(*x));
            self.d.push(' ');
            self.d.push_str(&clean_number(*y));
        }
        self.d.push(' ');
    }

    #[allow(clippy::type_complexity)]
    fn finish(mut self) -> Option<(String, Option<(Point, Point)>, Option<(Point, Point)>)> {
        self.flush_line();
        let d = self.d.trim().to_owned();
        (!d.is_empty()).then_some((d, self.start, self.end))
    }
}

type Cubic = (Point, Point, Point);

fn arc_segments(
    start: Point,
    through: Point,
    end: Point,
    angle: f64,
    ratio: f64,
) -> Option<Vec<Cubic>> {
    if !angle.is_finite() || !ratio.is_finite() || ratio <= 1e-9 {
        return None;
    }
    let (sin, cos) = angle.sin_cos();
    // Into a space where the ellipse is a circle: undo the axis rotation, then
    // shrink the major axis to the minor one.
    let to_circle = |(x, y): Point| ((cos * x + sin * y) / ratio, -sin * x + cos * y);
    let (a, b, c) = (to_circle(start), to_circle(through), to_circle(end));
    let determinant = 2.0 * (a.0 * (b.1 - c.1) + b.0 * (c.1 - a.1) + c.0 * (a.1 - b.1));
    let scale = (b.0 - a.0)
        .hypot(b.1 - a.1)
        .max((c.0 - a.0).hypot(c.1 - a.1));
    if scale <= 1e-12 || determinant.abs() <= 1e-9 * scale * scale {
        return None;
    }
    let square = |p: Point| p.0 * p.0 + p.1 * p.1;
    let center = (
        (square(a) * (b.1 - c.1) + square(b) * (c.1 - a.1) + square(c) * (a.1 - b.1)) / determinant,
        (square(a) * (c.0 - b.0) + square(b) * (a.0 - c.0) + square(c) * (b.0 - a.0)) / determinant,
    );
    let radius = (a.0 - center.0).hypot(a.1 - center.1);
    if !radius.is_finite() || radius > MAX_COORD_IN * 4.0 {
        return None;
    }
    let counterclockwise = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0) > 0.0;
    let t0 = (a.1 - center.1).atan2(a.0 - center.0);
    let t1 = (c.1 - center.1).atan2(c.0 - center.0);
    let sweep = if counterclockwise {
        (t1 - t0).rem_euclid(TAU)
    } else {
        -(t0 - t1).rem_euclid(TAU)
    };
    if sweep.abs() <= 1e-12 {
        return None;
    }
    let from_circle = |(x, y): Point| {
        let x = x * ratio;
        (cos * x - sin * y, sin * x + cos * y)
    };
    let original_center = from_circle(center);
    let mut segments = ellipse_segments(original_center, radius * ratio, radius, angle, t0, sweep);
    if let Some(last) = segments.last_mut() {
        last.2 = end;
    }
    Some(segments)
}

fn ellipse_point(center: Point, rx: f64, ry: f64, rotation: f64, t: f64) -> Point {
    let (sin, cos) = rotation.sin_cos();
    let (x, y) = (rx * t.cos(), ry * t.sin());
    (center.0 + cos * x - sin * y, center.1 + sin * x + cos * y)
}

fn ellipse_segments(
    center: Point,
    rx: f64,
    ry: f64,
    rotation: f64,
    start: f64,
    sweep: f64,
) -> Vec<Cubic> {
    let (sin, cos) = rotation.sin_cos();
    let derivative = |t: f64| {
        let (x, y) = (-rx * t.sin(), ry * t.cos());
        (cos * x - sin * y, sin * x + cos * y)
    };
    let count = (sweep.abs() / FRAC_PI_2).ceil().max(1.0) as usize;
    let step = sweep / count as f64;
    let alpha = 4.0 / 3.0 * (step / 4.0).tan();
    (0..count)
        .map(|index| {
            let ta = start + step * index as f64;
            let tb = ta + step;
            let (pa, pb) = (
                ellipse_point(center, rx, ry, rotation, ta),
                ellipse_point(center, rx, ry, rotation, tb),
            );
            let (da, db) = (derivative(ta), derivative(tb));
            (
                (pa.0 + alpha * da.0, pa.1 + alpha * da.1),
                (pb.0 - alpha * db.0, pb.1 - alpha * db.1),
                pb,
            )
        })
        .collect()
}

fn valid(value: f64) -> bool {
    value.is_finite() && value.abs() <= MAX_COORD_IN
}

fn same(a: Point, b: Point) -> bool {
    (a.0 - b.0).abs() <= 1e-9 && (a.1 - b.1).abs() <= 1e-9
}

fn lerp(from: Point, to: Point, t: f64) -> Point {
    (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t)
}

/// The corner at `corner` between the straight segments from `from` and to
/// `to`, rounded with a circular arc of `radius`: the point where the arc
/// leaves the first segment, the two control points of the cubic Bézier
/// that draws it, and the point where it joins the second segment. The arc
/// takes at most half of either segment. `None` when the segments do not
/// turn or turn straight back.
fn round_corner(
    from: Point,
    corner: Point,
    to: Point,
    radius: f64,
) -> Option<(Point, Point, Point, Point)> {
    let incoming = direction(from, corner)?;
    let outgoing = direction(corner, to)?;
    let turn = (incoming.0 * outgoing.0 + incoming.1 * outgoing.1)
        .clamp(-1.0, 1.0)
        .acos();
    if !(1e-3..=std::f64::consts::PI - 1e-3).contains(&turn) {
        return None;
    }
    let half = (turn / 2.0).tan();
    let room = (from.0 - corner.0)
        .hypot(from.1 - corner.1)
        .min((to.0 - corner.0).hypot(to.1 - corner.1))
        / 2.0;
    let tangent = (radius * half).min(room);
    if tangent <= 1e-9 {
        return None;
    }
    let radius = tangent / half;
    let handle = 4.0 / 3.0 * (turn / 4.0).tan() * radius;
    let enter = (
        corner.0 - incoming.0 * tangent,
        corner.1 - incoming.1 * tangent,
    );
    let leave = (
        corner.0 + outgoing.0 * tangent,
        corner.1 + outgoing.1 * tangent,
    );
    Some((
        enter,
        (enter.0 + incoming.0 * handle, enter.1 + incoming.1 * handle),
        (leave.0 - outgoing.0 * handle, leave.1 - outgoing.1 * handle),
        leave,
    ))
}

fn direction(from: Point, to: Point) -> Option<Point> {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length = dx.hypot(dy);
    (length > 1e-12).then(|| (dx / length, dy / length))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: &str, values: &[(&str, f64)]) -> GeometryRow {
        GeometryRow {
            kind: kind.into(),
            values: values
                .iter()
                .map(|(name, value)| ((*name).into(), *value))
                .collect(),
            ..GeometryRow::default()
        }
    }

    #[test]
    fn rounding_turns_corners_into_arcs_of_its_radius() {
        // Path data with its numbers written the shortest way.
        let tidy = |d: &str| {
            d.split(' ')
                .map(|token| {
                    token.parse::<f64>().map_or_else(
                        |_| token.to_owned(),
                        |value| ((value * 1e6).round() / 1e6).to_string(),
                    )
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        let rectangle = || GeometrySection {
            rows: vec![
                row("MoveTo", &[("X", 0.0), ("Y", 0.0)]),
                row("LineTo", &[("X", 2.0), ("Y", 0.0)]),
                row("LineTo", &[("X", 2.0), ("Y", 1.0)]),
                row("LineTo", &[("X", 0.0), ("Y", 1.0)]),
                row("LineTo", &[("X", 0.0), ("Y", 0.0)]),
            ],
            ..GeometrySection::default()
        };
        let mut notes = GeometryNotes::default();
        let paths = section_paths(&[rectangle()], 2.0, 1.0, 0.25, &mut notes);
        let d = &tidy(&paths[0].d);
        // All four corners, the one at the start included, and the outline
        // starts where the arc at its first corner ends.
        assert_eq!(d.matches('C').count(), 4, "{d}");
        assert!(d.starts_with("M 0.25 0 L 1.75 0 C"), "{d}");
        assert!(d.contains("2 0.25"), "{d}");
        assert!(d.ends_with("0.25 0 Z"), "{d}");
        // A radius larger than half the short side is cut to fit.
        let paths = section_paths(&[rectangle()], 2.0, 1.0, 5.0, &mut notes);
        assert!(
            tidy(&paths[0].d).starts_with("M 0.5 0 L 1.5 0 C"),
            "{}",
            paths[0].d
        );
        // An open route keeps its ends and its arrow directions.
        let route = GeometrySection {
            rows: vec![
                row("MoveTo", &[("X", 0.0), ("Y", 0.0)]),
                row("LineTo", &[("X", 1.0), ("Y", 0.0)]),
                row("LineTo", &[("X", 1.0), ("Y", 1.0)]),
                row("LineTo", &[("X", 3.0), ("Y", 1.0)]),
            ],
            ..GeometrySection::default()
        };
        let paths = section_paths(&[route], 3.0, 1.0, 0.1, &mut notes);
        let path = &paths[0];
        let d = tidy(&path.d);
        assert!(d.starts_with("M 0 0 L 0.9 0 C"), "{d}");
        assert!(d.ends_with("L 3 1"), "{d}");
        assert_eq!(path.d.matches('C').count(), 2);
        assert_eq!(path.end, Some(((3.0, 1.0), (1.0, 0.0))));
        // Straight runs and sharp turn-backs are left as they are.
        assert!(round_corner((0.0, 0.0), (1.0, 0.0), (2.0, 0.0), 0.1).is_none());
        assert!(round_corner((0.0, 0.0), (1.0, 0.0), (0.0, 0.0), 0.1).is_none());
    }

    fn paths(rows: Vec<GeometryRow>, width: f64, height: f64) -> (Vec<SectionPath>, GeometryNotes) {
        let mut notes = GeometryNotes::default();
        let section = GeometrySection {
            rows,
            ..GeometrySection::default()
        };
        (
            section_paths(&[section], width, height, 0.0, &mut notes),
            notes,
        )
    }

    fn endpoint(d: &str) -> Point {
        let numbers = d
            .split_whitespace()
            .filter_map(|token| token.parse::<f64>().ok())
            .collect::<Vec<_>>();
        (numbers[numbers.len() - 2], numbers[numbers.len() - 1])
    }

    #[test]
    fn a_positive_bow_draws_a_counterclockwise_half_circle_below_the_chord() {
        let (paths, notes) = paths(
            vec![
                row("MoveTo", &[("X", 0.0), ("Y", 0.0)]),
                row("ArcTo", &[("X", 2.0), ("Y", 0.0), ("A", 1.0)]),
            ],
            2.0,
            1.0,
        );
        assert!(notes.unsupported.is_empty() && !notes.invalid_rows);
        let path = &paths[0];
        assert!(path.d.contains('C'), "{}", path.d);
        assert_eq!(endpoint(&path.d), (2.0, 0.0));
        // Leaves straight down and arrives straight up: a half circle under the chord.
        let (_, leaving) = path.start.unwrap();
        let (_, arriving) = path.end.unwrap();
        assert!((leaving.1 + 1.0).abs() < 1e-6, "{leaving:?}");
        assert!((arriving.1 - 1.0).abs() < 1e-6, "{arriving:?}");
    }

    #[test]
    fn elliptical_arcs_pass_through_their_control_point() {
        let (paths, _) = paths(
            vec![
                row("MoveTo", &[("X", 0.0), ("Y", 0.0)]),
                // Upper half of an ellipse 4 wide and 2 high, centred at (2, 0).
                row(
                    "EllipticalArcTo",
                    &[
                        ("X", 4.0),
                        ("Y", 0.0),
                        ("A", 2.0),
                        ("B", 1.0),
                        ("C", 0.0),
                        ("D", 2.0),
                    ],
                ),
            ],
            4.0,
            2.0,
        );
        let d = &paths[0].d;
        assert_eq!(endpoint(d), (4.0, 0.0));
        // Two quarter segments: the first ends at the top of the ellipse.
        let numbers = d
            .split_whitespace()
            .filter_map(|token| token.parse::<f64>().ok())
            .collect::<Vec<_>>();
        assert!(
            (numbers[6] - 2.0).abs() < 1e-6 && (numbers[7] - 1.0).abs() < 1e-6,
            "{d}"
        );
    }

    #[test]
    fn ellipse_rows_and_relative_curves_are_closed_or_scaled() {
        let (paths, _) = paths(
            vec![row(
                "Ellipse",
                &[
                    ("X", 1.0),
                    ("Y", 1.0),
                    ("A", 2.0),
                    ("B", 1.0),
                    ("C", 1.0),
                    ("D", 1.5),
                ],
            )],
            2.0,
            2.0,
        );
        assert!(paths[0].d.ends_with('Z'), "{}", paths[0].d);
        assert_eq!(paths[0].d.matches('C').count(), 4);

        let (paths, _) = paths_with_curves();
        assert_eq!(endpoint(&paths[0].d), (4.0, 2.0));
    }

    fn paths_with_curves() -> (Vec<SectionPath>, GeometryNotes) {
        paths(
            vec![
                row("RelMoveTo", &[("X", 0.0), ("Y", 0.0)]),
                row(
                    "RelCubBezTo",
                    &[
                        ("X", 0.5),
                        ("Y", 1.0),
                        ("A", 0.0),
                        ("B", 0.5),
                        ("C", 0.25),
                        ("D", 1.0),
                    ],
                ),
                row(
                    "RelQuadBezTo",
                    &[("X", 1.0), ("Y", 1.0), ("A", 0.75), ("B", 0.0)],
                ),
            ],
            4.0,
            2.0,
        )
    }

    #[test]
    fn polylines_read_relative_and_absolute_points() {
        let mut polyline = row("PolylineTo", &[("X", 3.0), ("Y", 0.0)]);
        polyline
            .formulas
            .insert("A".into(), "POLYLINE(0, 1, 0.5, 2, 1, 1)".into());
        let (paths, notes) = paths(
            vec![row("MoveTo", &[("X", 0.0), ("Y", 0.0)]), polyline],
            2.0,
            4.0,
        );
        assert!(notes.approximated.is_empty());
        assert_eq!(
            paths[0].d,
            "M 0.000000 0.000000 L 1.000000 2.000000 L 2.000000 1.000000 L 3.000000 0.000000"
        );
    }

    #[test]
    fn nurbs_rows_follow_the_cubic_they_describe() {
        // A clamped cubic with four control points is a Bézier curve; Visio
        // stores its knots without the repeated end knots.
        let mut nurbs = row(
            "NURBSTo",
            &[
                ("X", 3.0),
                ("Y", 0.0),
                ("A", 1.0),
                ("B", 1.0),
                ("C", 0.0),
                ("D", 1.0),
            ],
        );
        nurbs.formulas.insert(
            "E".into(),
            "NURBS(1, 3, 1, 1, 1, 2, 0, 1, 2, 2, 0, 1)".into(),
        );
        let (paths, notes) = paths(
            vec![row("MoveTo", &[("X", 0.0), ("Y", 0.0)]), nurbs],
            3.0,
            2.0,
        );
        assert!(notes.approximated.is_empty(), "{:?}", notes.approximated);
        let numbers = paths[0]
            .d
            .split_whitespace()
            .filter_map(|token| token.parse::<f64>().ok())
            .collect::<Vec<_>>();
        // The Bézier's midpoint is (1.5, 1.5).
        let points = numbers.chunks_exact(2).collect::<Vec<_>>();
        let middle = points[points.len() / 2];
        assert!(
            (middle[0] - 1.5).abs() < 1e-6 && (middle[1] - 1.5).abs() < 1e-6,
            "{middle:?}"
        );
        assert_eq!(endpoint(&paths[0].d), (3.0, 0.0));
    }

    #[test]
    fn unsupported_rows_and_hidden_sections_are_reported_or_skipped() {
        let mut notes = GeometryNotes::default();
        let hidden = GeometrySection {
            cells: [("NoShow".into(), 1.0)].into(),
            rows: vec![
                row("MoveTo", &[("X", 0.0), ("Y", 0.0)]),
                row("LineTo", &[("X", 1.0), ("Y", 1.0)]),
            ],
            ..GeometrySection::default()
        };
        let odd = GeometrySection {
            cells: [("NoFill".into(), 1.0)].into(),
            rows: vec![
                row("MoveTo", &[("X", 0.0), ("Y", 0.0)]),
                row("InfiniteLine", &[("X", 1.0), ("Y", 1.0)]),
                row("LineTo", &[("X", 1.0), ("Y", 0.0)]),
            ],
            ..GeometrySection::default()
        };
        let paths = section_paths(&[hidden, odd], 1.0, 1.0, 0.0, &mut notes);
        assert_eq!(paths.len(), 1);
        assert!(paths[0].no_fill);
        assert!(notes.unsupported.contains("InfiniteLine"));
    }

    #[test]
    fn formula_values_reject_other_functions_and_text() {
        assert_eq!(
            formula_values("POLYLINE(1, 2)", "POLYLINE"),
            Some(vec![1.0, 2.0])
        );
        assert_eq!(formula_values("NURBS(1, 2)", "POLYLINE"), None);
        assert_eq!(formula_values("POLYLINE(1, x)", "POLYLINE"), None);
    }
}
