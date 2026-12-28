//! DXF document conversion to Page IR.

pub(crate) mod binary;
pub mod geometry;
pub(crate) mod polyline;
pub mod reader;
pub mod types;
pub mod writer;

use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::io::BufRead;

use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::Result;
use crate::ir::{
    IDENTITY, LineCap, LineJoin, Node, Page, Paint, SourceMeta, Stroke, TextAnchor, TextRun,
};

use self::geometry::{BBox, arc_to_svg_path, circle_path, deg_to_rad, fmt_coord};
use self::types::{DxfDocument, Entity, HatchBoundary, Layer};

const MAX_BLOCK_RECURSION: usize = 16;
/// Entities drawn from block definitions, counted over every INSERT. Nested
/// blocks multiply: ten inserts per level over eight levels is 10^8 entities
/// from a file of a few kilobytes, so expansion stops at this budget.
const MAX_BLOCK_EXPANSIONS: usize = 1_000_000;
const TARGET_PAGE_LONG_EDGE: f64 = 1200.0;
const MIN_PAGE_DIMENSION: f64 = 400.0;

pub(crate) fn convert<R: BufRead>(
    reader: R,
    _options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let mut warnings = Vec::new();
    let doc = reader::parse_with_warnings(reader, &mut warnings)?;

    let page = render_dxf_to_page(&doc, &mut warnings)?;
    sink.consume(page)?;

    Ok(warnings)
}

/// Renders a parsed DXF document into an IR [`Page`].
pub fn render_dxf_to_page(doc: &DxfDocument, warnings: &mut Vec<String>) -> Result<Page> {
    // 1. Compute overall bounding box of visible entities
    let mut bbox = BBox::new();
    let mut visited_blocks = HashSet::new();
    let mut bbox_budget = MAX_BLOCK_EXPANSIONS;

    for entity in &doc.entities {
        if is_layer_visible(doc, entity.layer()) {
            accumulate_entity_bbox(
                entity,
                doc,
                &mut bbox,
                &mut visited_blocks,
                0,
                &mut bbox_budget,
            );
        }
    }

    if !bbox.is_valid() {
        // Fallback bounding box if document has no visible geometry
        bbox.min_x = 0.0;
        bbox.min_y = 0.0;
        bbox.max_x = 800.0;
        bbox.max_y = 600.0;
        warnings.push(
            "DXF document contains no valid 2D visible bounds; using default viewport".into(),
        );
    }

    let raw_w = bbox.width().max(1.0);
    let raw_h = bbox.height().max(1.0);

    // Add 5% margin around content
    let margin = (raw_w.max(raw_h) * 0.05).max(10.0);
    let content_w = raw_w + 2.0 * margin;
    let content_h = raw_h + 2.0 * margin;

    // Normalize to target page dimension (preserving aspect ratio)
    let scale = (TARGET_PAGE_LONG_EDGE / content_w.max(content_h)).clamp(0.001, 10.0);
    let page_w = (content_w * scale).max(MIN_PAGE_DIMENSION);
    let page_h = (content_h * scale).max(MIN_PAGE_DIMENSION);

    let mut page = Page::new(1, page_w, page_h, "dxf");
    page.title = "CAD Drawing".into();
    // The same mapping as `map_pt` below, as a matrix: model x to the right,
    // model y up, onto page points with y down.
    page.source_space = Some(crate::ir::SourceSpace {
        name: "dxf-model-space".into(),
        unit: "drawing-unit".into(),
        to_page: [
            scale,
            0.0,
            0.0,
            -scale,
            (margin - bbox.min_x) * scale,
            (bbox.max_y + margin) * scale,
        ],
        visible_box: Some([
            bbox.min_x - margin,
            bbox.max_y + margin - page_h / scale,
            bbox.min_x - margin + page_w / scale,
            bbox.max_y + margin,
        ]),
        rotation: 0,
    });

    // Coordinate mapping helper:
    // Transforms CAD (x, y) [Y up] to Page (X, Y) [Y down]
    let map_pt = |x: f64, y: f64| -> (f64, f64) {
        let sx = (x - bbox.min_x + margin) * scale;
        let sy = (bbox.max_y - y + margin) * scale;
        (sx, sy)
    };

    // 2. Group entities by layer
    let mut layer_entities: HashMap<String, Vec<&Entity>> = HashMap::new();
    for entity in &doc.entities {
        if is_layer_visible(doc, entity.layer()) {
            layer_entities
                .entry(entity.layer().to_string())
                .or_default()
                .push(entity);
        }
    }

    // Sort layers for deterministic output ordering
    let mut layer_names: Vec<String> = layer_entities.keys().cloned().collect();
    layer_names.sort();

    let mut render_budget = MAX_BLOCK_EXPANSIONS;
    for layer_name in layer_names {
        let entities = &layer_entities[&layer_name];
        let layer_info = doc.find_layer(&layer_name).cloned().unwrap_or_default();
        let mut layer_nodes = Vec::new();

        for entity in entities {
            render_entity(
                entity,
                doc,
                &layer_info,
                &map_pt,
                scale,
                &mut layer_nodes,
                &mut HashSet::new(),
                0,
                &mut render_budget,
                warnings,
            );
        }

        if !layer_nodes.is_empty() {
            let meta = SourceMeta {
                semantic_role: format!("cad:layer:{layer_name}"),
                ..Default::default()
            };
            let group = Node::Group {
                id: format!("layer-{}", sanitize_id(&layer_name)),
                nodes: layer_nodes,
                transform: IDENTITY,
                opacity: 1.0,
                clip_id: None,
                meta,
            };
            page.nodes.push(group);
        }
    }
    if bbox_budget == 0 || render_budget == 0 {
        warnings.push(format!(
            "DXF block references expand to more than {MAX_BLOCK_EXPANSIONS} entities; later block contents are omitted"
        ));
    }

    Ok(page)
}

fn is_layer_visible(doc: &DxfDocument, layer_name: &str) -> bool {
    if let Some(layer) = doc.find_layer(layer_name) {
        !layer.is_off && !layer.is_frozen
    } else {
        true
    }
}

