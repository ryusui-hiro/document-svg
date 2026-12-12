//! Points, rectangles, matrices and the coordinate spaces annotations use.
//!
//! Every space is defined by one affine matrix to **page points**: the page
//! measured in points (1/72 inch) from its top-left corner, x to the right
//! and y down. That is the space of [`crate::ir`] and of the `viewBox` of
//! every page docsvg writes. A point in another space is taken to page
//! points with [`space_to_page`] and back with its inverse, so a round trip
//! only loses what floating point loses.

use serde::{Deserialize, Serialize};

use crate::ir::{IDENTITY, Matrix, compose, transform_point};

use super::manifest::PageManifest;

/// A point as `[x, y]`.
pub type Point = [f64; 2];

/// An axis-aligned rectangle in some coordinate space.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    /// The rectangle from `x0, y0` to `x1, y1`, in either order.
    #[must_use]
    pub fn from_corners(x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        Self {
            x: x0.min(x1),
            y: y0.min(y1),
            width: (x1 - x0).abs(),
            height: (y1 - y0).abs(),
        }
    }

    /// The smallest rectangle around `points`, or `None` when there are none
    /// or one is not finite.
    #[must_use]
    pub fn around(points: &[Point]) -> Option<Self> {
        let mut bounds = Bounds::default();
        for point in points {
            bounds.add(*point);
        }
        bounds.rect()
    }

    #[must_use]
    pub fn right(&self) -> f64 {
        self.x + self.width
    }

    #[must_use]
    pub fn bottom(&self) -> f64 {
        self.y + self.height
    }

    #[must_use]
    pub fn area(&self) -> f64 {
        self.width.max(0.0) * self.height.max(0.0)
    }

    /// The four corners, clockwise from the top-left.
    #[must_use]
    pub fn corners(&self) -> [Point; 4] {
        [
            [self.x, self.y],
            [self.right(), self.y],
            [self.right(), self.bottom()],
            [self.x, self.bottom()],
        ]
    }

    #[must_use]
    pub fn union(&self, other: &Rect) -> Rect {
        Rect::from_corners(
            self.x.min(other.x),
            self.y.min(other.y),
            self.right().max(other.right()),
            self.bottom().max(other.bottom()),
        )
    }

    /// The overlap of two rectangles, or `None` when they do not overlap.
    /// Rectangles that only touch overlap in a line of no area.
    #[must_use]
    pub fn intersection(&self, other: &Rect) -> Option<Rect> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        (x1 >= x0 && y1 >= y0).then(|| Rect::from_corners(x0, y0, x1, y1))
    }

    /// Whether `point` is inside or on the edge, `tolerance` points out.
    #[must_use]
    pub fn contains_point(&self, point: Point, tolerance: f64) -> bool {
        point[0] >= self.x - tolerance
            && point[0] <= self.right() + tolerance
            && point[1] >= self.y - tolerance
            && point[1] <= self.bottom() + tolerance
    }

    /// Whether `other` lies inside this rectangle, `tolerance` points out.
    #[must_use]
    pub fn contains_rect(&self, other: &Rect, tolerance: f64) -> bool {
        other.x >= self.x - tolerance
            && other.y >= self.y - tolerance
            && other.right() <= self.right() + tolerance
            && other.bottom() <= self.bottom() + tolerance
    }

    /// Intersection over union, from 0 (apart) to 1 (the same rectangle).
    #[must_use]
    pub fn iou(&self, other: &Rect) -> f64 {
        let overlap = self.intersection(other).map_or(0.0, |rect| rect.area());
        let union = self.area() + other.area() - overlap;
        if union <= 0.0 {
            // Two rectangles of no area: the same when they coincide.
            return if self == other { 1.0 } else { 0.0 };
        }
        overlap / union
    }

    /// The largest distance between matching edges: how far two boxes for
    /// the same thing disagree, in their own unit.
    #[must_use]
    pub fn max_edge_distance(&self, other: &Rect) -> f64 {
        [
            (self.x - other.x).abs(),
            (self.y - other.y).abs(),
            (self.right() - other.right()).abs(),
            (self.bottom() - other.bottom()).abs(),
        ]
        .into_iter()
        .fold(0.0, f64::max)
    }

    /// This rectangle with every corner taken through `matrix`, and the
    /// box around them.
    #[must_use]
    pub fn transformed(&self, matrix: Matrix) -> (Rect, [Point; 4]) {
        let quad = self.corners().map(|point| apply(matrix, point));
        (
            Rect::around(&quad).unwrap_or(Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            }),
            quad,
        )
    }

    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
    }
}

