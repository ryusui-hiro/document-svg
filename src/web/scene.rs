//! Reads one page of the page model into positioned elements and the scene
//! manifest.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::ir::{IDENTITY, Matrix, Node, Page, Paint, SourceMeta, TextAnchor, compose};

use super::types::{
    Certainty, ColorUse, FontUse, ItemKind, ItemRole, MissingItem, Rect, SceneImage, SceneItem,
    SceneManifest, SceneText,
};

/// One drawn element of the page with the groups it is drawn in.
pub(crate) struct Leaf<'a> {
    pub node: &'a Node,
    /// Enclosing groups, outermost first.
    pub ancestors: Vec<&'a Node>,
    /// The node's page-space transform.
    pub matrix: Matrix,
    pub bbox: Rect,
    pub certainty: Certainty,
    pub z: usize,
}

impl Leaf<'_> {
    pub fn id(&self) -> &str {
        node_id(self.node)
    }

    pub fn meta(&self) -> &SourceMeta {
        node_meta(self.node)
    }
}

pub(crate) fn node_id(node: &Node) -> &str {
    match node {
        Node::Path { id, .. }
        | Node::Text { id, .. }
        | Node::Image { id, .. }
        | Node::Group { id, .. } => id,
    }
}

pub(crate) fn node_meta(node: &Node) -> &SourceMeta {
    match node {
        Node::Path { meta, .. }
        | Node::Text { meta, .. }
        | Node::Image { meta, .. }
        | Node::Group { meta, .. } => meta,
    }
}

pub(crate) fn node_transform(node: &Node) -> Matrix {
    match node {
        Node::Path { transform, .. }
        | Node::Text { transform, .. }
        | Node::Image { transform, .. }
        | Node::Group { transform, .. } => *transform,
    }
}

pub(crate) fn node_clip(node: &Node) -> Option<&str> {
    match node {
        Node::Path { clip_id, .. }
        | Node::Text { clip_id, .. }
        | Node::Image { clip_id, .. }
        | Node::Group { clip_id, .. } => clip_id.as_deref(),
    }
}

/// The page's drawn elements in paint order, groups opened, each with its
/// box after every transform and clip.
pub(crate) fn leaves(page: &Page) -> Vec<Leaf<'_>> {
    let clips = page
        .clips
        .iter()
        .map(|clip| (clip.id.as_str(), clip))
        .collect::<HashMap<_, _>>();
    let mut out = Vec::new();
    let mut z = 0usize;
    walk(&page.nodes, &[], IDENTITY, None, &clips, &mut out, &mut z);
    out
}

fn walk<'a>(
    nodes: &'a [Node],
    ancestors: &[&'a Node],
    parent: Matrix,
    parent_clip: Option<Rect>,
    clips: &HashMap<&str, &crate::ir::ClipPath>,
    out: &mut Vec<Leaf<'a>>,
    z: &mut usize,
) {
    for node in nodes {
        let matrix = compose(parent, node_transform(node));
        let clip = node_clip(node)
            .and_then(|id| clip_box(id, parent, clips))
            .map(|clip| match parent_clip {
                Some(outer) => outer.intersection(&clip).unwrap_or_default(),
                None => clip,
            })
            .or(parent_clip);
        if let Node::Group { nodes, .. } = node {
            let mut chain = ancestors.to_vec();
            chain.push(node);
            walk(nodes, &chain, matrix, clip, clips, out, z);
            continue;
        }
        let (local, certainty) = local_box(node);
        let mut bbox = transform_rect(matrix, local);
        if let Some(clip) = clip {
            bbox = bbox.intersection(&clip).unwrap_or(Rect {
                x: bbox.x,
                y: bbox.y,
                width: 0.0,
                height: 0.0,
            });
        }
        out.push(Leaf {
            node,
            ancestors: ancestors.to_vec(),
            matrix,
            bbox,
            certainty,
            z: *z,
        });
        *z += 1;
    }
}

