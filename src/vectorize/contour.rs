//! Sub-pixel iso-contour tracing, corner-aware cubic Bézier fitting and
//! compact SVG path encoding for raster vectorization.
//!
//! The pipeline differs from bitmap tracers that first threshold an image to
//! one bit and then follow pixel edges:
//!
//! 1. Contours are marching-squares iso-lines of the grayscale field itself,
//!    so the anti-aliasing and scan blur around an edge place it with
//!    sub-pixel accuracy instead of on the pixel grid.
//! 2. Each loop is split at corners detected from its own turning angle, and
//!    every smooth run between them is fitted with least-squares cubic Bézier
//!    segments (after P. J. Schneider, *An Algorithm for Automatically Fitting
//!    Digitized Curves*, Graphics Gems, 1990) with Newton reparameterization,
//!    splitting only where the error budget is exceeded. Smooth joins share a
//!    centred tangent, so the outline stays G1-continuous away from corners.
//! 3. The result is written as relative path data in whole quarter-pixel
//!    units (the path carries a `scale(1/4)` transform), which needs neither
//!    decimal points nor leading zeros and keeps every vertex within 1/8 pixel.
//!    Positions are rounded absolutely and the deltas taken between rounded
//!    points, so rounding never accumulates along a path; repeated commands,
//!    redundant separators and zero-length moves are omitted, and axis-aligned
//!    lines use `h`/`v`.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use crate::error::{Error, Result};

pub(crate) type Point = [f64; 2];

/// Multiplicative hash for the dense integer edge identifiers used below.
#[derive(Default)]
struct EdgeHasher(u64);

impl Hasher for EdgeHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01B3);
        }
    }

    fn write_u64(&mut self, value: u64) {
        let mixed = value.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = mixed ^ (mixed >> 29);
    }
}

type EdgeMap<V> = HashMap<u64, V, BuildHasherDefault<EdgeHasher>>;

/// Traces the closed zero lines of a field sampled at pixel centres.
///
/// A pixel is inside where its value is negative. The image is padded with
/// outside values, so every loop is closed, and loops are oriented
/// consistently, so nested loops alternate between filled regions and holes
/// under the even-odd rule. `budget` caps the contour vertices of a whole page
/// and is decremented as vertices are found.
pub(crate) fn iso_contours(
    width: usize,
    height: usize,
    value: impl Fn(usize, usize) -> f32,
    budget: &mut usize,
) -> Result<Vec<Vec<Point>>> {
    let level = 0.0f32;
    let grid_width = width + 2;
    let grid_height = height + 2;
    let sample = |i: usize, j: usize| -> f32 {
        if i == 0 || j == 0 || i > width || j > height {
            255.0
        } else {
            value(i - 1, j - 1)
        }
    };
    let vertical_offset = ((grid_width - 1) * grid_height) as u64;
    let horizontal_edge = |i: usize, j: usize| (j * (grid_width - 1) + i) as u64;
    let vertical_edge = |i: usize, j: usize| vertical_offset + (j * grid_width + i) as u64;

    let mut next: EdgeMap<u64> = EdgeMap::default();
    let mut position: EdgeMap<Point> = EdgeMap::default();
    let mut starts: Vec<u64> = Vec::new();
    let mut link = |from: u64, to: u64, starts: &mut Vec<u64>, budget: &mut usize| -> Result<()> {
        if *budget == 0 {
            return Err(Error::LimitExceeded(
                "raster vectorization exceeds its contour vertex budget".into(),
            ));
        }
        *budget -= 1;
        next.insert(from, to);
        starts.push(from);
        Ok(())
    };

    let mut row_above: Vec<f32> = (0..grid_width).map(|i| sample(i, 0)).collect();
    let mut row_below: Vec<f32> = vec![0.0; grid_width];
    for j in 0..grid_height - 1 {
        for (i, value) in row_below.iter_mut().enumerate() {
            *value = sample(i, j + 1);
        }
        for i in 0..grid_width - 1 {
            // Corners clockwise on screen: top-left, top-right, bottom-right,
            // bottom-left; edge k joins corner k to corner k + 1.
            let values = [
                row_above[i],
                row_above[i + 1],
                row_below[i + 1],
                row_below[i],
            ];
            let inside = values.map(|value| value < level);
            if inside.iter().all(|&flag| flag == inside[0]) {
                continue;
            }
            let corners = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)];
            let edges = [
                horizontal_edge(i, j),
                vertical_edge(i + 1, j),
                horizontal_edge(i, j + 1),
                vertical_edge(i, j),
            ];
            let mut crossings = [(0u64, false); 4];
            let mut count = 0;
            for k in 0..4 {
                let k1 = (k + 1) % 4;
                if inside[k] == inside[k1] {
                    continue;
                }
                let t = f64::from(((level - values[k]) / (values[k1] - values[k])).clamp(0.0, 1.0));
                let (ax, ay) = (corners[k].0 as f64 - 0.5, corners[k].1 as f64 - 0.5);
                let (bx, by) = (corners[k1].0 as f64 - 0.5, corners[k1].1 as f64 - 0.5);
                position
                    .entry(edges[k])
                    .or_insert([ax + (bx - ax) * t, ay + (by - ay) * t]);
                crossings[count] = (edges[k], inside[k1]);
                count += 1;
            }
            let mut links = [(0u64, 0u64); 2];
            let mut link_count = 1;
            if count == 2 {
                links[0] = if crossings[0].1 {
                    (crossings[0].0, crossings[1].0)
                } else {
                    (crossings[1].0, crossings[0].0)
                };
            } else {
                // Saddle: crossings alternate entering/leaving. Rotate so the
                // first one enters, then decide from the cell centre whether
                // the two inside corners are joined.
                let rotation = if crossings[0].1 { 0 } else { 1 };
                let at = |m: usize| crossings[(rotation + m) % 4].0;
                let centre = values.iter().sum::<f32>() / 4.0;
                links = if centre < level {
                    [(at(0), at(3)), (at(2), at(1))]
                } else {
                    [(at(0), at(1)), (at(2), at(3))]
                };
                link_count = 2;
            }
            for &(from, to) in &links[..link_count] {
                link(from, to, &mut starts, budget)?;
            }
        }
        std::mem::swap(&mut row_above, &mut row_below);
    }

    let mut loops = Vec::new();
    for &start in &starts {
        if !next.contains_key(&start) {
            continue;
        }
        let mut contour = Vec::new();
        let mut current = start;
        while let Some(following) = next.remove(&current) {
            if let Some(&point) = position.get(&current) {
                contour.push(point);
            }
            current = following;
            if current == start {
                break;
            }
        }
        if contour.len() >= 3 {
            loops.push(contour);
        }
    }
    Ok(loops)
}

