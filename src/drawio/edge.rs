//! Connectors: the line along a route, its hops over other connectors, the
//! arrowheads at each end, and the label along the way.
//!
//! The arrowheads, the hops and the rounding of corners follow the source of
//! mxGraph and draw.io (Apache-2.0) closely. See `THIRD_PARTY_NOTICES.md`.

use super::*;

/// Drop the points a straight run passes through, so a jetty that happens to
/// line up with the next segment does not become a corner the rounded-corner
/// pass would try to draw an arc around.
pub(super) fn simplify(points: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    const EPSILON: f64 = 0.01;
    let points = dedupe(points);
    if points.len() < 3 {
        return points;
    }
    let mut result = vec![points[0]];
    for index in 1..points.len() - 1 {
        let previous = *result.last().expect("route has a first point");
        let current = points[index];
        let next = points[index + 1];
        let (ax, ay) = (current.0 - previous.0, current.1 - previous.1);
        let (bx, by) = (next.0 - current.0, next.1 - current.1);
        let collinear = (ax * by - ay * bx).abs() < EPSILON;
        // A point where the route doubles back is collinear too, and it has to
        // stay: dropping it would cut the corner off entirely.
        if !collinear || ax * bx + ay * by < 0.0 {
            result.push(current);
        }
    }
    result.push(*points.last().expect("route has a last point"));
    result
}

pub(super) fn dedupe(points: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    const EPSILON: f64 = 0.01;
    let mut result = Vec::<(f64, f64)>::with_capacity(points.len());
    for point in points {
        if result.last().is_some_and(|last| {
            (last.0 - point.0).abs() < EPSILON && (last.1 - point.1).abs() < EPSILON
        }) {
            continue;
        }
        result.push(point);
    }
    result
}

pub(super) fn distance(from: (f64, f64), to: (f64, f64)) -> f64 {
    ((to.0 - from.0).powi(2) + (to.1 - from.1).powi(2)).sqrt()
}

pub(super) fn unit(from: (f64, f64), to: (f64, f64)) -> (f64, f64) {
    let length = distance(from, to);
    if length <= f64::EPSILON {
        (0.0, 0.0)
    } else {
        ((to.0 - from.0) / length, (to.1 - from.1) / length)
    }
}

/// The parameter along `a`–`b` where the segment `c`–`d` crosses it.
fn crossing(a: (f64, f64), b: (f64, f64), c: (f64, f64), d: (f64, f64)) -> Option<f64> {
    let (rx, ry) = (b.0 - a.0, b.1 - a.1);
    let (sx, sy) = (d.0 - c.0, d.1 - c.1);
    let denominator = rx * sy - ry * sx;
    if denominator.abs() < 1e-9 {
        return None;
    }
    let (ox, oy) = (c.0 - a.0, c.1 - a.1);
    let t = (ox * sy - oy * sx) / denominator;
    let u = (ox * ry - oy * rx) / denominator;
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then_some(t)
}

/// How far `point` lies from the endless line through `a` and `b`.
fn line_distance(a: (f64, f64), b: (f64, f64), point: (f64, f64)) -> f64 {
    let (dx, dy) = unit(a, b);
    (dx * (point.1 - a.1) - dy * (point.0 - a.0)).abs()
}

/// How a connector hops over the ones drawn before it.
pub(super) struct Jumps<'a> {
    /// `arc`, `gap`, `sharp` or `line`.
    pub(super) kind: &'a str,
    /// Half the length of line a hop takes up.
    pub(super) half: f64,
    pub(super) earlier: &'a [Vec<(f64, f64)>],
}