/// The box a clip path (and the clips it sits in) allows, in page space.
fn clip_box(id: &str, parent: Matrix, clips: &HashMap<&str, &crate::ir::ClipPath>) -> Option<Rect> {
    let mut current = clips.get(id).copied();
    let mut result: Option<Rect> = None;
    let mut seen = HashSet::new();
    while let Some(clip) = current {
        if !seen.insert(clip.id.as_str()) {
            break;
        }
        let mut area = path_box(&clip.d)
            .map(|(rect, _)| transform_rect(compose(parent, clip.transform), rect));
        for member in &clip.additional_paths {
            if let Some((rect, _)) = path_box(&member.d) {
                let rect = transform_rect(compose(parent, member.transform), rect);
                area = Some(area.map_or(rect, |area| area.union(&rect)));
            }
        }
        if let Some(area) = area {
            result = Some(match result {
                Some(inner) => inner.intersection(&area).unwrap_or_default(),
                None => area,
            });
        }
        current = clip
            .parent_id
            .as_deref()
            .and_then(|parent_id| clips.get(parent_id).copied());
    }
    result
}

/// The node's box in its own coordinates.
fn local_box(node: &Node) -> (Rect, Certainty) {
    match node {
        Node::Path { d, stroke, .. } => {
            let (rect, certainty) = path_box(d).unwrap_or_default();
            let half = if matches!(stroke.paint, Paint::None) {
                0.0
            } else {
                stroke.width.max(0.0) / 2.0
            };
            (
                Rect {
                    x: rect.x - half,
                    y: rect.y - half,
                    width: rect.width + half * 2.0,
                    height: rect.height + half * 2.0,
                },
                certainty,
            )
        }
        Node::Image {
            x,
            y,
            width,
            height,
            ..
        } => (
            Rect {
                x: *x,
                y: *y,
                width: *width,
                height: *height,
            },
            Certainty::Exact,
        ),
        Node::Text {
            x, y, runs, anchor, ..
        } => {
            let size = runs
                .iter()
                .map(|run| run.font_size)
                .fold(0.0_f64, f64::max)
                .max(1.0);
            let width = runs
                .iter()
                .map(|run| {
                    run.target_advance
                        .unwrap_or_else(|| estimate_width(&run.text, run.font_size))
                })
                .sum::<f64>();
            let left = match anchor {
                TextAnchor::Start => *x,
                TextAnchor::Middle => x - width / 2.0,
                TextAnchor::End => x - width,
            };
            (
                Rect {
                    x: left,
                    y: y - size * 0.8,
                    width,
                    height: size,
                },
                Certainty::Estimated,
            )
        }
        Node::Group { .. } => (Rect::default(), Certainty::Exact),
    }
}

/// A text's width in a typical sans-serif face: half an em for most
/// characters, a full em for East Asian ones.
pub(crate) fn estimate_width(text: &str, size: f64) -> f64 {
    text.chars().map(|c| char_width(c) * size).sum()
}

pub(crate) fn char_width(c: char) -> f64 {
    if is_wide(c) {
        1.0
    } else if c == ' ' || "il.,:;'!|ftrj".contains(c) {
        0.3
    } else if c.is_ascii_uppercase() || "mwMW@%".contains(c) {
        0.68
    } else {
        0.53
    }
}

pub(crate) fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x20000..=0x3FFFD)
}

