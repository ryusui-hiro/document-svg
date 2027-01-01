//! Hatch patterns: families of parallel lines, clipped to the hatched area.

use super::curve::Point;
use super::geometry::{BBox, deg_to_rad};
use super::types::HatchLine;

/// A hatch denser than this is filled with a lighter tone instead.
pub(super) const MAX_HATCH_DASHES: usize = 60_000;

/// The dashes of a pattern inside the area the loops enclose, each from one
/// point to another. `None` where there would be too many to draw.
///
/// Areas count as AutoCAD's "Normal" style does: every other one, from the
/// outside in, is hatched.
pub(super) fn dashes(loops: &[Vec<Point>], lines: &[HatchLine]) -> Option<Vec<(Point, Point)>> {
    let mut bbox = BBox::new();
    for (x, y) in loops.iter().flatten() {
        bbox.update(*x, *y);
    }
    if !bbox.is_valid() {
        return Some(Vec::new());
    }
    let mut result = Vec::new();
    let edges: Vec<(Point, Point)> = loops
        .iter()
        .filter(|points| points.len() > 1)
        .flat_map(|points| {
            points
                .iter()
                .copied()
                .zip(points.iter().copied().cycle().skip(1))
                .take(points.len())
        })
        .collect();
    let edge_count = edges.len().max(1);
    for line in lines {
        hatch_family(&bbox, &edges, edge_count, line, &mut result)?;
    }
    Some(result)
}

fn hatch_family(
    bbox: &BBox,
    edges: &[(Point, Point)],
    edge_count: usize,
    line: &HatchLine,
    result: &mut Vec<(Point, Point)>,
) -> Option<()> {
    let (sin, cos) = deg_to_rad(line.angle_deg).sin_cos();
    // Along the lines, and across them, from the base point.
    let along = |p: Point| (p.0 - line.base.0) * cos + (p.1 - line.base.1) * sin;
    let across = |p: Point| (p.1 - line.base.1) * cos - (p.0 - line.base.0) * sin;
    let step = line.offset.1 * cos - line.offset.0 * sin;
    let shift = line.offset.0 * cos + line.offset.1 * sin;
    let corners = [
        (bbox.min_x, bbox.min_y),
        (bbox.max_x, bbox.min_y),
        (bbox.max_x, bbox.max_y),
        (bbox.min_x, bbox.max_y),
    ];
    let low = corners.iter().map(|p| across(*p)).fold(f64::MAX, f64::min);
    let high = corners.iter().map(|p| across(*p)).fold(f64::MIN, f64::max);
    if step.abs() < 1e-12 || !step.is_finite() || !shift.is_finite() {
        return Some(());
    }
    let (first, last) = {
        let (a, b) = (low / step, high / step);
        (a.min(b).ceil(), a.max(b).floor())
    };
    let count = last - first + 1.0;
    if count <= 0.0 {
        return Some(());
    }
    // Every line is tested against every edge.
    if count > MAX_HATCH_DASHES as f64 || count * edge_count as f64 > 4e7 {
        return None;
    }
    let turned: Vec<(Point, Point)> = edges
        .iter()
        .map(|(a, b)| ((along(*a), across(*a)), (along(*b), across(*b))))
        .collect();
    let period: f64 = line.dashes.iter().map(|dash| dash.abs()).sum();
    let mut crossings: Vec<f64> = Vec::new();
    for index in 0..count as usize {
        let number = first + index as f64;
        let level = number * step;
        crossings.clear();
        for (a, b) in &turned {
            // Half open, so that a corner on the line counts once.
            if (a.1 <= level) != (b.1 <= level) {
                crossings.push(a.0 + (level - a.1) / (b.1 - a.1) * (b.0 - a.0));
            }
        }
        crossings.sort_by(f64::total_cmp);
        let place = |t: f64| {
            (
                line.base.0 + t * cos - level * sin,
                line.base.1 + t * sin + level * cos,
            )
        };
        for pair in crossings.chunks_exact(2) {
            let (start, end) = (pair[0], pair[1]);
            if line.dashes.is_empty() || period <= 0.0 {
                result.push((place(start), place(end)));
            } else {
                if (end - start) / period * line.dashes.len() as f64 > MAX_HATCH_DASHES as f64 {
                    return None;
                }
                let origin = number * shift;
                let mut at = origin + ((start - origin) / period).floor() * period;
                while at < end {
                    for dash in &line.dashes {
                        let next = at + dash.abs();
                        if *dash >= 0.0 && next >= start && at <= end {
                            result.push((place(at.max(start)), place(next.min(end))));
                        }
                        at = next;
                    }
                }
            }
            if result.len() > MAX_HATCH_DASHES {
                return None;
            }
        }
    }
    Some(())
}