/// The part of a closed polygon inside an axis-aligned rectangle
/// `[left, top, right, bottom]` (Sutherland-Hodgman). A side may be infinite
/// to leave the polygon unclipped there. The rectangle is convex, so clipping
/// each loop on its own keeps what the even-odd rule fills inside it; where a
/// loop runs along a side the result has zero-width spurs, which fill nothing.
/// Edges are split so no two consecutive vertices are more than a pixel apart.
pub(crate) fn clip_to_rect(points: &[Point], bounds: [f64; 4]) -> Vec<Point> {
    let [left, top, right, bottom] = bounds;
    let mut polygon = points.to_vec();
    let sides: [(usize, f64, bool); 4] = [
        (0, left, true),
        (0, right, false),
        (1, top, true),
        (1, bottom, false),
    ];
    for (axis, limit, keep_above) in sides {
        if !limit.is_finite() || polygon.is_empty() {
            continue;
        }
        let inside = |point: &Point| {
            if keep_above {
                point[axis] >= limit
            } else {
                point[axis] <= limit
            }
        };
        let mut clipped = Vec::with_capacity(polygon.len() + 4);
        for (index, &current) in polygon.iter().enumerate() {
            let previous = polygon[(index + polygon.len() - 1) % polygon.len()];
            let (now_in, was_in) = (inside(&current), inside(&previous));
            if now_in != was_in {
                let t = (limit - previous[axis]) / (current[axis] - previous[axis]);
                let mut crossing = add(previous, scale(sub(current, previous), t));
                crossing[axis] = limit;
                clipped.push(crossing);
            }
            if now_in {
                clipped.push(current);
            }
        }
        polygon = clipped;
    }
    polygon.dedup();
    while polygon.len() > 1 && polygon.first() == polygon.last() {
        polygon.pop();
    }
    if polygon.len() < 3 || polygon_area(&polygon).abs() < 1e-12 {
        return Vec::new();
    }
    // A side can cut a long straight edge into the loop. Contour vertices are
    // about a pixel apart, and the curve fitter measures its error only at
    // vertices, so give the new edges vertices as dense; otherwise a fitted
    // curve may bow away from the side between two distant ones.
    let mut dense = Vec::with_capacity(polygon.len());
    for (index, &point) in polygon.iter().enumerate() {
        let next = polygon[(index + 1) % polygon.len()];
        let pieces = length(sub(next, point)).ceil().max(1.0) as usize;
        for piece in 0..pieces {
            dense.push(add(
                point,
                scale(sub(next, point), piece as f64 / pieces as f64),
            ));
        }
    }
    dense
}

