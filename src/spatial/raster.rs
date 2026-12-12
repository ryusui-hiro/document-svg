//! Regions in the map frame and the cells they mark.
//!
//! A grid cell `(i, j)` is column `i` from the left and row `j` from the
//! bottom (map +y up); it covers `[ox + i r, ox + (i + 1) r] x
//! [oy + j r, oy + (j + 1) r]`. Two rules decide whether a region marks a
//! cell:
//!
//! - **touch** (walls, obstacles, keepout and unknown areas): the region
//!   overlaps the inside of the cell at all. A wall thinner than a cell
//!   still blocks it.
//! - **centre** (floor and openings): the cell's centre is inside the
//!   region (even-odd over the region's rings).

use crate::fabrication::geometry::point_segment_distance;
use crate::sdk::geometry::Point;

/// Fraction of a cell by which cell boxes are shrunk before an overlap
/// test, so an edge lying exactly on a cell boundary marks neither side.
const SHRINK: f64 = 1e-6;

/// The occupancy grid's placement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Grid {
    pub origin: [f64; 2],
    pub resolution: f64,
    pub width: usize,
    pub height: usize,
}

impl Grid {
    pub fn centre(&self, i: usize, j: usize) -> Point {
        [
            self.origin[0] + (i as f64 + 0.5) * self.resolution,
            self.origin[1] + (j as f64 + 0.5) * self.resolution,
        ]
    }

    /// The cell holding `p`, row counted from the bottom.
    pub fn cell_of(&self, p: Point) -> Option<(usize, usize)> {
        let i = ((p[0] - self.origin[0]) / self.resolution).floor();
        let j = ((p[1] - self.origin[1]) / self.resolution).floor();
        (i >= 0.0 && j >= 0.0 && (i as usize) < self.width && (j as usize) < self.height)
            .then_some((i as usize, j as usize))
    }

    pub fn index(&self, i: usize, j: usize) -> usize {
        j * self.width + i
    }

    /// The cell's box, shrunk, as a counter-clockwise ring.
    pub fn cell_ring(&self, i: usize, j: usize) -> Vec<Point> {
        let e = SHRINK * self.resolution;
        let x0 = self.origin[0] + i as f64 * self.resolution + e;
        let y0 = self.origin[1] + j as f64 * self.resolution + e;
        let x1 = x0 + self.resolution - 2.0 * e;
        let y1 = y0 + self.resolution - 2.0 * e;
        vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
    }
}

/// Rings combined by the even-odd rule.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Shape {
    pub rings: Vec<Vec<Point>>,
    pub bounds: [f64; 4],
}

impl Shape {
    pub fn new(rings: Vec<Vec<Point>>) -> Self {
        let mut bounds = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for p in rings.iter().flatten() {
            bounds[0] = bounds[0].min(p[0]);
            bounds[1] = bounds[1].min(p[1]);
            bounds[2] = bounds[2].max(p[0]);
            bounds[3] = bounds[3].max(p[1]);
        }
        Self { rings, bounds }
    }

    fn edges(&self) -> impl Iterator<Item = (Point, Point)> + '_ {
        self.rings
            .iter()
            .flat_map(|ring| (0..ring.len()).map(move |k| (ring[k], ring[(k + 1) % ring.len()])))
    }

    /// Even-odd containment.
    pub fn contains(&self, p: Point) -> bool {
        let mut inside = false;
        for (a, b) in self.edges() {
            if (a[1] > p[1]) != (b[1] > p[1]) {
                let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                if p[0] < x {
                    inside = !inside;
                }
            }
        }
        inside
    }

    /// Distance from `p` to the nearest edge.
    pub fn boundary_distance(&self, p: Point) -> f64 {
        self.edges()
            .map(|(a, b)| point_segment_distance(p, a, b))
            .fold(f64::INFINITY, f64::min)
    }

    pub fn overlaps_bounds(&self, other: [f64; 4]) -> bool {
        self.bounds[0] <= other[2]
            && self.bounds[2] >= other[0]
            && self.bounds[1] <= other[3]
            && self.bounds[3] >= other[1]
    }

    /// Whether the shape overlaps the inside of the convex,
    /// counter-clockwise polygon `convex`.
    pub fn overlaps_convex(&self, convex: &[Point]) -> bool {
        if convex.len() < 3 {
            return false;
        }
        let bounds = ring_bounds(convex);
        if !self.overlaps_bounds(bounds) {
            return false;
        }
        let scale = (bounds[2] - bounds[0]).max(bounds[3] - bounds[1]);
        let margin = scale * 1e-9;
        if self
            .edges()
            .any(|(a, b)| segment_enters_convex(a, b, convex, margin))
        {
            return true;
        }
        self.contains(centroid(convex))
    }

    /// The area enclosed, by the even-odd rule for nested rings.
    pub fn area(&self) -> f64 {
        // Rings nested an odd number of times are holes.
        let mut total = 0.0;
        for (k, ring) in self.rings.iter().enumerate() {
            let depth = self
                .rings
                .iter()
                .enumerate()
                .filter(|(m, other)| *m != k && ring_contains(other, ring[0]))
                .count();
            let area = signed_area(ring).abs();
            total += if depth % 2 == 0 { area } else { -area };
        }
        total.abs()
    }
}

