//! Blend modes, knockout groups and luminosity masks on the drawn nodes:
//! reading PDF blend mode names, isolating blended page content and lifting
//! it out of clips, masking each member of a knockout group where later
//! members draw, and turning a luminosity soft mask's colours into grey.

use super::rectangle_path;
use crate::ir::{IDENTITY, Node, Page, Paint, SourceMeta, Stroke};

/// Whether any node, at any depth, uses a blend mode other than Normal.
fn uses_blend_mode(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| {
        let meta = match node {
            Node::Path { meta, .. }
            | Node::Text { meta, .. }
            | Node::Image { meta, .. }
            | Node::Group { meta, .. } => meta,
        };
        (!meta.blend_mode.is_empty() && meta.blend_mode != "normal")
            || matches!(node, Node::Group { nodes, .. } if uses_blend_mode(nodes))
    })
}

/// The SVG writer puts a node's clip around its blend wrapper, and a
/// clipped group is a group of its own in browsers: the blend then mixes
/// with that group's empty backdrop instead of the content beneath, so a
/// clipped Multiply form (every form is clipped to its BBox) or clipped
/// path drew as Normal. A blended node with a clip is moved into a group
/// that carries the blend mode and no clip, so the clipped result blends.
fn lift_blend_modes_out_of_clips(nodes: &mut [Node]) {
    for node in nodes.iter_mut() {
        if let Node::Group { nodes, .. } = node {
            lift_blend_modes_out_of_clips(nodes);
        }
        let (clip_id, meta) = match node {
            Node::Path { clip_id, meta, .. }
            | Node::Text { clip_id, meta, .. }
            | Node::Image { clip_id, meta, .. }
            | Node::Group { clip_id, meta, .. } => (clip_id, meta),
        };
        if clip_id.is_none() || meta.blend_mode.is_empty() || meta.blend_mode == "normal" {
            continue;
        }
        let blend_mode = std::mem::replace(&mut meta.blend_mode, "normal".into());
        let id = match &*node {
            Node::Path { id, .. }
            | Node::Text { id, .. }
            | Node::Image { id, .. }
            | Node::Group { id, .. } => format!("{id}-blend"),
        };
        let inner = std::mem::replace(
            node,
            Node::Group {
                id,
                nodes: Vec::new(),
                transform: IDENTITY,
                opacity: 1.0,
                clip_id: None,
                meta: SourceMeta {
                    kind: "blend-group".into(),
                    blend_mode,
                    ..SourceMeta::default()
                },
            },
        );
        if let Node::Group { nodes, .. } = node {
            nodes.push(inner);
        }
    }
}

/// PDF page content blends against a transparent backdrop and is then
/// composited onto the paper, as poppler and Quartz both render it. In the
/// SVG the white page-background rectangle would otherwise be the backdrop:
/// Screen, Lighten, Difference or Hue over an empty part of the page then
/// blended with white and vanished. One isolated group keeps the paper out
/// of the blend; pages without blend modes are left as they were.
pub(super) fn isolate_blended_page_content(page: &mut Page) {
    if !uses_blend_mode(&page.nodes) {
        return;
    }
    lift_blend_modes_out_of_clips(&mut page.nodes);
    let nodes = std::mem::take(&mut page.nodes);
    page.nodes.push(Node::Group {
        id: format!("pdf-page-group-{}", page.number),
        nodes,
        transform: IDENTITY,
        opacity: 1.0,
        clip_id: None,
        meta: SourceMeta {
            kind: "page-group".into(),
            source_id: format!("page:{}:group", page.number),
            isolation: true,
            ..SourceMeta::default()
        },
    });
}

