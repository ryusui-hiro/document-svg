//! Exact measurements of the scene as it is drawn.
//!
//! Every element's geometry comes from the same layout the SVG is written
//! from (the visual spec's sidecar), in the scene's units on the canvas.
//! Rectangles, diamonds, images, straight lines, polylines made only of
//! straight segments and connector routes are measured exactly. Ellipses,
//! rounded corners, curves, text ink and groups as a whole are not: their
//! answers say `approximate` with the reason, and a path that cannot be
//! read says `unknown`. Nothing here is a model's judgement.

use std::collections::{BTreeMap, HashMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::sdk::geometry::{Point, distance as point_distance, point_in_polygon, polygon_area};
use crate::visual_spec::{
    ComposeOptions, Diagnostic, Element, ElementKind, Frame, InlineAssetsOnly, ShapeKind,
    VisualSpec, compose,
};

use super::task::{Task, TaskReport, evaluate_measured};
use super::{DEFAULT_ELEMENT_LIMIT, DEFAULT_TOLERANCE, MAX_ELEMENT_LIMIT, MAX_PAIRS};

/// How far an answer can be trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Exactness {
    /// Computed from the exact outline that is drawn.
    Exact,
    /// Computed from a stand-in: a bounding box, a polygon around a curve,
    /// the box of a text rather than its glyphs. The reasons say which.
    Approximate,
    /// The geometry could not be read; the answer is not to be relied on.
    Unknown,
}

/// How two elements lie relative to each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    /// Further apart than the tolerance.
    Disjoint,
    /// Edges within the tolerance of each other, insides apart.
    Touching,
    /// Insides overlap.
    Overlapping,
    /// Two lines cross at a point.
    Crossing,
    /// The first holds the second.
    Contains,
    /// The first lies inside the second.
    Within,
    /// The same outline, within the tolerance.
    Equal,
}

impl Relation {
    /// Whether the insides share area (or two lines cross).
    #[must_use]
    pub fn overlaps(self) -> bool {
        matches!(
            self,
            Self::Overlapping | Self::Crossing | Self::Contains | Self::Within | Self::Equal
        )
    }
}

/// A question about the scene's geometry. Answers are in the scene's units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "query", rename_all = "snake_case", deny_unknown_fields)]
pub enum Query {
    /// The element's box on the canvas.
    Bbox {
        id: String,
    },
    /// The shortest distance between two elements' outlines, 0 when they
    /// touch or overlap, with the nearest points.
    Distance {
        a: String,
        b: String,
    },
    /// How two elements lie: disjoint, touching, overlapping, crossing,
    /// contains, within or equal; the overlap for two boxes.
    Intersect {
        a: String,
        b: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tolerance: Option<f64>,
    },
    /// Whether `outer` holds `inner`, and the room left on each side.
    Contains {
        outer: String,
        inner: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tolerance: Option<f64>,
    },
    /// The angle between two straight lines, and where they meet.
    Angle {
        a: String,
        b: String,
    },
    /// A line's or route's length, or an outline's perimeter.
    Length {
        id: String,
    },
    Area {
        id: String,
    },
    /// Whether connectors or relations lead from one element to the other.
    Connected {
        a: String,
        b: String,
    },
    /// Pairs whose insides overlap, among `ids` or among every shape, image
    /// and text.
    Overlaps {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ids: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tolerance: Option<f64>,
        /// Also list pairs that only touch.
        #[serde(default)]
        include_touching: bool,
    },
    /// Elements whose box meets `region`, in paint order, `limit` at a time.
    Elements {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<Frame>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<usize>,
    },
    /// The task's report, as [`super::evaluate`] gives it.
    Task,
}

impl Query {
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Bbox { .. } => "bbox",
            Self::Distance { .. } => "distance",
            Self::Intersect { .. } => "intersect",
            Self::Contains { .. } => "contains",
            Self::Angle { .. } => "angle",
            Self::Length { .. } => "length",
            Self::Area { .. } => "area",
            Self::Connected { .. } => "connected",
            Self::Overlaps { .. } => "overlaps",
            Self::Elements { .. } => "elements",
            Self::Task => "task",
        }
    }

    fn ids(&self) -> Vec<String> {
        match self {
            Self::Bbox { id } | Self::Length { id } | Self::Area { id } => vec![id.clone()],
            Self::Distance { a, b }
            | Self::Intersect { a, b, .. }
            | Self::Angle { a, b }
            | Self::Connected { a, b } => vec![a.clone(), b.clone()],
            Self::Contains { outer, inner, .. } => vec![outer.clone(), inner.clone()],
            Self::Overlaps { ids, .. } => ids.clone(),
            Self::Elements { .. } | Self::Task => Vec::new(),
        }
    }
}

/// The room between an inner box and an outer one on each side: negative
/// where the inner one runs over.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Margins {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Margins {
    #[must_use]
    pub fn smallest(&self) -> f64 {
        self.left.min(self.top).min(self.right).min(self.bottom)
    }
}

/// Two elements that overlap or touch.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OverlapPair {
    pub a: String,
    pub b: String,
    pub relation: Relation,
    /// The shared area, for two boxes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overlap_area: Option<f64>,
    pub exactness: Exactness,
}

/// One element as a listing shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ElementInfo {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub frame: Frame,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// A line's or route's points.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<Point>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    pub exactness: Exactness,
}