/// Grows to hold the points added to it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bounds {
    min: Point,
    max: Point,
    empty: bool,
    finite: bool,
}

impl Default for Bounds {
    fn default() -> Self {
        Self {
            min: [f64::INFINITY; 2],
            max: [f64::NEG_INFINITY; 2],
            empty: true,
            finite: true,
        }
    }
}

impl Bounds {
    pub(crate) fn add(&mut self, point: Point) {
        if !(point[0].is_finite() && point[1].is_finite()) {
            self.finite = false;
            return;
        }
        self.empty = false;
        self.min = [self.min[0].min(point[0]), self.min[1].min(point[1])];
        self.max = [self.max[0].max(point[0]), self.max[1].max(point[1])];
    }

    pub(crate) fn rect(&self) -> Option<Rect> {
        (!self.empty && self.finite)
            .then(|| Rect::from_corners(self.min[0], self.min[1], self.max[0], self.max[1]))
    }
}

/// `point` taken through `matrix`.
#[must_use]
pub fn apply(matrix: Matrix, point: Point) -> Point {
    let (x, y) = transform_point(matrix, point[0], point[1]);
    [x, y]
}

/// The matrix that undoes `matrix`, or `None` when it flattens the plane.
#[must_use]
pub fn invert(matrix: Matrix) -> Option<Matrix> {
    let [a, b, c, d, e, f] = matrix;
    let determinant = a * d - b * c;
    if !determinant.is_finite() || determinant.abs() < 1e-12 {
        return None;
    }
    let inverse = [
        d / determinant,
        -b / determinant,
        -c / determinant,
        a / determinant,
        (c * f - d * e) / determinant,
        (b * e - a * f) / determinant,
    ];
    inverse
        .iter()
        .all(|value| value.is_finite())
        .then_some(inverse)
}

/// `then` applied after `first`.
#[must_use]
pub fn then(first: Matrix, then: Matrix) -> Matrix {
    compose(then, first)
}

/// Twice the signed area of a polygon: positive when its points run
/// clockwise on a y-down page.
fn doubled_signed_area(points: &[Point]) -> f64 {
    let mut sum = 0.0;
    for (index, point) in points.iter().enumerate() {
        let next = points[(index + 1) % points.len()];
        sum += point[0] * next[1] - next[0] * point[1];
    }
    sum
}

/// The area of a simple polygon.
#[must_use]
pub fn polygon_area(points: &[Point]) -> f64 {
    if points.len() < 3 {
        return 0.0;
    }
    doubled_signed_area(points).abs() / 2.0
}

/// Whether `point` is inside the polygon (even-odd rule) or within
/// `tolerance` of one of its edges.
#[must_use]
pub fn point_in_polygon(point: Point, polygon: &[Point], tolerance: f64) -> bool {
    if polygon.len() < 3 {
        return polygon
            .windows(2)
            .any(|edge| distance_to_segment(point, edge[0], edge[1]) <= tolerance)
            || polygon
                .first()
                .is_some_and(|only| distance(point, *only) <= tolerance);
    }
    let mut inside = false;
    let mut previous = polygon[polygon.len() - 1];
    for &current in polygon {
        if distance_to_segment(point, previous, current) <= tolerance {
            return true;
        }
        if (current[1] > point[1]) != (previous[1] > point[1]) {
            let crossing = (previous[0] - current[0]) * (point[1] - current[1])
                / (previous[1] - current[1])
                + current[0];
            if point[0] < crossing {
                inside = !inside;
            }
        }
        previous = current;
    }
    inside
}