/// How much of each pixel of a `width` x `height` grid the closed loops
/// cover, from 0 to 1, row by row: the exact area an anti-aliasing renderer
/// would fill.
///
/// Each edge adds its signed area to an accumulation buffer, which a running
/// sum then turns into coverage (as font rasterizers do). That counts winding
/// rather than parity, which is the same here because nested contour loops
/// alternate in orientation. Points outside the grid are clamped onto its
/// edges, which leaves the coverage inside unchanged.
pub(crate) fn area_coverage(loops: &[Vec<Point>], width: usize, height: usize) -> Vec<f32> {
    let mut accumulation = vec![0f32; width * height + 2];
    let (right, bottom) = (width as f64, height as f64);
    for points in loops {
        for (index, &a) in points.iter().enumerate() {
            let b = points[(index + 1) % points.len()];
            let clamp = |point: Point| [point[0].clamp(0.0, right), point[1]];
            accumulate_edge(&mut accumulation, width, bottom, clamp(a), clamp(b));
        }
    }
    let mut sum = 0f32;
    accumulation[..width * height]
        .iter()
        .map(|&delta| {
            sum += delta;
            sum.abs().min(1.0)
        })
        .collect()
}

fn accumulate_edge(accumulation: &mut [f32], width: usize, bottom: f64, a: Point, b: Point) {
    if (a[1] - b[1]).abs() <= f64::EPSILON {
        return;
    }
    let (direction, top, low) = if a[1] < b[1] {
        (1.0, a, b)
    } else {
        (-1.0, b, a)
    };
    let slope = (low[0] - top[0]) / (low[1] - top[1]);
    let mut x = top[0];
    if top[1] < 0.0 {
        x -= top[1] * slope;
    }
    let first = top[1].max(0.0) as usize;
    let last = low[1].ceil().min(bottom).max(0.0) as usize;
    for row in first..last {
        let start = row * width;
        let height = ((row + 1) as f64).min(low[1]) - (row as f64).max(top[1]);
        let next = x + slope * height;
        let signed = (height * direction) as f32;
        let (x0, x1) = if x < next { (x, next) } else { (next, x) };
        let x0_floor = x0.floor();
        let x0_cell = x0_floor as usize;
        let x1_ceil = x1.ceil();
        let x1_cell = x1_ceil as usize;
        if x1_cell <= x0_cell + 1 {
            let middle = (0.5 * (x + next) - x0_floor) as f32;
            accumulation[start + x0_cell] += signed - signed * middle;
            accumulation[start + x0_cell + 1] += signed * middle;
        } else {
            let inverse = (1.0 / (x1 - x0)) as f32;
            let x0_fraction = (x0 - x0_floor) as f32;
            let first_area = 0.5 * inverse * (1.0 - x0_fraction) * (1.0 - x0_fraction);
            let x1_fraction = (x1 - x1_ceil + 1.0) as f32;
            let last_area = 0.5 * inverse * x1_fraction * x1_fraction;
            accumulation[start + x0_cell] += signed * first_area;
            if x1_cell == x0_cell + 2 {
                accumulation[start + x0_cell + 1] += signed * (1.0 - first_area - last_area);
            } else {
                let second_area = inverse * (1.5 - x0_fraction);
                accumulation[start + x0_cell + 1] += signed * (second_area - first_area);
                for cell in x0_cell + 2..x1_cell - 1 {
                    accumulation[start + cell] += signed * inverse;
                }
                let before_last = second_area + (x1_cell - x0_cell - 3) as f32 * inverse;
                accumulation[start + x1_cell - 1] += signed * (1.0 - before_last - last_area);
            }
            accumulation[start + x1_cell] += signed * last_area;
        }
        x = next;
    }
}

/// Which pixel centres of a `width` x `height` grid the closed loops cover
/// under the even-odd rule, row by row.
#[cfg(test)]
pub(crate) fn even_odd_coverage(loops: &[Vec<Point>], width: usize, height: usize) -> Vec<bool> {
    let mut crossings: Vec<Vec<f64>> = vec![Vec::new(); height];
    for points in loops {
        for (index, &a) in points.iter().enumerate() {
            let b = points[(index + 1) % points.len()];
            if a[1] == b[1] {
                continue;
            }
            let (low, high) = if a[1] < b[1] { (a, b) } else { (b, a) };
            // Rows whose centre y + 0.5 lies in [low, high).
            let first = (low[1] - 0.5).ceil().max(0.0);
            let last = (high[1] - 0.5).ceil().min(height as f64);
            let mut row = first;
            while row < last {
                let y = row + 0.5;
                let x = low[0] + (y - low[1]) / (high[1] - low[1]) * (high[0] - low[0]);
                crossings[row as usize].push(x);
                row += 1.0;
            }
        }
    }
    let mut covered = vec![false; width * height];
    for (row, xs) in crossings.iter_mut().enumerate() {
        xs.sort_by(f64::total_cmp);
        for pair in xs.chunks_exact(2) {
            // Centres x + 0.5 in [pair[0], pair[1]).
            let from = ((pair[0] - 0.5).ceil().max(0.0) as usize).min(width);
            let to = ((pair[1] - 0.5).ceil().max(0.0) as usize).min(width);
            if from < to {
                covered[row * width + from..row * width + to].fill(true);
            }
        }
    }
    covered
}

