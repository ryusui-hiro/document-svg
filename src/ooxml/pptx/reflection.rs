//! `<a:reflection>`: a picture or a shape upside down below itself, seen less
//! and less.

use quick_xml::events::BytesStart;

use super::{ClipPath, EMU_PER_POINT, IDENTITY, Node, Page, Paint, SourceMeta, Stroke, compose};
use crate::ir::{GradientStop, LinearGradient, MaskDefinition, Matrix};
use crate::ooxml::{attribute, parse_i64};

#[derive(Clone, Debug)]
pub(super) struct Reflection {
    /// Where along the reflection it starts to fade and where it is done, and
    /// how much of it is seen there, as shares.
    start: (f64, f64),
    end: (f64, f64),
    distance: f64,
    /// Its height over that of the object.
    scale: f64,
}

impl Reflection {
    pub(super) fn read(start: &BytesStart<'_>) -> Self {
        let share = |name: &[u8], default: i64| {
            parse_i64(attribute(start, name), default) as f64 / 100_000.0
        };
        Self {
            start: (share(b"stPos", 0), share(b"stA", 100_000)),
            end: (share(b"endPos", 100_000), share(b"endA", 0)),
            distance: parse_i64(attribute(start, b"dist"), 0) as f64 / EMU_PER_POINT,
            scale: share(b"sy", 100_000).abs().clamp(0.0, 4.0),
        }
    }

    /// Adds the reflection of the nodes and clips from these numbers on,
    /// which are drawn inside of `corners`. The text of a shape is left out,
    /// so that nobody reads it twice.
    pub(super) fn draw(
        &self,
        page: &mut Page,
        (nodes, clips): (usize, usize),
        corners: [(f64, f64); 4],
        id: &str,
    ) {
        let (mut top, mut bottom) = (f64::INFINITY, f64::NEG_INFINITY);
        let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
        for (x, y) in corners {
            (left, right) = (left.min(x), right.max(x));
            (top, bottom) = (top.min(y), bottom.max(y));
        }
        let height = (bottom - top) * self.scale;
        if !(height > 0.01 && right > left) || nodes >= page.nodes.len() {
            return;
        }
        let first = bottom + self.distance;
        let mirror = [1.0, 0.0, 0.0, -self.scale, 0.0, first + self.scale * bottom];
        let mask_id = format!("{id}-reflection");
        let own_clips = page.clips.get(clips..).unwrap_or_default().to_vec();
        let renamed = |clip: &mut Option<String>| {
            if let Some(clip) = clip
                && own_clips.iter().any(|own| own.id == *clip)
            {
                clip.push_str("-reflection");
            }
        };
        let mut mirrored = page.nodes[nodes..]
            .iter()
            .filter(|node| is_drawn(node))
            .cloned()
            .collect::<Vec<_>>();
        for node in &mut mirrored {
            if let Node::Group { nodes, .. } = node {
                for node in nodes {
                    rename(node, &renamed);
                }
            }
            let (Node::Path {
                id,
                transform,
                clip_id,
                meta,
                ..
            }
            | Node::Image {
                id,
                transform,
                clip_id,
                meta,
                ..
            }
            | Node::Group {
                id,
                transform,
                clip_id,
                meta,
                ..
            }) = node
            else {
                continue;
            };
            id.push_str("-reflection");
            *transform = compose(mirror, *transform);
            renamed(clip_id);
            *meta = SourceMeta {
                kind: "reflection".into(),
                mask_id: mask_id.clone(),
                image_effects: std::mem::take(&mut meta.image_effects),
                soft_edge: meta.soft_edge,
                ..SourceMeta::default()
            };
        }
        page.clips
            .extend(own_clips.iter().cloned().map(|mut clip: ClipPath| {
                clip.id.push_str("-reflection");
                clip.transform = compose(mirror, clip.transform);
                renamed(&mut clip.parent_id);
                clip
            }));
        // What is seen of it, with room for what the line of a shape adds.
        let margin = 64.0;
        let stop = |(offset, opacity): (f64, f64)| GradientStop {
            offset: offset.clamp(0.0, 1.0),
            color: "#FFFFFF".into(),
            opacity: opacity.clamp(0.0, 1.0),
        };
        page.masks.push(MaskDefinition {
            id: mask_id.clone(),
            mask_type: "alpha".into(),
            nodes: vec![Node::Path {
                id: format!("{mask_id}-fade"),
                d: format!(
                    "M{} {}H{}V{}H{}Z",
                    left - margin,
                    first - margin,
                    right + margin,
                    first + height,
                    left - margin
                ),
                fill_rule: "nonzero".into(),
                fill: Paint::LinearGradient(Box::new(LinearGradient {
                    x1: 0.0,
                    y1: first,
                    x2: 0.0,
                    y2: first + height,
                    stops: vec![stop(self.start), stop(self.end)],
                })),
                stroke: Stroke::default(),
                transform: IDENTITY as Matrix,
                clip_id: None,
                meta: SourceMeta::default(),
            }],
            transfer_values: Vec::new(),
        });
        page.nodes.splice(nodes..nodes, mirrored);
    }
}

/// Whether it is a picture or an outline, or a group of them that has effects
/// of its own. The place of a text box is an empty group.
fn is_drawn(node: &Node) -> bool {
    match node {
        Node::Path { .. } | Node::Image { .. } => true,
        Node::Group { nodes, .. } => !nodes.is_empty() && nodes.iter().all(is_drawn),
        Node::Text { .. } => false,
    }
}

fn rename(node: &mut Node, renamed: &impl Fn(&mut Option<String>)) {
    let (Node::Path { id, clip_id, .. }
    | Node::Text { id, clip_id, .. }
    | Node::Image { id, clip_id, .. }
    | Node::Group { id, clip_id, .. }) = node;
    id.push_str("-reflection");
    renamed(clip_id);
    if let Node::Group { nodes, .. } = node {
        for node in nodes {
            rename(node, renamed);
        }
    }
}