/// A path's box from its points and control points, which may be a little
/// larger than the curve itself.
pub(crate) fn path_box(d: &str) -> Option<(Rect, Certainty)> {
    let mut min = (f64::INFINITY, f64::INFINITY);
    let mut max = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut curved = false;
    let mut add = |x: f64, y: f64| {
        if x.is_finite() && y.is_finite() {
            min = (min.0.min(x), min.1.min(y));
            max = (max.0.max(x), max.1.max(y));
        }
    };
    for segment in svgtypes::SimplifyingPathParser::from(d) {
        match segment.ok()? {
            svgtypes::SimplePathSegment::MoveTo { x, y }
            | svgtypes::SimplePathSegment::LineTo { x, y } => add(x, y),
            svgtypes::SimplePathSegment::CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                curved = true;
                add(x1, y1);
                add(x2, y2);
                add(x, y);
            }
            svgtypes::SimplePathSegment::Quadratic { x1, y1, x, y } => {
                curved = true;
                add(x1, y1);
                add(x, y);
            }
            svgtypes::SimplePathSegment::ClosePath => {}
        }
    }
    (min.0 <= max.0).then_some((
        Rect {
            x: min.0,
            y: min.1,
            width: max.0 - min.0,
            height: max.1 - min.1,
        },
        if curved {
            Certainty::Approximate
        } else {
            Certainty::Exact
        },
    ))
}

pub(crate) fn transform_rect(matrix: Matrix, rect: Rect) -> Rect {
    let corners = [
        crate::ir::transform_point(matrix, rect.x, rect.y),
        crate::ir::transform_point(matrix, rect.right(), rect.y),
        crate::ir::transform_point(matrix, rect.x, rect.bottom()),
        crate::ir::transform_point(matrix, rect.right(), rect.bottom()),
    ];
    let left = corners.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let right = corners
        .iter()
        .map(|p| p.0)
        .fold(f64::NEG_INFINITY, f64::max);
    let top = corners.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let bottom = corners
        .iter()
        .map(|p| p.1)
        .fold(f64::NEG_INFINITY, f64::max);
    Rect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    }
}

/// How much a matrix scales lengths, on average over both axes.
pub(crate) fn matrix_scale(matrix: Matrix) -> f64 {
    let [a, b, c, d, _, _] = matrix;
    ((a * a + b * b).sqrt() + (c * c + d * d).sqrt()) / 2.0
}

pub(crate) fn solid_color(paint: &Paint) -> Option<String> {
    match paint {
        Paint::Solid { color, opacity } if *opacity > 0.0 => Some(normalize_color(color)),
        _ => None,
    }
}

/// `#RRGGBB` in upper case for a hex colour; other spellings as written.
pub(crate) fn normalize_color(color: &str) -> String {
    let trimmed = color.trim();
    if let Some(hex) = trimmed.strip_prefix('#')
        && hex.chars().all(|c| c.is_ascii_hexdigit())
    {
        if hex.len() == 3 {
            return format!(
                "#{}",
                hex.chars()
                    .flat_map(|c| [c, c])
                    .collect::<String>()
                    .to_ascii_uppercase()
            );
        }
        return format!("#{}", hex.to_ascii_uppercase());
    }
    trimmed.to_owned()
}

/// The dominant style of a text node: the style of the run with the most
/// characters, its size scaled by the node's transform.
pub(crate) struct TextInfo {
    pub text: String,
    pub family: String,
    pub size: f64,
    pub bold: bool,
    pub italic: bool,
    pub color: Option<String>,
}

pub(crate) fn text_info(leaf: &Leaf<'_>) -> Option<TextInfo> {
    let Node::Text { runs, .. } = leaf.node else {
        return None;
    };
    let text = runs.iter().map(|run| run.text.as_str()).collect::<String>();
    let main = runs
        .iter()
        .filter(|run| !run.text.trim().is_empty())
        .max_by(|a, b| {
            a.text
                .chars()
                .count()
                .cmp(&b.text.chars().count())
                .then(b.font_size.total_cmp(&a.font_size))
        })
        .or(runs.first())?;
    let size = runs
        .iter()
        .filter(|run| !run.text.trim().is_empty())
        .map(|run| run.font_size)
        .fold(main.font_size, f64::max)
        * matrix_scale(leaf.matrix);
    Some(TextInfo {
        text,
        family: first_family(&main.font_family),
        size: round2(size),
        bold: main.bold,
        italic: main.italic,
        color: solid_color(&main.fill),
    })
}