/// Signed shoelace area of a closed polygon.
pub(crate) fn polygon_area(points: &[Point]) -> f64 {
    let mut twice = 0.0;
    for (index, a) in points.iter().enumerate() {
        let b = points[(index + 1) % points.len()];
        twice += a[0] * b[1] - b[0] * a[1];
    }
    twice / 2.0
}

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}

fn add(a: Point, b: Point) -> Point {
    [a[0] + b[0], a[1] + b[1]]
}

fn scale(a: Point, factor: f64) -> Point {
    [a[0] * factor, a[1] * factor]
}

fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn length(a: Point) -> f64 {
    dot(a, a).sqrt()
}

fn normalize(a: Point) -> Point {
    let len = length(a);
    if len > 1e-12 {
        scale(a, 1.0 / len)
    } else {
        [0.0, 0.0]
    }
}

/// A turn sharper than this (cosine of the angle between the incoming and
/// outgoing chords) marks a corner; about 70 degrees.
const CORNER_COSINE: f64 = 0.34;
/// Loops with fewer vertices than this are written as polygons.
const MIN_FITTED_VERTICES: usize = 8;
/// Loops with fewer vertices than this may be written as polygons when that
/// is shorter than curves.
const MAX_POLYGON_VERTICES: usize = 32;

/// Fits one closed contour and appends it to `writer`.
pub(crate) fn fit_loop(points: &[Point], tolerance: f64, writer: &mut PathWriter) {
    let n = points.len();
    if n < 3 {
        return;
    }
    // A small loop is often shorter as a plain polygon than as curves: a
    // cubic costs six numbers where a vertex costs two. Both stay within the
    // same tolerance, so the shorter one is written. Larger loops are always
    // curves, which stay smooth however far the page is zoomed.
    let polygon = (n < MAX_POLYGON_VERTICES).then(|| {
        let mut polygon = writer.fork();
        let vertices = simplify_closed(points, tolerance);
        polygon.move_to(vertices[0]);
        for &vertex in &vertices[1..] {
            polygon.line_to(vertex);
        }
        polygon.close();
        polygon
    });
    if n < MIN_FITTED_VERTICES {
        writer.absorb(polygon.expect("small loops have a polygon"));
        return;
    }
    let mut curves = writer.fork();
    fit_curves(points, tolerance, &mut curves);
    match polygon {
        Some(polygon) if polygon.data.len() <= curves.data.len() => writer.absorb(polygon),
        _ => writer.absorb(curves),
    }
}

/// Douglas-Peucker simplification of a closed polygon: the vertices kept are
/// a subset of the originals and every dropped one lies within `tolerance` of
/// the result. The loop is anchored at its first vertex and the vertex
/// farthest from it, so it can never collapse below a sliver.
pub(crate) fn simplify_closed(points: &[Point], tolerance: f64) -> Vec<Point> {
    let n = points.len();
    let far = (1..n)
        .max_by(|&a, &b| {
            length(sub(points[a], points[0])).total_cmp(&length(sub(points[b], points[0])))
        })
        .unwrap_or(0);
    let mut keep = vec![false; n + 1];
    keep[0] = true;
    keep[far] = true;
    keep[n] = true;
    let at = |index: usize| points[index % n];
    let mut pending = vec![(0usize, far), (far, n)];
    while let Some((start, end)) = pending.pop() {
        let (a, b) = (at(start), at(end));
        let chord = sub(b, a);
        let chord_length = length(chord);
        let mut worst = (tolerance, None);
        for index in start + 1..end {
            let offset = sub(at(index), a);
            let distance = if chord_length < 1e-9 {
                length(offset)
            } else {
                let along = (dot(offset, chord) / (chord_length * chord_length)).clamp(0.0, 1.0);
                length(sub(offset, scale(chord, along)))
            };
            if distance > worst.0 {
                worst = (distance, Some(index));
            }
        }
        if let Some(index) = worst.1 {
            keep[index] = true;
            pending.push((start, index));
            pending.push((index, end));
        }
    }
    let mut vertices: Vec<Point> = (0..n).filter(|&index| keep[index]).map(at).collect();
    if vertices.len() < 3 {
        // Two anchors only: the loop is a sliver thinner than the tolerance.
        // Keep the vertex farthest from the chord so it still has an inside.
        let (a, b) = (points[0], points[far]);
        let chord = normalize(sub(b, a));
        let third = (1..n)
            .filter(|&index| index != far)
            .max_by(|&i, &j| {
                let off = |k: usize| {
                    let offset = sub(points[k], a);
                    (offset[0] * chord[1] - offset[1] * chord[0]).abs()
                };
                off(i).total_cmp(&off(j))
            })
            .expect("a loop has at least three vertices");
        vertices = if third < far {
            vec![a, points[third], b]
        } else {
            vec![a, b, points[third]]
        };
    }
    vertices
}