/// Joins the edges of a boundary into closed loops. Files list them in
/// order, but some of them run backwards.
pub(super) fn join_edges(edges: Vec<Vec<Point>>) -> Vec<Vec<Point>> {
    let near = |a: Point, b: Point, size: f64| (a.0 - b.0).hypot(a.1 - b.1) <= size;
    let mut bbox = BBox::new();
    for (x, y) in edges.iter().flatten() {
        bbox.update(*x, *y);
    }
    let size = if bbox.is_valid() {
        bbox.width().hypot(bbox.height()) * 1e-4
    } else {
        0.0
    };
    let mut loops: Vec<Vec<Point>> = Vec::new();
    let mut current: Vec<Point> = Vec::new();
    for mut edge in edges {
        let (Some(&start), Some(&end)) = (edge.first(), edge.last()) else {
            continue;
        };
        if let (Some(&first), Some(&last)) = (current.first(), current.last()) {
            if near(first, last, size) && current.len() > 2 {
                loops.push(std::mem::take(&mut current));
            } else if !near(last, start, size) {
                if near(last, end, size) {
                    edge.reverse();
                } else if near(first, start, size) || near(first, end, size) {
                    // The first edge was the one that ran backwards.
                    current.reverse();
                    if near(first, end, size) {
                        edge.reverse();
                    }
                }
            }
        }
        if current.is_empty() {
            current = edge;
        } else {
            current.extend(edge.into_iter().skip(1));
        }
    }
    if current.len() > 2 {
        loops.push(current);
    }
    loops
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQUARE: [Point; 4] = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
    const HOLE: [Point; 4] = [(4.0, 4.0), (6.0, 4.0), (6.0, 6.0), (4.0, 6.0)];

    fn level(offset: f64, dashes: &[f64]) -> HatchLine {
        HatchLine {
            angle_deg: 0.0,
            base: (0.0, 0.5),
            offset: (0.0, offset),
            dashes: dashes.to_vec(),
        }
    }

    #[test]
    fn lines_stop_at_the_boundary_and_at_a_hole() {
        let result = dashes(&[SQUARE.to_vec(), HOLE.to_vec()], &[level(1.0, &[])]).unwrap();
        // Ten lines, of which two are cut in two by the hole.
        assert_eq!(result.len(), 12);
        assert!(result.contains(&((0.0, 4.5), (4.0, 4.5))));
        assert!(result.contains(&((6.0, 4.5), (10.0, 4.5))));
    }

    #[test]
    fn dashes_keep_their_place_from_line_to_line() {
        let mut line = level(1.0, &[1.0, -1.0]);
        line.offset = (1.0, 1.0);
        let result = dashes(&[SQUARE.to_vec()], &[line]).unwrap();
        assert!(result.contains(&((0.0, 0.5), (1.0, 0.5))));
        assert!(result.contains(&((1.0, 1.5), (2.0, 1.5))));
    }

    #[test]
    fn a_pattern_too_dense_to_draw_is_given_up() {
        assert!(dashes(&[SQUARE.to_vec()], &[level(1e-6, &[])]).is_none());
    }

    #[test]
    fn edges_that_run_backwards_still_make_a_loop() {
        let loops = join_edges(vec![
            vec![(0.0, 0.0), (10.0, 0.0)],
            vec![(10.0, 10.0), (10.0, 0.0)],
            vec![(10.0, 10.0), (0.0, 10.0)],
            vec![(0.0, 0.0), (0.0, 10.0)],
        ]);
        assert_eq!(loops.len(), 1);
        assert_eq!(loops[0].first(), loops[0].last());
    }
}
