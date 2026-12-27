//! Connector routes: draw.io's `mxEdgeStyle` routers, the perimeters that say
//! where a line meets a shape, and the fixed connection points. The steps and
//! their order are mxGraph's, because the route a connector takes depends on
//! both.
//!
//! The routers, the table of route patterns, the perimeters and the connection
//! points follow the source of mxGraph and draw.io (Apache-2.0) closely.
//! See `THIRD_PARTY_NOTICES.md`.

use super::*;

type Point = (f64, f64);

/// `mxEdgeStyle.orthBuffer`: how far a route clears a shape before it turns.
const ORTH_BUFFER: f64 = 10.0;

/// The routers draw.io registers by name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Router {
    Orthogonal,
    Segment,
    Elbow,
    SideToSide,
    TopToBottom,
    EntityRelation,
    Isometric,
    Loop,
}

impl Router {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "orthogonalEdgeStyle" => Self::Orthogonal,
            "segmentEdgeStyle" => Self::Segment,
            "elbowEdgeStyle" => Self::Elbow,
            "sideToSideEdgeStyle" => Self::SideToSide,
            "topToBottomEdgeStyle" => Self::TopToBottom,
            "entityRelationEdgeStyle" => Self::EntityRelation,
            "isometricEdgeStyle" => Self::Isometric,
            "loopEdgeStyle" => Self::Loop,
            _ => return None,
        })
    }

    fn of(style: &Style) -> Option<Self> {
        if style.flag("noedgestyle") {
            return None;
        }
        match style.get("edgestyle") {
            Some(name) => Self::named(name),
            None => style.bare.iter().find_map(|token| Self::named(token)),
        }
    }
}

/// What a connector ends on: a shape, or another connector.
struct Terminal<'a> {
    cell: &'a Cell,
    rect: Rect,
    /// Where a line ends when no perimeter says otherwise: a shape's centre,
    /// a connector's middle.
    rest: Point,
}

impl Terminal<'_> {
    /// The centre a route aims at, which `routingCenterX` and
    /// `routingCenterY` move by a share of the shape's size.
    fn routing_center(&self) -> Point {
        routing_center(self.rect, Some(self))
    }
}

fn routing_center(rect: Rect, terminal: Option<&Terminal<'_>>) -> Point {
    let (x, y) = rect.center();
    terminal.map_or((x, y), |terminal| {
        let style = &terminal.cell.style;
        (
            x + style.number("routingcenterx", 0.0) * rect.width,
            y + style.number("routingcentery", 0.0) * rect.height,
        )
    })
}

fn at_point((x, y): Point) -> Rect {
    Rect {
        x,
        y,
        width: 0.0,
        height: 0.0,
    }
}

fn contains(rect: Rect, (x, y): Point) -> bool {
    rect.x <= x && x <= rect.right() && rect.y <= y && y <= rect.bottom()
}

fn tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn tenth_point((x, y): Point) -> Point {
    (tenth(x), tenth(y))
}

fn tenth_rect(rect: Rect) -> Rect {
    Rect {
        x: tenth(rect.x),
        y: tenth(rect.y),
        width: tenth(rect.width),
        height: tenth(rect.height),
    }
}

/// A connector's route with what others need of it, worked out once: how far
/// along each point lies, and the box around it.
#[derive(Default)]
pub(super) struct Track {
    pub(super) points: Vec<Point>,
    reached: Vec<f64>,
    bounds: Rect,
}

impl Track {
    fn new(points: Vec<Point>) -> Self {
        let mut total = 0.0;
        let mut reached = vec![0.0];
        for pair in points.windows(2) {
            total += distance(pair[0], pair[1]);
            reached.push(total);
        }
        Self {
            bounds: route_bounds(&points),
            points,
            reached,
        }
    }

    /// draw.io's `mxGraphView.getPoint`: the point at `x` along the route,
    /// from -1 at its start to 1 at its end, `y` pixels to the left of it. A
    /// position past an end carries on in the direction the route has there.
    pub(super) fn at(&self, x: f64, y: f64) -> Point {
        let count = self.points.len();
        if count < 2 {
            return self.points.first().copied().unwrap_or((0.0, 0.0));
        }
        let along = ((x / 2.0 + 0.5) * self.reached[count - 1]).round();
        let index = self.reached[1..count - 1].partition_point(|reached| reached.round() <= along);
        let from = self.points[index];
        let (dx, dy) = unit(from, self.points[index + 1]);
        let forward = along - self.reached[index];
        (
            from.0 + dx * forward + dy * y,
            from.1 + dy * forward - dx * y,
        )
    }
}

/// The route of the connector at `position`, without points when draw.io
/// leaves the connector out. The cells it ends on have to be placed already.
pub(super) fn route_edge(scene: &Scene<'_>, position: usize) -> Track {
    Track::new(route_points(scene, position))
}

fn route_points(scene: &Scene<'_>, position: usize) -> Vec<Point> {
    let cell = &scene.cells[position];
    let style = &cell.style;
    let origin = scene.origin(position);
    let geometry = &cell.geometry;
    let shift = |(x, y): Point| (x + origin.0, y + origin.1);
    let waypoints: Vec<Point> = geometry.points.iter().copied().map(shift).collect();
    let (Ok(source), Ok(target)) = (terminal(scene, &cell.source), terminal(scene, &cell.target))
    else {
        return Vec::new();
    };
    let looped = !cell.source.is_empty() && cell.source == cell.target && source.is_some();
    let start = source.as_ref().map_or_else(
        || geometry.source_point.map(shift),
        |source| connection_point(style, source, "exit"),
    );
    let end = target.as_ref().map_or_else(
        || geometry.target_point.map(shift),
        |target| connection_point(style, target, "entry"),
    );
    if (source.is_none() && start.is_none()) || (target.is_none() && end.is_none()) {
        return Vec::new();
    }
    let fixed_loop = style.flag("orthogonalloop")
        && ["exit", "entry"]
            .iter()
            .any(|prefix| connection_constraint(style, prefix).is_some());
    let router = if looped && waypoints.len() < 2 && !fixed_loop {
        style
            .get("loopstyle")
            .map_or(Some(Router::Loop), Router::named)
    } else {
        Router::of(style)
    };
    let route = Route {
        style,
        source: source.as_ref(),
        target: target.as_ref(),
        start,
        end,
        waypoints: &waypoints,
    };
    let bends = match router {
        None => waypoints.clone(),
        Some(Router::Orthogonal) => route.orthogonal(),
        Some(Router::Segment) => route.segment(),
        Some(Router::Elbow) => route.elbow(),
        Some(Router::SideToSide) => route.side_to_side(),
        Some(Router::TopToBottom) => route.top_to_bottom(),
        Some(Router::EntityRelation) => route.entity_relation(),
        Some(Router::Isometric) => route.isometric(),
        Some(Router::Loop) => route.self_loop(),
    };
    // The free ends come last, the target's before the source's: each aims at
    // the point next to it, which for a straight line is the other end.
    let orthogonal = style.get("orthogonal").map_or_else(
        || {
            !matches!(
                Router::of(style),
                None | Some(Router::Isometric | Router::Loop)
            )
        },
        |value| value != "0",
    );
    let floating = |terminal: Option<&Terminal<'_>>, toward: Option<Point>, side: &str| {
        let spacing = style.number("perimeterspacing", 0.0) + style.number(side, 0.0);
        Some(floating_point(terminal?, toward?, orthogonal, spacing))
    };
    let last = end.or_else(|| {
        let toward = bends
            .last()
            .copied()
            .or(start)
            .or_else(|| source.as_ref().map(|source| source.rect.center()));
        floating(target.as_ref(), toward, "targetperimeterspacing")
    });
    let first = start.or_else(|| {
        let toward = bends.first().copied().or(last);
        floating(source.as_ref(), toward, "sourceperimeterspacing")
    });
    let (Some(first), Some(last)) = (first, last) else {
        return Vec::new();
    };
    let mut points = vec![first];
    points.extend(bends);
    points.push(last);
    points.retain(|point| point.0.is_finite() && point.1.is_finite());
    let points = drop_close(points);
    // A point on a straight run still bends a curve, so a curve keeps it.
    if style.flag("curved") || style.flag("bezier") {
        dedupe(points)
    } else {
        simplify(points)
    }
}