/// Fits one closed contour with corner-aware cubic Bézier curves.
fn fit_curves(points: &[Point], tolerance: f64, writer: &mut PathWriter) {
    let n = points.len();
    let at = |index: isize| points[index.rem_euclid(n as isize) as usize];

    // Corner candidates from the turn between chords two vertices away, which
    // sees through the chamfer marching squares cuts into a sharp corner;
    // keep only the sharpest vertex of each run of candidates.
    let cosines: Vec<f64> = (0..n as isize)
        .map(|i| {
            let incoming = normalize(sub(at(i), at(i - 2)));
            let outgoing = normalize(sub(at(i + 2), at(i)));
            dot(incoming, outgoing)
        })
        .collect();
    let mut corners: Vec<usize> = Vec::new();
    for i in 0..n {
        if cosines[i] >= CORNER_COSINE {
            continue;
        }
        let previous = cosines[(i + n - 1) % n];
        let following = cosines[(i + 1) % n];
        if cosines[i] <= previous && cosines[i] < following {
            corners.push(i);
        }
    }

    let (splits, smooth_splits) = if corners.is_empty() {
        (vec![0, n / 2], true)
    } else {
        (corners, false)
    };
    let tangent_out = |index: usize| -> Point {
        let i = index as isize;
        if smooth_splits {
            normalize(sub(at(i + 1), at(i - 1)))
        } else {
            normalize(sub(at(i + 1), at(i)))
        }
    };
    let tangent_in = |index: usize| -> Point {
        let i = index as isize;
        if smooth_splits {
            normalize(sub(at(i - 1), at(i + 1)))
        } else {
            normalize(sub(at(i - 1), at(i)))
        }
    };

    writer.move_to(points[splits[0]]);
    let tolerance_squared = tolerance * tolerance;
    let mut chain = Vec::new();
    for (k, &start) in splits.iter().enumerate() {
        let end = splits[(k + 1) % splits.len()];
        let span = if end > start {
            end - start
        } else {
            end + n - start
        };
        chain.clear();
        chain.extend((0..=span).map(|offset| points[(start + offset) % n]));
        fit_cubic(
            &chain,
            tangent_out(start),
            tangent_in(end),
            tolerance_squared,
            writer,
            0,
        );
    }
    writer.close();
}

fn bezier(control: &[Point; 4], t: f64) -> Point {
    let s = 1.0 - t;
    let b0 = s * s * s;
    let b1 = 3.0 * s * s * t;
    let b2 = 3.0 * s * t * t;
    let b3 = t * t * t;
    [
        control[0][0] * b0 + control[1][0] * b1 + control[2][0] * b2 + control[3][0] * b3,
        control[0][1] * b0 + control[1][1] * b1 + control[2][1] * b2 + control[3][1] * b3,
    ]
}

const MAX_FIT_DEPTH: usize = 48;

fn fit_cubic(
    points: &[Point],
    tangent_start: Point,
    tangent_end: Point,
    tolerance_squared: f64,
    writer: &mut PathWriter,
    depth: usize,
) {
    let first = points[0];
    let last = points[points.len() - 1];
    if points.len() == 2 || depth >= MAX_FIT_DEPTH {
        let third = length(sub(last, first)) / 3.0;
        writer.curve_to(
            add(first, scale(tangent_start, third)),
            add(last, scale(tangent_end, third)),
            last,
        );
        return;
    }

    let mut parameters = chord_length_parameters(points);
    let mut control = generate_bezier(points, &parameters, tangent_start, tangent_end);
    let (mut error, mut split) = max_error(points, &control, &parameters);
    if error < tolerance_squared {
        writer.curve_to(control[1], control[2], control[3]);
        return;
    }
    if error < tolerance_squared * 4.0 {
        for _ in 0..4 {
            reparameterize(points, &mut parameters, &control);
            control = generate_bezier(points, &parameters, tangent_start, tangent_end);
            (error, split) = max_error(points, &control, &parameters);
            if error < tolerance_squared {
                writer.curve_to(control[1], control[2], control[3]);
                return;
            }
        }
    }

    let centre = normalize(sub(points[split - 1], points[split + 1]));
    fit_cubic(
        &points[..=split],
        tangent_start,
        centre,
        tolerance_squared,
        writer,
        depth + 1,
    );
    fit_cubic(
        &points[split..],
        scale(centre, -1.0),
        tangent_end,
        tolerance_squared,
        writer,
        depth + 1,
    );
}

fn chord_length_parameters(points: &[Point]) -> Vec<f64> {
    let mut parameters = Vec::with_capacity(points.len());
    let mut total = 0.0;
    parameters.push(0.0);
    for pair in points.windows(2) {
        total += length(sub(pair[1], pair[0]));
        parameters.push(total);
    }
    if total > 0.0 {
        for value in &mut parameters {
            *value /= total;
        }
    }
    parameters
}

