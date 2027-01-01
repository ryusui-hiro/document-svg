//! The outlines of DXF entities in drawing units, before they are scaled to
//! a page: straight pieces and pieces of ellipses, which stay exact under
//! every turn, mirroring and unequal scale of a block reference.

use std::f64::consts::{PI, TAU};

use super::geometry::{BBox, fmt_coord};
use crate::ir::{Matrix, transform_point};

pub(super) type Point = (f64, f64);

/// The largest turn a curve makes between two points when it is cut up.
const FLATTEN_STEP: f64 = PI / 60.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Segment {
    Line(Point),
    /// `center + u cos t + v sin t`, from `t0` to `t1`.
    Arc {
        center: Point,
        u: Point,
        v: Point,
        t0: f64,
        t1: f64,
    },
}

fn at(center: Point, u: Point, v: Point, t: f64) -> Point {
    let (sin, cos) = t.sin_cos();
    (
        center.0 + u.0 * cos + v.0 * sin,
        center.1 + u.1 * cos + v.1 * sin,
    )
}

fn distance(a: Point, b: Point) -> f64 {
    (b.0 - a.0).hypot(b.1 - a.1)
}

impl Segment {
    pub(super) fn end(&self) -> Point {
        match *self {
            Self::Line(end) => end,
            Self::Arc {
                center, u, v, t1, ..
            } => at(center, u, v, t1),
        }
    }

    /// How long the piece is, begun at `start`.
    pub(super) fn length(&self, start: Point) -> f64 {
        match *self {
            Self::Line(end) => distance(start, end),
            Self::Arc {
                center,
                u,
                v,
                t0,
                t1,
            } => {
                if self.is_circular() {
                    return u.0.hypot(u.1) * (t1 - t0).abs();
                }
                let steps = 256;
                let mut length = 0.0;
                let mut from = at(center, u, v, t0);
                for step in 1..=steps {
                    let to = at(
                        center,
                        u,
                        v,
                        t0 + (t1 - t0) * f64::from(step) / f64::from(steps),
                    );
                    length += distance(from, to);
                    from = to;
                }
                length
            }
        }
    }