/// Drops every point less than one unit from the one before it on both axes,
/// dropped or not, as draw.io does, the last one too. Between shapes that are not quite level a
/// connector would otherwise end in a step too small to see, and its arrowhead
/// would point along that step.
fn drop_close(points: Vec<Point>) -> Vec<Point> {
    let mut kept = Vec::<Point>::with_capacity(points.len());
    for (index, &point) in points.iter().enumerate() {
        let close = index > 0 && {
            let before = points[index - 1];
            (before.0 - point.0).abs() < 1.0 && (before.1 - point.1).abs() < 1.0
        };
        // A connector keeps two ends, however near.
        if !close || (index + 1 == points.len() && kept.len() < 2) {
            kept.push(point);
        }
    }
    kept
}

/// The cell a connector ends on, if it names one. An error is an end draw.io
/// does not show, and then not the connector either.
fn terminal<'a>(scene: &Scene<'a>, id: &str) -> std::result::Result<Option<Terminal<'a>>, ()> {
    let Some(&position) = scene.index.get(id) else {
        return Ok(None);
    };
    if scene.absent[position] {
        return Err(());
    }
    let cell = &scene.cells[position];
    if cell.vertex {
        let rect = scene.rect(position);
        return Ok(Some(Terminal {
            cell,
            rect,
            rest: rect.center(),
        }));
    }
    if !cell.edge {
        return Ok(None);
    }
    // Connectors that end on each other have no route to give.
    let track = scene.tracks.get(&position).ok_or(())?;
    Ok(Some(Terminal {
        cell,
        rect: track.bounds,
        rest: track.at(0.0, 0.0),
    }))
}

/// The connection point `prefix` (`exit` or `entry`) names, as fractions of
/// the shape's box.
fn connection_constraint(style: &Style, prefix: &str) -> Option<Point> {
    let read = |axis: &str| {
        style
            .get(&format!("{prefix}{axis}"))?
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map(bounded)
    };
    read("x").zip(read("y"))
}

fn rotate(point: Point, degrees: f64, center: Point) -> Point {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (x, y) = (point.0 - center.0, point.1 - center.1);
    (x * cos - y * sin + center.0, y * cos + x * sin + center.1)
}

/// Where a fixed connection point lies: on the shape's box turned to its
/// `direction`, then, unless `exitPerimeter=0`, pushed out along the line
/// from the centre to the shape's perimeter.
fn connection_point(style: &Style, terminal: &Terminal<'_>, prefix: &str) -> Option<Point> {
    let shape = &terminal.cell.style;
    // This perimeter fixes the end even where the connector names no point.
    if shape.get("perimeter") == Some("centerPerimeter") {
        return Some(terminal.rect.center());
    }
    let (px, py) = connection_constraint(style, prefix)?;
    let bounds = grown(terminal.rect, shape.number("perimeterspacing", 0.0));
    let center = bounds.center();
    let turns = shape.get("anchorpointdirection") != Some("0");
    let (sideways, turn) = match shape.get("direction") {
        Some("north") => (true, 270.0),
        Some("west") => (false, 180.0),
        Some("south") => (true, 90.0),
        _ => (false, 0.0),
    };
    let turn = if turns { turn } else { 0.0 };
    let legacy = shape.get("legacyanchorpoints") != Some("0");
    // The older rule turns the box only along with the anchor points.
    let bounds = if sideways && (turns || !legacy) {
        directed_rect(bounds, "south").0
    } else {
        bounds
    };
    let mut point = (
        bounds.x + px * bounds.width + style.number(&format!("{prefix}dx"), 0.0),
        bounds.y + py * bounds.height + style.number(&format!("{prefix}dy"), 0.0),
    );
    let perimeter = style
        .get(&format!("{prefix}perimeter"))
        .is_none_or(|value| value != "0");
    if terminal.cell.vertex && !(legacy && perimeter) {
        let (mut across, mut down) = (shape.flag("fliph"), shape.flag("flipv"));
        if sideways {
            std::mem::swap(&mut across, &mut down);
        }
        if across {
            point.0 = 2.0 * center.0 - point.0;
        }
        if down {
            point.1 = 2.0 * center.1 - point.1;
        }
    }
    if turn != 0.0 {
        point = rotate(point, turn, center);
    }
    if perimeter {
        point = perimeter_point(terminal, point, false, 0.0);
    }
    let rotation = shape.number("rotation", 0.0);
    if rotation != 0.0 {
        point = rotate(point, rotation, center);
    }
    Some(point)
}

fn floating_point(terminal: &Terminal<'_>, toward: Point, orthogonal: bool, spacing: f64) -> Point {
    let rotation = terminal.cell.style.number("rotation", 0.0);
    if !terminal.cell.vertex || rotation == 0.0 {
        return perimeter_point(terminal, toward, orthogonal, spacing);
    }
    let center = terminal.rect.center();
    let toward = rotate(toward, -rotation, center);
    let point = perimeter_point(terminal, toward, false, spacing);
    rotate(point, rotation, center)
}

fn grown(rect: Rect, by: f64) -> Rect {
    Rect {
        x: rect.x - by,
        y: rect.y - by,
        width: rect.width + 2.0 * by,
        height: rect.height + 2.0 * by,
    }
}