/// The distance between two points.
#[must_use]
pub fn distance(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The distance from `point` to the segment from `a` to `b`.
#[must_use]
pub fn distance_to_segment(point: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx * dx + dy * dy;
    if length <= 0.0 {
        return distance(point, a);
    }
    let t = (((point[0] - a[0]) * dx + (point[1] - a[1]) * dy) / length).clamp(0.0, 1.0);
    distance(point, [a[0] + t * dx, a[1] + t * dy])
}

/// The page-space box of path data `d` drawn through `matrix`, and whether
/// it is exact. Curves are bounded at their true extremes, arcs through the
/// cubic curves SVG readers turn them into; `None` when `d` draws nothing
/// or does not parse.
#[must_use]
pub fn path_bounds(d: &str, matrix: Matrix) -> Option<(Rect, bool)> {
    use svgtypes::{SimplePathSegment, SimplifyingPathParser};
    let mut bounds = Bounds::default();
    let mut current = [0.0, 0.0];
    let mut exact = true;
    for segment in SimplifyingPathParser::from(d) {
        let Ok(segment) = segment else {
            // A path that stops parsing is drawn up to the error.
            exact = false;
            break;
        };
        match segment {
            SimplePathSegment::MoveTo { x, y } | SimplePathSegment::LineTo { x, y } => {
                current = apply(matrix, [x, y]);
                bounds.add(current);
            }
            SimplePathSegment::CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                let points = [
                    current,
                    apply(matrix, [x1, y1]),
                    apply(matrix, [x2, y2]),
                    apply(matrix, [x, y]),
                ];
                cubic_bounds(points, &mut bounds);
                current = points[3];
            }
            SimplePathSegment::Quadratic { x1, y1, x, y } => {
                let control = apply(matrix, [x1, y1]);
                let end = apply(matrix, [x, y]);
                // The same curve as a cubic.
                let points = [
                    current,
                    [
                        current[0] + 2.0 / 3.0 * (control[0] - current[0]),
                        current[1] + 2.0 / 3.0 * (control[1] - current[1]),
                    ],
                    [
                        end[0] + 2.0 / 3.0 * (control[0] - end[0]),
                        end[1] + 2.0 / 3.0 * (control[1] - end[1]),
                    ],
                    end,
                ];
                cubic_bounds(points, &mut bounds);
                current = end;
            }
            SimplePathSegment::ClosePath => {}
        }
    }
    bounds.rect().map(|rect| (rect, exact))
}

/// Adds the end points and the extremes of a cubic Bézier curve.
fn cubic_bounds(points: [Point; 4], bounds: &mut Bounds) {
    bounds.add(points[0]);
    bounds.add(points[3]);
    for axis in 0..2 {
        let [p0, p1, p2, p3] = points.map(|point| point[axis]);
        // The derivative is a quadratic a t^2 + b t + c.
        let a = -p0 + 3.0 * p1 - 3.0 * p2 + p3;
        let b = 2.0 * (p0 - 2.0 * p1 + p2);
        let c = p1 - p0;
        let mut roots = [None, None];
        if a.abs() < 1e-12 {
            if b.abs() > 1e-12 {
                roots[0] = Some(-c / b);
            }
        } else {
            let discriminant = b * b - 4.0 * a * c;
            if discriminant >= 0.0 {
                let root = discriminant.sqrt();
                roots = [Some((-b + root) / (2.0 * a)), Some((-b - root) / (2.0 * a))];
            }
        }
        for t in roots.into_iter().flatten() {
            if t > 0.0 && t < 1.0 {
                bounds.add(cubic_point(points, t));
            }
        }
    }
}

fn cubic_point(points: [Point; 4], t: f64) -> Point {
    let u = 1.0 - t;
    let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    let mut point = [0.0, 0.0];
    for (weight, control) in weights.iter().zip(points) {
        point[0] += weight * control[0];
        point[1] += weight * control[1];
    }
    point
}

/// A coordinate space an annotation's geometry can be written in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CoordinateSpace {
    /// Page points, top-left origin, y down: the canonical space.
    #[default]
    PagePt,
    /// 0..1 of the page's width and height, top-left origin, y down.
    Normalized,
    /// The user space of the page SVG docsvg wrote, as a browser reports it
    /// for a click on that SVG (`viewBox` units).
    SvgUser,
    /// Device pixels of a rendering of the whole page; needs a [`Viewport`].
    Pixel,
    /// The source document's own space, when the page records one: PDF user
    /// space (y up, CropBox and /Rotate applied), DXF model space, or the
    /// user space of an SVG input.
    Source,
}

impl CoordinateSpace {
    /// Every space, in the order they are listed in the schema.
    pub const ALL: [CoordinateSpace; 5] = [
        CoordinateSpace::PagePt,
        CoordinateSpace::Normalized,
        CoordinateSpace::SvgUser,
        CoordinateSpace::Pixel,
        CoordinateSpace::Source,
    ];