/// The route with a hop at each crossing of the connectors drawn before it, as
/// draw.io's `jumpStyle` does: a half circle for `arc`, a break for `gap`, a
/// peak for `sharp`, a break between two ticks for `line`. Hops bulge up, or
/// to the right on an upright line, whichever way the connector runs.
/// `budget` bounds the segment pairs tested on the page, so a diagram with
/// thousands of hopping connectors stays quick; past it, lines just cross.
///
/// `route` is the connector up to its ends and `line` the same points with the
/// ends drawn back to make room for the heads. As in draw.io the room for a
/// hop counts from where the line starts but up to where the route ends, so
/// that a line may hop within its arrowhead.
pub(super) fn jumped_path(
    route: &[(f64, f64)],
    line: &[(f64, f64)],
    arc: f64,
    jumps: &Jumps<'_>,
    budget: &mut usize,
) -> String {
    const NEAR: f64 = 0.5;
    if route.len() < 2 {
        return String::new();
    }
    let half = jumps.half;
    let mut path = String::new();
    // The run of line since the last hop, and whether it starts afresh.
    let mut run = vec![line[0]];
    let mut fresh = true;
    for (part, pair) in route.windows(2).enumerate() {
        let (a, b) = (pair[0], pair[1]);
        let length = distance(a, b);
        let mut hops = Vec::new();
        'earlier: for other in jumps.earlier {
            for index in 0..other.len().saturating_sub(1) {
                if *budget == 0 {
                    break 'earlier;
                }
                *budget -= 1;
                let (c, d) = (other[index], other[index + 1]);
                let Some(t) = crossing(a, b, c, d) else {
                    continue;
                };
                let along = t * length;
                // A connector that joins this line and runs along it does not
                // cross it.
                let on_line = |point: (f64, f64)| line_distance(a, b, point) <= NEAR;
                let joins = (index > 0 && on_line(c) && on_line(other[index - 1]))
                    || (on_line(d) && other.get(index + 2).is_some_and(|next| on_line(*next)));
                if along > NEAR && along < length - NEAR && !joins {
                    hops.push(along);
                }
            }
        }
        hops.sort_by(f64::total_cmp);
        hops.dedup();
        let (dx, dy) = unit(a, b);
        let at = |along: f64| (a.0 + dx * along, a.1 + dy * along);
        let mut before = if part == 0 { line[0] } else { a };
        // Half a hop along the line, from the first crossing on.
        let mut step = None;
        for (index, &along) in hops.iter().enumerate() {
            let middle = at(along);
            let next = hops.get(index + 1).copied().unwrap_or(length);
            let (sx, sy) = *step.get_or_insert_with(|| {
                let (ux, uy) = unit(before, middle);
                (ux * half, uy * half)
            });
            // Crossings too close together for a hop each are left as they are.
            if next - along <= half || distance(before, middle) <= half || half <= 0.0 {
                before = middle;
                continue;
            }
            // draw.io picks the side by the step in whole pixels.
            let (across, down) = ((sx + 0.5).floor(), (sy + 0.5).floor());
            let side = if across < 0.0 || (across == 0.0 && down <= 0.0) {
                1.0
            } else {
                -1.0
            };
            let from = (middle.0 - sx, middle.1 - sy);
            let to = (middle.0 + sx, middle.1 + sy);
            let beside = |(x, y): (f64, f64), by: f64| (x - sy * by, y + sx * by);
            run.push(from);
            add_points(&mut path, &run, arc, fresh);
            run = vec![to];
            fresh = matches!(jumps.kind, "gap" | "line");
            let mut command = |letter: &str, (x, y): (f64, f64)| {
                path.push_str(&format!(" {letter} {} {}", n(x), n(y)));
            };
            match jumps.kind {
                "gap" => {}
                "line" => {
                    for end in [from, to] {
                        command("M", beside(end, -1.0));
                        command("L", beside(end, 1.0));
                    }
                }
                "sharp" => {
                    command("L", beside(from, side));
                    command("L", beside(to, side));
                    command("L", to);
                }
                _ => {
                    let sweep = u8::from(side < 0.0);
                    command(&format!("A {} {} 0 0 {sweep}", n(half), n(half)), to);
                }
            }
        }
        run.push(if part + 2 == route.len() {
            line[line.len() - 1]
        } else {
            b
        });
    }
    add_points(&mut path, &run, arc, fresh);
    path.trim_start().to_owned()
}

/// draw.io's `mxShape.addPoints`: the points joined by lines, with `arc`
/// pixels of each corner rounded off, or half of the way to the next point if
/// that is shorter. The way in counts from where the corner before ended. A
/// path that is not `fresh` already stands at the first point.
fn add_points(path: &mut String, points: &[(f64, f64)], arc: f64, fresh: bool) {
    let mut push = |command: String| {
        if !path.is_empty() {
            path.push(' ');
        }
        path.push_str(&command);
    };
    let mut previous = points[0];
    if fresh {
        push(format!("M {} {}", n(previous.0), n(previous.1)));
    }
    for index in 1..points.len() - 1 {
        let corner = points[index];
        let next = points[index + 1];
        let before = arc.min(distance(previous, corner) / 2.0);
        let after = arc.min(distance(corner, next) / 2.0);
        if before.max(after) <= 0.01 {
            push(format!("L {} {}", n(corner.0), n(corner.1)));
            previous = corner;
            continue;
        }
        let incoming = unit(corner, previous);
        let outgoing = unit(corner, next);
        previous = (corner.0 + outgoing.0 * after, corner.1 + outgoing.1 * after);
        push(format!(
            "L {} {} Q {} {} {} {}",
            n(corner.0 + incoming.0 * before),
            n(corner.1 + incoming.1 * before),
            n(corner.0),
            n(corner.1),
            n(previous.0),
            n(previous.1)
        ));
    }
    let last = points[points.len() - 1];
    push(format!("L {} {}", n(last.0), n(last.1)));
}