    fn is_circular(&self) -> bool {
        match *self {
            Self::Line(_) => false,
            Self::Arc { u, v, .. } => {
                let (a, b) = (u.0.hypot(u.1), v.0.hypot(v.1));
                (a - b).abs() <= 1e-9 * a && (u.0 * v.0 + u.1 * v.1).abs() <= 1e-9 * a * b
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Subpath {
    pub start: Point,
    pub segments: Vec<Segment>,
    pub closed: bool,
}

impl Subpath {
    pub(super) fn line(start: Point, end: Point) -> Self {
        Self {
            start,
            segments: vec![Segment::Line(end)],
            closed: false,
        }
    }

    pub(super) fn polygon(points: &[Point], closed: bool) -> Self {
        Self {
            start: points.first().copied().unwrap_or_default(),
            segments: points.iter().skip(1).map(|p| Segment::Line(*p)).collect(),
            closed,
        }
    }

    pub(super) fn arc(center: Point, u: Point, v: Point, t0: f64, t1: f64) -> Self {
        Self {
            start: at(center, u, v, t0),
            segments: vec![Segment::Arc {
                center,
                u,
                v,
                t0,
                t1,
            }],
            closed: (t1 - t0).abs() >= TAU - 1e-9,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    pub(super) fn transformed(&self, matrix: Matrix) -> Self {
        let point = |p: Point| transform_point(matrix, p.0, p.1);
        let vector = |p: Point| {
            (
                matrix[0] * p.0 + matrix[2] * p.1,
                matrix[1] * p.0 + matrix[3] * p.1,
            )
        };
        Self {
            start: point(self.start),
            segments: self
                .segments
                .iter()
                .map(|segment| match *segment {
                    Segment::Line(end) => Segment::Line(point(end)),
                    Segment::Arc {
                        center,
                        u,
                        v,
                        t0,
                        t1,
                    } => Segment::Arc {
                        center: point(center),
                        u: vector(u),
                        v: vector(v),
                        t0,
                        t1,
                    },
                })
                .collect(),
            closed: self.closed,
        }
    }

    /// Grows a box by everything the outline touches.
    pub(super) fn add_to(&self, bbox: &mut BBox) {
        bbox.update(self.start.0, self.start.1);
        for segment in &self.segments {
            let end = segment.end();
            bbox.update(end.0, end.1);
            if let Segment::Arc {
                center,
                u,
                v,
                t0,
                t1,
            } = *segment
            {
                let (low, high) = (t0.min(t1), t0.max(t1));
                // Where the curve turns back in x, and where in y.
                for turn in [v.0.atan2(u.0), v.1.atan2(u.1)] {
                    for t in [turn, turn + PI] {
                        let t = low + (t - low).rem_euclid(TAU);
                        if t <= high {
                            let p = at(center, u, v, t);
                            bbox.update(p.0, p.1);
                        }
                    }
                }
            }
        }
    }

    /// The outline as straight pieces, for clipping a hatch against it.
    pub(super) fn flattened(&self) -> Vec<Point> {
        let mut points = vec![self.start];
        for segment in &self.segments {
            match *segment {
                Segment::Line(end) => points.push(end),
                Segment::Arc {
                    center,
                    u,
                    v,
                    t0,
                    t1,
                } => {
                    let steps = ((t1 - t0).abs() / FLATTEN_STEP).ceil().clamp(1.0, 720.0) as u32;
                    points.extend((1..=steps).map(|step| {
                        at(
                            center,
                            u,
                            v,
                            t0 + (t1 - t0) * f64::from(step) / f64::from(steps),
                        )
                    }));
                }
            }
        }
        points
    }

    /// The SVG path data, in the coordinates the outline has.
    pub(super) fn write(&self, d: &mut String) {
        if !d.is_empty() {
            d.push(' ');
        }
        push_point(d, "M", self.start);
        for segment in &self.segments {
            match *segment {
                Segment::Line(end) => {
                    d.push(' ');
                    push_point(d, "L", end);
                }
                Segment::Arc {
                    center,
                    u,
                    v,
                    t0,
                    t1,
                } => write_arc(d, center, u, v, t0, t1),
            }
        }
        if self.closed {
            d.push_str(" Z");
        }
    }
}

fn push_point(d: &mut String, command: &str, point: Point) {
    d.push_str(command);
    d.push(' ');
    d.push_str(&fmt_coord(point.0));
    d.push(' ');
    d.push_str(&fmt_coord(point.1));
}

/// Writes a piece of an ellipse given by two conjugate half axes, as SVG
/// wants it: by its principal axes.
fn write_arc(d: &mut String, center: Point, u: Point, v: Point, t0: f64, t1: f64) {
    // The turn of the parameter that makes the half axes perpendicular.
    let dot = u.0 * v.0 + u.1 * v.1;
    let (uu, vv) = (u.0 * u.0 + u.1 * u.1, v.0 * v.0 + v.1 * v.1);
    let round = (uu - vv).abs() <= 1e-9 * uu.max(vv) && dot.abs() <= 1e-9 * uu.max(vv);
    let (rx, ry, degrees) = if round {
        let radius = uu.sqrt();
        (radius, radius, 0.0)
    } else {
        let turn = 0.5 * (2.0 * dot).atan2(uu - vv);
        let (sin, cos) = turn.sin_cos();
        let major = (u.0 * cos + v.0 * sin, u.1 * cos + v.1 * sin);
        let minor = (v.0 * cos - u.0 * sin, v.1 * cos - u.1 * sin);
        (
            major.0.hypot(major.1),
            minor.0.hypot(minor.1),
            major.1.atan2(major.0).to_degrees(),
        )
    };
    // Path coordinates have y down, so a turn from u to v is clockwise
    // where the cross product is positive.
    let sweep = (u.0 * v.1 - u.1 * v.0) * (t1 - t0) > 0.0;
    let mut steps = 1;
    if (t1 - t0).abs() > TAU * 0.75 {
        // An SVG arc cannot return to where it starts.
        steps = 2;
    }
    let step = (t1 - t0) / f64::from(steps);
    let large = step.abs() > PI;
    for index in 1..=steps {
        let end = at(center, u, v, t0 + step * f64::from(index));
        d.push_str(&format!(
            " A {} {} {} {} {} {} {}",
            fmt_coord(rx),
            fmt_coord(ry),
            fmt_coord(degrees),
            u8::from(large),
            u8::from(sweep),
            fmt_coord(end.0),
            fmt_coord(end.1)
        ));
    }
}

/// The arc of a polyline segment with a bulge: the tangent of a quarter of
/// the angle it turns through, positive to the left.
pub(super) fn bulge_segment(start: Point, end: Point, bulge: f64) -> Segment {
    let chord = distance(start, end);
    if bulge.abs() < 1e-9 || chord <= 0.0 || !bulge.is_finite() {
        return Segment::Line(end);
    }
    let sweep = 4.0 * bulge.atan();
    let radius = chord * (1.0 + bulge * bulge) / (4.0 * bulge.abs());
    // From the middle of the chord to the center, to the left of the chord.
    let offset = chord * (1.0 - bulge * bulge) / (4.0 * bulge);
    let (dx, dy) = ((end.0 - start.0) / chord, (end.1 - start.1) / chord);
    let center = (
        (start.0 + end.0) / 2.0 - dy * offset,
        (start.1 + end.1) / 2.0 + dx * offset,
    );
    let t0 = (start.1 - center.1).atan2(start.0 - center.0);
    Segment::Arc {
        center,
        u: (radius, 0.0),
        v: (0.0, radius),
        t0,
        t1: t0 + sweep,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_circle_scaled_unequally_and_turned_is_an_ellipse() {
        let circle = Subpath::arc((1.0, 0.0), (2.0, 0.0), (0.0, 2.0), 0.0, TAU);
        // Twice as wide, then turned by a quarter.
        let moved = circle.transformed([0.0, 2.0, -1.0, 0.0, 10.0, 20.0]);
        let mut bbox = BBox::new();
        moved.add_to(&mut bbox);
        assert!((bbox.min_x - 8.0).abs() < 1e-9 && (bbox.max_x - 12.0).abs() < 1e-9);
        assert!((bbox.min_y - 18.0).abs() < 1e-9 && (bbox.max_y - 26.0).abs() < 1e-9);
        let mut d = String::new();
        moved.write(&mut d);
        assert!(d.contains("A 4 2 90 0"), "{d}");
    }

    #[test]
    fn a_bulge_of_one_is_a_half_circle_to_the_right_of_the_chord() {
        let arc = bulge_segment((0.0, 0.0), (100.0, 0.0), 1.0);
        let path = Subpath {
            start: (0.0, 0.0),
            segments: vec![arc],
            closed: false,
        };
        let mut bbox = BBox::new();
        path.add_to(&mut bbox);
        assert!((bbox.min_y + 50.0).abs() < 1e-9 && bbox.max_y.abs() < 1e-9);
        assert!((arc.length((0.0, 0.0)) - 50.0 * PI).abs() < 1e-9);
    }
}