/// Where a line from `toward` meets the terminal, on the perimeter its style
/// names. draw.io's default is the box, whatever the shape looks like; a name
/// it does not know, like `perimeter=none`, leaves the line at the centre.
fn perimeter_point(
    terminal: &Terminal<'_>,
    toward: Point,
    orthogonal: bool,
    spacing: f64,
) -> Point {
    let style = &terminal.cell.style;
    if !terminal.cell.vertex {
        return terminal.rest;
    }
    let name = style.get("perimeter").unwrap_or("rectanglePerimeter");
    let bounds = grown(
        terminal.rect,
        spacing + style.number("perimeterspacing", 0.0),
    );
    if bounds.width <= 0.0 && bounds.height <= 0.0 {
        return terminal.rest;
    }
    let (cx, cy) = bounds.center();
    let (flip_h, flip_v) = (style.flag("fliph"), style.flag("flipv"));
    let mirror = |(x, y): Point| {
        (
            if flip_h { 2.0 * cx - x } else { x },
            if flip_v { 2.0 * cy - y } else { y },
        )
    };
    perimeter(name, style, bounds, mirror(toward), orthogonal)
        .filter(|point| point.0.is_finite() && point.1.is_finite())
        .map_or(terminal.rest, mirror)
}

fn perimeter(
    name: &str,
    style: &Style,
    bounds: Rect,
    toward: Point,
    orthogonal: bool,
) -> Option<Point> {
    let direction = style.text("direction", "east");
    match name {
        "rectanglePerimeter" => Some(rectangle_perimeter(bounds, toward, orthogonal)),
        "orthogonalPerimeter" => Some(rectangle_perimeter(bounds, toward, true)),
        "calloutPerimeter" => {
            let tail = style.number("size", 30.0).min(bounds.height).max(0.0);
            Some(rectangle_perimeter(
                callout_box(bounds, tail, &direction, style),
                toward,
                orthogonal,
            ))
        }
        "ellipsePerimeter" => ellipse_perimeter(bounds, toward, orthogonal),
        "rhombusPerimeter" => rhombus_perimeter(bounds, toward, orthogonal),
        "trianglePerimeter" => triangle_perimeter(bounds, toward, orthogonal, &direction),
        "lifelinePerimeter" | "backbonePerimeter" => {
            let half = style.number("strokewidth", 1.0) / 2.0 - 1.0;
            let (cx, cy) = bounds.center();
            if name == "lifelinePerimeter" {
                let half = if toward.0 < cx { -(half + 1.0) } else { half };
                let head = style.number("size", 40.0);
                return Some((
                    cx + half,
                    toward.1.max(bounds.y + head).min(bounds.bottom()),
                ));
            }
            let half = half + (style.number("backbonesize", 2.0) / 2.0 - 1.0);
            if matches!(direction.as_str(), "north" | "south") {
                let half = if toward.0 < cx { -(half + 1.0) } else { half };
                return Some((cx + half, toward.1.max(bounds.y).min(bounds.bottom())));
            }
            let half = if toward.1 < cy { -(half + 1.0) } else { half };
            Some((toward.0.max(bounds.x).min(bounds.right()), cy + half))
        }
        "parallelogramPerimeter"
        | "trapezoidPerimeter"
        | "stepPerimeter"
        | "hexagonPerimeter"
        | "hexagonPerimeter2" => {
            let outline = perimeter_outline(name, style, bounds, &direction);
            // The older hexagon is met on the way to its centre from a point
            // off its corner, where the others leave the line at the centre.
            let off_corner = (toward.0 < bounds.x || toward.0 > bounds.right())
                && (toward.1 < bounds.y || toward.1 > bounds.bottom());
            let orthogonal = orthogonal && !(name == "hexagonPerimeter" && off_corner);
            let (mut cx, mut cy) = bounds.center();
            if orthogonal {
                if toward.0 < bounds.x || toward.0 > bounds.right() {
                    cy = toward.1;
                } else {
                    cx = toward.0;
                }
            }
            (0..outline.len())
                .filter_map(|index| {
                    let next = outline[(index + 1) % outline.len()];
                    intersection(outline[index], next, (cx, cy), toward)
                })
                .min_by(|a, b| distance(*a, toward).total_cmp(&distance(*b, toward)))
        }
        _ => None,
    }
}

/// Where the segments `a`–`b` and `c`–`d` cross.
fn intersection(a: Point, b: Point, c: Point, d: Point) -> Option<Point> {
    let denominator = (d.1 - c.1) * (b.0 - a.0) - (d.0 - c.0) * (b.1 - a.1);
    let along = ((d.0 - c.0) * (a.1 - c.1) - (d.1 - c.1) * (a.0 - c.0)) / denominator;
    let across = ((b.0 - a.0) * (a.1 - c.1) - (b.1 - a.1) * (a.0 - c.0)) / denominator;
    ((0.0..=1.0).contains(&along) && (0.0..=1.0).contains(&across))
        .then_some((a.0 + along * (b.0 - a.0), a.1 + along * (b.1 - a.1)))
}

/// The box of a callout's bubble: its bounds less the tail, which sits at the
/// bottom until the shape is turned or mirrored.
fn callout_box(bounds: Rect, tail: f64, direction: &str, style: &Style) -> Rect {
    let tail = tail.round();
    let mirrored = if matches!(direction, "north" | "south") {
        style.flag("fliph")
    } else {
        style.flag("flipv")
    };
    let (left, top, right, bottom) = match (direction, mirrored) {
        ("south", false) | ("north", true) => (tail, 0.0, 0.0, 0.0),
        ("north", false) | ("south", true) => (0.0, 0.0, tail, 0.0),
        ("west", false) => (0.0, tail, 0.0, 0.0),
        ("west", true) => (0.0, 0.0, 0.0, tail),
        (_, true) => (0.0, tail, 0.0, 0.0),
        _ => (0.0, 0.0, 0.0, tail),
    };
    Rect {
        x: bounds.x + left,
        y: bounds.y + top,
        width: bounds.width - left - right,
        height: bounds.height - top - bottom,
    }
}

fn rectangle_perimeter(bounds: Rect, toward: Point, orthogonal: bool) -> Point {
    let (cx, cy) = bounds.center();
    let (dx, dy) = (toward.0 - cx, toward.1 - cy);
    let alpha = dy.atan2(dx);
    let beta = PI / 2.0 - alpha;
    let corner = bounds.height.atan2(bounds.width);
    let mut point = if alpha < corner - PI || alpha > PI - corner {
        (bounds.x, cy - bounds.width * alpha.tan() / 2.0)
    } else if alpha < -corner {
        (cx - bounds.height * beta.tan() / 2.0, bounds.y)
    } else if alpha < corner {
        (bounds.right(), cy + bounds.width * alpha.tan() / 2.0)
    } else {
        (cx + bounds.height * beta.tan() / 2.0, bounds.bottom())
    };
    if orthogonal {
        if toward.0 >= bounds.x && toward.0 <= bounds.right() {
            point.0 = toward.0;
        } else if toward.1 >= bounds.y && toward.1 <= bounds.bottom() {
            point.1 = toward.1;
        }
        if toward.0 < bounds.x {
            point.0 = bounds.x;
        } else if toward.0 > bounds.right() {
            point.0 = bounds.right();
        }
        if toward.1 < bounds.y {
            point.1 = bounds.y;
        } else if toward.1 > bounds.bottom() {
            point.1 = bounds.bottom();
        }
    }
    point
}