/// What a query found.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Answer {
    Box {
        frame: Frame,
    },
    Distance {
        distance: f64,
        /// The nearest point on each element.
        nearest: [Point; 2],
    },
    Relation {
        relation: Relation,
        /// The shared box, for two boxes that overlap or touch.
        #[serde(skip_serializing_if = "Option::is_none")]
        overlap: Option<Frame>,
        #[serde(skip_serializing_if = "Option::is_none")]
        overlap_area: Option<f64>,
        /// The gap between them when they are apart.
        #[serde(skip_serializing_if = "Option::is_none")]
        gap: Option<f64>,
        /// Where two lines cross or touch.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        points: Vec<Point>,
    },
    Containment {
        contains: bool,
        /// Measured between the boxes.
        margins: Margins,
    },
    Angle {
        /// Between the lines' directions, from their first point to their
        /// last, 0 to 180.
        degrees: f64,
        /// The smaller angle between the lines, 0 to 90.
        acute_degrees: f64,
        /// Where the lines, extended, meet; none when they are parallel.
        #[serde(skip_serializing_if = "Option::is_none")]
        intersection: Option<Point>,
    },
    Length {
        length: f64,
    },
    Area {
        area: f64,
    },
    Connection {
        connected: bool,
        /// The element ids from `a` to `b`.
        path: Vec<String>,
    },
    Overlaps {
        pairs: Vec<OverlapPair>,
        /// Elements looked at.
        checked: usize,
        truncated: bool,
    },
    Elements {
        elements: Vec<ElementInfo>,
        /// Elements that meet the region, before `limit`.
        total: usize,
        truncated: bool,
    },
    Task {
        task: TaskReport,
    },
    Error {
        error: String,
    },
}

/// One query's answer.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Measurement {
    pub query: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<String>,
    /// Always `computed`: the core measured it from the drawn geometry.
    pub source: &'static str,
    pub exactness: Exactness,
    /// The scene's units.
    pub units: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    #[serde(flatten)]
    pub answer: Answer,
}

/// Added to every tolerance, so that a distance equal to the tolerance
/// counts as within it despite floating-point rounding.
pub(crate) const EPSILON: f64 = 1e-9;

// ---------------------------------------------------------------------------
// The measured scene.

#[derive(Clone, Debug)]
pub(crate) enum Outline {
    /// A closed outline; `boxed` when it is the axis-aligned box itself.
    Region { points: Vec<Point>, boxed: bool },
    /// An open line of straight segments.
    Line(Vec<Point>),
}

#[derive(Clone, Debug)]
pub(crate) struct Shape {
    pub id: String,
    pub kind: ElementKind,
    pub shape: Option<ShapeKind>,
    pub parent: Option<String>,
    pub frame: Frame,
    pub text: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub outline: Outline,
    pub exactness: Exactness,
    pub reasons: Vec<String>,
    /// For an ellipse, the exact area; otherwise computed from the outline.
    pub exact_area: Option<f64>,
}

impl Shape {
    pub fn bbox(&self) -> Frame {
        match &self.outline {
            Outline::Region { points, .. } | Outline::Line(points) => {
                bounds(points).unwrap_or(self.frame)
            }
        }
    }

    pub fn is_box(&self) -> bool {
        matches!(self.outline, Outline::Region { boxed: true, .. })
    }

    pub fn info(&self) -> ElementInfo {
        ElementInfo {
            id: self.id.clone(),
            kind: self.kind.name(),
            shape: self.shape.map(shape_name),
            parent: self.parent.clone(),
            frame: self.frame,
            text: self.text.clone(),
            points: match (&self.outline, self.shape) {
                (Outline::Line(points), _) => points.clone(),
                (Outline::Region { points, .. }, Some(ShapeKind::Path)) => points.clone(),
                _ => Vec::new(),
            },
            from: self.from.clone(),
            to: self.to.clone(),
            exactness: self.exactness,
        }
    }
}

fn shape_name(shape: ShapeKind) -> &'static str {
    match shape {
        ShapeKind::Rect => "rect",
        ShapeKind::RoundedRect => "rounded_rect",
        ShapeKind::Ellipse => "ellipse",
        ShapeKind::Diamond => "diamond",
        ShapeKind::Path => "path",
    }
}

/// The scene laid out and drawn, with every element's geometry.
#[derive(Clone, Debug)]
pub(crate) struct Measured {
    pub units: &'static str,
    pub canvas: Frame,
    pub shapes: Vec<Shape>,
    pub index: HashMap<String, usize>,
    /// Links from connectors and relations.
    pub links: Vec<(String, String)>,
    pub svg: String,
    pub diagnostics: Vec<Diagnostic>,
}

pub(crate) fn compose_options() -> ComposeOptions {
    ComposeOptions {
        // A workspace scene is drawn in memory; a picture that is not a
        // data: URI becomes a reported placeholder instead of refusing.
        allow_missing_assets: true,
        precision: 3,
        include_metadata: false,
    }
}

/// Lays `scene` out and draws it.
pub(crate) fn measure(scene: &VisualSpec) -> Result<Measured, Vec<Diagnostic>> {
    let composition = compose(scene, &InlineAssetsOnly, &compose_options())
        .map_err(|rejected| rejected.diagnostics)?;
    let elements: HashMap<&str, &Element> = scene
        .walk()
        .into_iter()
        .map(|(element, _)| (element.id.as_str(), element))
        .collect();
    let mut shapes = Vec::new();
    for drawn in &composition.sidecar.elements {
        let Some(element) = elements.get(drawn.id.as_str()) else {
            continue;
        };
        shapes.push(shape_of(scene, element, drawn));
    }
    let index = shapes
        .iter()
        .enumerate()
        .map(|(position, shape)| (shape.id.clone(), position))
        .collect();
    let mut links: Vec<(String, String)> = shapes
        .iter()
        .filter_map(|shape| Some((shape.from.clone()?, shape.to.clone()?)))
        .collect();
    links.extend(
        scene
            .relations
            .iter()
            .map(|relation| (relation.from.clone(), relation.to.clone())),
    );
    Ok(Measured {
        units: scene.units.name(),
        canvas: Frame {
            x: 0.0,
            y: 0.0,
            width: scene.canvas.width,
            height: scene.canvas.height,
        },
        shapes,
        index,
        links,
        svg: composition.svg,
        diagnostics: composition.diagnostics,
    })
}

