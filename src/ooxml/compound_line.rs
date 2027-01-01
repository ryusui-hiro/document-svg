//! Lines of more than one stroke: `cmpd` of an `<a:ln>`.

use std::fmt::Write;

use svgtypes::{SimplePathSegment, SimplifyingPathParser};

use crate::ir::{Node, Paint, SourceMeta, Stroke};

type Point = (f64, f64);

/// How many straight pieces stand for a curve.
const PIECES: usize = 24;
/// A path with more points than this keeps its one stroke.
const MOST_POINTS: usize = 20_000;

/// Each stroke's start and end across the line, as shares of its width from
/// the left edge of one who walks along it. Measured in a PDF from Word.
fn strokes(compound: &str) -> Option<&'static [(f64, f64)]> {
    match compound {
        "dbl" => Some(&[(0.0, 1.0 / 3.0), (2.0 / 3.0, 1.0)]),
        "thickThin" => Some(&[(0.0, 0.6), (0.8, 1.0)]),
        "thinThick" => Some(&[(0.0, 0.2), (0.4, 1.0)]),
        "tri" => Some(&[(0.0, 1.0 / 6.0), (1.0 / 3.0, 2.0 / 3.0), (5.0 / 6.0, 1.0)]),
        _ => None,
    }
}

/// The path as straight lines, each with whether it is closed.
fn lines(d: &str) -> Option<Vec<(Vec<Point>, bool)>> {
    let mut lines = Vec::<(Vec<Point>, bool)>::new();
    let mut count = 0usize;
    for segment in SimplifyingPathParser::from(d) {
        let segment = segment.ok()?;
        if let SimplePathSegment::MoveTo { x, y } = segment {
            lines.push((vec![(x, y)], false));
            continue;
        }
        let (line, closed) = lines.last_mut()?;
        if *closed {
            // What follows a closed line starts where that did.
            let start = line[0];
            lines.push((vec![start], false));
        }
        let (line, closed) = lines.last_mut()?;
        let from = *line.last()?;
        match segment {
            SimplePathSegment::MoveTo { .. } => {}
            SimplePathSegment::LineTo { x, y } => line.push((x, y)),
            SimplePathSegment::CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => line.extend((1..=PIECES).map(|step| {
                let t = step as f64 / PIECES as f64;
                let u = 1.0 - t;
                let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                let mix = |values: [f64; 4]| {
                    values
                        .iter()
                        .zip(weights)
                        .map(|(value, weight)| value * weight)
                        .sum::<f64>()
                };
                (mix([from.0, x1, x2, x]), mix([from.1, y1, y2, y]))
            })),
            SimplePathSegment::Quadratic { x1, y1, x, y } => {
                line.extend((1..=PIECES).map(|step| {
                    let t = step as f64 / PIECES as f64;
                    let u = 1.0 - t;
                    let mix = |a: f64, b: f64, c: f64| u * u * a + 2.0 * u * t * b + t * t * c;
                    (mix(from.0, x1, x), mix(from.1, y1, y))
                }));
            }
            SimplePathSegment::ClosePath => *closed = true,
        }
        count += PIECES;
        if count > MOST_POINTS {
            return None;
        }
    }
    for (line, closed) in &mut lines {
        line.dedup_by(|one, other| (one.0 - other.0).hypot(one.1 - other.1) < 1e-6);
        if *closed && line.len() > 1 {
            let (first, last) = (line[0], line[line.len() - 1]);
            if (first.0 - last.0).hypot(first.1 - last.1) < 1e-6 {
                line.pop();
            }
        }
    }
    lines.retain(|(line, _)| line.len() > 1);
    Some(lines)
}