/// A luminosity soft mask takes the luminosity of its group's colours with
/// the weights of the PDF blend modes, 0.30 R + 0.59 G + 0.11 B (ISO
/// 32000-1 11.5.3), as poppler computes it. An SVG luminance mask weighs
/// them 0.2125, 0.7154 and 0.0721, so a red or green mask came out up to a
/// third off. Solid and gradient colours in the mask become the PDF gray,
/// which both read the same way; images are left as they are.
pub(super) fn gray_luminosity_mask_colours(nodes: &mut [Node]) {
    fn gray(color: &mut String) {
        let hex = color.trim_start_matches('#');
        if hex.len() != 6 {
            return;
        }
        let channel = |index: usize| {
            u8::from_str_radix(&hex[index..index + 2], 16)
                .ok()
                .map(f64::from)
        };
        if let (Some(red), Some(green), Some(blue)) = (channel(0), channel(2), channel(4)) {
            let value = (0.30 * red + 0.59 * green + 0.11 * blue)
                .round()
                .clamp(0.0, 255.0) as u8;
            *color = format!("#{value:02X}{value:02X}{value:02X}");
        }
    }
    fn paint(paint: &mut Paint) {
        match paint {
            Paint::Solid { color, .. } => gray(color),
            Paint::LinearGradient(gradient) => {
                gradient
                    .stops
                    .iter_mut()
                    .for_each(|stop| gray(&mut stop.color));
            }
            Paint::RadialGradient(gradient) => {
                gradient
                    .stops
                    .iter_mut()
                    .for_each(|stop| gray(&mut stop.color));
            }
            Paint::None | Paint::PatternRef { .. } => {}
        }
    }
    for node in nodes {
        match node {
            Node::Path { fill, stroke, .. } => {
                paint(fill);
                paint(&mut stroke.paint);
            }
            Node::Text { runs, stroke, .. } => {
                runs.iter_mut().for_each(|run| paint(&mut run.fill));
                paint(&mut stroke.paint);
            }
            Node::Group { nodes, .. } => gray_luminosity_mask_colours(nodes),
            Node::Image { .. } => {}
        }
    }
}

pub(super) fn pdf_blend_mode(name: &[u8]) -> String {
    known_pdf_blend_mode(name).unwrap_or("normal").into()
}

pub(super) fn known_pdf_blend_mode(name: &[u8]) -> Option<&'static str> {
    Some(match name {
        b"Normal" | b"Compatible" => "normal",
        b"Multiply" => "multiply",
        b"Screen" => "screen",
        b"Overlay" => "overlay",
        b"Darken" => "darken",
        b"Lighten" => "lighten",
        b"ColorDodge" => "color-dodge",
        b"ColorBurn" => "color-burn",
        b"HardLight" => "hard-light",
        b"SoftLight" => "soft-light",
        b"Difference" => "difference",
        b"Exclusion" => "exclusion",
        b"Hue" => "hue",
        b"Saturation" => "saturation",
        b"Color" => "color",
        b"Luminosity" => "luminosity",
        _ => return None,
    })
}

pub(super) fn children_are_opaque_normal(nodes: &[Node]) -> bool {
    !nodes.is_empty() && nodes.iter().all(node_is_opaque_normal)
}

fn node_is_opaque_normal(node: &Node) -> bool {
    let meta = match node {
        Node::Path { meta, .. }
        | Node::Text { meta, .. }
        | Node::Image { meta, .. }
        | Node::Group { meta, .. } => meta,
    };
    if !meta.mask_id.is_empty() || (!meta.blend_mode.is_empty() && meta.blend_mode != "normal") {
        return false;
    }
    match node {
        Node::Path { fill, stroke, .. } => paint_is_opaque(fill) && paint_is_opaque(&stroke.paint),
        Node::Text { runs, opacity, .. } => {
            *opacity >= 1.0 - 1e-12 && runs.iter().all(|run| paint_is_opaque(&run.fill))
        }
        Node::Image { .. } => false,
        Node::Group { nodes, opacity, .. } => {
            *opacity >= 1.0 - 1e-12 && children_are_opaque_normal(nodes)
        }
    }
}

fn paint_is_opaque(paint: &Paint) -> bool {
    match paint {
        Paint::None => true,
        Paint::Solid { opacity, .. } => *opacity >= 1.0 - 1e-12,
        Paint::LinearGradient(gradient) => gradient
            .stops
            .iter()
            .all(|stop| stop.opacity >= 1.0 - 1e-12),
        Paint::RadialGradient(gradient) => gradient
            .stops
            .iter()
            .all(|stop| stop.opacity >= 1.0 - 1e-12),
        Paint::PatternRef { opacity, .. } => *opacity >= 1.0 - 1e-12,
    }
}