fn sanitize_id(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn accumulate_entity_bbox(
    entity: &Entity,
    doc: &DxfDocument,
    bbox: &mut BBox,
    visited_blocks: &mut HashSet<String>,
    depth: usize,
    budget: &mut usize,
) {
    match entity {
        Entity::Line { start, end, .. } => {
            bbox.update(start.0, start.1);
            bbox.update(end.0, end.1);
        }
        Entity::Point { pt, .. } => {
            bbox.update(pt.0, pt.1);
        }
        Entity::Circle { center, radius, .. } => {
            bbox.update(center.0 - radius, center.1 - radius);
            bbox.update(center.0 + radius, center.1 + radius);
        }
        Entity::Arc {
            center,
            radius,
            start_deg,
            end_deg,
            ..
        } => {
            // Include start and end points
            let s_rad = deg_to_rad(*start_deg);
            let e_rad = deg_to_rad(*end_deg);
            bbox.update(
                center.0 + radius * s_rad.cos(),
                center.1 + radius * s_rad.sin(),
            );
            bbox.update(
                center.0 + radius * e_rad.cos(),
                center.1 + radius * e_rad.sin(),
            );

            // Check quadrant extremes (0, 90, 180, 270 deg)
            // `rem_euclid` rather than adding 360 in a loop: at 1e308
            // degrees an addition no longer changes the value.
            let mut sweep = end_deg - start_deg;
            if sweep <= 0.0 {
                sweep = sweep.rem_euclid(360.0);
                if sweep <= 0.0 {
                    sweep = 360.0;
                }
            }
            for quad in [0.0, 90.0, 180.0, 270.0] {
                let d = (quad - start_deg).rem_euclid(360.0);
                if d <= sweep {
                    let q_rad = deg_to_rad(quad);
                    bbox.update(
                        center.0 + radius * q_rad.cos(),
                        center.1 + radius * q_rad.sin(),
                    );
                }
            }
        }
        Entity::Ellipse {
            center, major_axis, ..
        } => {
            let r = (major_axis.0 * major_axis.0 + major_axis.1 * major_axis.1).sqrt();
            bbox.update(center.0 - r, center.1 - r);
            bbox.update(center.0 + r, center.1 + r);
        }
        Entity::LwPolyline {
            vertices,
            is_closed,
            ..
        } => {
            for v in vertices {
                bbox.update(v.x, v.y);
            }
            // A bulged segment reaches beyond its two vertices. Measure the
            // same segments `render_entity` draws: each consecutive pair,
            // plus last-to-first only when the polyline is closed.
            if vertices.len() >= 2 {
                for pair in vertices.windows(2) {
                    geometry::update_bbox_with_bulge_segment(
                        bbox,
                        pair[0].x,
                        pair[0].y,
                        pair[1].x,
                        pair[1].y,
                        pair[0].bulge,
                    );
                }
                if *is_closed {
                    let last = &vertices[vertices.len() - 1];
                    let first = &vertices[0];
                    geometry::update_bbox_with_bulge_segment(
                        bbox, last.x, last.y, first.x, first.y, last.bulge,
                    );
                }
            }
        }
        Entity::Spline { control_points, .. } => {
            for pt in control_points {
                bbox.update(pt.0, pt.1);
            }
        }
        Entity::Solid { points, .. } => {
            for pt in points {
                bbox.update(pt.0, pt.1);
            }
        }
        Entity::MText {
            text,
            insert,
            height,
            rotation_deg,
            ..
        } if text.contains("\\S") || text.contains("\\s") => {
            // These labels are longer in the inline preview than in the source
            // layout. Include their approximate width rather than clipping the
            // restored values to the usual two-character MTEXT bounds.
            let (preview, stacks) = decode_dxf_text(text);
            if !stacks.inline && !stacks.malformed {
                bbox.update(insert.0, insert.1);
                bbox.update(insert.0 + height * 2.0, insert.1 + height);
                return;
            }
            let height = height.max(0.0);
            let advance = preview
                .split('\n')
                .map(|line| crate::svg::estimate_text_width(line, height))
                .fold(0.0, f64::max)
                * 1.15;
            let (sin, cos) = deg_to_rad(*rotation_deg).sin_cos();
            for x in [0.0, advance.max(2.0 * height)] {
                for y in [-height, height] {
                    bbox.update(insert.0 + x * cos - y * sin, insert.1 + x * sin + y * cos);
                }
            }
        }
        Entity::Text { insert, height, .. } | Entity::MText { insert, height, .. } => {
            bbox.update(insert.0, insert.1);
            bbox.update(insert.0 + height * 2.0, insert.1 + height);
        }
        Entity::Insert {
            block_name,
            insert,
            scale,
            rotation_deg,
            grid,
            ..
        } => {
            if depth < MAX_BLOCK_RECURSION
                && !visited_blocks.contains(block_name)
                && let Some(block) = doc.blocks.get(block_name)
            {
                visited_blocks.insert(block_name.clone());
                let mut block_bbox = BBox::new();
                for b_ent in &block.entities {
                    if !spend(budget) {
                        break;
                    }
                    accumulate_entity_bbox(
                        b_ent,
                        doc,
                        &mut block_bbox,
                        visited_blocks,
                        depth + 1,
                        budget,
                    );
                }
                visited_blocks.remove(block_name);

                if block_bbox.is_valid() {
                    let rad = deg_to_rad(*rotation_deg);
                    let cos = rad.cos();
                    let sin = rad.sin();
                    for corner in [
                        (
                            block_bbox.min_x - block.base_point.0,
                            block_bbox.min_y - block.base_point.1,
                        ),
                        (
                            block_bbox.max_x - block.base_point.0,
                            block_bbox.min_y - block.base_point.1,
                        ),
                        (
                            block_bbox.max_x - block.base_point.0,
                            block_bbox.max_y - block.base_point.1,
                        ),
                        (
                            block_bbox.min_x - block.base_point.0,
                            block_bbox.max_y - block.base_point.1,
                        ),
                    ] {
                        let sx = corner.0 * scale.0;
                        let sy = corner.1 * scale.1;
                        let rx = sx * cos - sy * sin + insert.0;
                        let ry = sx * sin + sy * cos + insert.1;
                        // The four grid extremes bound all instances in constant time.
                        for column in [0, grid.column_count() - 1] {
                            for row in [0, grid.row_count() - 1] {
                                let (dx, dy) = grid.offset(column, row, cos, sin);
                                bbox.update(rx + dx, ry + dy);
                            }
                        }
                    }
                }
            }
        }
        Entity::Hatch { .. } => {}
        Entity::Dimension {
            insert, block_name, ..
        } => {
            bbox.update(insert.0, insert.1);
            if let Some(name) = block_name
                && depth < MAX_BLOCK_RECURSION
                && !visited_blocks.contains(name)
                && let Some(block) = doc.find_block(name)
            {
                visited_blocks.insert(name.clone());
                for b_ent in &block.entities {
                    if !spend(budget) {
                        break;
                    }
                    accumulate_entity_bbox(b_ent, doc, bbox, visited_blocks, depth + 1, budget);
                }
                visited_blocks.remove(name);
            }
        }
        Entity::Leader { vertices, .. } => {
            for pt in vertices {
                bbox.update(pt.0, pt.1);
            }
        }
    }
}

/// Take one entity from the block expansion budget; false once it is spent.
fn spend(budget: &mut usize) -> bool {
    if *budget == 0 {
        return false;
    }
    *budget -= 1;
    true
}

fn resolve_color(ent_color: &Option<String>, layer: &Layer) -> String {
    ent_color
        .as_ref()
        .cloned()
        .unwrap_or_else(|| layer.color_hex.clone())
}

fn resolve_stroke_width(ent_lw: &Option<f64>, layer: &Layer, scale: f64) -> f64 {
    let raw_mm = ent_lw.or(layer.line_weight).unwrap_or(0.25); // default 0.25 mm
    // Convert mm to points (1 mm = 72 / 25.4 pt ~ 2.8346 pt)
    let pt = raw_mm * 72.0 / 25.4;
    // Stroke width scaled to display units, clamped to stay legible
    (pt * scale).clamp(0.75, 8.0)
}

fn resolve_dash_array(
    ent_lt: &Option<String>,
    layer: &Layer,
    doc: &DxfDocument,
    scale: f64,
) -> Vec<f64> {
    let lt_name = ent_lt
        .as_ref()
        .unwrap_or(&layer.linetype)
        .to_ascii_uppercase();

    if lt_name == "CONTINUOUS" || lt_name.is_empty() {
        return Vec::new();
    }

    if let Some(ltype) = doc.linetypes.get(&lt_name)
        && !ltype.pattern.is_empty()
    {
        let mut dashes = Vec::new();
        for seg in &ltype.pattern {
            let len = (seg.abs() * scale).max(1.0);
            dashes.push(len);
        }
        return dashes;
    }

    // Built-in standard fallbacks for common CAD linetypes
    if lt_name.contains("DASH") || lt_name.contains("HIDDEN") {
        vec![6.0, 3.0]
    } else if lt_name.contains("DOT") {
        vec![1.5, 3.0]
    } else if lt_name.contains("CENTER") {
        vec![12.0, 3.0, 3.0, 3.0]
    } else if lt_name.contains("PHANTOM") {
        vec![12.0, 3.0, 3.0, 3.0, 3.0, 3.0]
    } else {
        Vec::new()
    }
}

/// Maps a `TEXT` entity's DXF horizontal (`72`) and vertical (`73`)
/// justification onto an SVG text anchor and a baseline offset (in page
/// units, Y down) from the entity's alignment point.
///
/// Horizontal: Left -> start; Center, Middle, Aligned and Fit -> middle;
/// Right -> end. Vertical: Baseline sits on the point; Bottom puts the
/// descender bottom there; Middle centres the cap height on it; Top hangs
/// the cap height below it. The 0.7 cap-height and 0.2 descent ratios are
/// the usual sans-serif proportions, since no CAD font metrics are known.
fn text_alignment(h_align: u8, v_align: u8, font_size: f64) -> (TextAnchor, f64) {
    let anchor = match h_align {
        1 | 3 | 4 | 5 => TextAnchor::Middle,
        2 => TextAnchor::End,
        _ => TextAnchor::Start,
    };
    let baseline_dy = match v_align {
        1 => -0.2 * font_size,
        2 => 0.35 * font_size,
        3 => 0.7 * font_size,
        _ => 0.0,
    };
    (anchor, baseline_dy)
}

fn make_stroke(color_hex: &str, width: f64, dash_array: Vec<f64>) -> Stroke {
    Stroke {
        paint: Paint::solid(color_hex),
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        miter_limit: 4.0,
        dash_array,
        dash_offset: 0.0,
    }
}

#[allow(clippy::too_many_arguments, clippy::only_used_in_recursion)]
fn render_entity(
    entity: &Entity,
    doc: &DxfDocument,
    layer: &Layer,
    map_pt: &dyn Fn(f64, f64) -> (f64, f64),
    scale: f64,
    nodes: &mut Vec<Node>,
    visited_blocks: &mut HashSet<String>,
    depth: usize,
    budget: &mut usize,
    warnings: &mut Vec<String>,
) {
    let color_hex = resolve_color(
        match entity {
            Entity::Line { color, .. }
            | Entity::Point { color, .. }
            | Entity::Circle { color, .. }
            | Entity::Arc { color, .. }
            | Entity::Ellipse { color, .. }
            | Entity::LwPolyline { color, .. }
            | Entity::Spline { color, .. }
            | Entity::Solid { color, .. }
            | Entity::Text { color, .. }
            | Entity::MText { color, .. }
            | Entity::Insert { color, .. }
            | Entity::Hatch { color, .. }
            | Entity::Dimension { color, .. }
            | Entity::Leader { color, .. } => color,
        },
        layer,
    );

    let stroke_width = resolve_stroke_width(
        match entity {
            Entity::Line { line_weight, .. }
            | Entity::Circle { line_weight, .. }
            | Entity::Arc { line_weight, .. }
            | Entity::Ellipse { line_weight, .. }
            | Entity::LwPolyline { line_weight, .. }
            | Entity::Spline { line_weight, .. }
            | Entity::Insert { line_weight, .. } => line_weight,
            _ => &None,
        },
        layer,
        scale,
    );

    let dash_array = resolve_dash_array(
        match entity {
            Entity::Line { linetype, .. }
            | Entity::Circle { linetype, .. }
            | Entity::Arc { linetype, .. }
            | Entity::Ellipse { linetype, .. }
            | Entity::LwPolyline { linetype, .. } => linetype,
            _ => &None,
        },
        layer,
        doc,
        scale,
    );

    match entity {
        Entity::Line { start, end, .. } => {
            let (x1, y1) = map_pt(start.0, start.1);
            let (x2, y2) = map_pt(end.0, end.1);
            let d = format!(
                "M {} {} L {} {}",
                fmt_coord(x1),
                fmt_coord(y1),
                fmt_coord(x2),
                fmt_coord(y2)
            );
            nodes.push(Node::Path {
                id: String::new(),
                d,
                fill_rule: "nonzero".into(),
                fill: Paint::None,
                stroke: make_stroke(&color_hex, stroke_width, dash_array),
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta::default(),
            });
        }
        Entity::Point { pt, .. } => {
            let (x, y) = map_pt(pt.0, pt.1);
            let r = (stroke_width * 0.75).max(1.5);
            let d = circle_path(x, y, r);
            nodes.push(Node::Path {
                id: String::new(),
                d,
                fill_rule: "nonzero".into(),
                fill: Paint::solid(color_hex),
                stroke: Stroke::default(),
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta::default(),
            });
        }
        Entity::Circle { center, radius, .. } => {
            let (cx, cy) = map_pt(center.0, center.1);
            let r = radius * scale;
            let d = circle_path(cx, cy, r);
            nodes.push(Node::Path {
                id: String::new(),
                d,
                fill_rule: "nonzero".into(),
                fill: Paint::None,
                stroke: make_stroke(&color_hex, stroke_width, dash_array),
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta::default(),
            });
        }
        Entity::Arc {
            center,
            radius,
            start_deg,
            end_deg,
            ..
        } => {
            let (cx, cy) = map_pt(center.0, center.1);
            let r = radius * scale;
            let d = arc_to_svg_path(cx, cy, r, *start_deg, *end_deg, true);
            if !d.is_empty() {
                nodes.push(Node::Path {
                    id: String::new(),
                    d,
                    fill_rule: "nonzero".into(),
                    fill: Paint::None,
                    stroke: make_stroke(&color_hex, stroke_width, dash_array),
                    transform: IDENTITY,
                    clip_id: None,
                    meta: SourceMeta::default(),
                });
            }
        }
        Entity::Ellipse {
            center,
            major_axis,
            axis_ratio,
            ..
        } => {
            let (cx, cy) = map_pt(center.0, center.1);
            let a = (major_axis.0 * major_axis.0 + major_axis.1 * major_axis.1).sqrt() * scale;
            let b = (a * axis_ratio).max(0.1);
            // Invert angle for SVG display space
            let angle_rad = -major_axis.1.atan2(major_axis.0);
            let angle_deg = angle_rad * 180.0 / PI;

            let d = format!(
                "M {} {} A {} {} {} 1 0 {} {} A {} {} {} 1 0 {} {} Z",
                fmt_coord(cx - a),
                fmt_coord(cy),
                fmt_coord(a),
                fmt_coord(b),
                fmt_coord(angle_deg),
                fmt_coord(cx + a),
                fmt_coord(cy),
                fmt_coord(a),
                fmt_coord(b),
                fmt_coord(angle_deg),
                fmt_coord(cx - a),
                fmt_coord(cy),
            );
            nodes.push(Node::Path {
                id: String::new(),
                d,
                fill_rule: "nonzero".into(),
                fill: Paint::None,
                stroke: make_stroke(&color_hex, stroke_width, dash_array),
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta::default(),
            });
        }
        Entity::LwPolyline {
            vertices,
            is_closed,
            ..
        } => {
            if vertices.len() >= 2 {
                let mut d = String::new();
                for i in 0..vertices.len() {
                    let v = &vertices[i];
                    let (x, y) = map_pt(v.x, v.y);
                    if i == 0 {
                        d.push_str(&format!("M {} {}", fmt_coord(x), fmt_coord(y)));
                    } else {
                        let prev = &vertices[i - 1];
                        let (px, py) = map_pt(prev.x, prev.y);
                        if prev.bulge.abs() > 1e-9 {
                            let arc_cmd =
                                geometry::bulge_to_svg_arc(px, py, x, y, prev.bulge, true);
                            d.push(' ');
                            d.push_str(&arc_cmd);
                        } else {
                            d.push_str(&format!(" L {} {}", fmt_coord(x), fmt_coord(y)));
                        }
                    }
                }
                if *is_closed && !vertices.is_empty() {
                    let last = vertices.last().unwrap();
                    let first = &vertices[0];
                    let (fx, fy) = map_pt(first.x, first.y);
                    let (lx, ly) = map_pt(last.x, last.y);
                    if last.bulge.abs() > 1e-9 {
                        let arc_cmd = geometry::bulge_to_svg_arc(lx, ly, fx, fy, last.bulge, true);
                        d.push(' ');
                        d.push_str(&arc_cmd);
                    }
                    d.push_str(" Z");
                }
                nodes.push(Node::Path {
                    id: String::new(),
                    d,
                    fill_rule: "nonzero".into(),
                    fill: Paint::None,
                    stroke: make_stroke(&color_hex, stroke_width, dash_array),
                    transform: IDENTITY,
                    clip_id: None,
                    meta: SourceMeta::default(),
                });
            }
        }
        Entity::Spline {
            control_points,
            is_closed,
            ..
        } => {
            if control_points.len() >= 2 {
                let mut d = String::new();
                for (i, pt) in control_points.iter().enumerate() {
                    let (x, y) = map_pt(pt.0, pt.1);
                    if i == 0 {
                        d.push_str(&format!("M {} {}", fmt_coord(x), fmt_coord(y)));
                    } else {
                        d.push_str(&format!(" L {} {}", fmt_coord(x), fmt_coord(y)));
                    }
                }
                if *is_closed {
                    d.push_str(" Z");
                }
                nodes.push(Node::Path {
                    id: String::new(),
                    d,
                    fill_rule: "nonzero".into(),
                    fill: Paint::None,
                    stroke: make_stroke(&color_hex, stroke_width, dash_array),
                    transform: IDENTITY,
                    clip_id: None,
                    meta: SourceMeta::default(),
                });
            }
        }
        Entity::Solid { points, .. } => {
            let p0 = map_pt(points[0].0, points[0].1);
            let p1 = map_pt(points[1].0, points[1].1);
            let p2 = map_pt(points[2].0, points[2].1);
            let p3 = map_pt(points[3].0, points[3].1);
            // DXF SOLID vertex ordering is 0, 1, 3, 2 for non-self-intersecting quadrilateral
            let d = format!(
                "M {} {} L {} {} L {} {} L {} {} Z",
                fmt_coord(p0.0),
                fmt_coord(p0.1),
                fmt_coord(p1.0),
                fmt_coord(p1.1),
                fmt_coord(p3.0),
                fmt_coord(p3.1),
                fmt_coord(p2.0),
                fmt_coord(p2.1),
            );
            nodes.push(Node::Path {
                id: String::new(),
                d,
                fill_rule: "nonzero".into(),
                fill: Paint::solid(color_hex),
                stroke: Stroke::default(),
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta::default(),
            });
        }
        Entity::Text {
            text,
            insert,
            height,
            rotation_deg,
            h_align,
            v_align,
            ..
        } => {
            if !text.is_empty() {
                let (x, y) = map_pt(insert.0, insert.1);
                let font_size = (height * scale).clamp(6.0, 100.0);
                let (anchor, baseline_dy) = text_alignment(*h_align, *v_align, font_size);
                // Negative rotation because Y is flipped
                let rad = deg_to_rad(-*rotation_deg);
                let transform = if rotation_deg.abs() > 1e-4 {
                    let cos = rad.cos();
                    let sin = rad.sin();
                    // Rotate around the alignment point (x, y); the baseline
                    // origin below is offset from it along the (pre-rotation)
                    // vertical, so the offset turns with the text.
                    [
                        cos,
                        sin,
                        -sin,
                        cos,
                        x * (1.0 - cos) + y * sin,
                        y * (1.0 - cos) - x * sin,
                    ]
                } else {
                    IDENTITY
                };
                let run = TextRun {
                    text: clean_dxf_text(text, warnings),
                    font_family: "sans-serif, Arial, 'Hiragino Sans'".into(),
                    font_size,
                    bold: false,
                    italic: false,
                    fill: Paint::solid(color_hex),
                    baseline_shift: 0.0,
                    glyph_x_offsets: Vec::new(),
                    target_advance: None,
                    underline: false,
                    line_through: false,
                    ..TextRun::default()
                };
                nodes.push(Node::Text {
                    id: String::new(),
                    x,
                    y: y + baseline_dy,
                    runs: vec![run],
                    anchor,
                    transform,
                    opacity: 1.0,
                    stroke: Stroke::default(),
                    clip_id: None,
                    meta: SourceMeta::default(),
                });
            }
        }
        Entity::MText {
            text,
            insert,
            height,
            rotation_deg,
            ..
        } => {
            if !text.is_empty() {
                let (x, y) = map_pt(insert.0, insert.1);
                let font_size = (height * scale).clamp(6.0, 100.0);
                // Negative rotation because Y is flipped
                let rad = deg_to_rad(-*rotation_deg);
                let transform = if rotation_deg.abs() > 1e-4 {
                    let cos = rad.cos();
                    let sin = rad.sin();
                    // Rotate around (x, y)
                    [
                        cos,
                        sin,
                        -sin,
                        cos,
                        x * (1.0 - cos) + y * sin,
                        y * (1.0 - cos) - x * sin,
                    ]
                } else {
                    IDENTITY
                };
                let run = TextRun {
                    text: clean_dxf_text(text, warnings),
                    font_family: "sans-serif, Arial, 'Hiragino Sans'".into(),
                    font_size,
                    bold: false,
                    italic: false,
                    fill: Paint::solid(color_hex),
                    baseline_shift: 0.0,
                    glyph_x_offsets: Vec::new(),
                    target_advance: None,
                    underline: false,
                    line_through: false,
                    ..TextRun::default()
                };
                nodes.push(Node::Text {
                    id: String::new(),
                    x,
                    y,
                    runs: vec![run],
                    anchor: TextAnchor::Start,
                    transform,
                    opacity: 1.0,
                    stroke: Stroke::default(),
                    clip_id: None,
                    meta: SourceMeta::default(),
                });
            }
        }
        Entity::Insert {
            block_name,
            insert,
            scale: blk_scale,
            rotation_deg,
            grid,
            ..
        } => {
            if depth >= MAX_BLOCK_RECURSION && doc.find_block(block_name).is_some() {
                let warning = format!(
                    "DXF blocks are nested more than {MAX_BLOCK_RECURSION} levels deep; deeper block contents are omitted"
                );
                if !warnings.contains(&warning) {
                    warnings.push(warning);
                }
            }
            if depth < MAX_BLOCK_RECURSION
                && !visited_blocks.contains(block_name)
                && let Some(block) = doc.find_block(block_name)
                && !block.entities.is_empty()
            {
                visited_blocks.insert(block_name.clone());
                let rad = deg_to_rad(*rotation_deg);
                let cos = rad.cos();
                let sin = rad.sin();

                'grid: for row in 0..grid.row_count() {
                    for column in 0..grid.column_count() {
                        let (dx, dy) = grid.offset(column, row, cos, sin);
                        let block_map_pt = |bx: f64, by: f64| -> (f64, f64) {
                            let rel_x = (bx - block.base_point.0) * blk_scale.0;
                            let rel_y = (by - block.base_point.1) * blk_scale.1;
                            let rx = rel_x * cos - rel_y * sin + insert.0;
                            let ry = rel_x * sin + rel_y * cos + insert.1;
                            map_pt(rx + dx, ry + dy)
                        };

                        for b_entity in &block.entities {
                            if !spend(budget) {
                                break 'grid;
                            }
                            render_entity(
                                b_entity,
                                doc,
                                layer,
                                &block_map_pt,
                                scale * blk_scale.0.abs().max(0.1),
                                nodes,
                                visited_blocks,
                                depth + 1,
                                budget,
                                warnings,
                            );
                        }
                    }
                }
                visited_blocks.remove(block_name);
            }
        }
        Entity::Dimension {
            block_name,
            text,
            insert,
            color,
            ..
        } => {
            let mut drawn_block = false;
            if let Some(name) = block_name
                && depth < MAX_BLOCK_RECURSION
                && !visited_blocks.contains(name)
                && let Some(block) = doc.find_block(name)
            {
                visited_blocks.insert(name.clone());
                let block_map_pt = |bx: f64, by: f64| -> (f64, f64) { map_pt(bx, by) };
                for b_entity in &block.entities {
                    if !spend(budget) {
                        break;
                    }
                    render_entity(
                        b_entity,
                        doc,
                        layer,
                        &block_map_pt,
                        scale,
                        nodes,
                        visited_blocks,
                        depth + 1,
                        budget,
                        warnings,
                    );
                }
                visited_blocks.remove(name);
                drawn_block = true;
            }
            if !drawn_block && !text.is_empty() && text != "<>" {
                let (x, y) = map_pt(insert.0, insert.1);
                let color_hex = resolve_color(color, layer);
                let run = TextRun {
                    text: clean_dxf_text(text, warnings),
                    font_family: "sans-serif, Arial, 'Hiragino Sans'".into(),
                    font_size: 9.0,
                    bold: false,
                    italic: false,
                    fill: Paint::solid(color_hex),
                    baseline_shift: 0.0,
                    glyph_x_offsets: Vec::new(),
                    target_advance: None,
                    underline: false,
                    line_through: false,
                    ..TextRun::default()
                };
                nodes.push(Node::Text {
                    id: String::new(),
                    x,
                    y,
                    runs: vec![run],
                    anchor: TextAnchor::Middle,
                    transform: IDENTITY,
                    opacity: 1.0,
                    stroke: Stroke::default(),
                    clip_id: None,
                    meta: SourceMeta::default(),
                });
            }
        }
        Entity::Leader {
            vertices, color, ..
        } => {
            if vertices.len() >= 2 {
                let stroke_w = resolve_stroke_width(&None, layer, scale);
                let color_hex = resolve_color(color, layer);
                let mut d = String::new();
                for (i, pt) in vertices.iter().enumerate() {
                    let p = map_pt(pt.0, pt.1);
                    if i == 0 {
                        d.push_str(&format!("M {} {}", fmt_coord(p.0), fmt_coord(p.1)));
                    } else {
                        d.push_str(&format!(" L {} {}", fmt_coord(p.0), fmt_coord(p.1)));
                    }
                }
                nodes.push(Node::Path {
                    id: String::new(),
                    d,
                    fill_rule: "nonzero".into(),
                    fill: Paint::None,
                    stroke: Stroke {
                        paint: Paint::solid(color_hex),
                        width: stroke_w,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        miter_limit: 4.0,
                        dash_array: Vec::new(),
                        dash_offset: 0.0,
                    },
                    transform: IDENTITY,
                    clip_id: None,
                    meta: SourceMeta::default(),
                });
            }
        }
        Entity::Hatch {
            boundaries,
            is_solid,
            color,
            ..
        } => {
            let color_hex = resolve_color(color, layer);
            let stroke_w = resolve_stroke_width(&None, layer, scale);
            for b in boundaries {
                match b {
                    HatchBoundary::Polyline {
                        vertices,
                        is_closed,
                    } => {
                        if vertices.len() >= 2 {
                            let mut d = String::new();
                            for (i, v) in vertices.iter().enumerate() {
                                let p = map_pt(v.x, v.y);
                                if i == 0 {
                                    d.push_str(&format!("M {} {}", fmt_coord(p.0), fmt_coord(p.1)));
                                } else {
                                    d.push_str(&format!(
                                        " L {} {}",
                                        fmt_coord(p.0),
                                        fmt_coord(p.1)
                                    ));
                                }
                            }
                            if *is_closed {
                                d.push_str(" Z");
                            }
                            nodes.push(Node::Path {
                                id: String::new(),
                                d,
                                fill_rule: "nonzero".into(),
                                fill: if *is_solid {
                                    Paint::solid(&color_hex)
                                } else {
                                    Paint::None
                                },
                                stroke: Stroke {
                                    paint: Paint::solid(&color_hex),
                                    width: stroke_w,
                                    line_cap: LineCap::Round,
                                    line_join: LineJoin::Round,
                                    miter_limit: 4.0,
                                    dash_array: Vec::new(),
                                    dash_offset: 0.0,
                                },
                                transform: IDENTITY,
                                clip_id: None,
                                meta: SourceMeta::default(),
                            });
                        }
                    }
                    HatchBoundary::Edges(edges) => {
                        for edge in edges {
                            render_entity(
                                edge,
                                doc,
                                layer,
                                map_pt,
                                scale,
                                nodes,
                                visited_blocks,
                                depth + 1,
                                budget,
                                warnings,
                            );
                        }
                    }
                }
            }
        }
    }
}