    /// The name used in JSON, such as `page-pt`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            CoordinateSpace::PagePt => "page-pt",
            CoordinateSpace::Normalized => "normalized",
            CoordinateSpace::SvgUser => "svg-user",
            CoordinateSpace::Pixel => "pixel",
            CoordinateSpace::Source => "source",
        }
    }
}

/// How a page was shown, for coordinates in [`CoordinateSpace::Pixel`].
///
/// `width` and `height` are the CSS size of the whole rendered page, so the
/// zoom is `width / page width`. Pixel coordinates are device pixels:
/// CSS pixels times `device_pixel_ratio`. Coordinates relative to a scrolled
/// or panned view must have the scroll offset added first.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Viewport {
    pub width: f64,
    pub height: f64,
    #[serde(default = "one")]
    pub device_pixel_ratio: f64,
}

fn one() -> f64 {
    1.0
}

/// The matrix that takes a point in `space` to page points on `page`.
///
/// # Errors
///
/// When `space` is `pixel` and no usable `viewport` is given, or `source`
/// on a page whose reader records no source space.
pub fn space_to_page(
    page: &PageManifest,
    space: CoordinateSpace,
    viewport: Option<&Viewport>,
) -> Result<Matrix, String> {
    match space {
        CoordinateSpace::PagePt => Ok(IDENTITY),
        CoordinateSpace::Normalized => Ok(page.transforms.page_to_normalized_inverse()),
        CoordinateSpace::SvgUser => Ok(page.transforms.svg_user_to_page),
        CoordinateSpace::Pixel => {
            let viewport = viewport.ok_or("pixel coordinates need a viewport")?;
            let usable = |value: f64| value.is_finite() && value > 0.0;
            if !(usable(viewport.width)
                && usable(viewport.height)
                && usable(viewport.device_pixel_ratio))
            {
                return Err(
                    "the viewport width, height and devicePixelRatio must be positive".into(),
                );
            }
            Ok([
                page.width / (viewport.width * viewport.device_pixel_ratio),
                0.0,
                0.0,
                page.height / (viewport.height * viewport.device_pixel_ratio),
                0.0,
                0.0,
            ])
        }
        CoordinateSpace::Source => page
            .source_space
            .as_ref()
            .map(|space| space.to_page)
            .ok_or_else(|| {
                format!(
                    "{} records no source coordinate space; use page-pt or normalized",
                    page.page_id
                )
            }),
    }
}

/// The matrix that takes device pixels of a page a viewer shows turned by
/// `rotation` degrees clockwise (0, 90, 180 or 270) to page points.
///
/// `viewport` is the CSS size of the page as shown, after the turn (a
/// portrait page turned by 90 is shown landscape), and its device pixel
/// ratio; pixels are measured from the top-left corner of the shown page,
/// with any scroll offset already added. With `rotation` 0 this is the
/// matrix of [`CoordinateSpace::Pixel`]. Zoom and device pixel ratio only
/// scale the pixels, so the same place on the page comes back at any zoom.
///
/// # Errors
///
/// When the page size or the viewport is not positive, or the rotation is
/// not a multiple of 90.
pub fn view_to_page(
    page_width: f64,
    page_height: f64,
    viewport: &Viewport,
    rotation: i32,
) -> Result<Matrix, String> {
    let usable = |value: f64| value.is_finite() && value > 0.0;
    if !(usable(page_width) && usable(page_height)) {
        return Err("the page width and height must be positive".into());
    }
    if !(usable(viewport.width) && usable(viewport.height) && usable(viewport.device_pixel_ratio)) {
        return Err("the viewport width, height and devicePixelRatio must be positive".into());
    }
    let (w, h) = (page_width, page_height);
    let sx = 1.0 / (viewport.width * viewport.device_pixel_ratio);
    let sy = 1.0 / (viewport.height * viewport.device_pixel_ratio);
    match rotation.rem_euclid(360) {
        0 => Ok([w * sx, 0.0, 0.0, h * sy, 0.0, 0.0]),
        // Turned clockwise: the page's left edge is shown at the top.
        90 => Ok([0.0, -h * sx, w * sy, 0.0, 0.0, h]),
        180 => Ok([-w * sx, 0.0, 0.0, -h * sy, w, h]),
        270 => Ok([0.0, h * sx, -w * sy, 0.0, w, 0.0]),
        other => Err(format!(
            "a view turns the page by 0, 90, 180 or 270 degrees, not {other}"
        )),
    }
}