pub(super) fn ring_bounds(ring: &[Point]) -> [f64; 4] {
    Shape::new(vec![ring.to_vec()]).bounds
}

fn ring_contains(ring: &[Point], p: Point) -> bool {
    Shape::new(vec![ring.to_vec()]).contains(p)
}

pub(super) fn signed_area(ring: &[Point]) -> f64 {
    let mut sum = 0.0;
    for k in 0..ring.len() {
        let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
        sum += a[0] * b[1] - b[0] * a[1];
    }
    sum / 2.0
}

pub(super) fn centroid(ring: &[Point]) -> Point {
    let area = signed_area(ring);
    if area.abs() < 1e-300 {
        let n = ring.len().max(1) as f64;
        let (x, y) = ring
            .iter()
            .fold((0.0, 0.0), |(x, y), p| (x + p[0], y + p[1]));
        return [x / n, y / n];
    }
    let (mut cx, mut cy) = (0.0, 0.0);
    for k in 0..ring.len() {
        let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
        let cross = a[0] * b[1] - b[0] * a[1];
        cx += (a[0] + b[0]) * cross;
        cy += (a[1] + b[1]) * cross;
    }
    [cx / (6.0 * area), cy / (6.0 * area)]
}

/// Whether the ring is convex (and not degenerate).
pub(super) fn is_convex(ring: &[Point]) -> bool {
    let n = ring.len();
    if n < 3 || signed_area(ring).abs() < 1e-300 {
        return false;
    }
    let mut sign = 0.0;
    for k in 0..n {
        let (a, b, c) = (ring[k], ring[(k + 1) % n], ring[(k + 2) % n]);
        let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
        if cross.abs() <= 1e-15 * (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-300) {
            continue;
        }
        if sign == 0.0 {
            sign = cross.signum();
        } else if cross.signum() != sign {
            return false;
        }
    }
    true
}

/// The ring turned counter-clockwise.
pub(super) fn counter_clockwise(mut ring: Vec<Point>) -> Vec<Point> {
    if signed_area(&ring) < 0.0 {
        ring.reverse();
    }
    ring
}

/// Whether the segment `a`-`b` passes through the inside of a convex,
/// counter-clockwise polygon by more than `margin` (Cyrus-Beck).
fn segment_enters_convex(a: Point, b: Point, convex: &[Point], margin: f64) -> bool {
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    let d = [b[0] - a[0], b[1] - a[1]];
    for k in 0..convex.len() {
        let (p, q) = (convex[k], convex[(k + 1) % convex.len()]);
        let edge = [q[0] - p[0], q[1] - p[1]];
        let length = edge[0].hypot(edge[1]);
        if length == 0.0 {
            continue;
        }
        // Inside is to the left: cross(edge, x - p) / |edge| > margin.
        let f = |x: Point| (edge[0] * (x[1] - p[1]) - edge[1] * (x[0] - p[0])) / length - margin;
        let (fa, fd) = (f(a), (edge[0] * d[1] - edge[1] * d[0]) / length);
        if fd == 0.0 {
            if fa <= 0.0 {
                return false;
            }
            continue;
        }
        let t = -fa / fd;
        if fd > 0.0 {
            t0 = t0.max(t);
        } else {
            t1 = t1.min(t);
        }
        if t0 >= t1 {
            return false;
        }
    }
    t1 - t0 > 0.0
}