/// Cleans DXF MTEXT formatting codes (e.g. `\P`, `\A1;`, `\C1;`, `%%c`, `%%d`, `%%p`).
fn clean_dxf_text(s: &str, warnings: &mut Vec<String>) -> String {
    let (text, stacks) = decode_dxf_text(s);
    for (applies, message) in [
        (
            stacks.inline,
            "DXF stacked tolerances and fractions are shown inline; original vertical layout is not reproduced",
        ),
        (
            stacks.malformed,
            "DXF malformed text stack was left as literal text",
        ),
    ] {
        if applies && !warnings.iter().any(|warning| warning == message) {
            warnings.push(message.into());
        }
    }
    text
}

#[derive(Default)]
struct StackStatus {
    inline: bool,
    malformed: bool,
}

fn decode_dxf_text(s: &str) -> (String, StackStatus) {
    let mut out = String::with_capacity(s.len());
    let mut stacks = StackStatus::default();
    let mut chars = s.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '%' && chars.peek() == Some(&'%') {
            chars.next();
            if let Some(code) = chars.next() {
                match code {
                    'd' | 'D' => out.push('°'), // degree symbol
                    'p' | 'P' => out.push('±'), // plus-minus
                    'c' | 'C' => out.push('Ø'), // diameter symbol
                    other => {
                        out.push('%');
                        out.push('%');
                        out.push(other);
                    }
                }
                continue;
            }
        } else if c == '\\'
            && let Some(&next_c) = chars.peek()
        {
            let upper = next_c.to_ascii_uppercase();
            if upper == 'P' {
                chars.next();
                out.push('\n');
                continue;
            } else if next_c == '~' {
                chars.next();
                out.push(' ');
                continue;
            } else if next_c == '{' || next_c == '}' || next_c == '\\' {
                chars.next();
                out.push(next_c);
                continue;
            } else if upper == 'U'
                && let Some(decoded) = read_dxf_unicode_escape(&mut chars)
            {
                out.push(decoded);
                continue;
            } else if matches!(upper, 'L' | 'O' | 'K') {
                // Formatting toggles for underline, overline, strikethrough
                chars.next();
                continue;
            } else if upper == 'S' {
                chars.next();
                // Probe without committing the input; malformed stacks must not
                // consume the following label or commands.
                let mut stack = chars.clone();
                if let Some((top, delimiter, bottom)) = read_dxf_stack(&mut stack) {
                    chars = stack;
                    stacks.inline = true;
                    if delimiter == '^' {
                        out.push_str("(upper ");
                        out.push_str(top.trim());
                        out.push_str("; lower ");
                        out.push_str(bottom.trim());
                        out.push(')');
                    } else {
                        // Keep a mixed number distinct from an adjacent
                        // inline fraction, even without a source space.
                        let adjacent_digit = out.ends_with(|c: char| c.is_ascii_digit())
                            || chars.peek().is_some_and(char::is_ascii_digit);
                        if adjacent_digit {
                            out.push('(');
                        }
                        append_fraction_operand(&mut out, top.trim());
                        out.push('/');
                        append_fraction_operand(&mut out, bottom.trim());
                        if adjacent_digit {
                            out.push(')');
                        }
                    }
                } else {
                    stacks.malformed = true;
                    out.push('\\');
                    out.push(next_c);
                }
                continue;
            } else if matches!(upper, 'A' | 'C' | 'H' | 'W' | 'T' | 'Q' | 'F') {
                // Skip until ';'
                chars.next();
                for inner in chars.by_ref() {
                    if inner == ';' {
                        break;
                    }
                }
                continue;
            }
        }
        if c != '{' && c != '}' {
            out.push(c);
        }
    }

    (out, stacks)
}

