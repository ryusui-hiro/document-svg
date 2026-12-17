//! Drawing objects as SVG nodes: placement in the sheet, shape outlines
//! and preset shape paths.

use super::{DrawingContent, DrawingObject, ShapeContent, place_paint};
use crate::ir::{
    ClipPath, IDENTITY, Matrix, Node, Page, Paint, SourceMeta, Stroke, TextAnchor, TextRun,
};
use crate::ooxml::chart::render_chart;

/// `translate(c) · rotate(θ) · scale(sx, sy) · translate(−c)`.
pub(super) fn about_centre(
    rectangle: [f64; 4],
    rotation: f64,
    scale_x: f64,
    scale_y: f64,
) -> Matrix {
    let (sin, cos) = rotation.to_radians().sin_cos();
    let (a, b, c, d) = (cos * scale_x, sin * scale_x, -sin * scale_y, cos * scale_y);
    let centre_x = rectangle[0] + rectangle[2] / 2.0;
    let centre_y = rectangle[1] + rectangle[3] / 2.0;
    [
        a,
        b,
        c,
        d,
        centre_x - (a * centre_x + c * centre_y),
        centre_y - (b * centre_x + d * centre_y),
    ]
}

fn rectangle_path(rectangle: [f64; 4]) -> String {
    format!(
        "M {} {} H {} V {} H {} Z",
        fmt(rectangle[0]),
        fmt(rectangle[1]),
        fmt(rectangle[0] + rectangle[2]),
        fmt(rectangle[1] + rectangle[3]),
        fmt(rectangle[0])
    )
}

