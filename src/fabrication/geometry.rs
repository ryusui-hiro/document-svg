//! Plane geometry for closed profiles: areas, containment, segment
//! intersection and distance, and a grid that finds nearby segments without
//! comparing every pair.

use std::collections::{HashMap, HashSet};

pub type Point = [f64; 2];

/// Signed area of a ring: positive for counter-clockwise rings in a y-up
/// frame.
pub fn signed_area(ring: &[Point]) -> f64 {
    let n = ring.len();
    if n < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..n {
        let a = ring[i];
        let b = ring[(i + 1) % n];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    sum / 2.0
}

pub fn perimeter(ring: &[Point]) -> f64 {
    let n = ring.len();
    (0..n).map(|i| distance(ring[i], ring[(i + 1) % n])).sum()
}

/// Area centroid of a ring; the vertex mean for a degenerate one.
pub fn centroid(ring: &[Point]) -> Point {
    let n = ring.len();
    let area = signed_area(ring);
    if n == 0 {
        return [0.0, 0.0];
    }
    if area.abs() < f64::EPSILON {
        let (sx, sy) = ring
            .iter()
            .fold((0.0, 0.0), |(x, y), p| (x + p[0], y + p[1]));
        return [sx / n as f64, sy / n as f64];
    }
    let (mut cx, mut cy) = (0.0, 0.0);
    for i in 0..n {
        let a = ring[i];
        let b = ring[(i + 1) % n];
        let cross = a[0] * b[1] - b[0] * a[1];
        cx += (a[0] + b[0]) * cross;
        cy += (a[1] + b[1]) * cross;
    }
    [cx / (6.0 * area), cy / (6.0 * area)]
}

pub fn distance(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: Point,
    pub max: Point,
}

impl Default for Bounds {
    fn default() -> Self {
        Self::empty()
    }
}

impl Bounds {
    pub fn empty() -> Self {
        Self {
            min: [f64::INFINITY, f64::INFINITY],
            max: [f64::NEG_INFINITY, f64::NEG_INFINITY],
        }
    }

    pub fn add(&mut self, p: Point) {
        self.min[0] = self.min[0].min(p[0]);
        self.min[1] = self.min[1].min(p[1]);
        self.max[0] = self.max[0].max(p[0]);
        self.max[1] = self.max[1].max(p[1]);
    }

    pub fn of<'a>(rings: impl IntoIterator<Item = &'a [Point]>) -> Self {
        let mut bounds = Self::empty();
        for ring in rings {
            for p in ring {
                bounds.add(*p);
            }
        }
        bounds
    }

    pub fn is_valid(&self) -> bool {
        self.min[0].is_finite() && self.max[0] >= self.min[0] && self.max[1] >= self.min[1]
    }

    pub fn width(&self) -> f64 {
        self.max[0] - self.min[0]
    }

    pub fn height(&self) -> f64 {
        self.max[1] - self.min[1]
    }
}