/// The part of the convex ring on the right of the directed line `p`-`q`,
/// further than `margin` from it (one Sutherland-Hodgman step).
fn clip_right(ring: &[Point], p: Point, q: Point, margin: f64) -> Vec<Point> {
    let edge = [q[0] - p[0], q[1] - p[1]];
    let length = edge[0].hypot(edge[1]).max(1e-300);
    let side = |x: Point| -(edge[0] * (x[1] - p[1]) - edge[1] * (x[0] - p[0])) / length - margin;
    let mut out = Vec::new();
    for k in 0..ring.len() {
        let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
        let (sa, sb) = (side(a), side(b));
        if sa > 0.0 {
            out.push(a);
        }
        if (sa > 0.0) != (sb > 0.0) {
            let t = sa / (sa - sb);
            out.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
        }
    }
    out
}

/// Call `visit(i, j)` for every cell whose centre is inside `shape`.
pub(super) fn for_each_centre(grid: &Grid, shape: &Shape, mut visit: impl FnMut(usize, usize)) {
    let r = grid.resolution;
    let [_, y0, _, y1] = shape.bounds;
    if !(y0.is_finite() && y1.is_finite()) {
        return;
    }
    let j_lo = (((y0 - grid.origin[1]) / r) - 0.5).ceil().max(0.0) as usize;
    let j_hi = ((((y1 - grid.origin[1]) / r) - 0.5).floor()).min(grid.height as f64 - 1.0);
    if j_hi < 0.0 {
        return;
    }
    let j_hi = j_hi as usize;
    let mut crossings = Vec::new();
    for j in j_lo..=j_hi {
        let yc = grid.origin[1] + (j as f64 + 0.5) * r;
        crossings.clear();
        for (a, b) in shape.edges() {
            if (a[1] > yc) != (b[1] > yc) {
                crossings.push(a[0] + (yc - a[1]) * (b[0] - a[0]) / (b[1] - a[1]));
            }
        }
        crossings.sort_by(f64::total_cmp);
        for pair in crossings.chunks_exact(2) {
            let lo = ((pair[0] - grid.origin[0]) / r - 0.5).ceil().max(0.0);
            let hi = ((pair[1] - grid.origin[0]) / r - 0.5).ceil() - 1.0;
            let hi = hi.min(grid.width as f64 - 1.0);
            if hi < lo {
                continue;
            }
            for i in lo as usize..=hi as usize {
                visit(i, j);
            }
        }
    }
}

/// Call `visit(i, j)` for every cell the shape overlaps (touch rule);
/// some cells may be visited more than once.
pub(super) fn for_each_touch(grid: &Grid, shape: &Shape, mut visit: impl FnMut(usize, usize)) {
    for_each_centre(grid, shape, &mut visit);
    let r = grid.resolution;
    let e = SHRINK * r;
    let (ox, oy) = (grid.origin[0], grid.origin[1]);
    for (a, b) in shape.edges() {
        let (ymin, ymax) = (a[1].min(b[1]), a[1].max(b[1]));
        let j_lo = (((ymin - oy) / r).floor() - 1.0).max(0.0) as usize;
        let j_hi = ((ymax - oy) / r).floor() + 1.0;
        if j_hi < 0.0 {
            continue;
        }
        let j_hi = (j_hi as usize).min(grid.height.saturating_sub(1));
        for j in j_lo..=j_hi {
            let s0 = oy + j as f64 * r + e;
            let s1 = oy + (j + 1) as f64 * r - e;
            if ymax < s0 || ymin > s1 {
                continue;
            }
            let (xa, xb) = if a[1] == b[1] {
                (a[0].min(b[0]), a[0].max(b[0]))
            } else {
                let at = |y: f64| {
                    let t = ((y - a[1]) / (b[1] - a[1])).clamp(0.0, 1.0);
                    a[0] + t * (b[0] - a[0])
                };
                let (u, v) = (at(s0), at(s1));
                (u.min(v), u.max(v))
            };
            let lo = ((xa - ox + e) / r - 1.0).ceil().max(0.0);
            let hi = ((xb - ox - e) / r).floor().min(grid.width as f64 - 1.0);
            if hi < lo {
                continue;
            }
            for i in lo as usize..=hi as usize {
                visit(i, j);
            }
        }
    }
}