fn ellipse_perimeter(bounds: Rect, toward: Point, orthogonal: bool) -> Option<Point> {
    let (a, b) = (bounds.width / 2.0, bounds.height / 2.0);
    let (cx, cy) = bounds.center();
    let (px, py) = toward;
    // draw.io drops the fraction of the slope's rise and run.
    let (dx, dy) = ((px - cx).trunc(), (py - cy).trunc());
    if dx == 0.0 {
        return Some(if dy == 0.0 {
            (px, py)
        } else {
            (cx, cy + b * dy.signum())
        });
    }
    if orthogonal {
        if py >= bounds.y && py <= bounds.bottom() {
            let ty = py - cy;
            let reach = (a * a * (1.0 - ty * ty / (b * b))).max(0.0).sqrt();
            return Some((cx + if px <= bounds.x { -reach } else { reach }, py));
        }
        if px >= bounds.x && px <= bounds.right() {
            let tx = px - cx;
            let reach = (b * b * (1.0 - tx * tx / (a * a))).max(0.0).sqrt();
            return Some((px, cy + if py <= bounds.y { -reach } else { reach }));
        }
    }
    let slope = dy / dx;
    let reach = a * b / (a * a * slope * slope + b * b).sqrt();
    // The crossing nearer to the other end, which is the one on its side.
    let reach = if px < cx { -reach } else { reach };
    Some((cx + reach, cy + slope * reach))
}

fn rhombus_perimeter(bounds: Rect, toward: Point, orthogonal: bool) -> Option<Point> {
    let (cx, cy) = bounds.center();
    let (px, py) = toward;
    if cx == px {
        return Some((cx, if cy > py { bounds.y } else { bounds.bottom() }));
    }
    if cy == py {
        return Some((if cx > px { bounds.x } else { bounds.right() }, cy));
    }
    let mut aim = (cx, cy);
    if orthogonal {
        if px >= bounds.x && px <= bounds.right() {
            aim.0 = px;
        } else if py >= bounds.y && py <= bounds.bottom() {
            aim.1 = py;
        }
    }
    let tip = (cx, if py < cy { bounds.y } else { bounds.bottom() });
    let side = (if px < cx { bounds.x } else { bounds.right() }, cy);
    intersection(toward, aim, tip, side)
}

fn triangle_perimeter(
    bounds: Rect,
    toward: Point,
    orthogonal: bool,
    direction: &str,
) -> Option<Point> {
    let Rect {
        x,
        y,
        width,
        height,
    } = bounds;
    let (right, bottom) = (bounds.right(), bounds.bottom());
    let (cx, cy) = bounds.center();
    let vertical = matches!(direction, "north" | "south");
    let (start, corner, end) = match direction {
        "north" => ((x, bottom), (cx, y), (right, bottom)),
        "south" => ((x, y), (cx, bottom), (right, y)),
        "west" => ((right, y), (x, cy), (right, bottom)),
        _ => ((x, y), (right, cy), (x, bottom)),
    };
    let (dx, dy) = (toward.0 - cx, toward.1 - cy);
    let alpha = if vertical { dx.atan2(dy) } else { dy.atan2(dx) };
    let t = if vertical {
        width.atan2(height)
    } else {
        height.atan2(width)
    };
    let base = if matches!(direction, "north" | "west") {
        alpha > -t && alpha < t
    } else {
        alpha < t - PI || alpha > PI - t
    };
    let found = if base {
        if orthogonal && vertical && toward.0 >= start.0 && toward.0 <= end.0 {
            Some((toward.0, start.1))
        } else if orthogonal && !vertical && toward.1 >= start.1 && toward.1 <= end.1 {
            Some((start.0, toward.1))
        } else {
            Some(match direction {
                "north" => (cx + height * alpha.tan() / 2.0, bottom),
                "south" => (cx - height * alpha.tan() / 2.0, y),
                "west" => (right, cy + width * alpha.tan() / 2.0),
                _ => (x, cy - width * alpha.tan() / 2.0),
            })
        }
    } else {
        let mut aim = (cx, cy);
        if orthogonal {
            if toward.1 >= y && toward.1 <= bottom {
                aim = (
                    if vertical {
                        cx
                    } else if direction == "west" {
                        right
                    } else {
                        x
                    },
                    toward.1,
                );
            } else if toward.0 >= x && toward.0 <= right {
                aim = (
                    toward.0,
                    if !vertical {
                        cy
                    } else if direction == "north" {
                        bottom
                    } else {
                        y
                    },
                );
            }
        }
        if (vertical && toward.0 <= cx) || (!vertical && toward.1 <= cy) {
            intersection(toward, aim, start, corner)
        } else {
            intersection(toward, aim, corner, end)
        }
        .or(Some(aim))
    };
    found.or(Some((cx, cy)))
}

/// The outline draw.io's perimeter of a slanted shape follows, for the
/// shape's `direction`.
fn perimeter_outline(name: &str, style: &Style, bounds: Rect, direction: &str) -> Vec<Point> {
    let Rect {
        x,
        y,
        width,
        height,
    } = bounds;
    let (right, bottom) = (bounds.right(), bounds.bottom());
    let (cx, cy) = bounds.center();
    let vertical = matches!(direction, "north" | "south");
    let along = if vertical { height } else { width };
    let hexagon = name.starts_with("hexagon");
    let size = if name == "hexagonPerimeter" {
        // The older hexagon has no size of its own.
        along * 0.25
    } else if style.get("fixedsize").is_some_and(|value| value != "0") {
        let limit = match (name, direction) {
            ("parallelogramPerimeter", "east" | "west") | ("trapezoidPerimeter", "east") => 0.5,
            _ => 1.0,
        };
        style.number("size", 20.0).min(along * limit).max(0.0)
    } else {
        along
            * style
                .number("size", if hexagon { 0.25 } else { 0.2 })
                .clamp(0.0, 1.0)
    };
    match (name, direction) {
        ("parallelogramPerimeter", "north" | "south") => vec![
            (x, y),
            (right, y + size),
            (right, bottom),
            (x, bottom - size),
        ],
        ("parallelogramPerimeter", _) => vec![
            (x + size, y),
            (right, y),
            (right - size, bottom),
            (x, bottom),
        ],
        ("trapezoidPerimeter", "west") => vec![
            (x, y),
            (right, y),
            (right - size, bottom),
            (x + size, bottom),
        ],
        ("trapezoidPerimeter", "north") => vec![
            (x, y + size),
            (right, y),
            (right, bottom),
            (x, bottom - size),
        ],
        ("trapezoidPerimeter", "south") => vec![
            (x, y),
            (right, y + size),
            (right, bottom - size),
            (x, bottom),
        ],
        ("trapezoidPerimeter", _) => vec![
            (x + size, y),
            (right - size, y),
            (right, bottom),
            (x, bottom),
        ],
        ("stepPerimeter", "west") => vec![
            (x + size, y),
            (right, y),
            (right - size, cy),
            (right, bottom),
            (x + size, bottom),
            (x, cy),
        ],
        ("stepPerimeter", "north") => vec![
            (x, y + size),
            (cx, y),
            (right, y + size),
            (right, bottom),
            (cx, bottom - size),
            (x, bottom),
        ],
        ("stepPerimeter", "south") => vec![
            (x, y),
            (cx, y + size),
            (right, y),
            (right, bottom - size),
            (cx, bottom),
            (x, bottom - size),
        ],
        ("stepPerimeter", _) => vec![
            (x, y),
            (right - size, y),
            (right, cy),
            (right - size, bottom),
            (x, bottom),
            (x + size, cy),
        ],
        (_, "north" | "south") => vec![
            (cx, y),
            (right, y + size),
            (right, bottom - size),
            (cx, bottom),
            (x, bottom - size),
            (x, y + size),
        ],
        _ => vec![
            (x + size, y),
            (right - size, y),
            (right, cy),
            (right - size, bottom),
            (x + size, bottom),
            (x, cy),
        ],
    }
}