pub(super) fn edge_path(points: &[(f64, f64)], arc: f64, curved: bool) -> String {
    if points.len() < 2 {
        return String::new();
    }
    let mut path = String::new();
    if !curved || points.len() == 2 {
        add_points(&mut path, points, arc, true);
        return path;
    }
    // mxGraph draws a curved connector as quadratic segments whose control
    // points are the waypoints and whose ends are the segment midpoints, the
    // last one running to the end itself.
    path.push_str(&format!("M {} {}", n(points[0].0), n(points[0].1)));
    let last = points.len() - 1;
    for index in 1..last {
        let control = points[index];
        let next = points[index + 1];
        let end = if index + 1 == last {
            next
        } else {
            (
                f64::midpoint(control.0, next.0),
                f64::midpoint(control.1, next.1),
            )
        };
        path.push_str(&format!(
            " Q {} {} {} {}",
            n(control.0),
            n(control.1),
            n(end.0),
            n(end.1)
        ));
    }
    path
}

/// One arrowhead: its outline, whether it is filled, and how far back along the
/// line it starts so the stroke does not show through the tip.
pub(super) struct Marker {
    pub(super) parts: Vec<(String, MarkerPaint)>,
    pub(super) trim: f64,
}

/// How one piece of an arrowhead is painted.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MarkerPaint {
    /// Filled and outlined with the line's own colour.
    Solid,
    /// Filled white, which is how an entity-relationship end draws the "zero"
    /// ring over the line it sits on.
    Hollow,
    /// Drawn as lines only.
    Line,
}

impl Marker {
    pub(super) fn solid(d: String, trim: f64) -> Self {
        Self {
            parts: vec![(d, MarkerPaint::Solid)],
            trim,
        }
    }

    pub(super) fn line(d: String, trim: f64) -> Self {
        Self {
            parts: vec![(d, MarkerPaint::Line)],
            trim,
        }
    }

    /// A head that the style may ask to be left unfilled.
    pub(super) fn head(d: String, filled: bool, trim: f64) -> Self {
        if filled {
            Self::solid(d, trim)
        } else {
            Self::line(d, trim)
        }
    }
}

/// Which end of a connector a head is for, and whether the style fills it.
#[derive(Clone, Copy)]
pub(super) struct End {
    pub(super) start: bool,
    pub(super) filled: bool,
}

