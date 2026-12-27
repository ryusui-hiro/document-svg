//! Connectors that are drawn as an outline rather than a line: draw.io's
//! `flexArrow` and `link` (mxGraph's `mxArrowConnector`) and its older
//! `arrow`.
//!
//! Both follow the source of mxGraph (Apache-2.0) closely.
//! See `THIRD_PARTY_NOTICES.md`.

use super::*;

type Point = (f64, f64);

/// The outline of a connector whose `shape` has one, and whether it closes
/// and takes the fill. `None` for a connector that is drawn as a line.
pub(super) fn arrow_outline(style: &Style, route: &[Point]) -> Option<(String, bool)> {
    if route.len() < 2 {
        return None;
    }
    let stroke = stroke_width(style);
    let shape = style.get("shape")?;
    let (default_width, open) = match shape {
        "arrow" => return Some((classic_arrow(route[0], route[route.len() - 1]), true)),
        "flexArrow" => (10.0, false),
        "link" => (4.0, true),
        _ => return None,
    };
    let width = style.number("width", default_width) + (stroke - 1.0).max(0.0);
    let head = |arrow: &str, default: &str, across: &str, size: &str| Head {
        shown: !open && style.text(arrow, default) != "none",
        width: width + style.number(across, 20.0) + stroke,
        length: 3.0 * style.number(size, 6.0) + stroke,
    };
    let arrow = Arrow {
        width,
        stroke,
        open,
        rounded: style.flag("rounded"),
        start: head("startarrow", "none", "startwidth", "startsize"),
        end: head("endarrow", "classic", "endwidth", "endsize"),
    };
    Some((arrow.outline(&dedupe(route.to_vec())), !open))
}

/// draw.io's `shape=arrow`: a fat arrow straight from one end to the other.
fn classic_arrow(from: Point, to: Point) -> String {
    const SIZE: f64 = 30.0;
    let (dx, dy) = unit(from, to);
    let length = distance(from, to) - SIZE;
    let at = |along: f64, side: f64| {
        (
            from.0 + dx * along + dy * side,
            from.1 + dy * along - dx * side,
        )
    };
    polygon_path(&[
        at(0.0, -SIZE / 6.0),
        at(0.0, SIZE / 6.0),
        at(length, SIZE / 6.0),
        at(length, SIZE / 2.0),
        to,
        at(length, -SIZE / 2.0),
        at(length, -SIZE / 6.0),
    ])
}

struct Head {
    shown: bool,
    width: f64,
    length: f64,
}

struct Arrow {
    width: f64,
    stroke: f64,
    /// Two parallel lines rather than a closed outline.
    open: bool,
    rounded: bool,
    start: Head,
    end: Head,
}

impl Arrow {
    /// The five corners of a head whose tip is at `tip`, the arrow running on
    /// from it along `direction`.
    fn head(&self, head: &Head, tip: Point, (dx, dy): Point) -> [Point; 5] {
        let spacing = self.stroke / 2.0;
        let at = |along: f64, side: f64| {
            (
                tip.0 + dx * along - dy * side,
                tip.1 + dy * along + dx * side,
            )
        };
        let back = head.length + spacing;
        let (neck, wing) = (self.width / 2.0, head.width / 2.0);
        [
            at(back, neck),
            at(back, wing),
            at(spacing, 0.0),
            at(back, -wing),
            at(back, -neck),
        ]
    }

    /// `mxArrowConnector.paintEdgeShape`: along one side of the route to its
    /// end and back along the other.
    fn outline(&self, route: &[Point]) -> String {
        if route.len() < 2 {
            return String::new();
        }
        let half = self.width / 2.0;
        let spacing = if self.open { 0.0 } else { self.stroke / 2.0 };
        let mut there: Vec<String> = Vec::new();
        // The way back, collected from its far end and drawn in reverse.
        let mut back: Vec<String> = Vec::new();
        let line = |(x, y): Point| format!("L {} {}", n(x), n(y));
        let curve = |control: Point, end: Point| {
            format!(
                "Q {} {} {} {}",
                n(control.0),
                n(control.1),
                n(end.0),
                n(end.1)
            )
        };
        // The two sides of the line at `point` running along `direction`.
        let sides = |point: Point, (dx, dy): Point| {
            (
                (point.0 + dy * half, point.1 - dx * half),
                (point.0 - dy * half, point.1 + dx * half),
            )
        };
        let mut heading = unit(route[0], route[1]);
        let move_to = |(x, y): Point| format!("M {} {}", n(x), n(y));
        if self.start.shown {
            for (index, corner) in self
                .head(&self.start, route[0], heading)
                .into_iter()
                .enumerate()
            {
                there.push(if index == 0 {
                    move_to(corner)
                } else {
                    line(corner)
                });
            }
        } else {
            let start = (
                route[0].0 + heading.0 * spacing,
                route[0].1 + heading.1 * spacing,
            );
            let (left, right) = sides(start, heading);
            if self.open {
                there.push(move_to(left));
                back.push(line(right));
            } else {
                there.push(move_to(right));
                there.push(line(left));
            }
        }
        for corner in route.windows(3) {
            let next = unit(corner[1], corner[2]);
            let (sx, sy) = (heading.0 + next.0, heading.1 + next.1);
            let length = sx.hypot(sy);
            if length == 0.0 {
                continue;
            }
            let (sx, sy) = (sx / length, sy / length);
            let turn = heading.0 * next.1 - heading.1 * next.0;
            let rounded = turn != 0.0 && self.rounded;
            // How far the mitre reaches, kept from running away on a corner
            // that nearly doubles back.
            let cosine = ((heading.0 * next.0 + heading.1 * next.1 + 1.0) / 2.0)
                .max(0.0)
                .sqrt()
                .max(0.04);
            let floor = cosine.max((self.stroke / 200.0 + 0.04).min(0.35));
            let cosine = if rounded {
                floor.max(0.1)
            } else {
                floor.max(0.06)
            };
            let reach = half / cosine;
            let left = (corner[1].0 + sy * reach, corner[1].1 - sx * reach);
            let right = (corner[1].0 - sy * reach, corner[1].1 + sx * reach);
            let (across, onward) = (self.width, next);
            if !rounded {
                there.push(line(left));
                back.push(line(right));
            } else if turn > 0.0 {
                // A turn to the right is rounded on the left, and the other way.
                let from = (right.0 + heading.1 * across, right.1 - heading.0 * across);
                let to = (right.0 + onward.1 * across, right.1 - onward.0 * across);
                there.push(line(from));
                there.push(curve(left, to));
                back.push(line(right));
            } else {
                there.push(line(left));
                let from = (left.0 - heading.1 * across, left.1 + heading.0 * across);
                let to = (left.0 - onward.1 * across, left.1 + onward.0 * across);
                back.push(curve(right, from));
                back.push(line(to));
            }
            heading = next;
        }
        let last = route[route.len() - 1];
        if self.end.shown {
            let backwards = (-heading.0, -heading.1);
            there.extend(self.head(&self.end, last, backwards).map(line));
        } else {
            let end = (last.0 - heading.0 * spacing, last.1 - heading.1 * spacing);
            let (left, right) = sides(end, heading);
            there.push(line(left));
            there.push(if self.open {
                move_to(right)
            } else {
                line(right)
            });
        }
        back.reverse();
        there.extend(back);
        if !self.open {
            there.push("Z".into());
        }
        there.join(" ")
    }
}