fn generate_bezier(
    points: &[Point],
    parameters: &[f64],
    tangent_start: Point,
    tangent_end: Point,
) -> [Point; 4] {
    let first = points[0];
    let last = points[points.len() - 1];
    let (mut c00, mut c01, mut c11, mut x0, mut x1) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (point, &t) in points.iter().zip(parameters) {
        let s = 1.0 - t;
        let b0 = s * s * s;
        let b1 = 3.0 * s * s * t;
        let b2 = 3.0 * s * t * t;
        let b3 = t * t * t;
        let a0 = scale(tangent_start, b1);
        let a1 = scale(tangent_end, b2);
        c00 += dot(a0, a0);
        c01 += dot(a0, a1);
        c11 += dot(a1, a1);
        let residual = sub(*point, add(scale(first, b0 + b1), scale(last, b2 + b3)));
        x0 += dot(a0, residual);
        x1 += dot(a1, residual);
    }
    let determinant = c00 * c11 - c01 * c01;
    let chord = length(sub(last, first));
    let epsilon = 1e-6 * chord;
    let (mut alpha_start, mut alpha_end) = if determinant.abs() > 1e-12 {
        (
            (x0 * c11 - x1 * c01) / determinant,
            (c00 * x1 - c01 * x0) / determinant,
        )
    } else {
        (0.0, 0.0)
    };
    if alpha_start < epsilon
        || alpha_end < epsilon
        || alpha_start > chord * 2.0
        || alpha_end > chord * 2.0
    {
        alpha_start = chord / 3.0;
        alpha_end = chord / 3.0;
    }
    [
        first,
        add(first, scale(tangent_start, alpha_start)),
        add(last, scale(tangent_end, alpha_end)),
        last,
    ]
}

fn max_error(points: &[Point], control: &[Point; 4], parameters: &[f64]) -> (f64, usize) {
    let mut worst = 0.0;
    let mut split = points.len() / 2;
    for index in 1..points.len() - 1 {
        let offset = sub(bezier(control, parameters[index]), points[index]);
        let distance = dot(offset, offset);
        if distance >= worst {
            worst = distance;
            split = index;
        }
    }
    (worst, split.clamp(1, points.len() - 2))
}

fn reparameterize(points: &[Point], parameters: &mut [f64], control: &[Point; 4]) {
    let first_derivative = [
        scale(sub(control[1], control[0]), 3.0),
        scale(sub(control[2], control[1]), 3.0),
        scale(sub(control[3], control[2]), 3.0),
    ];
    let second_derivative = [
        scale(sub(first_derivative[1], first_derivative[0]), 2.0),
        scale(sub(first_derivative[2], first_derivative[1]), 2.0),
    ];
    for (point, t) in points.iter().zip(parameters.iter_mut()) {
        let u = *t;
        let s = 1.0 - u;
        let q = bezier(control, u);
        let q1 = add(
            add(
                scale(first_derivative[0], s * s),
                scale(first_derivative[1], 2.0 * s * u),
            ),
            scale(first_derivative[2], u * u),
        );
        let q2 = add(
            scale(second_derivative[0], s),
            scale(second_derivative[1], u),
        );
        let difference = sub(q, *point);
        let denominator = dot(q1, q1) + dot(difference, q2);
        if denominator.abs() > 1e-12 {
            *t = (u - dot(difference, q1) / denominator).clamp(0.0, 1.0);
        }
    }
}

/// Control points closer than this to their chord make a straight segment,
/// unless the writer is told otherwise.
const STRAIGHT_TOLERANCE: f64 = 0.12;

/// Straight pieces a recorded curve is flattened into.
const CURVE_SAMPLES: usize = 8;

/// Path units per pixel unless the writer is told otherwise: coordinates are
/// written as integers in this unit and the path is drawn with a matching
/// `scale(1 / units)`.
pub(crate) const PATH_UNITS_PER_PIXEL: f64 = 4.0;

/// Writes compact relative SVG path data in integer units of a fraction of a
/// pixel.
pub(crate) struct PathWriter {
    /// Units per pixel.
    units: f64,
    /// Control points closer than this to their chord make a straight segment.
    straight: f64,
    data: String,
    current: (i64, i64),
    current_exact: Point,
    start: (i64, i64),
    start_exact: Point,
    last_command: u8,
    commands: usize,
    /// When recording, the closed loops written so far, in pixels: every
    /// vertex as rounded to the grid and every curve flattened, so the
    /// outline can be compared with the image without parsing the path.
    outline: Option<Vec<Vec<Point>>>,
}

impl Default for PathWriter {
    fn default() -> Self {
        Self::new(PATH_UNITS_PER_PIXEL, STRAIGHT_TOLERANCE)
    }
}

impl PathWriter {
    /// A writer of integers in `units` per pixel that writes a curve as a
    /// line when its control points are within `straight` pixels of the chord.
    pub(crate) fn new(units: f64, straight: f64) -> Self {
        Self {
            units,
            straight,
            data: String::new(),
            current: (0, 0),
            current_exact: [0.0, 0.0],
            start: (0, 0),
            start_exact: [0.0, 0.0],
            last_command: 0,
            commands: 0,
            outline: None,
        }
    }