/// Whether the shape overlaps cell `(i, j)` (touch rule), tested alone.
pub(super) fn touches_cell(grid: &Grid, shape: &Shape, i: usize, j: usize) -> bool {
    shape.overlaps_convex(&grid.cell_ring(i, j))
}

/// Whether every part of `walls` inside cell `(i, j)` lies inside the
/// convex, counter-clockwise `opening`.
pub(super) fn opening_covers(
    grid: &Grid,
    opening: &[Point],
    walls: &[&Shape],
    i: usize,
    j: usize,
) -> bool {
    let cell = grid.cell_ring(i, j);
    let cell_bounds = ring_bounds(&cell);
    let margin = grid.resolution * SHRINK;
    let near: Vec<&&Shape> = walls
        .iter()
        .filter(|w| w.overlaps_bounds(cell_bounds))
        .collect();
    for k in 0..opening.len() {
        let (p, q) = (opening[k], opening[(k + 1) % opening.len()]);
        let outside = clip_right(&cell, p, q, margin);
        if outside.len() < 3 || signed_area(&outside).abs() < 1e-24 {
            continue;
        }
        if near.iter().any(|w| w.overlaps_convex(&outside)) {
            return false;
        }
    }
    true
}

/// The rectangles of a centreline of `thickness`, one per segment, each
/// lengthened by half the thickness at both ends so corners are covered.
pub(super) fn thick_polyline(points: &[Point], closed: bool, thickness: f64) -> Vec<Shape> {
    let half = thickness / 2.0;
    let mut shapes = Vec::new();
    let count = if closed {
        points.len()
    } else {
        points.len().saturating_sub(1)
    };
    if points.len() == 1 {
        let [x, y] = points[0];
        shapes.push(Shape::new(vec![vec![
            [x - half, y - half],
            [x + half, y - half],
            [x + half, y + half],
            [x - half, y + half],
        ]]));
    }
    for k in 0..count {
        let (a, b) = (points[k], points[(k + 1) % points.len()]);
        let length = (b[0] - a[0]).hypot(b[1] - a[1]);
        let (ux, uy) = if length > 0.0 {
            ((b[0] - a[0]) / length, (b[1] - a[1]) / length)
        } else {
            (1.0, 0.0)
        };
        let (nx, ny) = (-uy * half, ux * half);
        let (ex, ey) = (ux * half, uy * half);
        shapes.push(Shape::new(vec![vec![
            [a[0] - ex - nx, a[1] - ey - ny],
            [b[0] + ex - nx, b[1] + ey - ny],
            [b[0] + ex + nx, b[1] + ey + ny],
            [a[0] - ex + nx, a[1] - ey + ny],
        ]]));
    }
    shapes
}

