//! Fitting maps to measured points, and flattening curves to a tolerance
//! measured in machine units.

use crate::ir::{Matrix, compose};
use crate::sdk::geometry::apply;

use super::source::{P, Seg, Subpath};

pub(crate) fn distance(a: P, b: P) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

pub(crate) fn point_segment_distance(p: P, a: P, b: P) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx * dx + dy * dy;
    if length <= f64::EPSILON {
        return distance(p, a);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / length).clamp(0.0, 1.0);
    distance(p, [a[0] + t * dx, a[1] + t * dy])
}

pub(crate) fn polyline_length(points: &[P]) -> f64 {
    points.windows(2).map(|w| distance(w[0], w[1])).sum()
}

/// A matrix fitted to point pairs, and the largest distance between a
/// mapped point and its measured partner.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fit {
    pub matrix: Matrix,
    pub residual: f64,
    /// `similarity` or `affine`.
    pub kind: &'static str,
}

/// Fits `from -> to`: a similarity (move, turn, uniform scale; mirrored
/// when `mirrored`) from two pairs, an affine map from three or more.
pub(crate) fn fit(pairs: &[(P, P)], mirrored: bool) -> Result<Fit, String> {
    if pairs
        .iter()
        .any(|(a, b)| !a.iter().chain(b.iter()).all(|v| v.is_finite()))
    {
        return Err("a point is not a finite number".into());
    }
    let matrix = match pairs.len() {
        0 | 1 => return Err("two or more point pairs are needed".into()),
        2 => {
            let flip = |p: P| if mirrored { [p[0], -p[1]] } else { p };
            let (p1, p2) = (flip(pairs[0].0), flip(pairs[1].0));
            let (q1, q2) = (pairs[0].1, pairs[1].1);
            let (dpx, dpy) = (p2[0] - p1[0], p2[1] - p1[1]);
            let (dqx, dqy) = (q2[0] - q1[0], q2[1] - q1[1]);
            let denominator = dpx * dpx + dpy * dpy;
            if denominator <= 1e-18 || dqx.hypot(dqy) <= 1e-12 {
                return Err("the two points coincide".into());
            }
            // (dq) / (dp) as complex numbers.
            let ar = (dqx * dpx + dqy * dpy) / denominator;
            let ai = (dqy * dpx - dqx * dpy) / denominator;
            let br = q1[0] - (ar * p1[0] - ai * p1[1]);
            let bi = q1[1] - (ai * p1[0] + ar * p1[1]);
            let similarity = [ar, ai, -ai, ar, br, bi];
            if mirrored {
                compose(similarity, [1.0, 0.0, 0.0, -1.0, 0.0, 0.0])
            } else {
                similarity
            }
        }
        _ => {
            // Least squares for x' = a x + c y + e and y' = b x + d y + f.
            let mut m = [[0.0f64; 3]; 3];
            let mut vx = [0.0f64; 3];
            let mut vy = [0.0f64; 3];
            for (p, q) in pairs {
                let row = [p[0], p[1], 1.0];
                for i in 0..3 {
                    for j in 0..3 {
                        m[i][j] += row[i] * row[j];
                    }
                    vx[i] += row[i] * q[0];
                    vy[i] += row[i] * q[1];
                }
            }
            let sx = solve3(m, vx).ok_or("the points lie on one line")?;
            let sy = solve3(m, vy).ok_or("the points lie on one line")?;
            [sx[0], sy[0], sx[1], sy[1], sx[2], sy[2]]
        }
    };
    if !matrix.iter().all(|v| v.is_finite()) || crate::sdk::geometry::invert(matrix).is_none() {
        return Err("the fitted map flattens the plane".into());
    }
    let residual = pairs
        .iter()
        .map(|(p, q)| distance(apply(matrix, *p), *q))
        .fold(0.0, f64::max);
    Ok(Fit {
        matrix,
        residual,
        kind: if pairs.len() == 2 {
            "similarity"
        } else {
            "affine"
        },
    })
}