/// Even-odd point in ring test.
pub fn point_in_ring(p: Point, ring: &[Point]) -> bool {
    let n = ring.len();
    let mut inside = false;
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (ring[i], ring[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0];
            if p[0] < x {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

fn orient(a: Point, b: Point, c: Point) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn on_segment(a: Point, b: Point, p: Point) -> bool {
    p[0] <= a[0].max(b[0])
        && p[0] >= a[0].min(b[0])
        && p[1] <= a[1].max(b[1])
        && p[1] >= a[1].min(b[1])
}

/// Whether two closed segments share any point, touching included.
pub fn segments_intersect(a: Point, b: Point, c: Point, d: Point) -> bool {
    let sign = |value: f64| {
        if value > 0.0 {
            1
        } else if value < 0.0 {
            -1
        } else {
            0
        }
    };
    let o1 = sign(orient(a, b, c));
    let o2 = sign(orient(a, b, d));
    let o3 = sign(orient(c, d, a));
    let o4 = sign(orient(c, d, b));
    if o1 != o2 && o3 != o4 {
        return true;
    }
    (o1 == 0 && on_segment(a, b, c))
        || (o2 == 0 && on_segment(a, b, d))
        || (o3 == 0 && on_segment(c, d, a))
        || (o4 == 0 && on_segment(c, d, b))
}

/// Where two segments cross, if they cross at one point.
pub fn intersection_point(a: Point, b: Point, c: Point, d: Point) -> Option<Point> {
    let r = [b[0] - a[0], b[1] - a[1]];
    let s = [d[0] - c[0], d[1] - c[1]];
    let denominator = r[0] * s[1] - r[1] * s[0];
    if denominator.abs() < f64::EPSILON {
        return None;
    }
    let t = ((c[0] - a[0]) * s[1] - (c[1] - a[1]) * s[0]) / denominator;
    Some([a[0] + t * r[0], a[1] + t * r[1]])
}

pub fn point_segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let length = dx * dx + dy * dy;
    if length == 0.0 {
        return distance(p, a);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / length).clamp(0.0, 1.0);
    distance(p, [a[0] + t * dx, a[1] + t * dy])
}

pub fn segment_distance(a: Point, b: Point, c: Point, d: Point) -> f64 {
    if segments_intersect(a, b, c, d) {
        return 0.0;
    }
    point_segment_distance(a, c, d)
        .min(point_segment_distance(b, c, d))
        .min(point_segment_distance(c, a, b))
        .min(point_segment_distance(d, a, b))
}

/// One edge of a ring, named by ring and edge index.
#[derive(Clone, Copy, Debug)]
pub struct Edge {
    pub ring: usize,
    pub index: usize,
    pub a: Point,
    pub b: Point,
}

/// All edges of the rings.
pub fn edges(rings: &[&[Point]]) -> Vec<Edge> {
    let mut out = Vec::new();
    for (ring, points) in rings.iter().enumerate() {
        let n = points.len();
        for index in 0..n {
            out.push(Edge {
                ring,
                index,
                a: points[index],
                b: points[(index + 1) % n],
            });
        }
    }
    out
}

/// Most grid cells along one side, so a huge drawing with a tiny margin
/// cannot allocate without bound.
const MAX_GRID_SIDE: f64 = 2048.0;
/// Most candidate pairs looked at, so a pathological drawing ends with an
/// error instead of running for hours.
pub const MAX_PAIRS: usize = 50_000_000;

/// Pairs of edges whose boxes, grown by `margin`, overlap. Calls `visit`
/// once per pair (i < j); returns false if the pair budget ran out.
pub fn near_pairs(edges: &[Edge], margin: f64, mut visit: impl FnMut(usize, usize)) -> bool {
    if edges.len() < 2 {
        return true;
    }
    let mut bounds = Bounds::empty();
    let mut total = 0.0;
    for edge in edges {
        bounds.add(edge.a);
        bounds.add(edge.b);
        total += distance(edge.a, edge.b);
    }
    let extent = bounds.width().max(bounds.height()).max(f64::MIN_POSITIVE);
    let mean = total / edges.len() as f64;
    let cell = mean
        .max(margin)
        .max(extent / MAX_GRID_SIDE)
        .max(f64::MIN_POSITIVE);
    let key = |x: f64, y: f64| -> (i64, i64) {
        (
            ((x - bounds.min[0]) / cell).floor() as i64,
            ((y - bounds.min[1]) / cell).floor() as i64,
        )
    };
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, edge) in edges.iter().enumerate() {
        let (x0, y0) = key(
            edge.a[0].min(edge.b[0]) - margin,
            edge.a[1].min(edge.b[1]) - margin,
        );
        let (x1, y1) = key(
            edge.a[0].max(edge.b[0]) + margin,
            edge.a[1].max(edge.b[1]) + margin,
        );
        for gx in x0..=x1 {
            for gy in y0..=y1 {
                grid.entry((gx, gy)).or_default().push(i);
            }
        }
    }
    let mut seen: HashSet<(usize, usize)> = HashSet::new();
    let mut budget = MAX_PAIRS;
    let mut cells: Vec<_> = grid.into_iter().collect();
    cells.sort_by_key(|(key, _)| *key);
    for (_, members) in cells {
        for (position, &i) in members.iter().enumerate() {
            for &j in &members[position + 1..] {
                let pair = if i < j { (i, j) } else { (j, i) };
                if !seen.insert(pair) {
                    continue;
                }
                if budget == 0 {
                    return false;
                }
                budget -= 1;
                let (p, q) = (&edges[pair.0], &edges[pair.1]);
                let overlap = p.a[0].min(p.b[0]) - margin <= q.a[0].max(q.b[0])
                    && q.a[0].min(q.b[0]) - margin <= p.a[0].max(p.b[0])
                    && p.a[1].min(p.b[1]) - margin <= q.a[1].max(q.b[1])
                    && q.a[1].min(q.b[1]) - margin <= p.a[1].max(p.b[1]);
                if overlap {
                    visit(pair.0, pair.1);
                }
            }
        }
    }
    true
}

/// A regular polygon on a circle, counter-clockwise, with enough sides that
/// the chord never strays more than `tolerance` inside the circle.
pub fn circle_ring(center: Point, radius: f64, tolerance: f64) -> Vec<Point> {
    let sides = circle_sides(radius, tolerance);
    (0..sides)
        .map(|k| {
            let angle = std::f64::consts::TAU * k as f64 / sides as f64;
            [
                center[0] + radius * angle.cos(),
                center[1] + radius * angle.sin(),
            ]
        })
        .collect()
}

pub fn circle_sides(radius: f64, tolerance: f64) -> usize {
    let ratio = (1.0 - (tolerance / radius).min(1.0)).clamp(-1.0, 1.0);
    let sides = (std::f64::consts::PI / ratio.acos()).ceil();
    if sides.is_finite() {
        (sides as usize).clamp(16, 720)
    } else {
        720
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_area_centroid_and_containment() {
        let square = [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]];
        assert_eq!(signed_area(&square), 4.0);
        assert_eq!(centroid(&square), [1.0, 1.0]);
        assert!(point_in_ring([1.0, 1.0], &square));
        assert!(!point_in_ring([3.0, 1.0], &square));
    }

    #[test]
    fn crossing_touching_and_apart() {
        assert!(segments_intersect(
            [0.0, 0.0],
            [2.0, 2.0],
            [0.0, 2.0],
            [2.0, 0.0]
        ));
        assert!(segments_intersect(
            [0.0, 0.0],
            [2.0, 0.0],
            [1.0, 0.0],
            [1.0, 1.0]
        ));
        assert!(!segments_intersect(
            [0.0, 0.0],
            [1.0, 0.0],
            [0.0, 1.0],
            [1.0, 1.0]
        ));
        assert_eq!(
            segment_distance([0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]),
            1.0
        );
    }

    #[test]
    fn circle_chords_stay_within_tolerance() {
        let ring = circle_ring([0.0, 0.0], 10.0, 0.01);
        let n = ring.len() as f64;
        let sagitta = 10.0 * (1.0 - (std::f64::consts::PI / n).cos());
        assert!(sagitta <= 0.01 + 1e-12, "{sagitta}");
    }
}
