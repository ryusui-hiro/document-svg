//! Arrowheads at the ends of Visio lines: the seven sizes and the shapes of
//! each arrowhead family, from plain triangles to rings and crow's feet.

use super::{RenderContext, SectionPath, VisioShape, apply, cell_number, clean_number, safe_id};
use crate::ir::{LineCap, LineJoin, Node, Paint, SourceMeta, Stroke};

/// Arrowhead lengths in points for Visio's seven sizes, from very small to colossal.
const ARROW_LENGTHS: [f64; 7] = [4.0, 5.5, 7.0, 9.0, 12.0, 16.0, 22.0];

pub(super) fn push_arrowheads(
    context: &mut RenderContext<'_>,
    shape: &VisioShape,
    paths: &[SectionPath],
    stroke: &Stroke,
    transform: [f64; 6],
    meta: &SourceMeta,
) {
    if matches!(stroke.paint, Paint::None) {
        return;
    }
    let Paint::Solid { color, .. } = &stroke.paint else {
        return;
    };
    let line_width = stroke.width * 72.0 * context.scale;
    let ends = [
        (
            "BeginArrow",
            "BeginArrowSize",
            paths.first().and_then(|path| path.start),
            true,
        ),
        (
            "EndArrow",
            "EndArrowSize",
            paths.last().and_then(|path| path.end),
            false,
        ),
    ];
    let mut approximated = false;
    for (kind_cell, size_cell, tangent, backwards) in ends {
        let kind = cell_number(&shape.cells, kind_cell, 0.0);
        if kind < 1.0 || !kind.is_finite() {
            continue;
        }
        let Some((point, direction)) = tangent else {
            continue;
        };
        let direction = if backwards {
            (-direction.0, -direction.1)
        } else {
            direction
        };
        let tip = apply(transform, point);
        let ahead = apply(transform, (point.0 + direction.0, point.1 + direction.1));
        let (dx, dy) = (ahead.0 - tip.0, ahead.1 - tip.1);
        let length = dx.hypot(dy);
        if length <= 1e-12 {
            continue;
        }
        let (ux, uy) = (dx / length, dy / length);
        let size = cell_number(&shape.cells, size_cell, 2.0).clamp(0.0, 6.0) as usize;
        let arrow_length = ARROW_LENGTHS[size] + line_width * 1.5;
        let (parts, exact) = arrowhead(kind as i64, tip, (ux, uy), arrow_length);
        approximated |= !exact;
        let end = if backwards { "begin" } else { "end" };
        for (index, (d, fill)) in parts.into_iter().enumerate() {
            context.page.nodes.push(Node::Path {
                id: if index == 0 {
                    format!("visio-arrow-{}-{end}", safe_id(&shape.id))
                } else {
                    format!("visio-arrow-{}-{end}-{index}", safe_id(&shape.id))
                },
                d,
                fill_rule: "nonzero".into(),
                fill: match fill {
                    ArrowFill::Solid => Paint::solid(color.clone()),
                    // Visio draws a hollow head over the line it ends, so
                    // the line does not show through it.
                    ArrowFill::Hollow => Paint::solid("#FFFFFF"),
                    ArrowFill::Lines => Paint::None,
                },
                stroke: Stroke {
                    paint: Paint::solid(color.clone()),
                    width: line_width.max(0.5),
                    line_cap: LineCap::Butt,
                    line_join: LineJoin::Miter,
                    miter_limit: 10.0,
                    ..Stroke::default()
                },
                transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                clip_id: None,
                meta: meta.clone(),
            });
        }
    }
    if approximated {
        context.warn(format!(
            "Visio shape '{}' uses an arrowhead style that is drawn as a filled triangle",
            shape.name
        ));
    }
}

#[derive(Clone, Copy)]
enum ArrowFill {
    /// Filled with the line colour.
    Solid,
    /// Outlined, with the inside covering the line under it.
    Hollow,
    /// Strokes only.
    Lines,
}