fn solve3(m: [[f64; 3]; 3], v: [f64; 3]) -> Option<[f64; 3]> {
    let det = |m: [[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let d = det(m);
    let scale = m
        .iter()
        .flatten()
        .map(|v| v.abs())
        .fold(0.0, f64::max)
        .max(1e-300);
    if !d.is_finite() || d.abs() <= 1e-12 * scale.powi(3) {
        return None;
    }
    let mut out = [0.0; 3];
    for (k, slot) in out.iter_mut().enumerate() {
        let mut replaced = m;
        for row in 0..3 {
            replaced[row][k] = v[row];
        }
        *slot = det(replaced) / d;
    }
    Some(out)
}

/// The map that turns by `degrees` (clockwise on a y-down page) and scales
/// by `scale`, then moves to `origin`.
pub(crate) fn scale_rotate(scale: f64, degrees: f64, origin: P) -> Matrix {
    let (sin, cos) = degrees.to_radians().sin_cos();
    [
        scale * cos,
        scale * sin,
        -scale * sin,
        scale * cos,
        origin[0],
        origin[1],
    ]
}

/// A subpath flattened in machine units.
pub(crate) struct Flat {
    pub points: Vec<P>,
    /// The largest distance measured between the curve and its chords.
    pub max_deviation: f64,
}

/// How many points `subpath` needs at `tolerance` once taken through
/// `matrix`, without making them: `None` when it would be more than
/// `limit`.
pub(crate) fn count_points(
    subpath: &Subpath,
    matrix: Matrix,
    tolerance: f64,
    limit: usize,
) -> Option<usize> {
    let mut total = 1usize;
    let mut current = apply(matrix, subpath.start);
    for seg in &subpath.segs {
        let (n, end) = divisions(seg, current, matrix, tolerance);
        if !n.is_finite() || n > limit as f64 {
            return None;
        }
        total = total.checked_add(n as usize)?;
        if total > limit {
            return None;
        }
        current = end;
    }
    Some(total)
}

/// How many chords a segment needs so that none strays more than
/// `tolerance` from the curve (the second-derivative bound: a chord over a
/// parameter step `h` strays at most `h^2 / 8` times the largest second
/// derivative), and where the segment ends, in machine units.
fn divisions(seg: &Seg, current: P, matrix: Matrix, tolerance: f64) -> (f64, P) {
    let m = |p: P| apply(matrix, p);
    let norm = |v: P| v[0].hypot(v[1]);
    match seg {
        Seg::Line(p) => (1.0, m(*p)),
        Seg::Quad(c, p) => {
            let (c, p) = (m(*c), m(*p));
            let second = norm([
                2.0 * (current[0] - 2.0 * c[0] + p[0]),
                2.0 * (current[1] - 2.0 * c[1] + p[1]),
            ]);
            ((second / (8.0 * tolerance)).sqrt().ceil().max(1.0), p)
        }
        Seg::Cubic(a, b, p) => {
            let (a, b, p) = (m(*a), m(*b), m(*p));
            let d1 = norm([
                current[0] - 2.0 * a[0] + b[0],
                current[1] - 2.0 * a[1] + b[1],
            ]);
            let d2 = norm([a[0] - 2.0 * b[0] + p[0], a[1] - 2.0 * b[1] + p[1]]);
            let second = 6.0 * d1.max(d2);
            ((second / (8.0 * tolerance)).sqrt().ceil().max(1.0), p)
        }
        Seg::Ellipse {
            center,
            major,
            minor,
            t0,
            t1,
        } => {
            let major = linear(matrix, *major);
            let minor = linear(matrix, *minor);
            let second = (norm(major).powi(2) + norm(minor).powi(2)).sqrt();
            let step = (8.0 * tolerance / second.max(1e-300)).sqrt();
            let n = ((t1 - t0).abs() / step).ceil().max(1.0);
            let end = ellipse_point(m(*center), major, minor, *t1);
            (n, end)
        }
    }
}

fn linear(matrix: Matrix, v: P) -> P {
    [
        matrix[0] * v[0] + matrix[2] * v[1],
        matrix[1] * v[0] + matrix[3] * v[1],
    ]
}

fn ellipse_point(center: P, major: P, minor: P, t: f64) -> P {
    let (sin, cos) = t.sin_cos();
    [
        center[0] + major[0] * cos + minor[0] * sin,
        center[1] + major[1] * cos + minor[1] * sin,
    ]
}

/// The curve of one segment at parameter `t` (0..1), machine units.
fn evaluate(seg: &Seg, current: P, matrix: Matrix, t: f64) -> P {
    let m = |p: P| apply(matrix, p);
    match seg {
        Seg::Line(p) => {
            let p = m(*p);
            [
                current[0] + (p[0] - current[0]) * t,
                current[1] + (p[1] - current[1]) * t,
            ]
        }
        Seg::Quad(c, p) => {
            let (c, p) = (m(*c), m(*p));
            let u = 1.0 - t;
            [
                u * u * current[0] + 2.0 * u * t * c[0] + t * t * p[0],
                u * u * current[1] + 2.0 * u * t * c[1] + t * t * p[1],
            ]
        }
        Seg::Cubic(a, b, p) => {
            let (a, b, p) = (m(*a), m(*b), m(*p));
            let u = 1.0 - t;
            let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            [
                w0 * current[0] + w1 * a[0] + w2 * b[0] + w3 * p[0],
                w0 * current[1] + w1 * a[1] + w2 * b[1] + w3 * p[1],
            ]
        }
        Seg::Ellipse {
            center,
            major,
            minor,
            t0,
            t1,
        } => ellipse_point(
            m(*center),
            linear(matrix, *major),
            linear(matrix, *minor),
            t0 + (t1 - t0) * t,
        ),
    }
}

/// Flattens `subpath` through `matrix` so that no chord strays more than
/// `tolerance`, and measures how far the chords do stray (at the middle and
/// quarter points of every step).
pub(crate) fn flatten(subpath: &Subpath, matrix: Matrix, tolerance: f64) -> Flat {
    let mut points = vec![apply(matrix, subpath.start)];
    let mut current = points[0];
    let mut max_deviation: f64 = 0.0;
    for seg in &subpath.segs {
        let (n, end) = divisions(seg, current, matrix, tolerance);
        let n = n as usize;
        let mut previous = current;
        for k in 1..=n {
            let t = k as f64 / n as f64;
            let point = if k == n {
                end
            } else {
                evaluate(seg, current, matrix, t)
            };
            if !matches!(seg, Seg::Line(_)) {
                for fraction in [0.25, 0.5, 0.75] {
                    let probe =
                        evaluate(seg, current, matrix, (k as f64 - 1.0 + fraction) / n as f64);
                    max_deviation =
                        max_deviation.max(point_segment_distance(probe, previous, point));
                }
            }
            points.push(point);
            previous = point;
        }
        current = end;
    }
    Flat {
        points,
        max_deviation,
    }
}

/// Points along the exact curve, in machine units, `per_segment` per
/// segment: what a traced path is compared with.
pub(crate) fn sample(subpath: &Subpath, matrix: Matrix, per_segment: usize) -> Vec<P> {
    let mut current = apply(matrix, subpath.start);
    let mut out = vec![current];
    for seg in &subpath.segs {
        let n = if matches!(seg, Seg::Line(_)) {
            1
        } else {
            per_segment.max(1)
        };
        for k in 1..=n {
            out.push(evaluate(seg, current, matrix, k as f64 / n as f64));
        }
        current = *out.last().unwrap_or(&current);
    }
    out
}

/// The largest distance from any of `samples` to the polyline `path`.
pub(crate) fn hausdorff_one_way(samples: &[P], path: &[P]) -> f64 {
    if path.len() == 1 {
        return samples
            .iter()
            .map(|p| distance(*p, path[0]))
            .fold(0.0, f64::max);
    }
    // Large inputs are thinned so the comparison stays quick.
    let budget = 4_000_000usize;
    let stride = ((samples.len() * path.len().max(1)) / budget).max(1);
    samples
        .iter()
        .step_by(stride)
        .map(|p| {
            path.windows(2)
                .map(|w| point_segment_distance(*p, w[0], w[1]))
                .fold(f64::INFINITY, f64::min)
        })
        .fold(0.0, f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;
    const IDENTITY_MATRIX: Matrix = crate::ir::IDENTITY;

    #[test]
    fn two_points_fit_a_similarity_and_three_an_affine_map() {
        let pairs = [([0.0, 0.0], [10.0, 20.0]), ([1.0, 0.0], [10.0, 22.0])];
        let fit2 = fit(&pairs, false).unwrap();
        assert_eq!(fit2.kind, "similarity");
        let p = apply(fit2.matrix, [0.0, 1.0]);
        assert!(
            (p[0] - 8.0).abs() < 1e-9 && (p[1] - 20.0).abs() < 1e-9,
            "{p:?}"
        );
        let mirrored = fit(&pairs, true).unwrap();
        let p = apply(mirrored.matrix, [0.0, 1.0]);
        assert!(
            (p[0] - 12.0).abs() < 1e-9 && (p[1] - 20.0).abs() < 1e-9,
            "{p:?}"
        );
        let three = [
            ([0.0, 0.0], [5.0, 100.0]),
            ([100.0, 0.0], [105.0, 100.0]),
            ([0.0, 50.0], [5.0, 50.0]),
        ];
        let fit3 = fit(&three, false).unwrap();
        assert_eq!(fit3.kind, "affine");
        assert!(fit3.residual < 1e-9);
        let collinear = [
            ([0.0, 0.0], [0.0, 0.0]),
            ([1.0, 1.0], [1.0, 1.0]),
            ([2.0, 2.0], [2.0, 2.0]),
        ];
        assert!(fit(&collinear, false).is_err());
    }

    #[test]
    fn a_circle_is_flattened_within_the_tolerance() {
        let circle = Subpath {
            start: [10.0, 0.0],
            segs: vec![Seg::Ellipse {
                center: [0.0, 0.0],
                major: [10.0, 0.0],
                minor: [0.0, 10.0],
                t0: 0.0,
                t1: std::f64::consts::TAU,
            }],
            closed: true,
        };
        for tolerance in [0.5, 0.05, 0.01] {
            let flat = flatten(&circle, IDENTITY_MATRIX, tolerance);
            assert!(
                flat.max_deviation <= tolerance,
                "{tolerance}: {}",
                flat.max_deviation
            );
            assert!(flat.max_deviation > tolerance / 8.0, "not needlessly fine");
            let exact = sample(&circle, IDENTITY_MATRIX, 512);
            assert!(hausdorff_one_way(&exact, &flat.points) <= tolerance * 1.0001);
        }
        assert!(count_points(&circle, IDENTITY_MATRIX, 1e-9, 1000).is_none());
    }
}