/// The nodes for one drawing object occupying `rectangle`.
pub(in crate::ooxml) fn render_object(
    page: &mut Page,
    object: &DrawingObject,
    rectangle: [f64; 4],
    id: &str,
) -> Vec<Node> {
    let flip = if object.flip_horizontal || object.flip_vertical {
        about_centre(
            rectangle,
            0.0,
            if object.flip_horizontal { -1.0 } else { 1.0 },
            if object.flip_vertical { -1.0 } else { 1.0 },
        )
    } else {
        IDENTITY
    };
    let mut nodes = Vec::new();
    let [x, y, width, height] = rectangle;
    match &object.content {
        DrawingContent::Picture {
            picture,
            crop,
            outline,
            effects,
            opacity,
        } => {
            let mut geometry = rectangle;
            let mut clip_id = None;
            if let Some([left, top, right, bottom]) = *crop {
                let visible_width = 1.0 - left - right;
                let visible_height = 1.0 - top - bottom;
                if visible_width > 1e-4
                    && visible_height > 1e-4
                    && [left, top, right, bottom]
                        .iter()
                        .all(|value| value.is_finite() && value.abs() <= 10.0)
                {
                    geometry = [
                        x - width * left / visible_width,
                        y - height * top / visible_height,
                        width / visible_width,
                        height / visible_height,
                    ];
                    let clip = format!("{id}-crop");
                    page.clips.push(ClipPath {
                        id: clip.clone(),
                        d: rectangle_path(rectangle),
                        transform: IDENTITY,
                        fill_rule: "nonzero".into(),
                        parent_id: None,
                        additional_paths: Vec::new(),
                    });
                    clip_id = Some(clip);
                } else {
                    page.warn(format!(
                        "picture {} crop was ignored: srcRect leaves no visible area",
                        object.name
                    ));
                }
            }
            nodes.push(Node::Image {
                id: id.into(),
                href: picture.href.clone(),
                x: geometry[0],
                y: geometry[1],
                width: geometry[2],
                height: geometry[3],
                transform: flip,
                opacity: *opacity,
                clip_id,
                meta: SourceMeta {
                    kind: picture.kind.into(),
                    source_id: object.name.clone(),
                    alt_text: object.alt_text.clone(),
                    image_effects: effects.clone(),
                    ..SourceMeta::default()
                },
            });
            if let Some(outline) = outline {
                nodes.push(Node::Path {
                    id: format!("{id}-outline"),
                    d: rectangle_path(rectangle),
                    fill_rule: "nonzero".into(),
                    fill: Paint::None,
                    stroke: outline.clone(),
                    transform: flip,
                    clip_id: None,
                    meta: SourceMeta {
                        kind: "drawing-picture-outline".into(),
                        source_id: object.name.clone(),
                        ..SourceMeta::default()
                    },
                });
            }
        }
        DrawingContent::Placeholder(label) => {
            nodes.push(Node::Path {
                id: format!("{id}-placeholder"),
                d: rectangle_path(rectangle),
                fill_rule: "nonzero".into(),
                fill: Paint::solid("#F3F4F6"),
                stroke: Stroke {
                    paint: Paint::solid("#9CA3AF"),
                    width: 1.0,
                    miter_limit: 10.0,
                    dash_array: vec![4.0, 3.0],
                    ..Stroke::default()
                },
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta {
                    kind: "unsupported-image-placeholder".into(),
                    source_id: object.name.clone(),
                    alt_text: object.alt_text.clone(),
                    ..SourceMeta::default()
                },
            });
            nodes.push(Node::Text {
                id: format!("{id}-placeholder-label"),
                x: x + width / 2.0,
                y: y + height / 2.0 + 4.0,
                runs: vec![TextRun {
                    text: format!("{label} (not rendered)"),
                    font_family: "Arial, sans-serif".into(),
                    font_size: height.clamp(6.0, 10.0),
                    fill: Paint::solid("#4B5563"),
                    ..TextRun::default()
                }],
                anchor: TextAnchor::Middle,
                transform: IDENTITY,
                opacity: 1.0,
                stroke: Stroke::default(),
                clip_id: None,
                meta: SourceMeta {
                    kind: "unsupported-image-placeholder".into(),
                    source_id: object.name.clone(),
                    ..SourceMeta::default()
                },
            });
        }
        DrawingContent::Shape(shape) => {
            nodes.push(Node::Path {
                id: id.into(),
                d: shape_outline(shape, x, y, width, height),
                fill_rule: "nonzero".into(),
                fill: place_paint(&shape.fill, x, y, width, height),
                stroke: shape.stroke.clone(),
                transform: flip,
                clip_id: None,
                meta: SourceMeta {
                    kind: "drawing-shape".into(),
                    source_id: object.name.clone(),
                    alt_text: object.alt_text.clone(),
                    ..SourceMeta::default()
                },
            });
            if shape.preset == "line" && shape.arrows.iter().any(|arrow| *arrow) {
                let length = (shape.stroke.width * 3.0).max(4.5);
                let span = width.hypot(height).max(1e-9);
                let (unit_x, unit_y) = (width / span, height / span);
                let mut d = String::new();
                for (index, (tip_x, tip_y, direction)) in
                    [(x, y, -1.0), (x + width, y + height, 1.0)]
                        .into_iter()
                        .enumerate()
                {
                    if !shape.arrows[index] {
                        continue;
                    }
                    let (along_x, along_y) = (unit_x * direction, unit_y * direction);
                    let base_x = tip_x - along_x * length;
                    let base_y = tip_y - along_y * length;
                    let half = length / 2.0;
                    d.push_str(&format!(
                        "M {} {} L {} {} L {} {} Z ",
                        fmt(tip_x),
                        fmt(tip_y),
                        fmt(base_x - along_y * half),
                        fmt(base_y + along_x * half),
                        fmt(base_x + along_y * half),
                        fmt(base_y - along_x * half)
                    ));
                }
                nodes.push(Node::Path {
                    id: format!("{id}-arrowheads"),
                    d: d.trim_end().into(),
                    fill_rule: "nonzero".into(),
                    fill: shape.stroke.paint.clone(),
                    stroke: Stroke::default(),
                    transform: flip,
                    clip_id: None,
                    meta: SourceMeta {
                        kind: "drawing-arrowhead".into(),
                        source_id: object.name.clone(),
                        ..SourceMeta::default()
                    },
                });
            }
            let line_height = shape.font_size * 1.2;
            let text_height = shape.lines.len() as f64 * line_height;
            let inner_top = y + shape.insets[1];
            let inner_height = (height - shape.insets[1] - shape.insets[3]).max(0.0);
            let top = match shape.vertical {
                TextAnchor::Start => inner_top,
                TextAnchor::Middle => inner_top + (inner_height - text_height) / 2.0,
                TextAnchor::End => inner_top + inner_height - text_height,
            };
            for (line_index, (runs, alignment)) in shape.lines.iter().enumerate() {
                if runs.is_empty() {
                    continue;
                }
                let text_x = match alignment {
                    TextAnchor::Start => x + shape.insets[0],
                    TextAnchor::Middle => {
                        x + shape.insets[0] + (width - shape.insets[0] - shape.insets[2]) / 2.0
                    }
                    TextAnchor::End => x + width - shape.insets[2],
                };
                nodes.push(Node::Text {
                    id: format!("{}-text-{}", id, line_index + 1),
                    x: text_x,
                    y: top + line_index as f64 * line_height + shape.font_size,
                    runs: runs.clone(),
                    anchor: *alignment,
                    transform: IDENTITY,
                    opacity: 1.0,
                    stroke: Stroke::default(),
                    clip_id: None,
                    meta: SourceMeta {
                        kind: "drawing-text".into(),
                        source_id: object.name.clone(),
                        ..SourceMeta::default()
                    },
                });
            }
        }
        DrawingContent::Chart(chart) => {
            nodes.extend(render_chart(chart, x, y, width, height, id));
        }
    }
    if object.rotation.abs() > 1e-9 && !nodes.is_empty() {
        nodes = vec![Node::Group {
            id: format!("{id}-rotation"),
            nodes,
            transform: about_centre(rectangle, object.rotation, 1.0, 1.0),
            opacity: 1.0,
            clip_id: None,
            meta: SourceMeta {
                kind: "drawing-rotation".into(),
                source_id: object.name.clone(),
                ..SourceMeta::default()
            },
        }];
    }
    nodes
}