const WEST: u32 = 1;
const NORTH: u32 = 2;
const SOUTH: u32 = 4;
const EAST: u32 = 8;
const ALL: u32 = 15;

fn reversed(side: u32) -> u32 {
    match side {
        WEST => EAST,
        NORTH => SOUTH,
        SOUTH => NORTH,
        _ => WEST,
    }
}

/// The sides a shape's `portConstraint`, or the connector's own
/// `sourcePortConstraint` or `targetPortConstraint`, allows.
fn port_constraints(terminal: &Terminal<'_>, edge: &Style, key: &str) -> Option<u32> {
    let shape = &terminal.cell.style;
    let allowed = shape.get("portconstraint").or_else(|| edge.get(key))?;
    let rotation = if shape.flag("portconstraintrotation") {
        shape.number("rotation", 0.0)
    } else {
        0.0
    };
    let turns = if rotation > 45.0 {
        if rotation >= 135.0 { 2 } else { 1 }
    } else if rotation < -45.0 {
        if rotation <= -135.0 { 2 } else { 3 }
    } else {
        0
    };
    // Clockwise, so that turning the shape moves each side along.
    const SIDES: [(&str, u32); 4] = [
        ("north", NORTH),
        ("east", EAST),
        ("south", SOUTH),
        ("west", WEST),
    ];
    Some(
        SIDES
            .iter()
            .enumerate()
            .filter(|(_, (name, _))| allowed.contains(name))
            .fold(0, |mask, (index, _)| mask | SIDES[(index + turns) % 4].1),
    )
}

/// `mxEdgeStyle.routePatterns`: the steps from one shape to the other, by the
/// side the route leaves and the side it enters, both counted from the
/// quadrant the target lies in. Each step has a direction in its low four
/// bits and what it runs to in the rest.
const ROUTE_PATTERNS: [[&[u32]; 4]; 4] = [
    [
        &[513, 2308, 2081, 2562],
        &[513, 1090, 514, 2184, 2114, 2561],
        &[513, 1090, 514, 2564, 2184, 2562],
        &[513, 2308, 2561, 1090, 514, 2568, 2308],
    ],
    [
        &[514, 1057, 513, 2308, 2081, 2562],
        &[514, 2184, 2114, 2561],
        &[514, 2184, 2562, 1057, 513, 2564, 2184],
        &[514, 1057, 513, 2568, 2308, 2561],
    ],
    [
        &[1090, 514, 1057, 513, 2308, 2081, 2562],
        &[2114, 2561],
        &[1090, 2562, 1057, 513, 2564, 2184],
        &[1090, 514, 1057, 513, 2308, 2561, 2568],
    ],
    [
        &[2081, 2562],
        &[1057, 513, 1090, 514, 2184, 2114, 2561],
        &[1057, 513, 1090, 514, 2184, 2562, 2564],
        &[1057, 2561, 1090, 514, 2568, 2308],
    ],
];
const SIDE_MASK: u32 = 480;
const CENTER_MASK: u32 = 512;
const SOURCE_MASK: u32 = 1024;
const TARGET_MASK: u32 = 2048;

/// A connector's ends and waypoints, as the routers take them. `start` and
/// `end` are the fixed ends; a free one is found after the bends are.
struct Route<'a> {
    style: &'a Style,
    source: Option<&'a Terminal<'a>>,
    target: Option<&'a Terminal<'a>>,
    start: Option<Point>,
    end: Option<Point>,
    waypoints: &'a [Point],
}