/// The line beside this one, `by` to its right.
fn beside(line: &[Point], closed: bool, by: f64) -> Vec<Point> {
    let count = line.len();
    let direction = |from: Point, to: Point| {
        let (x, y) = (to.0 - from.0, to.1 - from.1);
        let length = x.hypot(y).max(1e-9);
        (x / length, y / length)
    };
    (0..count)
        .map(|index| {
            let before = (index > 0 || closed)
                .then(|| direction(line[(index + count - 1) % count], line[index]));
            let after = (index + 1 < count || closed)
                .then(|| direction(line[index], line[(index + 1) % count]));
            let (before, after) = match (before, after) {
                (Some(before), Some(after)) => (before, after),
                (Some(one), None) | (None, Some(one)) => (one, one),
                (None, None) => ((1.0, 0.0), (1.0, 0.0)),
            };
            // To the right, with y going down.
            let (x, y) = (-(before.1 + after.1), before.0 + after.0);
            // As far as the lines beside both pieces meet, but not without end.
            let scale = 2.0 / (x * x + y * y).max(0.25);
            (
                line[index].0 + x * scale * by,
                line[index].1 + y * scale * by,
            )
        })
        .collect()
}

/// Lines as a path.
fn path<'a>(lines: impl IntoIterator<Item = (Vec<Point>, &'a bool)>) -> String {
    let mut path = String::new();
    for (line, closed) in lines {
        for (index, (x, y)) in line.into_iter().enumerate() {
            let command = if index == 0 { 'M' } else { 'L' };
            let _ = write!(
                path,
                "{command}{} {}",
                crate::svg::number(x, 4),
                crate::svg::number(y, 4)
            );
        }
        if *closed {
            path.push('Z');
        }
    }
    path
}

/// The outline of an area `by` outside its edge. `None` for one that is not
/// closed.
pub(crate) fn around(d: &str, by: f64) -> Option<String> {
    let lines = lines(d)?;
    if lines.iter().any(|(line, closed)| !closed || line.len() < 3) {
        return None;
    }
    Some(path(lines.iter().map(|(line, closed)| {
        // Twice the area, and above zero where the inside is to the right.
        let area: f64 = (0..line.len())
            .map(|index| {
                let (from, to) = (line[index], line[(index + 1) % line.len()]);
                from.0 * to.1 - to.0 * from.1
            })
            .sum();
        (beside(line, true, -by * area.signum()), closed)
    })))
}

/// A path with its line drawn as the strokes of a compound one, or as it was.
pub(crate) fn split(node: Node, compound: &str) -> Vec<Node> {
    let Node::Path {
        id,
        d,
        fill_rule,
        fill,
        stroke,
        transform,
        clip_id,
        meta,
    } = &node
    else {
        return vec![node];
    };
    if matches!(stroke.paint, Paint::None) {
        return vec![node];
    }
    let own = id;
    let (Some(strokes), Some(lines)) = (strokes(compound), lines(d)) else {
        return vec![node];
    };
    let part = |id: String, d: String, fill: Paint, stroke: Stroke| Node::Path {
        // The first part has the shadow and the glow of the whole.
        meta: if id == *own {
            meta.clone()
        } else {
            SourceMeta {
                outer_shadow: None,
                glow: None,
                ..meta.clone()
            }
        },
        id,
        d,
        fill_rule: fill_rule.clone(),
        fill,
        stroke,
        transform: *transform,
        clip_id: clip_id.clone(),
    };
    let mut parts = Vec::new();
    if !matches!(fill, Paint::None) {
        parts.push(part(id.clone(), d.clone(), fill.clone(), Stroke::default()));
    }
    for (index, (start, end)) in strokes.iter().enumerate() {
        let by = ((start + end) / 2.0 - 0.5) * stroke.width;
        let path = path(
            lines
                .iter()
                .map(|(line, closed)| (beside(line, *closed, by), closed)),
        );
        let id = if parts.is_empty() {
            id.clone()
        } else {
            format!("{id}-stroke-{}", index + 1)
        };
        let stroke = Stroke {
            width: (end - start) * stroke.width,
            ..stroke.clone()
        };
        parts.push(part(id, path, Paint::None, stroke));
    }
    parts
}