/// The matrix that takes page points on `page` to `space`.
///
/// # Errors
///
/// As [`space_to_page`], and when that matrix cannot be inverted.
pub fn page_to_space(
    page: &PageManifest,
    space: CoordinateSpace,
    viewport: Option<&Viewport>,
) -> Result<Matrix, String> {
    let forward = space_to_page(page, space, viewport)?;
    invert(forward).ok_or_else(|| format!("the {} matrix cannot be inverted", space.name()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverting_and_composing_matrices_round_trips() {
        let matrix = compose(
            [0.0, 1.0, -1.0, 0.0, 30.0, 5.0],
            [2.0, 0.0, 0.5, 3.0, -7.0, 11.0],
        );
        let inverse = invert(matrix).unwrap();
        let point = apply(inverse, apply(matrix, [12.5, -3.25]));
        assert!(distance(point, [12.5, -3.25]) < 1e-9);
        assert!(invert([1.0, 2.0, 2.0, 4.0, 0.0, 0.0]).is_none());
        assert_eq!(then(IDENTITY, matrix), matrix);
    }

    #[test]
    fn curves_are_bounded_at_their_extremes_not_their_controls() {
        let (rect, exact) = path_bounds("M0 0 C0 100 100 100 100 0", IDENTITY).unwrap();
        assert!(exact);
        assert!((rect.height - 75.0).abs() < 1e-9, "{rect:?}");
        let (circle, _) =
            path_bounds("M 10 0 A 10 10 0 1 0 -10 0 A 10 10 0 1 0 10 0", IDENTITY).unwrap();
        assert!(circle.max_edge_distance(&Rect::from_corners(-10.0, -10.0, 10.0, 10.0)) < 0.05);
        let (rotated, _) =
            path_bounds("M0 0 H10 V20 H0 Z", [0.0, 1.0, -1.0, 0.0, 0.0, 0.0]).unwrap();
        assert_eq!(rotated, Rect::from_corners(-20.0, 0.0, 0.0, 10.0));
        assert!(path_bounds("", IDENTITY).is_none());
    }

    #[test]
    fn turned_views_map_their_corners_to_the_page() {
        let viewport = Viewport {
            width: 400.0,
            height: 200.0,
            device_pixel_ratio: 2.0,
        };
        // A 100 x 200 pt portrait page shown turned, 400 x 200 CSS px at 2x.
        let corner = |rotation: i32, point: Point| {
            apply(
                view_to_page(100.0, 200.0, &viewport, rotation).unwrap(),
                point,
            )
        };
        assert_eq!(corner(90, [0.0, 0.0]), [0.0, 200.0]);
        assert_eq!(corner(90, [800.0, 0.0]), [0.0, 0.0]);
        assert_eq!(corner(270, [0.0, 0.0]), [100.0, 0.0]);
        assert_eq!(corner(180, [0.0, 0.0]), [100.0, 200.0]);
        let plain = Viewport {
            width: 50.0,
            height: 100.0,
            device_pixel_ratio: 3.0,
        };
        let far = apply(
            view_to_page(100.0, 200.0, &plain, 0).unwrap(),
            [150.0, 300.0],
        );
        assert!(distance(far, [100.0, 200.0]) < 1e-9, "{far:?}");
        assert!(view_to_page(100.0, 200.0, &plain, 45).is_err());
    }

    #[test]
    fn rectangles_and_polygons_measure_overlap() {
        let a = Rect::from_corners(0.0, 0.0, 10.0, 10.0);
        let b = Rect::from_corners(5.0, 0.0, 15.0, 10.0);
        assert!((a.iou(&b) - 1.0 / 3.0).abs() < 1e-12);
        assert!(a.contains_rect(&Rect::from_corners(1.0, 1.0, 9.0, 9.0), 0.0));
        let triangle = [[0.0, 0.0], [10.0, 0.0], [0.0, 10.0]];
        assert!(point_in_polygon([2.0, 2.0], &triangle, 0.0));
        assert!(!point_in_polygon([8.0, 8.0], &triangle, 0.0));
        assert!(point_in_polygon([5.0, 5.2], &triangle, 0.5));
        assert!((polygon_area(&triangle) - 50.0).abs() < 1e-12);
    }
}