    /// Also keeps the geometry written, for [`Self::take_outline`].
    pub(crate) fn recording(mut self) -> Self {
        self.outline = Some(Vec::new());
        self
    }

    /// The loops written so far when recording; empty otherwise.
    pub(crate) fn take_outline(&mut self) -> Vec<Vec<Point>> {
        self.outline
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    fn pixel(&self, point: (i64, i64)) -> Point {
        [point.0 as f64 / self.units, point.1 as f64 / self.units]
    }

    fn record(&mut self, point: (i64, i64)) {
        let point = self.pixel(point);
        if let Some(ring) = self.outline.as_mut().and_then(|loops| loops.last_mut()) {
            ring.push(point);
        }
    }

    fn quantize(&self, point: Point) -> (i64, i64) {
        (
            (point[0] * self.units).round() as i64,
            (point[1] * self.units).round() as i64,
        )
    }

    pub(crate) fn commands(&self) -> usize {
        self.commands
    }

    /// An empty writer that continues from this one's position, for trying
    /// out one way of writing the next closed loop. Only valid between loops:
    /// a loop starts with an explicit `m`, so what the fork writes does not
    /// depend on the characters before it.
    fn fork(&self) -> PathWriter {
        debug_assert!(self.last_command == 0 || self.last_command == b'z');
        PathWriter {
            units: self.units,
            straight: self.straight,
            data: String::new(),
            current: self.current,
            current_exact: self.current_exact,
            start: self.start,
            start_exact: self.start_exact,
            last_command: self.last_command,
            commands: 0,
            outline: self.outline.as_ref().map(|_| Vec::new()),
        }
    }

    /// Appends what a fork of this writer wrote and takes over its position.
    fn absorb(&mut self, fork: PathWriter) {
        self.data.push_str(&fork.data);
        self.commands += fork.commands;
        self.current = fork.current;
        self.current_exact = fork.current_exact;
        self.start = fork.start;
        self.start_exact = fork.start_exact;
        self.last_command = fork.last_command;
        if let (Some(loops), Some(forked)) = (self.outline.as_mut(), fork.outline) {
            loops.extend(forked);
        }
    }

    pub(crate) fn finish(self) -> String {
        self.data
    }

    fn command(&mut self, command: u8) {
        let implicit =
            self.last_command == command || (command == b'l' && self.last_command == b'm');
        if !implicit {
            self.data.push(command as char);
        }
        self.last_command = command;
        self.commands += 1;
    }

    fn number(&mut self, value: i64) {
        if value >= 0
            && self
                .data
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_digit())
        {
            self.data.push(' ');
        }
        self.data.push_str(&value.to_string());
    }

    fn delta(&mut self, target: (i64, i64)) {
        self.number(target.0 - self.current.0);
        self.number(target.1 - self.current.1);
    }

    pub(crate) fn move_to(&mut self, point: Point) {
        let target = self.quantize(point);
        self.command(b'm');
        self.delta(target);
        self.current = target;
        self.current_exact = point;
        self.start = target;
        self.start_exact = point;
        let start = self.pixel(target);
        if let Some(loops) = self.outline.as_mut() {
            loops.push(vec![start]);
        }
    }

    pub(crate) fn line_to(&mut self, point: Point) {
        let target = self.quantize(point);
        if target == self.current {
            return;
        }
        // `h`/`v` cannot follow a moveto implicitly, so only use them once a
        // segment has been drawn.
        if self.last_command != b'm' && target.1 == self.current.1 {
            self.command(b'h');
            self.number(target.0 - self.current.0);
        } else if self.last_command != b'm' && target.0 == self.current.0 {
            self.command(b'v');
            self.number(target.1 - self.current.1);
        } else {
            self.command(b'l');
            self.delta(target);
        }
        self.record(target);
        self.current = target;
        self.current_exact = point;
    }

    pub(crate) fn curve_to(&mut self, control_start: Point, control_end: Point, point: Point) {
        let chord = sub(point, self.current_exact);
        let chord_length = length(chord);
        let off_chord = |control: Point| -> f64 {
            let offset = sub(control, self.current_exact);
            if chord_length < 1e-9 {
                length(offset)
            } else {
                (offset[0] * chord[1] - offset[1] * chord[0]).abs() / chord_length
            }
        };
        if off_chord(control_start) < self.straight && off_chord(control_end) < self.straight {
            self.line_to(point);
            return;
        }
        let target = self.quantize(point);
        let first = self.quantize(control_start);
        let second = self.quantize(control_end);
        self.command(b'c');
        let origin = self.current;
        for control in [first, second, target] {
            self.number(control.0 - origin.0);
            self.number(control.1 - origin.1);
        }
        if self.outline.is_some() {
            let control = [origin, first, second, target].map(|point| self.pixel(point));
            for step in 1..=CURVE_SAMPLES {
                let sample = bezier(&control, step as f64 / CURVE_SAMPLES as f64);
                if let Some(ring) = self.outline.as_mut().and_then(|loops| loops.last_mut()) {
                    ring.push(sample);
                }
            }
        }
        self.current = target;
        self.current_exact = point;
    }

