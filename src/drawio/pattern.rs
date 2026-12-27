//! draw.io's patterned fills: `fillStyle=hatch`, `dots`, `cross-hatch`,
//! `dashed`, `zigzag` and `zigzag-line` on a shape that is not a sketch.
//!
//! draw.io fills such a shape with an SVG pattern in the fill colour over
//! nothing, its size growing with the stroke width. The paint names the pattern
//! it wants in its id, and the page defines each one its shapes name.
//!
//! The sizes and lines of the patterns follow the source of draw.io's
//! `mxSvgCanvas2D` (Apache-2.0) closely. See `THIRD_PARTY_NOTICES.md`.

use super::*;
use crate::ir::TilingPatternDefinition;

const PREFIX: &str = "drawio-fill-";

/// The paint for `fillStyle=kind`, or `None` for a plain fill, which is what
/// `auto`, `solid` and a name draw.io does not know give.
pub(super) fn pattern_paint(kind: &str, width: f64, color: &str, opacity: f64) -> Option<Paint> {
    matches!(
        kind,
        "hatch" | "dots" | "cross-hatch" | "dashed" | "zigzag" | "zigzag-line"
    )
    .then(|| Paint::PatternRef {
        id: format!(
            "{PREFIX}{kind}_{}_{}",
            n(width),
            color.trim_start_matches('#')
        ),
        opacity,
    })
}

/// Whether a node is part of the shape itself, rather than its label, picture
/// or sheen, which draw.io paints apart from the shape's own settings.
pub(super) fn is_shape_part(meta: &SourceMeta) -> bool {
    !["drawio-label", "drawio-image", "drawio-glass"]
        .iter()
        .any(|kind| meta.kind.starts_with(kind))
}

/// Finish the fills of the shape parts a vertex has just drawn: `fillStyle`
/// patterns every plain one, whichever library the shape is from, and the
/// style's gradient runs across each part rather than the whole box.
pub(super) fn finish_fills(style: &Style, nodes: &mut [Node]) {
    let pattern = style
        .get("fillstyle")
        .filter(|kind| !is_rough(style) && pattern_paint(kind, 1.0, "", 1.0).is_some());
    let graded = style.color("gradientcolor").is_some();
    if pattern.is_none() && !graded {
        return;
    }
    for node in nodes {
        match node {
            Node::Group { nodes, .. } => finish_fills(style, nodes),
            Node::Path {
                d,
                fill,
                stroke,
                meta,
                ..
            } if is_shape_part(meta) => match fill {
                Paint::Solid { color, opacity } => {
                    let width = if matches!(stroke.paint, Paint::None) {
                        stroke_width(style)
                    } else {
                        stroke.width
                    };
                    if let Some(paint) =
                        pattern.and_then(|kind| pattern_paint(kind, width, color, *opacity))
                    {
                        *fill = paint;
                    }
                }
                // The coded shapes place gradients of their own.
                Paint::LinearGradient(gradient) if graded && meta.kind != "drawio-shaded" => {
                    if let (Some(part), [first, .., last]) = (path_bounds(d), &gradient.stops[..]) {
                        **gradient = super::gradient(
                            part,
                            &first.color,
                            &last.color,
                            style.get("gradientdirection").unwrap_or("south"),
                            first.opacity,
                        );
                    }
                }
                Paint::RadialGradient(gradient) if graded && meta.kind != "drawio-shaded" => {
                    if let Some(part) = path_bounds(d) {
                        let (cx, cy) = part.center();
                        gradient.transform =
                            [part.width / 2.0, 0.0, 0.0, part.height / 2.0, cx, cy];
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}

/// The definitions of every pattern `nodes` paint with, each once. Patterns are
/// laid out from `origin`, the drawing's own top left corner, as in draw.io.
pub(super) fn pattern_definitions(
    nodes: &[Node],
    origin: (f64, f64),
) -> Vec<TilingPatternDefinition> {
    let mut found: Vec<TilingPatternDefinition> = Vec::new();
    for node in nodes {
        if let Node::Group { nodes, .. } = node {
            for nested in pattern_definitions(nodes, origin) {
                if !found.iter().any(|known| known.id == nested.id) {
                    found.push(nested);
                }
            }
            continue;
        }
        let Node::Path {
            fill: Paint::PatternRef { id, .. },
            ..
        } = node
        else {
            continue;
        };
        if found.iter().any(|known| known.id == *id) {
            continue;
        }
        found.extend(definition(id, origin));
    }
    found
}

fn definition(id: &str, origin: (f64, f64)) -> Option<TilingPatternDefinition> {
    let mut fields = id.strip_prefix(PREFIX)?.split('_');
    let (kind, width, color) = (fields.next()?, fields.next()?, fields.next()?);
    let width = width.parse::<f64>().ok()?;
    let ink = Paint::solid(format!("#{color}"));
    let line = match kind {
        "cross-hatch" => 0.5 * width,
        _ => 1.5 * width,
    };
    let size = match kind {
        "cross-hatch" => 1.5 * (10.0 + line),
        "dots" => 10.0 + width,
        _ => 10.0 + line,
    };
    let d = match kind {
        "hatch" => line_path((0.0, 0.0), (0.0, size)),
        "dashed" => line_path((0.0, size / 4.0), (0.0, size * 0.75)),
        "cross-hatch" => rectangle_path(Rect {
            x: 0.0,
            y: 0.0,
            width: size,
            height: size,
        }),
        "dots" => ellipse_path(Rect {
            x: size / 4.0,
            y: size / 4.0,
            width: size / 2.0,
            height: size / 2.0,
        }),
        _ => polyline_path(&[
            (size / 4.0, 0.0),
            (size * 0.75, 0.0),
            (size / 4.0, size),
            (size * 0.75, size),
        ]),
    };
    let dots = kind == "dots";
    let turn = if dots { 0.0 } else { PI / 4.0 };
    let (sin, cos) = turn.sin_cos();
    Some(TilingPatternDefinition {
        id: id.to_owned(),
        x: 0.0,
        y: 0.0,
        width: size,
        height: size,
        transform: [cos, sin, -sin, cos, origin.0, origin.1],
        nodes: vec![Node::Path {
            id: format!("{id}-tile"),
            d,
            fill_rule: "nonzero".into(),
            fill: if dots { ink.clone() } else { Paint::None },
            stroke: if dots {
                Stroke::default()
            } else {
                Stroke {
                    paint: ink,
                    width: line,
                    miter_limit: MITER_LIMIT,
                    ..Stroke::default()
                }
            },
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta::default(),
        }],
    })
}