/// The outline of Visio line end `kind`, `length` long, with its tip at
/// `tip` and `forward` the unit direction the line runs out of it, as page
/// coordinates. The styles follow Visio's line-end gallery: triangles of
/// three proportions, filled or hollow, with straight, notched or rounded
/// backs; dots, rings and squares centred on the end; a diamond; ticks; and
/// the crow's feet and bars of database diagrams. Returns `false` beside
/// the parts when `kind` has no shape of its own here and a filled triangle
/// stands in for it.
fn arrowhead(
    kind: i64,
    tip: (f64, f64),
    forward: (f64, f64),
    length: f64,
) -> (Vec<(String, ArrowFill)>, bool) {
    // A point `along` back from the tip and `across` to one side of the line.
    let at = |along: f64, across: f64| {
        (
            tip.0 - forward.0 * along - forward.1 * across,
            tip.1 - forward.1 * along + forward.0 * across,
        )
    };
    let path = |points: &[(f64, f64)], close: bool| {
        let mut d = String::new();
        for (index, (x, y)) in points.iter().enumerate() {
            d.push_str(if index == 0 { "M " } else { " L " });
            d.push_str(&format!("{} {}", clean_number(*x), clean_number(*y)));
        }
        if close {
            d.push_str(" Z");
        }
        d
    };
    let circle = |centre: (f64, f64), radius: f64| {
        format!(
            "M {} {} A {r} {r} 0 1 0 {} {} A {r} {r} 0 1 0 {} {} Z",
            clean_number(centre.0 - radius),
            clean_number(centre.1),
            clean_number(centre.0 + radius),
            clean_number(centre.1),
            clean_number(centre.0 - radius),
            clean_number(centre.1),
            r = clean_number(radius)
        )
    };
    let l = length;
    let triangle =
        |long: f64, half: f64| path(&[at(0.0, 0.0), at(long, half), at(long, -half)], true);
    let notched = |depth: f64| {
        path(
            &[
                at(0.0, 0.0),
                at(l, 0.5 * l),
                at(l * (1.0 - depth), 0.0),
                at(l, -0.5 * l),
            ],
            true,
        )
    };
    let crows_foot = || {
        [0.5, 0.0, -0.5]
            .iter()
            .map(|side| path(&[at(l, 0.0), at(0.0, side * l)], false))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let bar = |along: f64| path(&[at(along, 0.5 * l), at(along, -0.5 * l)], false);
    let square = |centre: f64, half: f64| {
        path(
            &[
                at(centre - half, half),
                at(centre + half, half),
                at(centre + half, -half),
                at(centre - half, -half),
            ],
            true,
        )
    };
    use ArrowFill::{Hollow, Lines, Solid};
    let parts = match kind {
        1 => vec![(
            path(&[at(l, 0.4 * l), at(0.0, 0.0), at(l, -0.4 * l)], false),
            Lines,
        )],
        2 => vec![(triangle(0.5 * l, 0.5 * l), Solid)],
        3 | 43..=45 => vec![(triangle(l, 0.45 * l), Solid)],
        4 => vec![(triangle(l, 0.5 * l), Solid)],
        5 => vec![(notched(0.25), Solid)],
        6 => vec![(notched(-0.2), Solid)],
        12 => vec![(triangle(l, 0.4 * l), Solid)],
        13 => vec![(triangle(l, l / 3.0), Solid)],
        14 => vec![(triangle(l, l / 3.0), Hollow)],
        15 => vec![(triangle(0.5 * l, 0.5 * l), Hollow)],
        16 => vec![(triangle(l, 0.5 * l), Hollow)],
        17 => vec![(notched(0.25), Hollow)],
        18 => vec![(notched(-0.2), Hollow)],
        10 | 38 => vec![(circle(tip, 0.35 * l), Solid)],
        42 => vec![(circle(at(0.5 * l, 0.0), 0.5 * l), Solid)],
        11 => vec![(square(0.0, 0.35 * l), Solid)],
        20 => vec![(circle(tip, 0.5 * l), Hollow)],
        31..=34 | 41 => vec![(circle(at(0.5 * l, 0.0), 0.5 * l), Hollow)],
        21 => vec![(square(0.0, 0.5 * l), Hollow)],
        22 => vec![(
            path(
                &[
                    at(0.0, 0.0),
                    at(0.5 * l, 0.25 * l),
                    at(l, 0.0),
                    at(0.5 * l, -0.25 * l),
                ],
                true,
            ),
            Hollow,
        )],
        9 => vec![(
            path(&[at(-0.35 * l, -0.35 * l), at(0.35 * l, 0.35 * l)], false),
            Lines,
        )],
        23 => vec![(
            path(&[at(0.2 * l, -0.4 * l), at(0.6 * l, 0.4 * l)], false),
            Lines,
        )],
        // Database notation: one, one and only one, many, one or many, zero
        // or many, zero or one.
        24 => vec![(bar(0.35 * l), Lines)],
        25 | 26 => vec![(format!("{} {}", bar(0.35 * l), bar(0.7 * l)), Lines)],
        27 => vec![(crows_foot(), Lines)],
        28 => vec![(format!("{} {}", crows_foot(), bar(1.2 * l)), Lines)],
        29 => vec![
            (crows_foot(), Lines),
            (circle(at(1.35 * l, 0.0), 0.3 * l), Hollow),
        ],
        30 => vec![
            (bar(0.35 * l), Lines),
            (circle(at(1.0 * l, 0.0), 0.3 * l), Hollow),
        ],
        _ => return (vec![(triangle(l, 0.4 * l), Solid)], false),
    };
    (parts, true)
}