/// Reproduces `mxMarker`: the head is `size + strokeWidth` long, half as wide
/// as it is long for the standard heads and a third as wide for the thin ones,
/// and the classic head notches back to three quarters of its length.
pub(super) fn marker(
    kind: &str,
    tip: (f64, f64),
    direction: (f64, f64),
    size: f64,
    width: f64,
    end_of: End,
) -> Option<Marker> {
    let length = size + width;
    if length <= 0.0 || (direction.0 == 0.0 && direction.1 == 0.0) {
        return None;
    }
    // The arrows draw.io draws with a mitred tip pull the tip back so the
    // stroke's mitre lands on the end point: 1.118 strokes for the arrows,
    // less for the diamonds.
    let pull = width
        * match kind {
            "classic" | "classicThin" | "block" | "blockThin" | "doubleBlock" | "async"
            | "open" | "openThin" => 1.118,
            "diamond" => std::f64::consts::FRAC_1_SQRT_2,
            "diamondThin" => 0.9862,
            _ => 0.0,
        };
    let end = tip;
    let tip = (tip.0 - direction.0 * pull, tip.1 - direction.1 * pull);
    let perpendicular = (-direction.1, direction.0);
    let along = |distance: f64| {
        (
            tip.0 - direction.0 * distance,
            tip.1 - direction.1 * distance,
        )
    };
    let offset = |point: (f64, f64), amount: f64| {
        (
            point.0 + perpendicular.0 * amount,
            point.1 + perpendicular.1 * amount,
        )
    };
    let filled_default = !matches!(kind, "open" | "openThin" | "openAsync" | "halfCircle");
    let thin = kind.ends_with("Thin");
    let segment = |from: (f64, f64), to: (f64, f64)| {
        format!("M {} {} L {} {}", n(from.0), n(from.1), n(to.0), n(to.1))
    };
    // The marks drawn from `size + strokeWidth + 1`, as draw.io's own
    // markers in Graph.js measure them.
    let mark = size + width + 1.0;
    let half_side = if end_of.start {
        length / 2.0
    } else {
        -length / 2.0
    };
    match kind {
        "classic" | "classicThin" => {
            let back = along(length);
            let half = length / if thin { 3.0 } else { 2.0 };
            Some(Marker::head(
                polygon_path(&[
                    tip,
                    offset(back, half),
                    along(length * 0.75),
                    offset(back, -half),
                ]),
                filled_default,
                pull + length * 0.75,
            ))
        }
        "block" | "blockThin" => {
            let back = along(length);
            let half = length / if thin { 3.0 } else { 2.0 };
            Some(Marker::head(
                polygon_path(&[tip, offset(back, half), offset(back, -half)]),
                filled_default,
                pull + length,
            ))
        }
        // Two blocks, nose to tail; the line stops at the second.
        "doubleBlock" => {
            let half = length / 2.0;
            let (middle, back) = (along(length), along(2.0 * length));
            Some(Marker::head(
                format!(
                    "{} {}",
                    polygon_path(&[tip, offset(middle, half), offset(middle, -half)]),
                    polygon_path(&[middle, offset(back, half), offset(back, -half)])
                ),
                filled_default,
                pull + 2.0 * length,
            ))
        }
        // A bar across the very end of the line, which runs on to it.
        "baseDash" => Some(Marker::line(
            segment(offset(end, mark / 2.0), offset(end, -mark / 2.0)),
            0.0,
        )),
        // A crow's foot with a line down its middle and a filled ring behind
        // it, a length and a half back, where the line stops.
        "manyOptional" => {
            let back = |distance: f64| {
                (
                    end.0 - direction.0 * distance,
                    end.1 - direction.1 * distance,
                )
            };
            let radius = size / 2.0;
            let center = back(1.5 * mark);
            let apex = back(mark);
            let (left, right) = (offset(end, -mark / 2.0), offset(end, mark / 2.0));
            Some(Marker {
                parts: vec![
                    (
                        ellipse_path(Rect {
                            x: center.0 - radius,
                            y: center.1 - radius,
                            width: 2.0 * radius,
                            height: 2.0 * radius,
                        }),
                        MarkerPaint::Solid,
                    ),
                    (
                        format!(
                            "{} M {} {} L {} {} L {} {}",
                            segment(end, apex),
                            n(left.0),
                            n(left.1),
                            n(apex.0),
                            n(apex.1),
                            n(right.0),
                            n(right.1)
                        ),
                        MarkerPaint::Line,
                    ),
                ],
                trim: 1.5 * mark + radius + width / 2.0,
            })
        }
        // Half a block, on the left of the direction the connector runs in,
        // at both of its ends.
        "async" => {
            let back = along(length);
            Some(Marker::head(
                polygon_path(&[tip, offset(back, half_side), back]),
                filled_default,
                pull + length,
            ))
        }
        "open" | "openThin" => {
            let back = along(length);
            let half = length / if thin { 3.0 } else { 2.0 };
            Some(Marker::line(
                format!(
                    "M {} {} L {} {} L {} {}",
                    n(offset(back, half).0),
                    n(offset(back, half).1),
                    n(tip.0),
                    n(tip.1),
                    n(offset(back, -half).0),
                    n(offset(back, -half).1)
                ),
                pull * 2.0,
            ))
        }
        "openAsync" => Some(Marker::line(
            segment(tip, offset(along(length), half_side)),
            0.0,
        )),
        // An oval sits on the end point, `size` across.
        "oval" => {
            let radius = size / 2.0;
            Some(Marker::head(
                ellipse_path(Rect {
                    x: end.0 - radius,
                    y: end.1 - radius,
                    width: size,
                    height: size,
                }),
                filled_default,
                radius,
            ))
        }
        // A circle is `size + strokeWidth` in radius and stops a stroke short
        // of the end point.
        "circle" | "circlePlus" => {
            let radius = length;
            let center = along(radius + width);
            let circle = ellipse_path(Rect {
                x: center.0 - radius,
                y: center.1 - radius,
                width: radius * 2.0,
                height: radius * 2.0,
            });
            let mut head = Marker::head(circle, filled_default, radius * 2.0 + width);
            if kind == "circlePlus" {
                head.parts.push((
                    format!(
                        "{} {}",
                        segment(
                            (
                                center.0 - direction.0 * radius,
                                center.1 - direction.1 * radius
                            ),
                            (
                                center.0 + direction.0 * radius,
                                center.1 + direction.1 * radius
                            ),
                        ),
                        segment(offset(center, radius), offset(center, -radius)),
                    ),
                    MarkerPaint::Line,
                ));
            }
            Some(head)
        }
        "diamond" | "diamondThin" => {
            let half = length / if thin { 3.4 } else { 2.0 };
            let middle = along(length / 2.0);
            Some(Marker::head(
                polygon_path(&[
                    tip,
                    offset(middle, half),
                    along(length),
                    offset(middle, -half),
                ]),
                filled_default,
                pull + length,
            ))
        }
        "box" => {
            let back = along(mark);
            let half = mark / 2.0;
            Some(Marker::head(
                polygon_path(&[
                    offset(tip, half),
                    offset(tip, -half),
                    offset(back, -half),
                    offset(back, half),
                ]),
                filled_default,
                mark,
            ))
        }
        "dash" | "cross" => {
            let center = along(mark);
            let half = mark / 2.0;
            let corner = |forward: f64, side: f64| {
                offset(
                    (
                        center.0 + direction.0 * forward,
                        center.1 + direction.1 * forward,
                    ),
                    side,
                )
            };
            let mut d = segment(corner(half, half), corner(-half, -half));
            if kind == "cross" {
                d = format!("{d} {}", segment(corner(half, -half), corner(-half, half)));
            }
            Some(Marker::line(d, 0.0))
        }
        // An open half circle `size + strokeWidth + 1` in radius around the end
        // point, drawn as draw.io draws it, with two quadratic curves.
        "halfCircle" => {
            let back = along(mark);
            Some(Marker::line(
                format!(
                    "M {} {} Q {} {} {} {} Q {} {} {} {}",
                    n(offset(end, mark).0),
                    n(offset(end, mark).1),
                    n(offset(back, mark).0),
                    n(offset(back, mark).1),
                    n(back.0),
                    n(back.1),
                    n(offset(back, -mark).0),
                    n(offset(back, -mark).1),
                    n(offset(end, -mark).0),
                    n(offset(end, -mark).1)
                ),
                mark,
            ))
        }
        // Entity-relationship ends: a tick for one, a crow's foot for many and
        // a ring for zero, at the distances draw.io draws them.
        "ERone" | "ERmandOne" | "ERmany" | "ERoneToMany" | "ERzeroToOne" | "ERzeroToMany" => Some(
            entity_relationship_marker(kind, end, direction, size, width, end_of.filled),
        ),
        _ => None,
    }
}

