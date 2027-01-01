//! Drawing objects as SVG nodes: placement in the sheet, shape outlines
//! and preset shape paths.

use super::{DrawingContent, DrawingObject, ShapeContent, place_paint};
use crate::ir::{
    ClipPath, IDENTITY, Matrix, Node, Page, Paint, SourceMeta, Stroke, TextAnchor, TextRun,
};
use crate::ooxml::chart::render_chart;
use crate::ooxml::line_end::{end_shapes, without_ends};
use crate::ooxml::pptx::preset_outline;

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

pub(in crate::ooxml) fn rectangle_path(rectangle: [f64; 4]) -> String {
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
    if let Some(drawn) = &object.drawn {
        page.clips.extend(drawn.clips.iter().cloned());
        page.masks.extend(drawn.masks.iter().cloned());
        page.patterns.extend(drawn.patterns.iter().cloned());
        return named_nodes(object, &drawn.nodes, id);
    }
    let rectangle = if matches!(object.content, DrawingContent::Picture { .. }) {
        object.unturned(rectangle)
    } else {
        rectangle
    };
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
            raised,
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
                // It lies all outside the picture, unless that is raised.
                let by = if *raised { 0.0 } else { outline.width / 2.0 };
                nodes.push(Node::Path {
                    id: format!("{id}-outline"),
                    d: rectangle_path([x - by, y - by, width + 2.0 * by, height + 2.0 * by]),
                    fill_rule: "nonzero".into(),
                    fill: Paint::None,
                    stroke: (**outline).clone(),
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
            let outline = shape_outline(shape, x, y, width, height).unwrap_or_else(|| {
                page.warn(format!(
                    "preset geometry {} ({}) is approximated by its bounding box",
                    object.name, shape.preset
                ));
                rectangle_path([x, y, width, height])
            });
            let [head, tail] = &shape.line_ends;
            let open = matches!(shape.fill, Paint::None)
                .then(|| without_ends(&outline, &shape.stroke, head.as_ref(), tail.as_ref()));
            nodes.push(Node::Path {
                id: id.into(),
                d: open.flatten().unwrap_or_else(|| outline.clone()),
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
            let ends = end_shapes(&outline, &shape.stroke, head.as_ref(), tail.as_ref());
            for (index, end) in ends.into_iter().enumerate() {
                nodes.push(Node::Path {
                    id: format!("{id}-arrowhead-{}", index + 1),
                    d: end.d,
                    fill_rule: "nonzero".into(),
                    fill: end.fill,
                    stroke: end.stroke,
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

/// The nodes of a drawn shape under the names of one on a sheet.
fn named_nodes(object: &DrawingObject, nodes: &[Node], id: &str) -> Vec<Node> {
    let shape_kind = |node: &Node| match node {
        Node::Path { id, .. } if id.contains("-end-") => "drawing-arrowhead",
        Node::Text { .. } => "drawing-text",
        Node::Path { .. } => "drawing-shape",
        Node::Image { .. } => "drawing-image",
        Node::Group { .. } => "",
    };
    let is_picture = matches!(object.content, DrawingContent::Picture { .. });
    let mut counts = [0usize; 4];
    let mut nodes = nodes.to_vec();
    nodes.retain(|node| !matches!(node, Node::Path { meta, .. } if meta.kind == "background"));
    for (index, node) in nodes.iter_mut().enumerate() {
        let kind = shape_kind(node);
        let mut number = |at: usize| {
            counts[at] += 1;
            counts[at]
        };
        let name = match kind {
            "drawing-image" => match number(3) {
                1 if is_picture => id.to_owned(),
                more => format!("{id}-image-{more}"),
            },
            "drawing-shape" => match number(0) {
                1 if !is_picture => id.to_owned(),
                more => format!("{id}-part-{more}"),
            },
            "drawing-arrowhead" => format!("{id}-arrowhead-{}", number(1)),
            "drawing-text" => format!("{id}-text-{}", number(2)),
            _ => format!("{id}-group-{index}"),
        };
        let (Node::Path {
            id: node_id, meta, ..
        }
        | Node::Text {
            id: node_id, meta, ..
        }
        | Node::Image {
            id: node_id, meta, ..
        }
        | Node::Group {
            id: node_id, meta, ..
        }) = node;
        *node_id = name;
        if !kind.is_empty() {
            meta.kind = kind.into();
        }
        meta.source_id.clone_from(&object.name);
        if kind == "drawing-shape" && !is_picture || kind == "drawing-image" && is_picture {
            meta.alt_text.clone_from(&object.alt_text);
        }
    }
    nodes
}

/// A shape's outline: its custom geometry or its preset, `None` where that is
/// not known. Flips are the caller's transform.
fn shape_outline(shape: &ShapeContent, x: f64, y: f64, width: f64, height: f64) -> Option<String> {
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
            return Some(path);
        }
    }
    preset_outline(&shape.preset, &shape.adjustments, [x, y, width, height])
}

pub(super) fn fmt(value: f64) -> String {
    crate::svg::number(value, 5)
}