impl Route<'_> {
    /// The two ends as boxes with their routing centres, a fixed end being a
    /// box without a size.
    fn boxes(&self) -> Option<[(Rect, Point); 2]> {
        let end = |fixed: Option<Point>, terminal: Option<&Terminal<'_>>| {
            fixed
                .map(|point| (at_point(point), point))
                .or_else(|| terminal.map(|terminal| (terminal.rect, terminal.routing_center())))
        };
        Some([end(self.start, self.source)?, end(self.end, self.target)?])
    }

    /// How far the route runs straight out of an end: `jettySize`, where
    /// `auto` makes room for the arrowhead.
    fn jetty(&self, end: &str) -> f64 {
        let style = self.style;
        let key = format!("{end}jettysize");
        let value = style.get(&key).or_else(|| style.get("jettysize"));
        if value != Some("auto") {
            return value
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
                .map_or(ORTH_BUFFER, bounded);
        }
        let (arrow, size) = if end == "source" {
            (style.text("startarrow", "none"), "startsize")
        } else {
            (style.text("endarrow", "classic"), "endsize")
        };
        if arrow == "none" {
            return 2.0 * ORTH_BUFFER;
        }
        let size = style.number(size, DEFAULT_MARKER_SIZE);
        ((size + ORTH_BUFFER) / ORTH_BUFFER).ceil().max(2.0) * ORTH_BUFFER
    }

    /// `mxEdgeStyle.OrthConnector`.
    fn orthogonal(&self) -> Vec<Point> {
        let source = self.source.map(|source| tenth_rect(source.rect));
        let target = self.target.map(|target| tenth_rect(target.rect));
        let start = self.start.map(tenth_point);
        let end = self.end.map(tenth_point);
        let jetties = [self.jetty("source"), self.jetty("target")];
        let clearance = jetties[0] + jetties[1];
        let close = start
            .zip(end)
            .is_some_and(|(start, end)| distance(start, end) < clearance);
        if close || !self.waypoints.is_empty() {
            return self.segment();
        }
        // An end in the open counts as a box of one pixel.
        let place = |rect: Option<Rect>, point: Option<Point>| {
            rect.or_else(|| {
                point.map(|point| Rect {
                    width: 1.0,
                    height: 1.0,
                    ..at_point(point)
                })
            })
        };
        let (Some(from), Some(to)) = (place(source, start), place(target, end)) else {
            return Vec::new();
        };
        let turned = |rect: Rect, terminal: Option<&Terminal<'_>>| {
            let rotation =
                terminal.map_or(0.0, |terminal| terminal.cell.style.number("rotation", 0.0));
            if rotation == 0.0 {
                rect
            } else {
                turned_bounds(rect, shape_transform(rect, rotation, false, false))
            }
        };
        let geo = [turned(from, self.source), turned(to, self.target)];
        if geo
            .iter()
            .any(|rect| rect.width == 0.0 || rect.height == 0.0)
        {
            return Vec::new();
        }
        let allowed = [
            self.source
                .and_then(|end| port_constraints(end, self.style, "sourceportconstraint"))
                .unwrap_or(ALL),
            self.target
                .and_then(|end| port_constraints(end, self.style, "targetportconstraint"))
                .unwrap_or(ALL),
        ];
        // How far out each side the route may run, by the patterns' side bits:
        // left 1, top 2, right 4, bottom 8.
        let limit = |end: usize, side: u32| {
            let (rect, jetty) = (geo[end], jetties[end]);
            match side {
                1 => rect.x - jetty,
                2 => rect.y - jetty,
                4 => rect.right() + jetty,
                8 => rect.bottom() + jetty,
                _ => 0.0,
            }
        };
        let (from, to) = (geo[0].center(), geo[1].center());
        let (dx, dy) = (from.0 - to.0, from.1 - to.1);
        let quadrant: u32 = if dx < 0.0 {
            if dy < 0.0 { 2 } else { 1 }
        } else if dy <= 0.0 {
            if dx == 0.0 { 2 } else { 3 }
        } else {
            0
        };
        // Which side each end uses, and where along it: a fixed point decides
        // both.
        let mut side = [0u32; 2];
        let mut share = [
            if source.is_some() {
                (0.5, 0.5)
            } else {
                (0.0, 0.0)
            },
            if target.is_some() {
                (0.5, 0.5)
            } else {
                (0.0, 0.0)
            },
        ];
        for (index, fixed) in [source.and(start), target.and(end)].into_iter().enumerate() {
            let Some((x, y)) = fixed else { continue };
            let rect = geo[index];
            share[index] = ((x - rect.x) / rect.width, (y - rect.y) / rect.height);
            if (x - rect.x).abs() <= 1.0 {
                side[index] = WEST;
            } else if (x - rect.right()).abs() <= 1.0 {
                side[index] = EAST;
            }
            if (y - rect.y).abs() <= 1.0 {
                side[index] = NORTH;
            } else if (y - rect.bottom()).abs() <= 1.0 {
                side[index] = SOUTH;
            }
        }
        let above = geo[0].y - geo[1].bottom();
        let left = geo[0].x - geo[1].right();
        let below = geo[1].y - geo[0].bottom();
        let right = geo[1].x - geo[0].right();
        // The room between the shapes beyond their jetties: to the left,
        // above, to the right and below.
        let separation = [left, above, right, below].map(|gap| (gap - clearance).max(0.0));
        let mut level = [if left >= right { WEST } else { EAST }; 2];
        level[1] = reversed(level[0]);
        let mut plumb = [if above >= below { NORTH } else { SOUTH }; 2];
        plumb[1] = reversed(plumb[0]);
        let across = left.max(right);
        let down = above.max(below);
        let mut preferred = [[0u32; 2]; 2];
        for index in 0..2 {
            if side[index] != 0 {
                continue;
            }
            if level[index] & allowed[index] == 0 {
                level[index] = reversed(level[index]);
            }
            if plumb[index] & allowed[index] == 0 {
                plumb[index] = reversed(plumb[index]);
            }
            preferred[index] = [plumb[index], level[index]];
        }
        let mut settled = false;
        if down > 0.0 && across > 0.0 {
            // Apart on both axes: one corner does.
            if level[0] & allowed[0] > 0 && plumb[1] & allowed[1] > 0 {
                preferred = [[level[0], plumb[0]], [plumb[1], level[1]]];
                settled = true;
            } else if plumb[0] & allowed[0] > 0 && level[1] & allowed[1] > 0 {
                preferred = [[plumb[0], level[0]], [level[1], plumb[1]]];
                settled = true;
            }
        }
        if down > 0.0 && !settled {
            preferred = [[plumb[0], level[0]], [plumb[1], level[1]]];
            settled = true;
        }
        if across > 0.0 && !settled {
            preferred = [[level[0], plumb[0]], [level[1], plumb[1]]];
        }
        for index in 0..2 {
            if side[index] != 0 {
                continue;
            }
            let mask = allowed[index];
            if preferred[index][0] & mask == 0 {
                preferred[index][0] = preferred[index][1];
            }
            // The first of its own two choices and the other end's two that
            // the constraints allow.
            side[index] = [
                preferred[index][0],
                preferred[index][1],
                preferred[1 - index][index],
                preferred[1 - index][1 - index],
            ]
            .into_iter()
            .map(|choice| choice & mask)
            .find(|choice| *choice != 0)
            .unwrap_or(0);
            if mask.count_ones() == 1 {
                side[index] = mask;
            }
        }
        // Sides count clockwise from the west, then on from the quadrant.
        let clockwise = |side: u32| if side == EAST { 3 } else { side };
        let turn = |side: u32| (clockwise(side) + 3 - quadrant) % 4;
        let pattern = ROUTE_PATTERNS[turn(side[0]) as usize][turn(side[1]) as usize];
        let is_level = |side: u32| side & (EAST | WEST) != 0;
        let (rect, jetty) = (geo[0], jetties[0]);
        let on_side = (
            rect.x + share[0].0 * rect.width,
            rect.y + share[0].1 * rect.height,
        );
        let mut points: Vec<[f64; 2]> = vec![match side[0] {
            WEST => [rect.x - jetty, on_side.1],
            SOUTH => [on_side.0, rect.bottom() + jetty],
            EAST => [rect.right() + jetty, on_side.1],
            NORTH => [on_side.0, rect.y - jetty],
            _ => [rect.x, rect.y],
        }];
        let first_axis = usize::from(!is_level(side[0]));
        let mut last_axis = first_axis;
        for step in pattern {
            const VECTORS: [[f64; 2]; 4] = [[-1.0, 0.0], [0.0, -1.0], [1.0, 0.0], [0.0, 1.0]];
            let heading = (clockwise(step & 15) + quadrant - 1) as usize % 4;
            let vector = VECTORS[heading];
            let axis = heading % 2;
            let mut point = *points.last().expect("the route has a first point");
            if axis != last_axis {
                points.push(point);
            }
            let mut border = ((step & SIDE_MASK) >> 5) << quadrant;
            if border > 15 {
                border >>= 4;
            }
            let center = step & CENTER_MASK != 0;
            if step & (SOURCE_MASK | TARGET_MASK) != 0 && border < 9 {
                let end = usize::from(step & SOURCE_MASK == 0);
                let goal = match (center, axis) {
                    (true, 0) => geo[end].x + share[end].0 * geo[end].width,
                    (true, _) => geo[end].y + share[end].1 * geo[end].height,
                    _ => limit(end, border),
                };
                let ahead = (goal - point[axis]) * vector[axis];
                if ahead > 0.0 {
                    point[axis] += vector[axis] * ahead;
                }
            } else if center {
                point[axis] += vector[axis] * separation[heading] / 2.0;
            }
            let count = points.len();
            points[count - 1] = point;
            if count > 1 && points[count - 2][axis] == point[axis] {
                points.pop();
            } else {
                last_axis = axis;
            }
        }
        // The last point stays only when the route then arrives at the target
        // on the axis of the side it enters by.
        let turns = usize::from(usize::from(!is_level(side[1])) != first_axis);
        if turns != points.len() % 2 {
            points.pop();
        }
        points
            .into_iter()
            .map(|[x, y]| tenth_point((x, y)))
            .collect()
    }

    /// `mxEdgeStyle.SegmentConnector`: each waypoint fixes where one segment
    /// runs, the segments alternating between horizontal and vertical.
    fn segment(&self) -> Vec<Point> {
        const TOLERANCE: f64 = 1.0;
        let source = self.source.map(|source| tenth_rect(source.rect));
        let target = self.target.map(|target| tenth_rect(target.rect));
        let start = self.start.map(tenth_point);
        let end = self.end.map(tenth_point);
        let center = |rect: Option<Rect>, terminal: Option<&Terminal<'_>>| {
            rect.map(|rect| routing_center(rect, terminal))
        };
        let Some(mut point) = start.or_else(|| center(source, self.source)) else {
            return Vec::new();
        };
        let outside_level =
            |rect: Option<Rect>, y: f64| rect.is_some_and(|r| y < r.y || y > r.bottom());
        let outside_plumb =
            |rect: Option<Rect>, x: f64| rect.is_some_and(|r| x < r.x || x > r.right());
        let snap = |hint: &mut Point, end: Option<Point>| {
            let Some(end) = end else { return };
            if (hint.0 - end.0).abs() < TOLERANCE {
                hint.0 = end.0;
            }
            if (hint.1 - end.1).abs() < TOLERANCE {
                hint.1 = end.1;
            }
        };
        let mut result = Vec::new();
        let mut hints = self.waypoints.to_vec();
        let mut horizontal = true;
        let mut hint = point;
        if !hints.is_empty() {
            if let Some(first) = hints.first_mut() {
                snap(first, Some(point));
            }
            if let Some(last) = hints.last_mut() {
                snap(last, end);
            }
            hint = hints[0];
            // Which way the first segment runs: along a hint that lies in a
            // terminal's horizontal or vertical channel, tried from the source
            // and then from the target.
            let mut term = if start.is_some() { None } else { source };
            let mut fixed = start;
            let mut current = hint;
            for pass in 0..2 {
                let fixed_plumb = fixed.is_some_and(|fixed| fixed.0 == current.0);
                let fixed_level = fixed.is_some_and(|fixed| fixed.1 == current.1);
                let in_level = term.is_some_and(|t| current.1 >= t.y && current.1 <= t.bottom());
                let in_plumb = term.is_some_and(|t| current.0 >= t.x && current.0 <= t.right());
                let level = fixed_level || (fixed.is_none() && in_level);
                let plumb = fixed_plumb || (fixed.is_none() && in_plumb);
                if !(pass == 0 && ((level && plumb) || (fixed_plumb && fixed_level))) {
                    if fixed.is_some() && !fixed_level && !fixed_plumb && (in_level || in_plumb) {
                        horizontal = !in_level;
                        break;
                    }
                    if plumb || level {
                        horizontal = if pass == 1 && !hints.len().is_multiple_of(2) {
                            plumb
                        } else {
                            level
                        };
                        break;
                    }
                }
                term = if end.is_some() { None } else { target };
                fixed = end;
                current = hints[hints.len() - 1];
                if fixed_plumb && fixed_level {
                    hints.remove(0);
                    if hints.is_empty() {
                        break;
                    }
                }
            }
            if horizontal
                && start.map_or_else(|| outside_level(source, hint.1), |start| start.1 != hint.1)
            {
                result.push((point.0, hint.1));
            } else if !horizontal
                && start.map_or_else(|| outside_plumb(source, hint.0), |start| start.0 != hint.0)
            {
                result.push((hint.0, point.1));
            }
            if horizontal {
                point.1 = hint.1;
            } else {
                point.0 = hint.0;
            }
            for &next in &hints {
                horizontal = !horizontal;
                hint = next;
                if horizontal {
                    point.1 = hint.1;
                } else {
                    point.0 = hint.0;
                }
                result.push(point);
            }
        }
        if let Some(finish) = end.or_else(|| center(target, self.target)) {
            if horizontal
                && end.map_or_else(|| outside_level(target, hint.1), |end| end.1 != hint.1)
            {
                result.push((finish.0, hint.1));
            } else if !horizontal
                && end.map_or_else(|| outside_plumb(target, hint.0), |end| end.0 != hint.0)
            {
                result.push((hint.0, finish.1));
            }
        }
        // Bends inside a shape the line leaves freely are dropped.
        if let (None, Some(source)) = (start, source) {
            let inside = result
                .iter()
                .take_while(|bend| contains(source, **bend))
                .count();
            result.drain(..inside);
        }
        if let (None, Some(target)) = (end, target) {
            while result.last().is_some_and(|bend| contains(target, *bend)) {
                result.pop();
            }
        }
        let mut previous = self.start;
        let mut bends: Vec<Point> = Vec::new();
        for bend in result.into_iter().map(tenth_point) {
            if previous.is_none_or(|previous| {
                (previous.0 - bend.0).abs() >= TOLERANCE || (previous.1 - bend.1).abs() >= TOLERANCE
            }) {
                bends.push(bend);
                previous = Some(bend);
            }
        }
        if let (false, Some(end), Some(last)) =
            (self.waypoints.is_empty(), end, bends.last().copied())
            && (end.0 - last.0).abs() <= TOLERANCE
            && (end.1 - last.1).abs() <= TOLERANCE
        {
            bends.pop();
            if let Some(last) = bends.last_mut() {
                snap(last, Some(end));
            }
        }
        bends
    }

    /// `mxEdgeStyle.ElbowConnector`: two bends, sideways unless `elbow` says
    /// `vertical` or the waypoint lies past both shapes on one axis.
    fn elbow(&self) -> Vec<Point> {
        let (mut vertical, mut level) = (false, false);
        if let (Some(source), Some(target)) = (self.source, self.target) {
            let (from, to) = (source.rect, target.rect);
            if let Some(&(x, y)) = self.waypoints.first() {
                vertical = y < from.y.min(to.y) || y > from.bottom().max(to.bottom());
                level = x < from.x.min(to.x) || x > from.right().max(to.right());
            } else {
                vertical = from.x.max(to.x) == from.right().min(to.right());
                level = !vertical && from.y.max(to.y) == from.bottom().min(to.bottom());
            }
        }
        if level || (!vertical && self.style.get("elbow") != Some("vertical")) {
            self.side_to_side()
        } else {
            self.top_to_bottom()
        }
    }

    fn side_to_side(&self) -> Vec<Point> {
        let Some([(from, start), (to, end)]) = self.boxes() else {
            return Vec::new();
        };
        let hint = self.waypoints.first().copied();
        let (left, right) = (from.x.max(to.x), from.right().min(to.right()));
        let x = hint.map_or_else(|| (right + (left - right) / 2.0).round(), |hint| hint.0);
        let level = |rect: Rect, center: Point| {
            hint.map(|hint| hint.1)
                .filter(|y| *y >= rect.y && *y <= rect.bottom())
                .unwrap_or(center.1)
        };
        let clear = |point: Point| !contains(to, point) && !contains(from, point);
        let mut bends = Vec::new();
        bends.extend(Some((x, level(from, start))).filter(|point| clear(*point)));
        bends.extend(Some((x, level(to, end))).filter(|point| clear(*point)));
        if bends.is_empty() {
            if let Some(hint) = hint {
                bends.extend(Some((x, hint.1)).filter(|point| clear(*point)));
            } else {
                let top = from.y.max(to.y);
                bends.push((x, top + (from.bottom().min(to.bottom()) - top) / 2.0));
            }
        }
        bends
    }

    fn top_to_bottom(&self) -> Vec<Point> {
        let Some([(from, start), (to, end)]) = self.boxes() else {
            return Vec::new();
        };
        let hint = self.waypoints.first().copied();
        let (top, bottom) = (from.y.max(to.y), from.bottom().min(to.bottom()));
        let y = hint.map_or_else(|| (bottom + (top - bottom) / 2.0).round(), |hint| hint.1);
        let plumb = |rect: Rect, center: Point| {
            hint.map(|hint| hint.0)
                .filter(|x| *x >= rect.x && *x <= rect.right())
                .unwrap_or(center.0)
        };
        let clear = |point: Point| !contains(to, point) && !contains(from, point);
        let mut bends = Vec::new();
        bends.extend(Some((plumb(from, start), y)).filter(|point| clear(*point)));
        bends.extend(Some((plumb(to, end), y)).filter(|point| clear(*point)));
        if bends.is_empty() {
            if let Some(hint) = hint {
                bends.extend(Some((hint.0, y)).filter(|point| clear(*point)));
            } else {
                let left = from.x.max(to.x);
                bends.push((left + (from.right().min(to.right()) - left) / 2.0, y));
            }
        }
        bends
    }

    /// `mxEdgeStyle.EntityRelation`: straight out of the sides that face each
    /// other by `segment` pixels, and straight across between.
    fn entity_relation(&self) -> Vec<Point> {
        let Some([(from, start), (to, end)]) = self.boxes() else {
            return Vec::new();
        };
        let segment = self.style.number("segment", 30.0);
        // An end leaves to the west when the other one lies wholly to its
        // left, when it is pinned to the left half of its container, or when
        // its port constraint says so.
        let west = |own: Option<&Terminal<'_>>, fixed: bool, away: bool, key: &str| {
            let mut west = own.is_some() && away;
            if let Some(own) = own {
                if own.cell.geometry.relative {
                    west = own.cell.geometry.x <= 0.5;
                }
                if !fixed
                    && let Some(mask) = port_constraints(own, self.style, key)
                    && mask != 0
                    && mask != WEST | EAST
                {
                    west = mask == WEST;
                }
            }
            west
        };
        let source_west = west(
            self.source,
            self.start.is_some(),
            to.right() < from.x && self.target.is_some(),
            "sourceportconstraint",
        );
        // Without a shape at its target the connector enters from the west.
        let target_west = self.target.is_none()
            || west(
                self.target,
                self.end.is_some(),
                from.right() < to.x,
                "targetportconstraint",
            );
        let x0 = if source_west { from.x } else { from.right() };
        let x1 = if target_west { to.x } else { to.right() };
        if source_west == target_west {
            let x = if source_west {
                x0.min(x1) - segment
            } else {
                x0.max(x1) + segment
            };
            return vec![(x, start.1), (x, end.1)];
        }
        let out = (x0 + if source_west { -segment } else { segment }, start.1);
        let back = (x1 + if target_west { -segment } else { segment }, end.1);
        if (out.0 < back.0) == source_west {
            let middle = start.1 + (end.1 - start.1) / 2.0;
            vec![out, (out.0, middle), (back.0, middle), back]
        } else {
            vec![out, back]
        }
    }

    /// draw.io's `isometricEdgeStyle`: runs along the two axes of an
    /// isometric drawing, 30 degrees off the horizontal.
    fn isometric(&self) -> Vec<Point> {
        let start = self
            .start
            .or_else(|| self.source.map(|source| source.rect.center()));
        let end = self
            .end
            .or_else(|| self.target.map(|target| target.rect.center()));
        let (Some(start), Some(end)) = (start, end) else {
            return Vec::new();
        };
        let (sin, cos) = 30f64.to_radians().sin_cos();
        let (mut first, mut second) = ((cos, -sin), (-cos, -sin));
        if self.style.text("elbow", "horizontal") != "horizontal" {
            std::mem::swap(&mut first, &mut second);
        }
        let mut bends = Vec::new();
        let mut current = start;
        let mut run = |to: Point, corner: bool| {
            let (dx, dy) = (to.0 - current.0, to.1 - current.1);
            let scale = first.0 * second.1 - first.1 * second.0;
            let along = (second.1 * dx - second.0 * dy) / scale;
            let across = (first.0 * dy - first.1 * dx) / scale;
            if corner {
                bends.push((current.0 + first.0 * along, current.1 + first.1 * along));
                current = to;
            } else {
                current = (current.0 + second.0 * across, current.1 + second.1 * across);
            }
            bends.push(current);
        };
        let middle = self.waypoints.first().copied().unwrap_or((
            start.0 + (end.0 - start.0) / 2.0,
            start.1 + (end.1 - start.1) / 2.0,
        ));
        run(middle, true);
        run(end, false);
        bends
    }

    /// `mxEdgeStyle.Loop`: a connector from a shape to itself stands out of
    /// its right side, or goes round by its waypoint.
    fn self_loop(&self) -> Vec<Point> {
        if self.start.is_some() && self.end.is_some() {
            return self.waypoints.to_vec();
        }
        let Some(source) = self.source else {
            return Vec::new();
        };
        let rect = source.rect;
        let center = source.routing_center();
        let segment = self.style.number("segment", ORTH_BUFFER);
        let hint = self
            .waypoints
            .first()
            .copied()
            .filter(|hint| !contains(rect, *hint));
        let direction = self.style.text("direction", "west");
        let (mut x, mut y, mut dx, mut dy) = (0.0, 0.0, 0.0, 0.0);
        if matches!(direction.as_str(), "north" | "south") {
            x = center.0;
            dx = segment;
        } else {
            y = center.1;
            dy = segment;
        }
        match hint {
            Some(hint) if hint.0 >= rect.x && hint.0 <= rect.right() => {
                x = center.0;
                dx = (x - hint.0).abs().max(dy);
                y = hint.1;
                dy = 0.0;
            }
            Some(hint) => {
                x = hint.0;
                dy = (y - hint.1).abs().max(dy);
            }
            None => match direction.as_str() {
                "north" => y = rect.y - 2.0 * dx,
                "south" => y = rect.bottom() + 2.0 * dx,
                "east" => x = rect.x - 2.0 * dy,
                _ => x = rect.right() + 2.0 * dy,
            },
        }
        vec![(x - dx, y - dy), (x + dx, y + dy)]
    }
}