fn corners(frame: Frame) -> Vec<Point> {
    vec![
        [frame.x, frame.y],
        [frame.x + frame.width, frame.y],
        [frame.x + frame.width, frame.y + frame.height],
        [frame.x, frame.y + frame.height],
    ]
}

fn round(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

fn shape_of(
    scene: &VisualSpec,
    element: &Element,
    drawn: &crate::visual_spec::SidecarElement,
) -> Shape {
    let frame = drawn.frame;
    let mut reasons = Vec::new();
    let mut exactness = Exactness::Exact;
    let mut exact_area = None;
    let boxed = |points| Outline::Region {
        points,
        boxed: true,
    };
    let outline = match element.kind {
        ElementKind::Connector => {
            reasons.push("the route of the line; arrowheads are not part of it".to_owned());
            Outline::Line(drawn.points.clone())
        }
        ElementKind::Text => {
            exactness = Exactness::Approximate;
            reasons.push(format!(
                "{} is measured by its text box, not the ink of its glyphs",
                element.id
            ));
            boxed(corners(frame))
        }
        ElementKind::Image => boxed(corners(frame)),
        ElementKind::Group => {
            exactness = Exactness::Approximate;
            reasons.push(format!(
                "the group {} is measured as the box around it; ask about its children for their own outlines",
                element.id
            ));
            boxed(corners(frame))
        }
        ElementKind::Shape => match element.shape.unwrap_or_default() {
            ShapeKind::Rect => boxed(corners(frame)),
            ShapeKind::RoundedRect => {
                let radius = element
                    .style
                    .corner_radius
                    .or(scene.theme.corner_radius)
                    .unwrap_or(f64::NAN);
                if radius != 0.0 {
                    exactness = Exactness::Approximate;
                    reasons.push(format!(
                        "{} has rounded corners and is measured as its box",
                        element.id
                    ));
                }
                boxed(corners(frame))
            }
            ShapeKind::Diamond => {
                let (cx, cy) = (frame.x + frame.width / 2.0, frame.y + frame.height / 2.0);
                Outline::Region {
                    points: vec![
                        [cx, frame.y],
                        [frame.x + frame.width, cy],
                        [cx, frame.y + frame.height],
                        [frame.x, cy],
                    ],
                    boxed: false,
                }
            }
            ShapeKind::Ellipse => {
                exactness = Exactness::Approximate;
                reasons.push(format!(
                    "the ellipse {} is measured as a 64-sided polygon; its area is exact",
                    element.id
                ));
                let (rx, ry) = (frame.width / 2.0, frame.height / 2.0);
                exact_area = Some(std::f64::consts::PI * rx * ry);
                Outline::Region {
                    points: (0..64)
                        .map(|step| {
                            let angle = f64::from(step) * std::f64::consts::TAU / 64.0;
                            [
                                frame.x + rx + rx * angle.cos(),
                                frame.y + ry + ry * angle.sin(),
                            ]
                        })
                        .collect(),
                    boxed: false,
                }
            }
            ShapeKind::Path => match straight_path(element.path.as_deref().unwrap_or("")) {
                Some((points, closed)) => {
                    let points: Vec<Point> = points
                        .into_iter()
                        .map(|[x, y]| [round(frame.x + x), round(frame.y + y)])
                        .collect();
                    if closed {
                        Outline::Region {
                            points,
                            boxed: false,
                        }
                    } else {
                        Outline::Line(points)
                    }
                }
                None => {
                    match crate::sdk::geometry::path_bounds(
                        element.path.as_deref().unwrap_or(""),
                        crate::ir::IDENTITY,
                    ) {
                        Some((rect, _)) => {
                            exactness = Exactness::Approximate;
                            reasons.push(format!(
                                "the path of {} has curves or several parts and is measured as its bounding box",
                                element.id
                            ));
                            boxed(corners(Frame {
                                x: round(frame.x + rect.x),
                                y: round(frame.y + rect.y),
                                width: round(rect.width),
                                height: round(rect.height),
                            }))
                        }
                        None => {
                            exactness = Exactness::Unknown;
                            reasons.push(format!(
                                "the path of {} could not be read; its frame stands in for it",
                                element.id
                            ));
                            boxed(corners(frame))
                        }
                    }
                }
            },
        },
    };
    Shape {
        id: element.id.clone(),
        kind: element.kind,
        shape: (element.kind == ElementKind::Shape).then(|| element.shape.unwrap_or_default()),
        parent: drawn.parent.clone(),
        frame,
        text: drawn.text.clone(),
        from: drawn.from.clone(),
        to: drawn.to.clone(),
        outline,
        exactness,
        reasons,
        exact_area,
    }
}

/// The points of path data made of one run of straight segments, and
/// whether it is closed. Curves, arcs and several parts give `None`.
fn straight_path(d: &str) -> Option<(Vec<Point>, bool)> {
    use svgtypes::{SimplePathSegment, SimplifyingPathParser};
    let mut points: Vec<Point> = Vec::new();
    let mut closed = false;
    for segment in SimplifyingPathParser::from(d) {
        if closed {
            return None;
        }
        match segment.ok()? {
            SimplePathSegment::MoveTo { x, y } => {
                if !points.is_empty() {
                    return None;
                }
                points.push([x, y]);
            }
            SimplePathSegment::LineTo { x, y } => {
                if points.is_empty() {
                    return None;
                }
                points.push([x, y]);
            }
            SimplePathSegment::ClosePath => closed = true,
            _ => return None,
        }
    }
    if points.len() < 2 || (closed && points.len() < 3) {
        return None;
    }
    if closed && points.first() == points.last() {
        points.pop();
    }
    Some((points, closed))
}

fn bounds(points: &[Point]) -> Option<Frame> {
    let first = points.first()?;
    let (mut x0, mut y0, mut x1, mut y1) = (first[0], first[1], first[0], first[1]);
    for point in points {
        x0 = x0.min(point[0]);
        y0 = y0.min(point[1]);
        x1 = x1.max(point[0]);
        y1 = y1.max(point[1]);
    }
    Some(Frame {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

// ---------------------------------------------------------------------------
// Segment and outline geometry.

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn cross(a: Point, b: Point) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn lerp(a: Point, b: Point, t: f64) -> Point {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// The closest points of segments `p1 p2` and `q1 q2` and their distance.
fn segment_closest(p1: Point, p2: Point, q1: Point, q2: Point) -> (f64, Point, Point) {
    let d1 = sub(p2, p1);
    let d2 = sub(q2, q1);
    let r = sub(p1, q1);
    let a = dot(d1, d1);
    let e = dot(d2, d2);
    let f = dot(d2, r);
    // A proper or touching intersection first, so crossing lines read 0.
    let denominator = cross(d1, d2);
    if denominator.abs() > f64::EPSILON * a.max(e).max(1.0) {
        let qp = sub(q1, p1);
        let s = cross(qp, d2) / denominator;
        let t = cross(qp, d1) / denominator;
        if (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&t) {
            let point = lerp(p1, p2, s);
            return (0.0, point, point);
        }
    }
    let (s, t) = if a <= f64::EPSILON && e <= f64::EPSILON {
        (0.0, 0.0)
    } else if a <= f64::EPSILON {
        (0.0, (f / e).clamp(0.0, 1.0))
    } else {
        let c = dot(d1, r);
        if e <= f64::EPSILON {
            ((-c / a).clamp(0.0, 1.0), 0.0)
        } else {
            let b = dot(d1, d2);
            let denominator = a * e - b * b;
            let mut s = if denominator > 0.0 {
                ((b * f - c * e) / denominator).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut t = (b * s + f) / e;
            if t < 0.0 {
                t = 0.0;
                s = (-c / a).clamp(0.0, 1.0);
            } else if t > 1.0 {
                t = 1.0;
                s = ((b - c) / a).clamp(0.0, 1.0);
            }
            (s, t)
        }
    };
    let pa = lerp(p1, p2, s);
    let pb = lerp(q1, q2, t);
    (point_distance(pa, pb), pa, pb)
}

fn edges(outline: &Outline) -> Vec<(Point, Point)> {
    match outline {
        Outline::Line(points) => points.windows(2).map(|pair| (pair[0], pair[1])).collect(),
        Outline::Region { points, .. } => (0..points.len())
            .map(|index| (points[index], points[(index + 1) % points.len()]))
            .collect(),
    }
}

fn vertices(outline: &Outline) -> &[Point] {
    match outline {
        Outline::Line(points) | Outline::Region { points, .. } => points,
    }
}

fn region(outline: &Outline) -> Option<&[Point]> {
    match outline {
        Outline::Region { points, .. } => Some(points),
        Outline::Line(_) => None,
    }
}

fn boundary_distance(point: Point, outline: &Outline) -> f64 {
    edges(outline)
        .into_iter()
        .map(|(a, b)| crate::sdk::geometry::distance_to_segment(point, a, b))
        .fold(f64::INFINITY, f64::min)
}

/// The shortest distance between two outlines (0 when one is inside the
/// other's region or they meet) and the nearest points.
fn outline_distance(a: &Outline, b: &Outline) -> (f64, Point, Point) {
    if let Some(polygon) = region(a)
        && let Some(point) = vertices(b)
            .iter()
            .find(|point| point_in_polygon(**point, polygon, 0.0))
    {
        return (0.0, *point, *point);
    }
    if let Some(polygon) = region(b)
        && let Some(point) = vertices(a)
            .iter()
            .find(|point| point_in_polygon(**point, polygon, 0.0))
    {
        return (0.0, *point, *point);
    }
    let mut best = (f64::INFINITY, [0.0, 0.0], [0.0, 0.0]);
    for (p1, p2) in edges(a) {
        for (q1, q2) in edges(b) {
            let found = segment_closest(p1, p2, q1, q2);
            if found.0 < best.0 {
                best = found;
            }
        }
    }
    best
}

/// `line` cut where it crosses `outline`'s edges, as the midpoints of the
/// pieces, so each piece lies wholly inside, outside or on the outline.
fn piece_midpoints(line: &[(Point, Point)], outline: &Outline) -> Vec<Point> {
    let cuts_of = edges(outline);
    let mut midpoints = Vec::new();
    for &(p1, p2) in line {
        let direction = sub(p2, p1);
        let mut cuts = vec![0.0, 1.0];
        for &(q1, q2) in &cuts_of {
            let edge = sub(q2, q1);
            let denominator = cross(direction, edge);
            if denominator.abs() <= f64::EPSILON {
                // Parallel: cut where the edge's ends project onto the line.
                let length = dot(direction, direction);
                if length > 0.0 {
                    for end in [q1, q2] {
                        let t = dot(sub(end, p1), direction) / length;
                        if t > 0.0 && t < 1.0 {
                            cuts.push(t);
                        }
                    }
                }
                continue;
            }
            let qp = sub(q1, p1);
            let s = cross(qp, edge) / denominator;
            let t = cross(qp, direction) / denominator;
            if s > 0.0 && s < 1.0 && (0.0..=1.0).contains(&t) {
                cuts.push(s);
            }
        }
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
        for pair in cuts.windows(2) {
            midpoints.push(lerp(p1, p2, (pair[0] + pair[1]) / 2.0));
        }
    }
    midpoints
}

fn strictly_inside(point: Point, outline: &Outline, tolerance: f64) -> bool {
    region(outline).is_some_and(|polygon| point_in_polygon(point, polygon, 0.0))
        && boundary_distance(point, outline) > tolerance
}

fn inside_or_on(point: Point, outline: &Outline, tolerance: f64) -> bool {
    region(outline).is_some_and(|polygon| point_in_polygon(point, polygon, tolerance))
}

struct RelationFound {
    relation: Relation,
    overlap: Option<Frame>,
    overlap_area: Option<f64>,
    gap: Option<f64>,
    points: Vec<Point>,
}

fn box_relation(a: Frame, b: Frame, tolerance: f64) -> RelationFound {
    let left = a.x.max(b.x);
    let top = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    let (width, height) = (right - left, bottom - top);
    if width < -tolerance || height < -tolerance {
        let dx = width.min(0.0);
        let dy = height.min(0.0);
        return RelationFound {
            relation: Relation::Disjoint,
            overlap: None,
            overlap_area: None,
            gap: Some((dx * dx + dy * dy).sqrt()),
            points: Vec::new(),
        };
    }
    let overlap = Frame {
        x: left,
        y: top,
        width: width.max(0.0),
        height: height.max(0.0),
    };
    if width <= tolerance || height <= tolerance {
        return RelationFound {
            relation: Relation::Touching,
            overlap: Some(overlap),
            overlap_area: Some(0.0),
            gap: None,
            points: Vec::new(),
        };
    }
    let holds = |outer: Frame, inner: Frame| {
        inner.x >= outer.x - tolerance
            && inner.y >= outer.y - tolerance
            && inner.x + inner.width <= outer.x + outer.width + tolerance
            && inner.y + inner.height <= outer.y + outer.height + tolerance
    };
    let relation = match (holds(a, b), holds(b, a)) {
        (true, true) => Relation::Equal,
        (true, false) => Relation::Contains,
        (false, true) => Relation::Within,
        (false, false) => Relation::Overlapping,
    };
    RelationFound {
        relation,
        overlap: Some(overlap),
        overlap_area: Some(overlap.width * overlap.height),
        gap: None,
        points: Vec::new(),
    }
}

fn relation(a: &Shape, b: &Shape, tolerance: f64) -> RelationFound {
    if a.is_box() && b.is_box() {
        return box_relation(a.bbox(), b.bbox(), tolerance);
    }
    let (distance, _, _) = outline_distance(&a.outline, &b.outline);
    if distance > tolerance {
        return RelationFound {
            relation: Relation::Disjoint,
            overlap: None,
            overlap_area: None,
            gap: Some(distance),
            points: Vec::new(),
        };
    }
    let found = |relation| RelationFound {
        relation,
        overlap: None,
        overlap_area: None,
        gap: None,
        points: Vec::new(),
    };
    match (&a.outline, &b.outline) {
        (Outline::Line(_), Outline::Line(_)) => line_relation(&a.outline, &b.outline, tolerance),
        (Outline::Region { .. }, Outline::Line(_)) | (Outline::Line(_), Outline::Region { .. }) => {
            let (area, line, flipped) = if region(&a.outline).is_some() {
                (&a.outline, &b.outline, false)
            } else {
                (&b.outline, &a.outline, true)
            };
            let pieces = piece_midpoints(&edges(line), area);
            if pieces
                .iter()
                .all(|point| inside_or_on(*point, area, tolerance))
                && pieces
                    .iter()
                    .any(|point| strictly_inside(*point, area, tolerance))
            {
                found(if flipped {
                    Relation::Within
                } else {
                    Relation::Contains
                })
            } else if pieces
                .iter()
                .any(|point| strictly_inside(*point, area, tolerance))
            {
                found(Relation::Overlapping)
            } else {
                found(Relation::Touching)
            }
        }
        (Outline::Region { .. }, Outline::Region { .. }) => {
            let b_in_a = piece_midpoints(&edges(&b.outline), &a.outline);
            let a_in_b = piece_midpoints(&edges(&a.outline), &b.outline);
            let all_on = |points: &[Point], outline: &Outline| {
                points
                    .iter()
                    .all(|point| inside_or_on(*point, outline, tolerance))
            };
            let any_inside = |points: &[Point], outline: &Outline| {
                points
                    .iter()
                    .any(|point| strictly_inside(*point, outline, tolerance))
            };
            let relation = match (all_on(&b_in_a, &a.outline), all_on(&a_in_b, &b.outline)) {
                (true, true) => Relation::Equal,
                (true, false) => Relation::Contains,
                (false, true) => Relation::Within,
                (false, false)
                    if any_inside(&b_in_a, &a.outline) || any_inside(&a_in_b, &b.outline) =>
                {
                    Relation::Overlapping
                }
                (false, false) => Relation::Touching,
            };
            found(relation)
        }
    }
}

fn line_relation(a: &Outline, b: &Outline, tolerance: f64) -> RelationFound {
    let mut relation = Relation::Touching;
    let mut points = Vec::new();
    for (p1, p2) in edges(a) {
        for (q1, q2) in edges(b) {
            let (distance, pa, pb) = segment_closest(p1, p2, q1, q2);
            if distance > tolerance {
                continue;
            }
            let d1 = sub(p2, p1);
            let d2 = sub(q2, q1);
            let length = (dot(d1, d1) * dot(d2, d2)).sqrt();
            if cross(d1, d2).abs() <= 1e-9 * length.max(f64::MIN_POSITIVE) {
                // Parallel and within reach: overlapping if they share a
                // stretch longer than the tolerance.
                let unit = dot(d1, d1).sqrt();
                if unit > 0.0 {
                    let project = |point: Point| dot(sub(point, p1), d1) / unit;
                    let (s0, s1) = (project(q1).min(project(q2)), project(q1).max(project(q2)));
                    if s1.min(unit) - s0.max(0.0) > tolerance {
                        relation = Relation::Overlapping;
                    }
                }
                continue;
            }
            let qp = sub(q1, p1);
            let s = cross(qp, d2) / cross(d1, d2);
            let t = cross(qp, d1) / cross(d1, d2);
            let inner = |value: f64, length: f64| {
                let margin = tolerance / length.max(f64::MIN_POSITIVE);
                value > margin && value < 1.0 - margin
            };
            if distance == 0.0
                && inner(s, dot(d1, d1).sqrt())
                && inner(t, dot(d2, d2).sqrt())
                && relation != Relation::Overlapping
            {
                relation = Relation::Crossing;
            }
            let point = [(pa[0] + pb[0]) / 2.0, (pa[1] + pb[1]) / 2.0];
            if points.len() < 100
                && !points
                    .iter()
                    .any(|known: &Point| point_distance(*known, point) <= tolerance)
            {
                points.push(point);
            }
        }
    }
    RelationFound {
        relation,
        overlap: None,
        overlap_area: None,
        gap: None,
        points,
    }
}

fn margins(outer: Frame, inner: Frame) -> Margins {
    Margins {
        left: round(inner.x - outer.x),
        top: round(inner.y - outer.y),
        right: round(outer.x + outer.width - inner.x - inner.width),
        bottom: round(outer.y + outer.height - inner.y - inner.height),
    }
}

// ---------------------------------------------------------------------------
// Answering queries.

impl Measured {
    pub fn get(&self, id: &str) -> Result<&Shape, String> {
        self.index
            .get(id)
            .map(|position| &self.shapes[*position])
            .ok_or_else(|| format!("no element has the id {id:?}"))
    }

    pub fn answer(&self, query: &Query, task: Option<&Task>) -> Measurement {
        let mut measurement = Measurement {
            query: query.name(),
            ids: query.ids(),
            source: "computed",
            exactness: Exactness::Exact,
            units: self.units,
            reasons: Vec::new(),
            answer: Answer::Error {
                error: String::new(),
            },
        };
        match self.answer_inner(query, task, &mut measurement) {
            Ok(answer) => measurement.answer = answer,
            Err(error) => {
                measurement.exactness = Exactness::Unknown;
                measurement.reasons.clear();
                measurement.answer = Answer::Error { error };
            }
        }
        measurement
    }

    fn answer_inner(
        &self,
        query: &Query,
        task: Option<&Task>,
        out: &mut Measurement,
    ) -> Result<Answer, String> {
        let tolerance = |value: Option<f64>| -> Result<f64, String> {
            let value = value.unwrap_or(DEFAULT_TOLERANCE);
            if value.is_finite() && value >= 0.0 {
                Ok(value + EPSILON)
            } else {
                Err("tolerance is a number of units from 0".into())
            }
        };
        Ok(match query {
            Query::Bbox { id } => {
                let shape = self.get(id)?;
                use_shapes(out, &[shape]);
                Answer::Box {
                    frame: shape.bbox(),
                }
            }
            Query::Distance { a, b } => {
                let (a, b) = (self.get(a)?, self.get(b)?);
                use_shapes(out, &[a, b]);
                let (distance, pa, pb) = outline_distance(&a.outline, &b.outline);
                Answer::Distance {
                    distance: round(distance),
                    nearest: [[round(pa[0]), round(pa[1])], [round(pb[0]), round(pb[1])]],
                }
            }
            Query::Intersect { a, b, tolerance: t } => {
                let tolerance = tolerance(*t)?;
                let (a, b) = (self.get(a)?, self.get(b)?);
                use_shapes(out, &[a, b]);
                let found = relation(a, b, tolerance);
                Answer::Relation {
                    relation: found.relation,
                    overlap: found.overlap,
                    overlap_area: found.overlap_area.map(round),
                    gap: found.gap.map(round),
                    points: found
                        .points
                        .into_iter()
                        .map(|[x, y]| [round(x), round(y)])
                        .collect(),
                }
            }
            Query::Contains {
                outer,
                inner,
                tolerance: t,
            } => {
                let tolerance = tolerance(*t)?;
                let (outer, inner) = (self.get(outer)?, self.get(inner)?);
                use_shapes(out, &[outer, inner]);
                let margins = margins(outer.bbox(), inner.bbox());
                let contains = if outer.is_box() {
                    margins.smallest() >= -tolerance
                } else {
                    matches!(
                        relation(outer, inner, tolerance).relation,
                        Relation::Contains | Relation::Equal
                    )
                };
                if !outer.is_box() {
                    out.reasons.push(format!(
                        "{} is not a box: the margins are measured to its bounding box",
                        outer.id
                    ));
                    out.exactness = out.exactness.max(Exactness::Approximate);
                }
                Answer::Containment { contains, margins }
            }
            Query::Angle { a, b } => {
                let (a, b) = (self.get(a)?, self.get(b)?);
                use_shapes(out, &[a, b]);
                let line = |shape: &Shape| match &shape.outline {
                    Outline::Line(points) if points.len() == 2 => Ok((points[0], points[1])),
                    _ => Err(format!(
                        "{} is not one straight line; angle needs two lines of two points",
                        shape.id
                    )),
                };
                let ((p1, p2), (q1, q2)) = (line(a)?, line(b)?);
                let (d1, d2) = (sub(p2, p1), sub(q2, q1));
                let lengths = dot(d1, d1).sqrt() * dot(d2, d2).sqrt();
                if lengths == 0.0 {
                    return Err("a line of length 0 has no direction".into());
                }
                let cosine = (dot(d1, d2) / lengths).clamp(-1.0, 1.0);
                let degrees = cosine.acos().to_degrees();
                let denominator = cross(d1, d2);
                let intersection = (denominator.abs() > 1e-12 * lengths).then(|| {
                    let s = cross(sub(q1, p1), d2) / denominator;
                    let point = lerp(p1, p2, s);
                    [round(point[0]), round(point[1])]
                });
                Answer::Angle {
                    degrees: (degrees * 1e6).round() / 1e6,
                    acute_degrees: (degrees.min(180.0 - degrees) * 1e6).round() / 1e6,
                    intersection,
                }
            }
            Query::Length { id } => {
                let shape = self.get(id)?;
                use_shapes(out, &[shape]);
                let length = edges(&shape.outline)
                    .into_iter()
                    .map(|(p, q)| point_distance(p, q))
                    .sum::<f64>();
                Answer::Length {
                    length: round(length),
                }
            }
            Query::Area { id } => {
                let shape = self.get(id)?;
                let area = match (&shape.outline, shape.exact_area) {
                    (_, Some(area)) => {
                        // Exact even though the outline is a polygon.
                        out.reasons.push(format!(
                            "the area of the ellipse {} is computed from its radii",
                            shape.id
                        ));
                        out.exactness =
                            out.exactness.max(if shape.exactness == Exactness::Unknown {
                                Exactness::Unknown
                            } else {
                                Exactness::Exact
                            });
                        area
                    }
                    (Outline::Region { points, .. }, None) => {
                        use_shapes(out, &[shape]);
                        polygon_area(points)
                    }
                    (Outline::Line(_), None) => {
                        use_shapes(out, &[shape]);
                        0.0
                    }
                };
                Answer::Area { area: round(area) }
            }
            Query::Connected { a, b } => {
                self.get(a)?;
                self.get(b)?;
                let path = self.path_between(a, b);
                Answer::Connection {
                    connected: path.is_some(),
                    path: path.unwrap_or_default(),
                }
            }
            Query::Overlaps {
                ids,
                tolerance: t,
                include_touching,
            } => {
                let tolerance = tolerance(*t)?;
                let candidates: Vec<&Shape> = if ids.is_empty() {
                    self.shapes
                        .iter()
                        .filter(|shape| {
                            matches!(
                                shape.kind,
                                ElementKind::Shape | ElementKind::Image | ElementKind::Text
                            )
                        })
                        .collect()
                } else {
                    ids.iter()
                        .map(|id| self.get(id))
                        .collect::<Result<_, _>>()?
                };
                let (pairs, truncated) =
                    overlapping_pairs(&candidates, tolerance, *include_touching);
                for pair in &pairs {
                    use_shapes(out, &[self.get(&pair.a)?, self.get(&pair.b)?]);
                }
                Answer::Overlaps {
                    pairs,
                    checked: candidates.len(),
                    truncated,
                }
            }
            Query::Elements {
                region,
                limit,
                offset,
            } => {
                let limit = limit
                    .unwrap_or(DEFAULT_ELEMENT_LIMIT)
                    .min(MAX_ELEMENT_LIMIT);
                let (elements, total) = self.list(region.as_ref(), limit, offset.unwrap_or(0));
                Answer::Elements {
                    truncated: offset.unwrap_or(0) + elements.len() < total,
                    elements,
                    total,
                }
            }
            Query::Task => {
                let task = task.ok_or("the workspace has no task; set one with set_task")?;
                let report = evaluate_measured(self, task);
                out.exactness = report.exactness;
                out.reasons = report.reasons.clone();
                Answer::Task { task: report }
            }
        })
    }

    /// Elements whose box meets `region`, from `offset`, at most `limit`,
    /// and how many meet it.
    pub fn list(
        &self,
        region: Option<&Frame>,
        limit: usize,
        offset: usize,
    ) -> (Vec<ElementInfo>, usize) {
        let meets = |shape: &&Shape| {
            region.is_none_or(|region| {
                let frame = shape.bbox();
                frame.x <= region.x + region.width
                    && region.x <= frame.x + frame.width
                    && frame.y <= region.y + region.height
                    && region.y <= frame.y + frame.height
            })
        };
        let total = self.shapes.iter().filter(meets).count();
        let elements = self
            .shapes
            .iter()
            .filter(meets)
            .skip(offset)
            .take(limit)
            .map(Shape::info)
            .collect();
        (elements, total)
    }

    fn path_between(&self, from: &str, to: &str) -> Option<Vec<String>> {
        let mut neighbours: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (a, b) in &self.links {
            neighbours.entry(a).or_default().push(b);
            neighbours.entry(b).or_default().push(a);
        }
        let mut previous: HashMap<&str, &str> = HashMap::new();
        let mut queue = VecDeque::from([from]);
        let mut seen = std::collections::HashSet::from([from]);
        while let Some(here) = queue.pop_front() {
            if here == to {
                let mut path = vec![to.to_owned()];
                let mut at = to;
                while let Some(back) = previous.get(at) {
                    path.push((*back).to_owned());
                    at = back;
                }
                path.reverse();
                return Some(path);
            }
            for next in neighbours.get(here).into_iter().flatten() {
                if seen.insert(next) {
                    previous.insert(next, here);
                    queue.push_back(next);
                }
            }
        }
        None
    }
}

fn use_shapes(out: &mut Measurement, shapes: &[&Shape]) {
    for shape in shapes {
        out.exactness = out.exactness.max(shape.exactness);
        for reason in &shape.reasons {
            if !out.reasons.contains(reason) {
                out.reasons.push(reason.clone());
            }
        }
    }
}

pub(crate) fn pair_relation(a: &Shape, b: &Shape, tolerance: f64) -> (Relation, Option<f64>) {
    let found = relation(a, b, tolerance);
    (found.relation, found.overlap_area.map(round))
}

pub(crate) fn pair_distance(a: &Shape, b: &Shape) -> f64 {
    round(outline_distance(&a.outline, &b.outline).0)
}

pub(crate) fn box_margins(outer: &Shape, inner: &Shape) -> Margins {
    margins(outer.bbox(), inner.bbox())
}

fn overlapping_pairs(
    candidates: &[&Shape],
    tolerance: f64,
    include_touching: bool,
) -> (Vec<OverlapPair>, bool) {
    let boxes: Vec<Frame> = candidates.iter().map(|shape| shape.bbox()).collect();
    let mut pairs = Vec::new();
    for (i, a) in candidates.iter().enumerate() {
        for (j, b) in candidates.iter().enumerate().skip(i + 1) {
            let (p, q) = (boxes[i], boxes[j]);
            if p.x > q.x + q.width + tolerance
                || q.x > p.x + p.width + tolerance
                || p.y > q.y + q.height + tolerance
                || q.y > p.y + p.height + tolerance
            {
                continue;
            }
            // An element and the group around it always overlap.
            if a.parent.as_deref() == Some(b.id.as_str())
                || b.parent.as_deref() == Some(a.id.as_str())
            {
                continue;
            }
            let (relation, overlap_area) = pair_relation(a, b, tolerance);
            if relation.overlaps() || (include_touching && relation == Relation::Touching) {
                if pairs.len() == MAX_PAIRS {
                    return (pairs, true);
                }
                pairs.push(OverlapPair {
                    a: a.id.clone(),
                    b: b.id.clone(),
                    relation,
                    overlap_area,
                    exactness: a.exactness.max(b.exactness),
                });
            }
        }
    }
    (pairs, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_paths_are_read_and_curves_are_not() {
        assert_eq!(
            straight_path("M0 0 L10 0 L10 5"),
            Some((vec![[0.0, 0.0], [10.0, 0.0], [10.0, 5.0]], false))
        );
        assert_eq!(
            straight_path("M0 0 H10 V10 Z"),
            Some((vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]], true))
        );
        assert_eq!(straight_path("M0 0 C 1 1 2 2 3 3"), None);
        assert_eq!(straight_path("M0 0 L1 1 M5 5 L6 6"), None);
        assert_eq!(straight_path("nonsense"), None);
    }

    #[test]
    fn segments_meet_and_keep_apart() {
        let (d, p, _) = segment_closest([0.0, 0.0], [10.0, 10.0], [0.0, 10.0], [10.0, 0.0]);
        assert_eq!(d, 0.0);
        assert!((p[0] - 5.0).abs() < 1e-12 && (p[1] - 5.0).abs() < 1e-12);
        let (d, _, _) = segment_closest([0.0, 0.0], [10.0, 0.0], [0.0, 3.0], [10.0, 3.0]);
        assert!((d - 3.0).abs() < 1e-12);
        let (d, _, _) = segment_closest([0.0, 0.0], [1.0, 0.0], [4.0, 4.0], [4.0, 8.0]);
        assert!((d - 5.0).abs() < 1e-12);
    }

    #[test]
    fn boxes_touch_overlap_and_hold_each_other() {
        let frame = |x, y, width, height| Frame {
            x,
            y,
            width,
            height,
        };
        let a = frame(0.0, 0.0, 10.0, 10.0);
        assert_eq!(
            box_relation(a, frame(10.0, 0.0, 5.0, 5.0), 0.001).relation,
            Relation::Touching
        );
        assert_eq!(
            box_relation(a, frame(10.002, 0.0, 5.0, 5.0), 0.001).relation,
            Relation::Disjoint
        );
        assert_eq!(
            box_relation(a, frame(10.0005, 0.0, 5.0, 5.0), 0.001).relation,
            Relation::Touching
        );
        let overlap = box_relation(a, frame(5.0, 5.0, 10.0, 10.0), 0.001);
        assert_eq!(overlap.relation, Relation::Overlapping);
        assert_eq!(overlap.overlap_area, Some(25.0));
        assert_eq!(
            box_relation(a, frame(0.0, 0.0, 10.0, 10.0), 0.001).relation,
            Relation::Equal
        );
        assert_eq!(
            box_relation(a, frame(2.0, 2.0, 8.0, 3.0), 0.001).relation,
            Relation::Contains
        );
        assert_eq!(
            box_relation(frame(2.0, 2.0, 8.0, 3.0), a, 0.001).relation,
            Relation::Within
        );
    }
}