/// The crow's-foot family. Every distance is a multiple of
/// `size + strokeWidth + 1` along the line, as `mxMarker` measures them.
pub(super) fn entity_relationship_marker(
    kind: &str,
    tip: (f64, f64),
    direction: (f64, f64),
    size: f64,
    width: f64,
    filled: bool,
) -> Marker {
    let length = size + width + 1.0;
    let perpendicular = (-direction.1, direction.0);
    let at = |back: f64, side: f64| {
        (
            tip.0 - direction.0 * back + perpendicular.0 * side,
            tip.1 - direction.1 * back + perpendicular.1 * side,
        )
    };
    let half = length / 2.0;
    let tick = |back: f64| {
        let (from, to) = (at(back, half), at(back, -half));
        format!("M {} {} L {} {}", n(from.0), n(from.1), n(to.0), n(to.1))
    };
    let foot = {
        let (start, apex, end) = (at(0.0, -half), at(length, 0.0), at(0.0, half));
        format!(
            "M {} {} L {} {} L {} {}",
            n(start.0),
            n(start.1),
            n(apex.0),
            n(apex.1),
            n(end.0),
            n(end.1)
        )
    };
    let mut parts = Vec::new();
    let mut trim = 0.0;
    if kind.starts_with("ERzeroTo") {
        // The ring sits a length and a half back. A filled one covers the line,
        // which runs on to the end; otherwise the line stops at the ring and
        // goes on after it.
        let radius = size / 2.0;
        let center = at(1.5 * length, 0.0);
        parts.push((
            ellipse_path(Rect {
                x: center.0 - radius,
                y: center.1 - radius,
                width: radius * 2.0,
                height: radius * 2.0,
            }),
            if filled {
                MarkerPaint::Hollow
            } else {
                MarkerPaint::Line
            },
        ));
        if !filled {
            trim = 2.0 * length - width / 2.0;
        }
    }
    let mut glyph = match kind {
        "ERone" | "ERzeroToOne" => tick(half),
        "ERmandOne" => format!("{} {}", tick(half), tick(length)),
        "ERoneToMany" => format!("{} {}", tick(length), foot),
        _ => foot,
    };
    if trim > 0.0 {
        let from = at(length, 0.0);
        glyph.push_str(&format!(
            " M {} {} L {} {}",
            n(from.0),
            n(from.1),
            n(tip.0),
            n(tip.1)
        ));
    }
    parts.push((glyph, MarkerPaint::Line));
    Marker { parts, trim }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_edge(
    cell: &Cell,
    track: &Track,
    earlier: &[Vec<(f64, f64)>],
    jump_budget: &mut usize,
    nodes: &mut Vec<Node>,
    warnings: &mut Vec<String>,
    bounds: &mut Option<Rect>,
    clips: &mut Vec<ClipPath>,
) {
    let style = &cell.style;
    let route = track.points.as_slice();
    let look = appearance(style, route_bounds(route), "none", "#000000");
    let stroke_width = super::stroke_width(style);
    let end_kind = style.text("endarrow", "classic");
    let start_kind = style.text("startarrow", "none");
    let end_size = style.number("endsize", DEFAULT_MARKER_SIZE).max(0.0);
    let start_size = style.number("startsize", DEFAULT_MARKER_SIZE).max(0.0);
    for kind in [&end_kind, &start_kind] {
        if !matches!(
            kind.as_str(),
            "none"
                | ""
                | "classic"
                | "classicThin"
                | "block"
                | "blockThin"
                | "doubleBlock"
                | "baseDash"
                | "manyOptional"
                | "async"
                | "open"
                | "openThin"
                | "openAsync"
                | "oval"
                | "circle"
                | "circlePlus"
                | "diamond"
                | "diamondThin"
                | "box"
                | "dash"
                | "cross"
                | "halfCircle"
                | "ERone"
                | "ERmandOne"
                | "ERmany"
                | "ERoneToMany"
                | "ERzeroToOne"
                | "ERzeroToMany"
        ) {
            // Every arrowhead draw.io registers is drawn above; draw.io draws a
            // connector with any other name as a bare line, as this does.
            let warning = format!(
                "drawio arrowhead '{kind}' is not one draw.io knows; draw.io draws the connector without an arrowhead, and so does this conversion"
            );
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
    }
    if let Some(shape) = style.get("shape")
        && !matches!(
            shape,
            "connector" | "arrow" | "flexArrow" | "link" | "filledEdge" | "pipe" | "wire"
        )
    {
        let warning = format!(
            "drawio connector shape '{shape}' is not supported; it is drawn as a plain line"
        );
        if !warnings.contains(&warning) {
            warnings.push(warning);
        }
    }
    let filled = |key: &str| style.get(key) != Some("0");
    let last = route.len() - 1;
    let end_marker = marker(
        &end_kind,
        route[last],
        unit(route[last - 1], route[last]),
        end_size,
        stroke_width,
        End {
            start: false,
            filled: filled("endfill"),
        },
    );
    let start_marker = marker(
        &start_kind,
        route[0],
        unit(route[1], route[0]),
        start_size,
        stroke_width,
        End {
            start: true,
            filled: filled("startfill"),
        },
    );
    let mut line = route.to_vec();
    if let Some(head) = &end_marker {
        trim_end(&mut line, head.trim, true);
    }
    if let Some(head) = &start_marker {
        trim_end(&mut line, head.trim, false);
    }
    let meta = SourceMeta {
        kind: "drawio-edge".into(),
        source_id: cell.id.clone(),
        ..SourceMeta::default()
    };
    let bezier = style.flag("bezier") && line.len() > 3 && (line.len() - 1).is_multiple_of(3);
    let curved = style.flag("curved") || style.flag("bezier");
    let arc = if style.flag("rounded") {
        style.number("arcsize", 2.0 * CONNECTOR_ARC).max(0.0) / 2.0
    } else {
        0.0
    };
    let jump = style.text("jumpstyle", "none");
    let path = if matches!(jump.as_str(), "arc" | "gap" | "sharp" | "line") && !curved {
        let size = style.number("jumpsize", 6.0).clamp(0.0, 1_000.0);
        let jumps = Jumps {
            kind: &jump,
            half: (size - 2.0) / 2.0 + stroke_width,
            earlier,
        };
        jumped_path(route, &line, arc, &jumps, jump_budget)
    } else if bezier {
        // `bezier=1` takes the points in threes, as cubic curves.
        let mut path = format!("M {} {}", n(line[0].0), n(line[0].1));
        for part in line[1..].chunks_exact(3) {
            path.push_str(" C");
            for (x, y) in part {
                path.push_str(&format!(" {} {}", n(*x), n(*y)));
            }
        }
        path
    } else {
        edge_path(&line, arc, curved)
    };
    let outline = arrow_outline(style, route);
    let closed = outline.as_ref().is_some_and(|(_, closed)| *closed);
    let outlined = outline.is_some();
    let path = outline.map_or(path, |(outline, _)| outline);
    let plain = |stroke: &Stroke| Stroke {
        dash_array: Vec::new(),
        ..stroke.clone()
    };
    // The strokes a connector is laid down in: its line, its heads, or both.
    let mut line = look.stroke.clone();
    if style.flag("flowanimation") {
        // draw.io dashes the line to show the flow, and moves the dashes.
        if line.dash_array.is_empty() {
            line.dash_array = flow_dashes(style);
        }
        let warning =
            "drawio flowAnimation is drawn as a dashed line that does not move".to_owned();
        if !warnings.contains(&warning) {
            warnings.push(warning);
        }
    }
    let mut passes = if outlined {
        vec![(Some(line.clone()), None)]
    } else {
        vec![(Some(line.clone()), Some(plain(&line)))]
    };
    if let Some(shape @ ("filledEdge" | "pipe" | "wire")) = style.get("shape") {
        // These run a second line in the fill colour along the first.
        let inner = |width: f64| {
            matches!(look.fill, Paint::Solid { .. }).then(|| Stroke {
                paint: look.fill.clone(),
                width,
                ..line.clone()
            })
        };
        let hollow = style.number("width", 4.0).max(0.0);
        let overlay = match shape {
            "filledEdge" if stroke_width >= 3.0 => inner(stroke_width - 2.0),
            "filledEdge" => None,
            "pipe" => {
                let outer = Stroke {
                    width: hollow + 2.0 * stroke_width,
                    ..plain(&line)
                };
                passes = vec![(Some(outer.clone()), Some(outer))];
                inner(hollow)
            }
            _ => {
                passes = vec![(Some(plain(&line)), None)];
                inner(stroke_width)
            }
        };
        if shape == "wire" {
            passes.push((overlay, Some(plain(&line))));
        } else if let Some(overlay) = overlay {
            passes.push((Some(overlay.clone()), Some(plain(&overlay))));
        }
    }
    if let Some(shadow) = &look.shadow
        && !path.is_empty()
    {
        nodes.push(shadow_node(
            &format!("drawio-{}-shadow", cell.id),
            path.clone(),
            if closed { &look.fill } else { &Paint::None },
            &look.stroke,
            shadow,
            IDENTITY,
        ));
    }
    let heads = [("end", end_marker), ("start", start_marker)];
    // An outline or a head reaches to the sides of the route, and the page has
    // to hold it.
    let shapes = heads
        .iter()
        .filter_map(|(_, head)| head.as_ref())
        .flat_map(|head| head.parts.iter().map(|(d, _)| d));
    if outlined {
        extend_to(bounds, &path);
    } else {
        for d in shapes {
            extend_to(bounds, d);
        }
    }
    if style.get("shape") == Some("pipe") {
        let reach = style.number("width", 4.0).max(0.0) / 2.0 + stroke_width;
        extend(bounds, route_bounds(route).grow(reach));
    }
    for (pass, (line, head_stroke)) in passes.into_iter().enumerate() {
        let layer = if pass == 0 {
            String::new()
        } else {
            format!("-inner-{pass}")
        };
        if let Some(line) = line
            && !path.is_empty()
        {
            nodes.push(Node::Path {
                id: format!("drawio-{}{layer}", cell.id),
                d: path.clone(),
                fill_rule: "nonzero".into(),
                fill: if closed {
                    look.fill.clone()
                } else {
                    Paint::None
                },
                stroke: Stroke {
                    line_join: if outlined && style.flag("rounded") {
                        LineJoin::Round
                    } else {
                        LineJoin::Miter
                    },
                    ..line
                },
                transform: IDENTITY,
                clip_id: None,
                meta: meta.clone(),
            });
        }
        let Some(head_stroke) = head_stroke else {
            continue;
        };
        for (suffix, head) in &heads {
            let Some(head) = head else { continue };
            // `startFill=0` / `endFill=0` hollow out a head that is filled by
            // default; a head drawn as lines stays lines either way.
            let hollowed = !filled(&format!("{suffix}fill"));
            for (index, (d, paint)) in head.parts.iter().enumerate() {
                let fill = match paint {
                    MarkerPaint::Solid if hollowed => Paint::None,
                    MarkerPaint::Solid => {
                        // A head has the line's colour unless it is given one.
                        let key = format!("{suffix}fillcolor");
                        let color = match style.get(&key).or_else(|| style.get("strokecolor")) {
                            Some(value) => parse_color(value),
                            None => Some("#000000".to_owned()),
                        };
                        color.map_or(Paint::None, |color| Paint::Solid {
                            color,
                            opacity: fill_opacity(style),
                        })
                    }
                    MarkerPaint::Hollow => Paint::Solid {
                        color: "#FFFFFF".into(),
                        opacity: fill_opacity(style),
                    },
                    MarkerPaint::Line => Paint::None,
                };
                nodes.push(Node::Path {
                    id: format!("drawio-{}-{suffix}{layer}-{index}", cell.id),
                    d: d.clone(),
                    fill_rule: "nonzero".into(),
                    fill,
                    stroke: Stroke {
                        line_join: LineJoin::Miter,
                        ..head_stroke.clone()
                    },
                    transform: IDENTITY,
                    clip_id: None,
                    meta: SourceMeta {
                        kind: "drawio-edge-marker".into(),
                        ..meta.clone()
                    },
                });
            }
        }
    }
    draw_edge_label(cell, track, nodes, bounds, clips);
}

/// The dashes draw.io gives an animated line that has none of its own: its
/// `dashPattern`, or 8 pixels on and off.
fn flow_dashes(style: &Style) -> Vec<f64> {
    if style.get("dashpattern").is_none() {
        return vec![8.0, 8.0];
    }
    let mut dashed = style.clone();
    dashed.values.insert("dashed".into(), "1".into());
    dash_array(&dashed, stroke_width(style))
}

fn extend_to(bounds: &mut Option<Rect>, d: &str) {
    if let Some(rect) = path_bounds(d) {
        extend(bounds, rect);
    }
}

pub(super) fn route_bounds(route: &[(f64, f64)]) -> Rect {
    let mut bounds = None;
    for &(x, y) in route {
        extend(
            &mut bounds,
            Rect {
                x,
                y,
                width: 0.0,
                height: 0.0,
            },
        );
    }
    bounds.unwrap_or_default()
}

/// Pull one end of the line back by `amount` so a filled arrowhead covers the
/// stroke instead of sitting on top of it. As in draw.io only the end itself
/// moves, past the last bend if the last run is shorter than that.
pub(super) fn trim_end(points: &mut [(f64, f64)], amount: f64, from_end: bool) {
    let count = points.len();
    if amount <= 0.0 || count < 2 {
        return;
    }
    let (tip, neighbour) = if from_end {
        (count - 1, count - 2)
    } else {
        (0, 1)
    };
    let (dx, dy) = unit(points[tip], points[neighbour]);
    points[tip].0 += dx * amount;
    points[tip].1 += dy * amount;
}

pub(super) fn draw_edge_label(
    cell: &Cell,
    track: &Track,
    nodes: &mut Vec<Node>,
    bounds: &mut Option<Rect>,
    clips: &mut Vec<ClipPath>,
) {
    if cell.label.trim().is_empty() {
        return;
    }
    let offset = cell.geometry.offset.unwrap_or((0.0, 0.0));
    let (x, y) = if cell.geometry.relative {
        track.at(cell.geometry.x, cell.geometry.y)
    } else {
        // Without `relative=1` the label stands midway between the two ends,
        // wherever the route goes.
        let (first, last) = (track.points[0], track.points[track.points.len() - 1]);
        (
            f64::midpoint(first.0, last.0),
            f64::midpoint(first.1, last.1),
        )
    };
    let anchor = Rect {
        x: x + offset.0,
        y: y + offset.1,
        width: 0.0,
        height: 0.0,
    };
    draw_label(
        cell,
        anchor,
        (0.0, anchor.center()),
        nodes,
        bounds,
        clips,
        true,
    );
}