/// The first family of a CSS font list, without quotes.
/// The first family of a CSS font list, without quotes or a trailing style
/// word such as Bold or Italic, which PDF font names carry.
pub(crate) fn first_family(list: &str) -> String {
    let family = list
        .split(',')
        .next()
        .unwrap_or_default()
        .trim()
        .trim_matches(|c| c == '\'' || c == '"');
    let mut words = family.split_whitespace().collect::<Vec<_>>();
    while words.len() > 1
        && words.last().is_some_and(|word| {
            [
                "bold",
                "italic",
                "oblique",
                "regular",
                "medium",
                "light",
                "semibold",
                "black",
                "bolditalic",
                "boldoblique",
            ]
            .contains(&word.to_ascii_lowercase().as_str())
        })
    {
        words.pop();
    }
    words.join(" ")
}

pub(crate) fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

pub(crate) fn round_rect(rect: Rect) -> Rect {
    Rect {
        x: round2(rect.x),
        y: round2(rect.y),
        width: round2(rect.width),
        height: round2(rect.height),
    }
}

/// The media type and whether the picture's bytes are in the source.
pub(crate) fn image_source(href: &str) -> (String, bool) {
    if let Some(rest) = href.strip_prefix("data:") {
        let media = rest
            .split([';', ','])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        return (media, true);
    }
    let lower = href.to_ascii_lowercase();
    let media = if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else {
        ""
    };
    (media.into(), false)
}