/// A cell well inside the shapes (its whole box inside one of them) for
/// which `accept` holds, preferring cells near `target`. `None` when the
/// shapes are thinner than a cell there or `accept` fails everywhere.
pub(super) fn probe(
    grid: &Grid,
    shapes: &[Shape],
    target: Point,
    accept: impl Fn(usize, usize) -> bool,
) -> Option<(usize, usize)> {
    let r = grid.resolution;
    let inside = |i: usize, j: usize| {
        let c = grid.centre(i, j);
        shapes
            .iter()
            .any(|s| s.contains(c) && s.boundary_distance(c) >= 0.75 * r)
    };
    let try_point = |p: Point| {
        grid.cell_of(p)
            .filter(|&(i, j)| inside(i, j) && accept(i, j))
    };
    // The target and the centre of each shape's largest ring first.
    if let Some(found) = try_point(target) {
        return Some(found);
    }
    for shape in shapes {
        if let Some(ring) = shape
            .rings
            .iter()
            .max_by(|a, b| signed_area(a).abs().total_cmp(&signed_area(b).abs()))
            && let Some(found) = try_point(centroid(ring))
        {
            return Some(found);
        }
    }
    // Then a lattice over the bounds, nearest the target first.
    let mut bounds = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for s in shapes {
        bounds[0] = bounds[0].min(s.bounds[0]);
        bounds[1] = bounds[1].min(s.bounds[1]);
        bounds[2] = bounds[2].max(s.bounds[2]);
        bounds[3] = bounds[3].max(s.bounds[3]);
    }
    let (i0, j0) = (
        ((bounds[0] - grid.origin[0]) / r).floor().max(0.0) as usize,
        ((bounds[1] - grid.origin[1]) / r).floor().max(0.0) as usize,
    );
    let i1 = (((bounds[2] - grid.origin[0]) / r).floor().max(0.0) as usize)
        .min(grid.width.saturating_sub(1));
    let j1 = (((bounds[3] - grid.origin[1]) / r).floor().max(0.0) as usize)
        .min(grid.height.saturating_sub(1));
    if i0 > i1 || j0 > j1 {
        return None;
    }
    let cells = (i1 - i0 + 1) * (j1 - j0 + 1);
    let stride = ((cells as f64 / 40_000.0).sqrt().ceil() as usize).max(1);
    let mut best: Option<(f64, usize, usize)> = None;
    for j in (j0..=j1).step_by(stride) {
        for i in (i0..=i1).step_by(stride) {
            let c = grid.centre(i, j);
            let d = (c[0] - target[0]).hypot(c[1] - target[1]);
            if best.is_some_and(|(b, _, _)| d >= b) {
                continue;
            }
            if inside(i, j) && accept(i, j) {
                best = Some((d, i, j));
            }
        }
    }
    best.map(|(_, i, j)| (i, j))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Grid {
        Grid {
            origin: [0.0, 0.0],
            resolution: 1.0,
            width: 10,
            height: 10,
        }
    }

    fn cells(visit: impl Fn(&mut dyn FnMut(usize, usize))) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        visit(&mut |i, j| out.push((i, j)));
        out.sort_unstable();
        out.dedup();
        out
    }

    #[test]
    fn aligned_square_marks_its_cells_only() {
        let square = Shape::new(vec![vec![[2.0, 2.0], [4.0, 2.0], [4.0, 4.0], [2.0, 4.0]]]);
        let g = grid();
        let touch = cells(|v| for_each_touch(&g, &square, v));
        assert_eq!(touch, vec![(2, 2), (2, 3), (3, 2), (3, 3)]);
        let centre = cells(|v| for_each_centre(&g, &square, v));
        assert_eq!(centre, touch);
    }

    #[test]
    fn a_thin_line_blocks_every_cell_it_crosses() {
        let wall = thick_polyline(&[[0.5, 5.2], [9.5, 5.2]], false, 0.1);
        let g = grid();
        let touch = cells(|v| {
            for s in &wall {
                for_each_touch(&g, s, &mut *v);
            }
        });
        assert_eq!(touch.len(), 10);
        assert!(touch.iter().all(|&(_, j)| j == 5));
        // No centre is inside a wall 0.1 thick.
        assert!(cells(|v| for_each_centre(&g, &wall[0], v)).is_empty());
    }

    #[test]
    fn a_hole_stays_empty() {
        let ring = Shape::new(vec![
            vec![[0.0, 0.0], [6.0, 0.0], [6.0, 6.0], [0.0, 6.0]],
            vec![[2.0, 2.0], [4.0, 2.0], [4.0, 4.0], [2.0, 4.0]],
        ]);
        let centre = cells(|v| for_each_centre(&grid(), &ring, v));
        assert_eq!(centre.len(), 36 - 4);
        assert!(!centre.contains(&(2, 2)));
        assert!((ring.area() - 32.0).abs() < 1e-12);
    }

    #[test]
    fn an_opening_covers_wall_cells_only_where_it_covers_the_wall() {
        let g = grid();
        let wall = Shape::new(vec![vec![[0.0, 4.0], [10.0, 4.0], [10.0, 5.0], [0.0, 5.0]]]);
        let door = counter_clockwise(vec![[3.0, 3.5], [6.0, 3.5], [6.0, 5.5], [3.0, 5.5]]);
        assert!(opening_covers(&g, &door, &[&wall], 4, 4));
        assert!(!opening_covers(&g, &door, &[&wall], 2, 4));
        // A door only as deep as half the wall covers nothing.
        let shallow = counter_clockwise(vec![[3.0, 3.5], [6.0, 3.5], [6.0, 4.5], [3.0, 4.5]]);
        assert!(!opening_covers(&g, &shallow, &[&wall], 4, 4));
    }
}