pub(super) fn apply_path_knockout_masks(
    page: &mut Page,
    children: &mut [Node],
    mask_counter: &mut usize,
) -> bool {
    if children.len() < 2 || !children.iter().all(knockout_node_supported) {
        return false;
    }
    for index in 0..children.len() - 1 {
        let mut mask_nodes = vec![Node::Path {
            id: format!("pdf-knockout-backdrop-{}-{index}", page.number),
            d: rectangle_path(0.0, 0.0, page.width, page.height),
            fill_rule: "nonzero".into(),
            fill: Paint::solid("#FFFFFF"),
            stroke: Stroke::default(),
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta {
                kind: "knockout-mask-backdrop".into(),
                ..SourceMeta::default()
            },
        }];
        mask_nodes.extend(
            children[index + 1..]
                .iter()
                .filter_map(blackened_knockout_node),
        );
        *mask_counter += 1;
        let mask_id = format!("pdf-knockout-mask-{}-{}", page.number, mask_counter);
        page.masks.push(crate::ir::MaskDefinition {
            id: mask_id.clone(),
            mask_type: "luminance".into(),
            nodes: mask_nodes,
            transfer_values: Vec::new(),
        });
        node_meta_mut(&mut children[index]).mask_id = mask_id;
    }
    true
}

fn knockout_node_supported(node: &Node) -> bool {
    let meta = match node {
        Node::Path { meta, .. } | Node::Group { meta, .. } => meta,
        _ => return false,
    };
    if !meta.mask_id.is_empty() || (!meta.blend_mode.is_empty() && meta.blend_mode != "normal") {
        return false;
    }
    match node {
        Node::Path { .. } => true,
        Node::Group { nodes, .. } => !nodes.is_empty() && nodes.iter().all(knockout_node_supported),
        _ => false,
    }
}

fn blackened_knockout_node(node: &Node) -> Option<Node> {
    match node {
        Node::Path {
            id,
            d,
            fill_rule,
            fill,
            stroke,
            transform,
            clip_id,
            meta,
        } => Some(Node::Path {
            id: format!("{id}-knockout-shape"),
            d: d.clone(),
            fill_rule: fill_rule.clone(),
            fill: black_shape_paint(fill, meta.alpha_is_shape),
            stroke: Stroke {
                paint: black_shape_paint(&stroke.paint, meta.alpha_is_shape),
                width: stroke.width,
                line_cap: stroke.line_cap,
                line_join: stroke.line_join,
                miter_limit: stroke.miter_limit,
                dash_array: stroke.dash_array.clone(),
                dash_offset: stroke.dash_offset,
            },
            transform: *transform,
            clip_id: clip_id.clone(),
            meta: SourceMeta {
                kind: "knockout-shape".into(),
                ..SourceMeta::default()
            },
        }),
        Node::Group {
            id,
            nodes,
            transform,
            opacity,
            clip_id,
            meta,
        } => Some(Node::Group {
            id: format!("{id}-knockout-shape"),
            nodes: nodes.iter().filter_map(blackened_knockout_node).collect(),
            transform: *transform,
            opacity: if meta.alpha_is_shape { *opacity } else { 1.0 },
            clip_id: clip_id.clone(),
            meta: SourceMeta {
                kind: "knockout-shape-group".into(),
                ..SourceMeta::default()
            },
        }),
        _ => None,
    }
}

fn black_shape_paint(paint: &Paint, preserve_alpha: bool) -> Paint {
    match paint {
        Paint::None => Paint::None,
        Paint::Solid { opacity, .. } => Paint::Solid {
            color: "#000000".into(),
            opacity: if preserve_alpha { *opacity } else { 1.0 },
        },
        Paint::LinearGradient(gradient) => {
            let mut gradient = (**gradient).clone();
            for stop in &mut gradient.stops {
                stop.color = "#000000".into();
                if !preserve_alpha {
                    stop.opacity = 1.0;
                }
            }
            Paint::LinearGradient(Box::new(gradient))
        }
        Paint::RadialGradient(gradient) => {
            let mut gradient = (**gradient).clone();
            for stop in &mut gradient.stops {
                stop.color = "#000000".into();
                if !preserve_alpha {
                    stop.opacity = 1.0;
                }
            }
            Paint::RadialGradient(Box::new(gradient))
        }
        Paint::PatternRef { opacity, .. } => Paint::Solid {
            color: "#000000".into(),
            opacity: if preserve_alpha { *opacity } else { 1.0 },
        },
    }
}

fn node_meta_mut(node: &mut Node) -> &mut SourceMeta {
    match node {
        Node::Path { meta, .. }
        | Node::Text { meta, .. }
        | Node::Image { meta, .. }
        | Node::Group { meta, .. } => meta,
    }
}