/// The manifest of the page, with roles and uses filled in by the caller.
pub(crate) fn manifest(page: &Page, leaves: &[Leaf<'_>]) -> SceneManifest {
    let mut items = Vec::new();
    let mut missing = Vec::new();
    let clip_ids = page
        .clips
        .iter()
        .map(|clip| clip.id.as_str())
        .collect::<HashSet<_>>();
    let mask_ids = page
        .masks
        .iter()
        .map(|mask| mask.id.as_str())
        .collect::<HashSet<_>>();
    let pattern_ids = page
        .patterns
        .iter()
        .map(|pattern| pattern.id.as_str())
        .collect::<HashSet<_>>();
    let mut groups_seen = HashSet::new();
    let mut colors: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
    let mut note_color = |color: String, role: &str| {
        let entry = colors.entry(color).or_default();
        entry.0 += 1;
        if !entry.1.iter().any(|existing| existing == role) {
            entry.1.push(role.to_owned());
        }
    };
    let mut fonts: BTreeMap<String, (Vec<f64>, usize)> = BTreeMap::new();
    for leaf in leaves {
        // A group is listed once, before its first member.
        let mut parent_group = None;
        for (depth, group) in leaf.ancestors.iter().enumerate() {
            let id = node_id(group);
            if groups_seen.insert(id.to_owned()) {
                let meta = node_meta(group);
                let matrix = leaf.ancestors[..=depth]
                    .iter()
                    .fold(IDENTITY, |acc, node| compose(acc, node_transform(node)));
                items.push(SceneItem {
                    id: id.to_owned(),
                    kind: ItemKind::Group,
                    z: leaf.z,
                    bbox: Rect::default(),
                    bbox_certainty: Certainty::Exact,
                    source_id: meta.source_id.clone(),
                    semantic_role: meta.semantic_role.clone(),
                    group: parent_group.clone(),
                    transform: (matrix != IDENTITY).then_some(round_matrix(matrix)),
                    clip: node_clip(group).map(str::to_owned),
                    mask: (!meta.mask_id.is_empty()).then(|| meta.mask_id.clone()),
                    text: None,
                    fill: None,
                    stroke: None,
                    image: None,
                    role: ItemRole::Container,
                    used_by: None,
                });
            }
            parent_group = Some(id.to_owned());
        }
        let meta = leaf.meta();
        let clip = node_clip(leaf.node).map(str::to_owned);
        for clip_id in leaf
            .ancestors
            .iter()
            .filter_map(|group| node_clip(group))
            .chain(clip.as_deref())
        {
            if !clip_ids.contains(clip_id) {
                missing.push(MissingItem {
                    kind: "clip".into(),
                    reference: clip_id.to_owned(),
                    item: Some(leaf.id().to_owned()),
                    message: format!(
                        "{} is clipped by {clip_id}, which the page does not define",
                        leaf.id()
                    ),
                });
            }
        }
        if !meta.mask_id.is_empty() && !mask_ids.contains(meta.mask_id.as_str()) {
            missing.push(MissingItem {
                kind: "mask".into(),
                reference: meta.mask_id.clone(),
                item: Some(leaf.id().to_owned()),
                message: format!(
                    "{} is masked by {}, which the page does not define",
                    leaf.id(),
                    meta.mask_id
                ),
            });
        }
        let mut item = SceneItem {
            id: leaf.id().to_owned(),
            kind: ItemKind::Shape,
            z: leaf.z,
            bbox: round_rect(leaf.bbox),
            bbox_certainty: leaf.certainty,
            source_id: meta.source_id.clone(),
            semantic_role: meta.semantic_role.clone(),
            group: parent_group,
            transform: (leaf.matrix != IDENTITY).then_some(round_matrix(leaf.matrix)),
            clip,
            mask: (!meta.mask_id.is_empty()).then(|| meta.mask_id.clone()),
            text: None,
            fill: None,
            stroke: None,
            image: None,
            role: ItemRole::Body,
            used_by: None,
        };
        match leaf.node {
            Node::Text { .. } => {
                item.kind = ItemKind::Text;
                if let Some(info) = text_info(leaf) {
                    if let Some(color) = &info.color {
                        note_color(color.clone(), "text");
                    }
                    let font = fonts.entry(info.family.clone()).or_default();
                    if !font.0.contains(&info.size) {
                        font.0.push(info.size);
                    }
                    font.1 += info.text.chars().filter(|c| !c.is_whitespace()).count();
                    item.text = Some(SceneText {
                        text: info.text,
                        font_family: info.family,
                        font_size: info.size,
                        bold: info.bold,
                        italic: info.italic,
                        color: info.color,
                        heading_level: None,
                    });
                }
            }
            Node::Path { fill, stroke, .. } => {
                item.fill = paint_color(fill, &pattern_ids, leaf.id(), &mut missing);
                if let Some(color) = &item.fill {
                    note_color(color.clone(), "fill");
                }
                if let Paint::LinearGradient(gradient) = fill {
                    for stop in &gradient.stops {
                        note_color(normalize_color(&stop.color), "gradient");
                    }
                } else if let Paint::RadialGradient(gradient) = fill {
                    for stop in &gradient.stops {
                        note_color(normalize_color(&stop.color), "gradient");
                    }
                }
                if stroke.width > 0.0 {
                    item.stroke = paint_color(&stroke.paint, &pattern_ids, leaf.id(), &mut missing);
                    if let Some(color) = &item.stroke {
                        note_color(color.clone(), "stroke");
                    }
                }
            }
            Node::Image { href, .. } => {
                item.kind = ItemKind::Image;
                let (media_type, embedded) = image_source(href);
                if !embedded {
                    item.bbox_certainty = Certainty::Missing;
                    missing.push(MissingItem {
                        kind: "image".into(),
                        reference: href.clone(),
                        item: Some(leaf.id().to_owned()),
                        message: format!(
                            "picture {} refers to {href}, which was not fetched",
                            leaf.id()
                        ),
                    });
                }
                let (pixel_width, pixel_height) = pixel_size(href).unzip();
                item.image = Some(SceneImage {
                    media_type,
                    embedded,
                    alt: meta.alt_text.clone(),
                    pixel_width,
                    pixel_height,
                });
            }
            Node::Group { .. } => {}
        }
        items.push(item);
    }
    // A group's box is the union of its members'.
    let boxes = items
        .iter()
        .filter(|item| item.kind != ItemKind::Group)
        .filter_map(|item| item.group.clone().map(|group| (group, item.bbox)))
        .collect::<Vec<_>>();
    let parents = items
        .iter()
        .filter(|item| item.kind == ItemKind::Group)
        .map(|item| (item.id.clone(), item.group.clone()))
        .collect::<HashMap<_, _>>();
    let mut group_boxes: HashMap<String, Rect> = HashMap::new();
    for (group, rect) in boxes {
        let mut current = Some(group);
        let mut guard = 0;
        while let Some(id) = current {
            group_boxes
                .entry(id.clone())
                .and_modify(|existing| *existing = existing.union(&rect))
                .or_insert(rect);
            current = parents.get(&id).cloned().flatten();
            guard += 1;
            if guard > 256 {
                break;
            }
        }
    }
    for item in &mut items {
        if item.kind == ItemKind::Group
            && let Some(rect) = group_boxes.get(&item.id)
        {
            item.bbox = round_rect(*rect);
        }
    }
    for warning in &page.warnings {
        let lower = warning.to_ascii_lowercase();
        if lower.contains("not fetched")
            || lower.contains("is missing")
            || lower.contains("placeholder")
            || lower.contains("was not drawn")
            || lower.contains("omitted")
        {
            missing.push(MissingItem {
                kind: "reader".into(),
                reference: String::new(),
                item: None,
                message: warning.clone(),
            });
        }
    }
    let mut colors = colors
        .into_iter()
        .map(|(color, (uses, roles))| ColorUse { color, uses, roles })
        .collect::<Vec<_>>();
    colors.sort_by(|a, b| b.uses.cmp(&a.uses).then(a.color.cmp(&b.color)));
    let mut fonts = fonts
        .into_iter()
        .map(|(family, (mut sizes, characters))| {
            sizes.sort_by(f64::total_cmp);
            FontUse {
                family,
                sizes,
                characters,
            }
        })
        .collect::<Vec<_>>();
    fonts.sort_by(|a, b| {
        b.characters
            .cmp(&a.characters)
            .then(a.family.cmp(&b.family))
    });
    SceneManifest {
        page: page.number,
        width: page.width,
        height: page.height,
        source_format: page.source_format.clone(),
        title: page.title.clone(),
        background: None,
        items,
        links: Vec::new(),
        colors,
        fonts,
        missing,
        warnings: page.warnings.clone(),
    }
}

fn paint_color(
    paint: &Paint,
    patterns: &HashSet<&str>,
    id: &str,
    missing: &mut Vec<MissingItem>,
) -> Option<String> {
    match paint {
        Paint::PatternRef { id: pattern, .. } => {
            if !patterns.contains(pattern.as_str()) {
                missing.push(MissingItem {
                    kind: "pattern".into(),
                    reference: pattern.clone(),
                    item: Some(id.to_owned()),
                    message: format!(
                        "{id} is filled with {pattern}, which the page does not define"
                    ),
                });
            }
            None
        }
        _ => solid_color(paint),
    }
}

fn round_matrix(matrix: Matrix) -> [f64; 6] {
    matrix.map(|value| (value * 10_000.0).round() / 10_000.0)
}

/// The pixel size of an embedded raster picture.
pub(crate) fn pixel_size(href: &str) -> Option<(u32, u32)> {
    let bytes = decode_data_uri(href)?.1;
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

/// The media type and bytes of a `data:` URI.
pub(crate) fn decode_data_uri(href: &str) -> Option<(String, Vec<u8>)> {
    use base64::Engine;
    let rest = href.strip_prefix("data:")?;
    let (header, data) = rest.split_once(',')?;
    let media = header
        .split(';')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if header.ends_with(";base64") {
        let cleaned = data
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>();
        base64::engine::general_purpose::STANDARD
            .decode(cleaned)
            .ok()
            .map(|bytes| (media, bytes))
    } else {
        Some((media, percent_decode(data)))
    }
}

fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    let hex = |byte: u8| (byte as char).to_digit(16);
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2]))
        {
            out.push((high * 16 + low) as u8);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    out
}
