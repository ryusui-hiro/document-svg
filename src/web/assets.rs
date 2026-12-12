//! Writes each figure of the page as an asset: an embedded picture as its
//! own bytes, anything else as SVG drawn from the page model with the clips,
//! masks, patterns, gradients and transforms it uses.

use std::collections::{BTreeSet, HashMap, HashSet};

use sha2::{Digest, Sha256};

use crate::error::Result;
use crate::ir::{Node, Page, Paint};
use crate::svg::SvgOptions;

use super::scene::{Leaf, decode_data_uri, node_clip, node_meta, round_rect};
use super::structure::FigurePlan;
use super::types::{AssetKeeps, AssetRecord, Rect};

pub(crate) struct AssetFile {
    pub record: AssetRecord,
    pub bytes: Vec<u8>,
}

pub(crate) fn write_assets(
    page: &Page,
    leaves: &[Leaf<'_>],
    figures: &[FigurePlan],
    titles: &HashMap<String, String>,
) -> Result<Vec<AssetFile>> {
    let mut out = Vec::new();
    for figure in figures {
        let items = figure
            .leaves
            .iter()
            .map(|&leaf| leaves[leaf].id().to_owned())
            .collect::<Vec<_>>();
        if figure.raster
            && let Node::Image { href, .. } = leaves[figure.leaves[0]].node
            && let Some((media_type, bytes)) = decode_data_uri(href)
        {
            out.push(AssetFile {
                record: AssetRecord {
                    id: figure.id.clone(),
                    path: figure.path.clone(),
                    kind: "raster".into(),
                    media_type,
                    width_pt: super::scene::round2(figure.bbox.width),
                    height_pt: super::scene::round2(figure.bbox.height),
                    region: round_rect(figure.bbox),
                    page: page.number,
                    items,
                    keeps: AssetKeeps {
                        transform: leaves[figure.leaves[0]].matrix != crate::ir::IDENTITY,
                        ..AssetKeeps::default()
                    },
                    dependencies: Vec::new(),
                    missing: Vec::new(),
                    bytes: bytes.len(),
                    sha256: hex(&Sha256::digest(&bytes)),
                },
                bytes,
            });
            continue;
        }
        let selected = figure
            .leaves
            .iter()
            .map(|&leaf| &leaves[leaf])
            .collect::<Vec<_>>();
        let (sub, keeps, dependencies, missing) = sub_page(page, &selected);
        let mut sub = sub;
        sub.title = titles.get(&figure.id).cloned().unwrap_or_default();
        // A little room for strokes and antialiasing at the edges.
        let region = Rect {
            x: figure.bbox.x - 1.0,
            y: figure.bbox.y - 1.0,
            width: figure.bbox.width + 2.0,
            height: figure.bbox.height + 2.0,
        };
        let mut bytes = Vec::new();
        crate::svg::write_page_region(
            &sub,
            &mut bytes,
            SvgOptions {
                include_metadata: false,
                precision: 3,
            },
            [region.x, region.y, region.width, region.height],
        )?;
        out.push(AssetFile {
            record: AssetRecord {
                id: figure.id.clone(),
                path: figure.path.clone(),
                kind: "svg".into(),
                media_type: "image/svg+xml".into(),
                width_pt: super::scene::round2(region.width),
                height_pt: super::scene::round2(region.height),
                region: round_rect(region),
                page: page.number,
                items,
                keeps,
                dependencies,
                missing,
                bytes: bytes.len(),
                sha256: hex(&Sha256::digest(&bytes)),
            },
            bytes,
        });
    }
    Ok(out)
}

/// A page holding only the selected elements, each inside copies of the
/// groups it is drawn in, with the definitions they use.
fn sub_page(page: &Page, selected: &[&Leaf<'_>]) -> (Page, AssetKeeps, Vec<String>, Vec<String>) {
    let mut sub = Page::new(page.number, page.width, page.height, &page.source_format);
    let mut keeps = AssetKeeps::default();
    let mut used_ids: HashMap<String, usize> = HashMap::new();
    let mut unique = |id: &str| {
        let count = used_ids.entry(id.to_owned()).or_default();
        *count += 1;
        if *count == 1 {
            id.to_owned()
        } else {
            format!("{id}-part-{count}")
        }
    };
    // Consecutive elements in the same groups share one copy of them.
    let mut index = 0;
    while index < selected.len() {
        let chain = &selected[index].ancestors;
        let mut end = index + 1;
        while end < selected.len() && same_chain(&selected[end].ancestors, chain) {
            end += 1;
        }
        let mut nodes = selected[index..end]
            .iter()
            .map(|leaf| leaf.node.clone())
            .collect::<Vec<_>>();
        for group in chain.iter().rev() {
            let Node::Group {
                id,
                transform,
                opacity,
                clip_id,
                meta,
                ..
            } = group
            else {
                continue;
            };
            nodes = vec![Node::Group {
                id: unique(id),
                nodes,
                transform: *transform,
                opacity: *opacity,
                clip_id: clip_id.clone(),
                meta: meta.clone(),
            }];
        }
        sub.nodes.extend(nodes);
        index = end;
    }
    for leaf in selected {
        keeps.transform |= leaf.matrix != crate::ir::IDENTITY;
        keeps.text |= matches!(leaf.node, Node::Text { .. });
    }
    // Definitions the copied drawing refers to, followed through clip
    // parents and through what masks and patterns draw.
    let clips = page
        .clips
        .iter()
        .map(|clip| (clip.id.as_str(), clip))
        .collect::<HashMap<_, _>>();
    let masks = page
        .masks
        .iter()
        .map(|mask| (mask.id.as_str(), mask))
        .collect::<HashMap<_, _>>();
    let patterns = page
        .patterns
        .iter()
        .map(|pattern| (pattern.id.as_str(), pattern))
        .collect::<HashMap<_, _>>();
    let mut wanted = References::default();
    collect(&sub.nodes, &mut wanted);
    let mut missing = BTreeSet::new();
    let mut done = HashSet::new();
    loop {
        let mut more = References::default();
        for id in &wanted.masks {
            if done.insert(format!("mask:{id}")) {
                match masks.get(id.as_str()) {
                    Some(mask) => {
                        sub.masks.push((*mask).clone());
                        collect(&mask.nodes, &mut more);
                    }
                    None => {
                        missing.insert(format!("mask {id}"));
                    }
                }
            }
        }
        for id in &wanted.patterns {
            if done.insert(format!("pattern:{id}")) {
                match patterns.get(id.as_str()) {
                    Some(pattern) => {
                        sub.patterns.push((*pattern).clone());
                        collect(&pattern.nodes, &mut more);
                    }
                    None => {
                        missing.insert(format!("pattern {id}"));
                    }
                }
            }
        }
        for id in &wanted.clips {
            let mut current = Some(id.clone());
            while let Some(clip_id) = current {
                if !done.insert(format!("clip:{clip_id}")) {
                    break;
                }
                match clips.get(clip_id.as_str()) {
                    Some(clip) => {
                        sub.clips.push((*clip).clone());
                        current = clip.parent_id.clone();
                    }
                    None => {
                        missing.insert(format!("clip {clip_id}"));
                        current = None;
                    }
                }
            }
        }
        keeps.gradient |= more.gradients || wanted.gradients;
        if more.is_empty() {
            break;
        }
        wanted = more;
    }
    // Keep the source's definition order.
    let order = |id: &str, list: &[&str]| list.iter().position(|item| *item == id);
    let clip_order = page.clips.iter().map(|c| c.id.as_str()).collect::<Vec<_>>();
    sub.clips
        .sort_by_key(|clip| order(&clip.id, &clip_order).unwrap_or(usize::MAX));
    let mask_order = page.masks.iter().map(|m| m.id.as_str()).collect::<Vec<_>>();
    sub.masks
        .sort_by_key(|mask| order(&mask.id, &mask_order).unwrap_or(usize::MAX));
    let pattern_order = page
        .patterns
        .iter()
        .map(|p| p.id.as_str())
        .collect::<Vec<_>>();
    sub.patterns
        .sort_by_key(|pattern| order(&pattern.id, &pattern_order).unwrap_or(usize::MAX));
    keeps.clip = !sub.clips.is_empty();
    keeps.mask = !sub.masks.is_empty();
    keeps.pattern = !sub.patterns.is_empty();
    let mut dependencies = sub
        .clips
        .iter()
        .map(|clip| format!("clip {}", clip.id))
        .chain(sub.masks.iter().map(|mask| format!("mask {}", mask.id)))
        .chain(
            sub.patterns
                .iter()
                .map(|pattern| format!("pattern {}", pattern.id)),
        )
        .collect::<Vec<_>>();
    dependencies.dedup();
    (sub, keeps, dependencies, missing.into_iter().collect())
}

fn same_chain(a: &[&Node], b: &[&Node]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| std::ptr::eq(*x, *y))
}

#[derive(Default)]
struct References {
    clips: BTreeSet<String>,
    masks: BTreeSet<String>,
    patterns: BTreeSet<String>,
    gradients: bool,
}

impl References {
    fn is_empty(&self) -> bool {
        self.clips.is_empty() && self.masks.is_empty() && self.patterns.is_empty()
    }
}

fn collect(nodes: &[Node], out: &mut References) {
    for node in nodes {
        if let Some(clip) = node_clip(node) {
            out.clips.insert(clip.to_owned());
        }
        let meta = node_meta(node);
        if !meta.mask_id.is_empty() {
            out.masks.insert(meta.mask_id.clone());
        }
        let mut paint = |paint: &Paint| match paint {
            Paint::PatternRef { id, .. } => {
                out.patterns.insert(id.clone());
            }
            Paint::LinearGradient(_) | Paint::RadialGradient(_) => out.gradients = true,
            _ => {}
        };
        match node {
            Node::Path { fill, stroke, .. } => {
                paint(fill);
                paint(&stroke.paint);
            }
            Node::Text { runs, stroke, .. } => {
                for run in runs {
                    paint(&run.fill);
                }
                paint(&stroke.paint);
            }
            Node::Group { nodes, .. } => collect(nodes, out),
            Node::Image { .. } => {}
        }
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
