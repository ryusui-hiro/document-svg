//! Distances and containment in the contract's frame, from the SDK's and
//! the fabrication module's geometry.

use super::model::{Geometry, Point};
use crate::fabrication::geometry::segment_distance;
use crate::sdk::geometry::{distance, distance_to_segment, point_in_polygon};

/// Whether `point` is inside `geometry` or within `tolerance` of its edge.
/// Lines and points count as areas `tolerance` wide.
pub(crate) fn inside(geometry: &Geometry, point: Point, tolerance: f64) -> bool {
    match geometry {
        Geometry::Polygon { points } => point_in_polygon(point, points, tolerance),
        Geometry::Polyline { points } => distance_to_polyline(points, point) <= tolerance,
        Geometry::Point { point: centre } => distance(*centre, point) <= tolerance,
    }
}

/// Distance from `point` to the nearest point of `geometry`: 0 inside a
/// polygon.
pub(crate) fn distance_to(geometry: &Geometry, point: Point) -> f64 {
    match geometry {
        Geometry::Polygon { points } => {
            if point_in_polygon(point, points, 0.0) {
                0.0
            } else {
                distance_to_ring(points, point)
            }
        }
        Geometry::Polyline { points } => distance_to_polyline(points, point),
        Geometry::Point { point: centre } => distance(*centre, point),
    }
}

/// Distance between the segment `a`–`b` and `geometry`: 0 when it enters a
/// polygon.
pub(crate) fn segment_distance_to(geometry: &Geometry, a: Point, b: Point) -> f64 {
    match geometry {
        Geometry::Polygon { points } => {
            if point_in_polygon(a, points, 0.0) || point_in_polygon(b, points, 0.0) {
                return 0.0;
            }
            ring_edges(points)
                .map(|(c, d)| segment_distance(a, b, c, d))
                .fold(f64::INFINITY, f64::min)
        }
        Geometry::Polyline { points } => points
            .windows(2)
            .map(|edge| segment_distance(a, b, edge[0], edge[1]))
            .fold(
                points
                    .first()
                    .map_or(f64::INFINITY, |only| distance_to_segment(*only, a, b)),
                f64::min,
            ),
        Geometry::Point { point } => distance_to_segment(*point, a, b),
    }
}

fn ring_edges(points: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    (0..points.len()).map(move |index| (points[index], points[(index + 1) % points.len()]))
}

fn distance_to_ring(points: &[Point], point: Point) -> f64 {
    ring_edges(points)
        .map(|(a, b)| distance_to_segment(point, a, b))
        .fold(f64::INFINITY, f64::min)
}

pub(crate) fn distance_to_polyline(points: &[Point], point: Point) -> f64 {
    if points.len() == 1 {
        return distance(points[0], point);
    }
    points
        .windows(2)
        .map(|edge| distance_to_segment(point, edge[0], edge[1]))
        .fold(f64::INFINITY, f64::min)
}

/// The point a target or a start position stands for: a point itself, or
/// the area centroid of a polygon.
pub(crate) fn anchor(geometry: &Geometry) -> Point {
    match geometry {
        Geometry::Point { point } => *point,
        Geometry::Polygon { points } => crate::fabrication::geometry::centroid(points),
        Geometry::Polyline { points } => points.first().copied().unwrap_or([0.0, 0.0]),
    }
}

/// `sqrt(x² + y²)` with IEEE operations only, so it is the same on every
/// platform.
pub(crate) fn length(x: f64, y: f64) -> f64 {
    (x * x + y * y).sqrt()
}