/// Read a documented four-digit DXF escape, with the backslash already
/// consumed. Preserve malformed escapes literally without eating their suffix.
fn read_dxf_unicode_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<char> {
    let mut probe = chars.clone();
    if !matches!(probe.next(), Some('U' | 'u')) || probe.next()? != '+' {
        return None;
    }
    let mut value = 0u32;
    for _ in 0..4 {
        value = value * 16 + probe.next()?.to_digit(16)?;
    }
    let ch = char::from_u32(value)?;
    // Disallow control characters and non-XML BMP code points in labels.
    if ch.is_control() || matches!(ch, '\u{fffe}' | '\u{ffff}') {
        return None;
    }
    *chars = probe;
    Some(ch)
}

fn append_fraction_operand(out: &mut String, text: &str) {
    // Escaped slashes inside an operand must not make its boundary ambiguous.
    if text.contains('/') {
        out.push('(');
        out.push_str(text);
        out.push(')');
    } else {
        out.push_str(text);
    }
}

fn read_dxf_stack(chars: &mut impl Iterator<Item = char>) -> Option<(String, char, String)> {
    let mut top = String::new();
    let mut bottom = String::new();
    let mut delimiter = None;
    while let Some(character) = chars.next() {
        let literal = match character {
            ';' => {
                let delimiter = delimiter?;
                return (!(top.trim().is_empty() && bottom.trim().is_empty()))
                    .then_some((top, delimiter, bottom));
            }
            // No ordinary formatting directives are valid inside a stack.
            // Stop on a new command or group boundary so malformed inputs
            // do not cause repeated scans of the remaining document.
            '{' | '}' | '\r' | '\n' => return None,
            '\\' => match chars.next()? {
                escaped @ (';' | '/' | '#' | '^' | '{' | '}' | '\\') => escaped,
                _ => return None,
            },
            separator @ ('/' | '#' | '^') if delimiter.is_none() => {
                delimiter = Some(separator);
                continue;
            }
            literal => literal,
        };
        if delimiter.is_some() {
            bottom.push(literal);
        } else {
            top.push(literal);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct DummySink(pub Vec<Page>);
    impl PageConsumer for DummySink {
        fn consume(&mut self, page: Page) -> Result<()> {
            self.0.push(page);
            Ok(())
        }
    }

    #[test]
    fn converts_simple_dxf_to_page() {
        let dxf_content = r#"  0
SECTION
  2
ENTITIES
  0
LINE
  8
Walls
 10
0.0
 20
0.0
 11
500.0
 21
300.0
  0
CIRCLE
  8
Columns
 10
250.0
 20
150.0
 40
50.0
  0
ENDSEC
  0
EOF
"#;
        let options = ConvertOptions::default();
        let mut sink = DummySink(Vec::new());
        let warnings = convert(Cursor::new(dxf_content), &options, &mut sink).expect("convert DXF");
        assert!(warnings.is_empty() || warnings.iter().all(|w| !w.is_empty()));
        assert_eq!(sink.0.len(), 1);
        let page = &sink.0[0];
        assert!(page.width >= 400.0);
        assert!(page.height >= 400.0);
        // Groups for layer "Walls" and "Columns"
        assert!(!page.nodes.is_empty());
    }

    #[test]
    fn renders_explicit_dxf_unicode_in_visible_text() {
        assert_eq!(
            decode_dxf_text(r"配\U+7ba1 / \U+0158ez / \U+0394 / \U+2220").0,
            "配管 / Řez / Δ / ∠",
        );
        assert_eq!(
            decode_dxf_text(r"\U+0000 \U+D800 \U+FFFF \U+12Z tail").0,
            r"\U+0000 \U+D800 \U+FFFF \U+12Z tail",
        );
        assert_eq!(decode_dxf_text(r"\\U+2220 %%p").0, r"\U+2220 ±");
    }

    #[test]
    fn cleans_dxf_text_formatting() {
        let clean_dxf_text = |text| decode_dxf_text(text).0;
        assert_eq!(clean_dxf_text(r"\A1;Hello\PWorld"), "Hello\nWorld");
        assert_eq!(clean_dxf_text("%%c50.0"), "Ø50.0");
        assert_eq!(clean_dxf_text("45%%d"), "45°");
        assert_eq!(clean_dxf_text(r"%%p0.05"), "±0.05");
        assert_eq!(clean_dxf_text(r"{\fArial;Sample Text}"), "Sample Text");
        assert_eq!(
            clean_dxf_text(r"\LUnderline\l and \ONormal\o"),
            "Underline and Normal"
        );
        assert_eq!(clean_dxf_text(r"Item\~1"), "Item 1");
    }

    /// Converts an unframed drawing holding only `entities` and returns the
    /// page with the extent, in page points, of everything its paths draw.
    /// The extent is worked out from the SVG path data alone (arc radii and
    /// flags), not from the DXF bulges, so it checks what a viewer shows.
    fn drawn_extent(entities: &str) -> (Page, [f64; 4]) {
        let source = format!("0\nSECTION\n2\nENTITIES\n{entities}0\nENDSEC\n0\nEOF\n");
        let mut sink = DummySink(Vec::new());
        let warnings = convert(Cursor::new(source), &ConvertOptions::default(), &mut sink).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let page = sink.0.pop().unwrap();
        let mut extent = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        let mut grow = |x: f64, y: f64| {
            extent = [
                extent[0].min(x),
                extent[1].min(y),
                extent[2].max(x),
                extent[3].max(y),
            ];
        };
        let mut paths = 0;
        for group in &page.nodes {
            let Node::Group { nodes, .. } = group else {
                panic!("expected one group per layer")
            };
            for node in nodes {
                let Node::Path { d, .. } = node else {
                    panic!("expected a path")
                };
                paths += 1;
                let tokens: Vec<&str> = d.split_whitespace().collect();
                let number = |i: usize| tokens[i].parse::<f64>().unwrap();
                let (mut i, mut current, mut first) = (0, (0.0, 0.0), (0.0, 0.0));
                while i < tokens.len() {
                    match tokens[i] {
                        "M" | "L" => {
                            current = (number(i + 1), number(i + 2));
                            if tokens[i] == "M" {
                                first = current;
                            }
                            grow(current.0, current.1);
                            i += 3;
                        }
                        "A" => {
                            let r = number(i + 1);
                            assert_eq!(number(i + 2), r);
                            let (large, sweep) = (tokens[i + 4] == "1", tokens[i + 5] == "1");
                            let end = (number(i + 6), number(i + 7));
                            // SVG arc centre (implementation notes F.6.5)
                            // for a circle: on the left of the chord when
                            // exactly one of the two flags is set.
                            let (dx, dy) = (end.0 - current.0, end.1 - current.1);
                            let half = dx.hypot(dy) / 2.0;
                            let h = (r * r - half * half).max(0.0).sqrt();
                            let side = if large == sweep { 1.0 } else { -1.0 };
                            let cx = (current.0 + end.0) / 2.0 + side * h * dy / (2.0 * half);
                            let cy = (current.1 + end.1) / 2.0 - side * h * dx / (2.0 * half);
                            let a0 = (current.1 - cy).atan2(current.0 - cx);
                            let a1 = (end.1 - cy).atan2(end.0 - cx);
                            // Sweep 1 turns towards growing angles.
                            let turn = if sweep {
                                (a1 - a0).rem_euclid(2.0 * PI)
                            } else {
                                -(a0 - a1).rem_euclid(2.0 * PI)
                            };
                            for step in 0..=3600 {
                                let a = a0 + turn * f64::from(step) / 3600.0;
                                grow(cx + r * a.cos(), cy + r * a.sin());
                            }
                            current = end;
                            i += 8;
                        }
                        "Z" => {
                            current = first;
                            i += 1;
                        }
                        other => panic!("unexpected path token {other} in {d}"),
                    }
                }
            }
        }
        assert!(paths > 0);
        (page, extent)
    }

    fn lwpolyline(flags: u8, vertices: &[(f64, f64, f64)]) -> String {
        let mut entity = format!("0\nLWPOLYLINE\n90\n{}\n70\n{flags}\n", vertices.len());
        for (x, y, bulge) in vertices {
            entity.push_str(&format!("10\n{x}\n20\n{y}\n42\n{bulge}\n"));
        }
        entity
    }

    /// The drawn extent must lie inside the page, and inside the visible box
    /// the manifest reports, with the usual margin left on every side.
    fn assert_drawing_fits(entities: &str) -> (Page, [f64; 4]) {
        let (page, extent) = drawn_extent(entities);
        let space = page.source_space.as_ref().unwrap();
        let scale = space.to_page[0];
        let margin = 10.0 * scale - 1e-3;
        assert!(
            extent[0] >= margin
                && extent[1] >= margin
                && extent[2] <= page.width - margin
                && extent[3] <= page.height - margin,
            "drawn extent {extent:?} leaves the {}x{} page for {entities:?}",
            page.width,
            page.height
        );
        (page, extent)
    }

    #[test]
    fn unframed_bulge_arcs_stay_inside_the_page() {
        for bulge in [1.0, -1.0, 0.5, -0.5, 2.0, -2.0, 5.0, -5.0] {
            for (start, end) in [
                ((0.0, 0.0), (100.0, 0.0)),
                // Reversed and mirrored chords.
                ((100.0, 0.0), (0.0, 0.0)),
                ((0.0, 0.0), (-100.0, 0.0)),
                ((20.0, -30.0), (20.0, 70.0)),
                ((-3.0, 4.0), (57.0, 84.0)),
            ] {
                let open = lwpolyline(0, &[(start.0, start.1, bulge), (end.0, end.1, 0.0)]);
                let (page, extent) = assert_drawing_fits(&open);
                // The box is tight, not merely large: the same margin is
                // left on every side (a side padded up to the minimum page
                // size may have more).
                let gap = extent[0];
                assert!(gap > 0.0 && (extent[1] - gap).abs() < 0.05, "{extent:?}");
                for (size, far) in [(page.width, extent[2]), (page.height, extent[3])] {
                    assert!(
                        size == MIN_PAGE_DIMENSION || (size - far - gap).abs() < 0.05,
                        "bounds are not tight around {extent:?} on {size}"
                    );
                }
                // The same arc as the closing edge of a closed polyline.
                let closed = lwpolyline(1, &[(end.0, end.1, 0.0), (start.0, start.1, bulge)]);
                assert_drawing_fits(&closed);
            }
        }
    }

    #[test]
    fn isolated_semicircle_page_covers_the_side_it_bends_to() {
        // The case from the report: one open LWPOLYLINE, (0,0) to (100,0).
        // A positive bulge reaches y = -50 in the drawing, a negative one
        // y = +50; the chord itself has no height at all.
        for (bulge, low, high) in [(1.0, -50.0, 0.0), (-1.0, 0.0, 50.0)] {
            let (page, _) =
                assert_drawing_fits(&lwpolyline(0, &[(0.0, 0.0, bulge), (100.0, 0.0, 0.0)]));
            let visible = page.source_space.as_ref().unwrap().visible_box.unwrap();
            assert!(visible[0] <= 0.0 && visible[2] >= 100.0);
            assert!(visible[1] <= low && visible[3] >= high, "{visible:?}");
        }
    }

    #[test]
    fn open_polyline_does_not_measure_a_closing_arc() {
        // The last vertex of an open polyline may carry a bulge; no segment
        // leaves it, so it must not enlarge the page.
        let plain = lwpolyline(0, &[(0.0, 0.0, 0.0), (100.0, 0.0, 0.0), (100.0, 40.0, 0.0)]);
        let dangling = lwpolyline(0, &[(0.0, 0.0, 0.0), (100.0, 0.0, 0.0), (100.0, 40.0, 1.0)]);
        let (a, a_extent) = drawn_extent(&plain);
        let (b, b_extent) = drawn_extent(&dangling);
        assert_eq!((a.width, a.height), (b.width, b.height));
        assert_eq!(a.source_space, b.source_space);
        assert_eq!(a_extent, b_extent);
        // Closing it does draw, and measure, that arc.
        let closed = lwpolyline(1, &[(0.0, 0.0, 0.0), (100.0, 0.0, 0.0), (100.0, 40.0, 1.0)]);
        let (c, _) = assert_drawing_fits(&closed);
        assert_ne!(c.source_space, a.source_space);
    }

    #[test]
    fn straight_and_degenerate_polylines_keep_their_frame() {
        let straight = lwpolyline(
            1,
            &[(0.0, 0.0, 0.0), (500.0, 0.0, 0.0), (500.0, 300.0, 0.0)],
        );
        let (page, _) = assert_drawing_fits(&straight);
        let space = page.source_space.as_ref().unwrap();
        // 500 x 300 plus the 5 % margin (25) on each side.
        let visible = space.visible_box.unwrap();
        assert!((visible[0] + 25.0).abs() < 1e-9 && (visible[3] - 325.0).abs() < 1e-9);
        assert!((space.to_page[0] - TARGET_PAGE_LONG_EDGE / 550.0).abs() < 1e-9);
        // Bulges too small to draw, and one on a zero-length segment, leave
        // the frame exactly as it was.
        let tiny = lwpolyline(
            1,
            &[
                (0.0, 0.0, 1e-12),
                (500.0, 0.0, 3.0),
                (500.0, 0.0, 0.0),
                (500.0, 300.0, 0.0),
            ],
        );
        let mut sink = DummySink(Vec::new());
        let source = format!("0\nSECTION\n2\nENTITIES\n{tiny}0\nENDSEC\n0\nEOF\n");
        convert(Cursor::new(source), &ConvertOptions::default(), &mut sink).unwrap();
        assert_eq!(sink.0[0].source_space, page.source_space);
    }
}