/// A shape's outline: its custom geometry, a rounded rectangle with its own
/// corner adjustment, or its preset. Flips are the caller's transform.
fn shape_outline(shape: &ShapeContent, x: f64, y: f64, width: f64, height: f64) -> String {
    if !shape.custom.is_empty() {
        let mut path = String::new();
        for (command, points) in &shape.custom {
            if *command != 'Z' && points.is_empty() {
                continue;
            }
            if !path.is_empty() {
                path.push(' ');
            }
            path.push(*command);
            for (u, v) in points {
                path.push_str(&format!(" {} {}", fmt(x + u * width), fmt(y + v * height)));
            }
        }
        if !path.is_empty() {
            return path;
        }
    }
    if shape.preset == "roundRect"
        && let Some(adjust) = shape.adjust
    {
        let radius = width.min(height) * adjust.clamp(0.0, 50_000.0) / 100_000.0;
        return rounded_rectangle_path(x, y, width, height, radius);
    }
    shape_path(&shape.preset, x, y, width, height)
}

fn rounded_rectangle_path(x: f64, y: f64, width: f64, height: f64, radius: f64) -> String {
    format!(
        "M {} {} H {} A {r} {r} 0 0 1 {} {} V {} A {r} {r} 0 0 1 {} {} H {} A {r} {r} 0 0 1 {} {} V {} A {r} {r} 0 0 1 {} {} Z",
        fmt(x + radius),
        fmt(y),
        fmt(x + width - radius),
        fmt(x + width),
        fmt(y + radius),
        fmt(y + height - radius),
        fmt(x + width - radius),
        fmt(y + height),
        fmt(x + radius),
        fmt(x),
        fmt(y + height - radius),
        fmt(y + radius),
        fmt(x + radius),
        fmt(y),
        r = fmt(radius),
    )
}

pub(super) fn shape_path(preset: &str, x: f64, y: f64, width: f64, height: f64) -> String {
    match preset {
        "line" => format!(
            "M {} {} L {} {}",
            fmt(x),
            fmt(y),
            fmt(x + width),
            fmt(y + height)
        ),
        "rightBrace" => format!(
            "M {} {} C {} {} {} {} {} {} C {} {} {} {} {} {}",
            fmt(x),
            fmt(y),
            fmt(x + width * 0.7),
            fmt(y),
            fmt(x + width * 0.7),
            fmt(y + height * 0.35),
            fmt(x + width),
            fmt(y + height / 2.0),
            fmt(x + width * 0.7),
            fmt(y + height * 0.65),
            fmt(x + width * 0.7),
            fmt(y + height),
            fmt(x),
            fmt(y + height)
        ),
        "leftBrace" => format!(
            "M {} {} C {} {} {} {} {} {} C {} {} {} {} {} {}",
            fmt(x + width),
            fmt(y),
            fmt(x + width * 0.3),
            fmt(y),
            fmt(x + width * 0.3),
            fmt(y + height * 0.35),
            fmt(x),
            fmt(y + height / 2.0),
            fmt(x + width * 0.3),
            fmt(y + height * 0.65),
            fmt(x + width * 0.3),
            fmt(y + height),
            fmt(x + width),
            fmt(y + height)
        ),
        "ellipse" => format!(
            "M {} {} A {} {} 0 1 0 {} {} A {} {} 0 1 0 {} {} Z",
            fmt(x),
            fmt(y + height / 2.0),
            fmt(width / 2.0),
            fmt(height / 2.0),
            fmt(x + width),
            fmt(y + height / 2.0),
            fmt(width / 2.0),
            fmt(height / 2.0),
            fmt(x),
            fmt(y + height / 2.0)
        ),
        "roundRect" => {
            let radius = width.min(height) * 0.166_67;
            format!(
                "M {} {} H {} A {r} {r} 0 0 1 {} {} V {} A {r} {r} 0 0 1 {} {} H {} A {r} {r} 0 0 1 {} {} V {} A {r} {r} 0 0 1 {} {} Z",
                fmt(x + radius),
                fmt(y),
                fmt(x + width - radius),
                fmt(x + width),
                fmt(y + radius),
                fmt(y + height - radius),
                fmt(x + width - radius),
                fmt(y + height),
                fmt(x + radius),
                fmt(x),
                fmt(y + height - radius),
                fmt(y + radius),
                fmt(x + radius),
                fmt(y),
                r = fmt(radius),
            )
        }
        "triangle" => format!(
            "M {} {} L {} {} H {} Z",
            fmt(x + width / 2.0),
            fmt(y),
            fmt(x + width),
            fmt(y + height),
            fmt(x)
        ),
        "rightArrow" => format!(
            "M {} {} H {} V {} L {} {} L {} {} V {} H {} Z",
            fmt(x),
            fmt(y + height * 0.25),
            fmt(x + width * 0.6),
            fmt(y),
            fmt(x + width),
            fmt(y + height * 0.5),
            fmt(x + width * 0.6),
            fmt(y + height),
            fmt(y + height * 0.75),
            fmt(x),
        ),
        _ => rectangle_path([x, y, width, height]),
    }
}

pub(super) fn fmt(value: f64) -> String {
    let value = if value.abs() < 0.000_005 { 0.0 } else { value };
    format!("{value:.5}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}