    pub(crate) fn close(&mut self) {
        self.data.push('z');
        self.last_command = b'z';
        self.commands += 1;
        self.current = self.start;
        self.current_exact = self.start_exact;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_dark_pixel_gives_one_closed_loop_around_its_centre() {
        let mut values = [255u8; 9];
        values[4] = 0;
        let mut budget = 1_000;
        let loops = iso_contours(
            3,
            3,
            |x, y| f32::from(values[y * 3 + x]) - 128.0,
            &mut budget,
        )
        .unwrap();
        assert_eq!(loops.len(), 1);
        let area = polygon_area(&loops[0]).abs();
        assert!(area > 0.3 && area < 1.0, "area {area}");
        for point in &loops[0] {
            assert!((point[0] - 1.5).abs() <= 0.51 && (point[1] - 1.5).abs() <= 0.51);
        }
    }

    #[test]
    fn anti_aliasing_moves_the_edge_by_a_sub_pixel_amount() {
        // A vertical edge: dark, a 25 % gray, white. The 128 iso-line lies a
        // fraction of a pixel to the right of the dark column's centre.
        let values = [0u8, 64, 255, 0, 64, 255, 0, 64, 255];
        let mut budget = 1_000;
        let loops = iso_contours(
            3,
            3,
            |x, y| f32::from(values[y * 3 + x]) - 128.0,
            &mut budget,
        )
        .unwrap();
        let right = loops[0].iter().map(|p| p[0]).fold(f64::MIN, f64::max);
        assert!(
            (right - (1.5 + 64.0 / 191.0)).abs() < 1e-3,
            "edge at {right}"
        );
    }

    #[test]
    fn the_vertex_budget_is_enforced() {
        let values = [0u8; 16];
        let mut budget = 2;
        assert!(matches!(
            iso_contours(
                4,
                4,
                |x, y| f32::from(values[y * 4 + x]) - 128.0,
                &mut budget
            ),
            Err(Error::LimitExceeded(_))
        ));
    }

    #[test]
    fn path_data_is_relative_compact_and_free_of_rounding_drift() {
        let mut writer = PathWriter::default();
        writer.move_to([1.04, 2.0]);
        writer.line_to([1.5, 2.1]);
        writer.line_to([2.0, 2.1]);
        writer.line_to([2.0, 1.5]);
        writer.line_to([0.0, 0.0]);
        writer.close();
        writer.move_to([10.0, 10.0]);
        writer.line_to([10.0, 10.0]);
        // Quarter-pixel units: (1.04, 2) rounds to (4, 8), and the deltas are
        // taken between rounded points.
        assert_eq!(writer.finish(), "m4 8 2 0h2v-2l-8-6zm36 32");
    }

    #[test]
    fn a_small_square_is_written_as_a_four_vertex_polygon() {
        // Eight samples around a 2x2 square: the corners are all that is
        // needed, and four lines are shorter than any curves.
        let square: Vec<Point> = [
            [0.0, 0.0],
            [1.0, 0.0],
            [2.0, 0.0],
            [2.0, 1.0],
            [2.0, 2.0],
            [1.0, 2.0],
            [0.0, 2.0],
            [0.0, 1.0],
        ]
        .into_iter()
        .map(|[x, y]| [x + 5.0, y + 5.0])
        .collect();
        let mut writer = PathWriter::default();
        fit_loop(&square, 0.25, &mut writer);
        let data = writer.finish();
        assert!(!data.contains('c'), "{data}");
        assert_eq!(data, "m20 20 8 0v8h-8z");
    }

    #[test]
    fn simplifying_never_flattens_a_sliver_to_nothing() {
        let sliver = [[0.0, 0.0], [5.0, 0.1], [10.0, 0.0], [5.0, -0.1]];
        let kept = simplify_closed(&sliver, 0.25);
        assert_eq!(kept.len(), 3);
        assert!(polygon_area(&kept).abs() > 0.0);
    }

    #[test]
    fn a_circle_is_fitted_with_few_curves_close_to_the_samples() {
        let samples: Vec<Point> = (0..200)
            .map(|i| {
                let angle = i as f64 / 200.0 * std::f64::consts::TAU;
                [50.0 + 30.0 * angle.cos(), 50.0 + 30.0 * angle.sin()]
            })
            .collect();
        let mut writer = PathWriter::default();
        fit_loop(&samples, 0.25, &mut writer);
        let commands = writer.commands();
        let data = writer.finish();
        assert!(data.contains('c'));
        assert!(commands <= 12, "{commands} commands: {data}");
    }
}
