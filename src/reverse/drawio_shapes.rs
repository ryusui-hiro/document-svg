//! Editable draw.io for SVG pages that carry no diagram source: rectangles,
//! ellipses and text become draw.io shapes, lines between shapes become
//! connectors attached to them, and other outlines become shapes of their
//! own drawn with an inline stencil.
//!
//! This is a reading of the drawing, not the diagram it was drawn from: the
//! original shape types, styles and connection points are not known. Groups
//! of the drawing become draw.io groups, with their members placed relative
//! to the group as draw.io places them.

use std::io::Write;

use base64::Engine;
use flate2::Compression;
use flate2::write::DeflateEncoder;
use resvg::usvg;

use super::scene::{
    Anchor, Bounds, ImageFormat, ImageGeometry, ImageItem, Item, Marker, MarkerKind, Paint,
    Picture, Point, Segment, Shadow, Shape, ShapeKind, Stroke, TextBlock, TextLine, build_scene,
    escape_attribute, escape_text,
};
use super::{EditableSummary, PIXELS_PER_POINT, SvgPage, drawio_picture_diagram};
use crate::error::Result;

const BASELINE_OFFSET: f64 = 0.88;
const LINE_HEIGHT: f64 = 1.2;
/// How close, in pixels, a line end must come to a shape's outline to be
/// taken as attached to it.
const ATTACH_DISTANCE: f64 = 8.0;

pub(super) fn write_editable(
    pages: &[SvgPage],
    render: &usvg::Options<'_>,
    summary: &mut EditableSummary,
) -> Result<String> {
    let mut diagrams = String::new();
    let mut count = 0usize;
    for (index, page) in pages.iter().enumerate() {
        let number = index + 1;
        if !page.diagrams.is_empty() {
            for diagram in &page.diagrams {
                diagrams.push_str(diagram);
                count += 1;
            }
            continue;
        }
        let scene = build_scene(&page.bytes, page.width_points, page.height_points, render)?;
        let before = summary.pictures();
        summary.add_scene_notes(&scene);
        count += 1;
        if scene.whole_page.is_some() {
            summary.pages_kept_as_pictures += 1;
            summary.mark_page(number, before);
            diagrams.push_str(&drawio_picture_diagram(page, number));
            continue;
        }
        summary.pages_rebuilt += 1;
        diagrams.push_str(&page_diagram(&scene, page, number, summary));
        summary.mark_page(number, before);
    }
    Ok(format!(
        "<mxfile host=\"document-svg\" agent=\"document-svg {}\" type=\"device\" pages=\"{count}\">{diagrams}</mxfile>\n",
        env!("CARGO_PKG_VERSION")
    ))
}

/// One cell before it is written, so labels and connectors can still be
/// attached to it.
struct Vertex {
    id: String,
    bounds: Bounds,
    style: String,
    label: Option<String>,
    label_style: String,
    attachable: bool,
    /// The corners of a small outline, to find an arrowhead's tip.
    corners: Vec<Point>,
    /// The innermost group of the drawing this cell belongs to.
    group: Option<usize>,
}

struct Edge {
    id: String,
    points: Vec<Point>,
    style: String,
    curved: bool,
    arrow_start: bool,
    arrow_end: bool,
    /// The arrow at that end is an open "V" rather than a filled triangle.
    open_start: bool,
    open_end: bool,
    /// The SVG markers at the ends, and the line's width in pixels.
    start_marker: Option<Marker>,
    end_marker: Option<Marker>,
    line_width: f64,
    group: Option<usize>,
}

enum Cell {
    Vertex(Vertex),
    Edge(Edge),
}

fn px(points: f64) -> f64 {
    (points * PIXELS_PER_POINT * 100.0).round() / 100.0
}

fn page_diagram(
    scene: &super::scene::Scene,
    page: &SvgPage,
    number: usize,
    summary: &mut EditableSummary,
) -> String {
    let mut cells = Vec::new();
    let mut next = 0usize;
    let mut groups = Vec::new();
    let mut items = Vec::new();
    let mut owners = Vec::new();
    flatten(&scene.items, None, &mut items, &mut owners, &mut groups);
    // The page's own background, and a diagram background drawn over the
    // whole page under everything else, are the model's background: as
    // cells they would widen the content a reader crops the page to.
    let mut background = String::new();
    while let Some(Item::Shape(shape)) = items.first()
        && let Some(color) = super::pptx::page_background(shape, scene.width, scene.height)
    {
        background = format!(" background=\"#{}\"", color.hex());
        items.remove(0);
        owners.remove(0);
    }
    let mut shadow = None;
    for (index, item) in items.iter().enumerate() {
        if let (Item::Shape(copy), Some(Item::Shape(shape))) = (item, items.get(index + 1))
            && let Some(found) = silhouette_shadow(copy, shape)
        {
            shadow = Some(found);
            *summary
                .approximations
                .entry("flat copies drawn just under a shape became that shape's shadow".into())
                .or_default() += 1;
            continue;
        }
        next += 1;
        let id = format!("page-{number}-{next}");
        let first = cells.len();
        match item {
            Item::Shape(shape) => match shadow.take() {
                Some(shadow) => {
                    let mut shape = (*shape).clone();
                    shape.shadow = Some(shadow);
                    cells.push(shape_cell(&shape, id));
                }
                None => cells.push(shape_cell(shape, id)),
            },
            Item::Text(text) => cells.push(Cell::Vertex(text_vertex(text, id))),
            Item::Image(image) => {
                cells.push(Cell::Vertex(image_vertex(image, id)));
                if let Some(outline) = image_outline(image) {
                    next += 1;
                    cells.push(shape_cell(&outline, format!("page-{number}-{next}")));
                }
            }
            Item::Picture(picture) => cells.push(Cell::Vertex(picture_vertex(picture, id))),
            Item::Group(_) => {}
        }
        for cell in &mut cells[first..] {
            match cell {
                Cell::Vertex(vertex) => vertex.group = owners[index],
                Cell::Edge(edge) => edge.group = owners[index],
            }
        }
    }
    merge_arrowheads(&mut cells);
    merge_open_arrowheads(&mut cells);
    merge_stacked_text(&mut cells);
    attach_labels(&mut cells);
    let layout = group_layout(&groups, &cells, number);
    summary.groups += layout.kept;
    let mut body = String::new();
    let mut opened = vec![false; groups.len()];
    let vertices = cells
        .iter()
        .filter_map(|cell| match cell {
            Cell::Vertex(vertex) if vertex.attachable => Some((vertex.id.clone(), vertex.bounds)),
            _ => None,
        })
        .collect::<Vec<_>>();
    for cell in &cells {
        match cell {
            Cell::Vertex(vertex) => {
                let (parent, origin) = layout.open(vertex.group, &mut opened, &mut body);
                let value = vertex.label.as_deref().unwrap_or("");
                let style = format!("{}{}", vertex.style, vertex.label_style);
                body.push_str(&format!(
                    r#"<mxCell id="{id}" value="{value}" style="{style}" vertex="1" parent="{parent}"><mxGeometry x="{x}" y="{y}" width="{w}" height="{h}" as="geometry"/></mxCell>"#,
                    id = vertex.id,
                    value = escape_attribute(value),
                    style = escape_attribute(&style),
                    x = px(vertex.bounds.x0 - origin.x),
                    y = px(vertex.bounds.y0 - origin.y),
                    w = px(vertex.bounds.width()).max(1.0),
                    h = px(vertex.bounds.height()).max(1.0),
                ));
                if vertex.label.is_some() || vertex.style.starts_with("text;") {
                    summary.text_boxes += 1;
                }
                if !vertex.style.starts_with("text;") {
                    if vertex.style.contains("shape=image") {
                        if vertex.style.contains("image=data:image/svg+xml") {
                            summary.element_pictures += 1;
                        } else {
                            summary.images += 1;
                        }
                    } else {
                        summary.shapes += 1;
                    }
                }
            }
            Cell::Edge(edge) => {
                let (parent, origin) = layout.open(edge.group, &mut opened, &mut body);
                let (start, end) = (edge.points[0], edge.points[edge.points.len() - 1]);
                let mut source = attached_to(&vertices, start);
                let mut target = attached_to(&vertices, end);
                // A line from one side of a shape to another, such as a
                // lane's header rule, is part of that shape's drawing. As a
                // connector from the shape to itself it would be routed as a
                // loop.
                if source.is_some() && source == target {
                    source = None;
                    target = None;
                }
                let mut attributes = String::new();
                if let Some(source) = &source {
                    attributes.push_str(&format!(r#" source="{source}""#));
                }
                if let Some(target) = &target {
                    attributes.push_str(&format!(r#" target="{target}""#));
                }
                let mut style = edge.style.clone();
                style.push_str(&arrow_style(
                    "end",
                    edge.arrow_end,
                    edge.open_end,
                    edge.end_marker.as_ref(),
                    edge.line_width,
                ));
                style.push_str(&arrow_style(
                    "start",
                    edge.arrow_start,
                    edge.open_start,
                    edge.start_marker.as_ref(),
                    edge.line_width,
                ));
                if edge.curved {
                    style.push_str("curved=1;");
                }
                let waypoints = &edge.points[1..edge.points.len() - 1];
                let array = if waypoints.is_empty() {
                    String::new()
                } else {
                    format!(
                        r#"<Array as="points">{}</Array>"#,
                        waypoints
                            .iter()
                            .map(|point| format!(
                                r#"<mxPoint x="{}" y="{}"/>"#,
                                px(point.x - origin.x),
                                px(point.y - origin.y)
                            ))
                            .collect::<String>()
                    )
                };
                body.push_str(&format!(
                    r#"<mxCell id="{id}" value="" style="{style}" edge="1" parent="{parent}"{attributes}><mxGeometry relative="1" as="geometry"><mxPoint x="{sx}" y="{sy}" as="sourcePoint"/><mxPoint x="{tx}" y="{ty}" as="targetPoint"/>{array}</mxGeometry></mxCell>"#,
                    id = edge.id,
                    style = escape_attribute(&style),
                    sx = px(start.x - origin.x),
                    sy = px(start.y - origin.y),
                    tx = px(end.x - origin.x),
                    ty = px(end.y - origin.y),
                ));
                summary.connectors += 1;
            }
        }
    }
    let width = (page.width_points * PIXELS_PER_POINT).round().max(1.0);
    let height = (page.height_points * PIXELS_PER_POINT).round().max(1.0);
    format!(
        "<diagram id=\"page-{number}\" name=\"Page {number}\">\
         <mxGraphModel dx=\"{width}\" dy=\"{height}\" grid=\"0\" gridSize=\"10\" guides=\"1\" \
         tooltips=\"1\" connect=\"1\" arrows=\"1\" fold=\"1\" page=\"1\" pageScale=\"1\" \
         pageWidth=\"{width}\" pageHeight=\"{height}\" math=\"0\" shadow=\"0\"{background}>\
         <root><mxCell id=\"0\"/><mxCell id=\"1\" parent=\"0\"/>{body}</root></mxGraphModel></diagram>"
    )
}

/// A group of the drawing: the group it sits in, and its id, if it has one.
struct GroupInfo {
    parent: Option<usize>,
    id: Option<String>,
}

/// The drawing's items in paint order, each with the innermost group it
/// belongs to.
fn flatten<'a>(
    items: &'a [Item],
    owner: Option<usize>,
    out: &mut Vec<&'a Item>,
    owners: &mut Vec<Option<usize>>,
    groups: &mut Vec<GroupInfo>,
) {
    for item in items {
        if let Item::Group(group) = item {
            groups.push(GroupInfo {
                parent: owner,
                id: group.id.clone(),
            });
            let index = groups.len() - 1;
            flatten(&group.children, Some(index), out, owners, groups);
        } else {
            out.push(item);
            owners.push(owner);
        }
    }
}

/// Which groups are written and where. A group whose members were merged
/// away until fewer than two remain, such as a shape and the text that
/// became its label, is not worth a draw.io group: its members join the
/// group around it.
struct GroupLayout {
    /// For every group, the nearest written group at or around it.
    written: Vec<Option<usize>>,
    /// For every written group, its cell id, its parent and its bounds.
    cells: Vec<Option<(String, Option<usize>, Bounds)>>,
    kept: usize,
}

impl GroupLayout {
    /// The parent id and origin for a member of `group`. The group's own
    /// cell, and those of the groups around it, are written before their
    /// first member so they sit at its place in the paint order.
    fn open(
        &self,
        group: Option<usize>,
        opened: &mut [bool],
        body: &mut String,
    ) -> (String, Point) {
        let Some(group) = group.and_then(|group| self.written[group]) else {
            return ("1".into(), Point { x: 0.0, y: 0.0 });
        };
        let mut chain = Vec::new();
        let mut current = Some(group);
        while let Some(index) = current {
            chain.push(index);
            current = self.cells[index].as_ref().and_then(|cell| cell.1);
        }
        for &index in chain.iter().rev() {
            if opened[index] {
                continue;
            }
            opened[index] = true;
            let (id, parent, bounds) = self.cells[index].as_ref().expect("a written group");
            let (parent_id, origin) = match parent {
                Some(parent) => {
                    let (parent_id, _, parent_bounds) =
                        self.cells[*parent].as_ref().expect("a written group");
                    (
                        parent_id.clone(),
                        Point {
                            x: parent_bounds.x0,
                            y: parent_bounds.y0,
                        },
                    )
                }
                None => ("1".into(), Point { x: 0.0, y: 0.0 }),
            };
            body.push_str(&format!(
                r#"<mxCell id="{id}" value="" style="group" vertex="1" connectable="0" parent="{parent_id}"><mxGeometry x="{x}" y="{y}" width="{w}" height="{h}" as="geometry"/></mxCell>"#,
                id = escape_attribute(id),
                x = px(bounds.x0 - origin.x),
                y = px(bounds.y0 - origin.y),
                w = px(bounds.width()).max(1.0),
                h = px(bounds.height()).max(1.0),
            ));
        }
        let (id, _, bounds) = self.cells[group].as_ref().expect("a written group");
        (
            id.clone(),
            Point {
                x: bounds.x0,
                y: bounds.y0,
            },
        )
    }
}

fn group_layout(groups: &[GroupInfo], cells: &[Cell], number: usize) -> GroupLayout {
    // How many members each group holds directly: cells, and groups that
    // hold anything at all.
    let mut members = vec![0usize; groups.len()];
    let mut bounds: Vec<Option<Bounds>> = vec![None; groups.len()];
    for cell in cells {
        let (group, cell_bounds) = match cell {
            Cell::Vertex(vertex) => (vertex.group, vertex.bounds),
            Cell::Edge(edge) => (edge.group, points_bounds(&edge.points)),
        };
        if let Some(group) = group {
            members[group] += 1;
            let mut current = Some(group);
            while let Some(index) = current {
                bounds[index] = Some(match bounds[index] {
                    Some(mut existing) => {
                        existing.union(&cell_bounds);
                        existing
                    }
                    None => cell_bounds,
                });
                current = groups[index].parent;
            }
        }
    }
    // A group counts as a member of its parent once it holds something;
    // children come after their parents, so walk backwards.
    let mut holds = vec![false; groups.len()];
    for index in (0..groups.len()).rev() {
        if (members[index] > 0 || holds[index])
            && let Some(parent) = groups[index].parent
        {
            holds[parent] = true;
        }
    }
    let mut direct = members.clone();
    for (index, group) in groups.iter().enumerate() {
        if let Some(parent) = group.parent
            && (members[index] > 0 || holds[index])
        {
            direct[parent] += 1;
        }
    }
    let mut written = vec![None; groups.len()];
    let mut layout_cells = vec![None; groups.len()];
    let mut kept = 0;
    let mut used = std::collections::HashSet::new();
    for (index, group) in groups.iter().enumerate() {
        let parent = group.parent.and_then(|parent| written[parent]);
        if direct[index] >= 2
            && let Some(group_bounds) = bounds[index]
        {
            kept += 1;
            let mut id = group
                .id
                .clone()
                .filter(|id| !id.is_empty())
                .map(|id| format!("page-{number}-group-{id}"))
                .unwrap_or_else(|| format!("page-{number}-group-{kept}"));
            if !used.insert(id.clone()) {
                id = format!("page-{number}-group-{kept}");
                used.insert(id.clone());
            }
            layout_cells[index] = Some((id, parent, group_bounds));
            written[index] = Some(index);
        } else {
            written[index] = parent;
        }
    }
    GroupLayout {
        written,
        cells: layout_cells,
        kept,
    }
}

fn points_bounds(points: &[Point]) -> Bounds {
    let mut bounds = Bounds {
        x0: points[0].x,
        y0: points[0].y,
        x1: points[0].x,
        y1: points[0].y,
    };
    for point in points {
        bounds.x0 = bounds.x0.min(point.x);
        bounds.y0 = bounds.y0.min(point.y);
        bounds.x1 = bounds.x1.max(point.x);
        bounds.y1 = bounds.y1.max(point.y);
    }
    bounds
}

fn fill_style(fill: Option<&Paint>) -> String {
    match fill {
        None => "fillColor=none;".into(),
        Some(Paint::Solid(color)) => {
            let mut style = format!("fillColor=#{};", color.hex());
            if color.a < 0.999 {
                style.push_str(&format!("fillOpacity={};", (color.a * 100.0).round()));
            }
            style
        }
        Some(Paint::Gradient(gradient)) => {
            let first = gradient.stops.first().map(|(_, color)| *color);
            let last = gradient.stops.last().map(|(_, color)| *color);
            let direction = match gradient.angle.rem_euclid(360.0) {
                angle if !(45.0..315.0).contains(&angle) => "east",
                angle if angle < 135.0 => "south",
                angle if angle < 225.0 => "west",
                _ => "north",
            };
            match (first, last) {
                (Some(first), Some(last)) => format!(
                    "fillColor=#{};gradientColor=#{};gradientDirection={direction};",
                    first.hex(),
                    last.hex()
                ),
                _ => "fillColor=none;".into(),
            }
        }
    }
}

/// draw.io's keys for the arrow at one end of a connector: the marker's
/// shape and, for a marker read from the SVG, its size. draw.io draws an
/// arrow `size` plus the line width long.
fn arrow_style(
    end: &str,
    present: bool,
    open: bool,
    marker: Option<&Marker>,
    line_width: f64,
) -> String {
    if !present {
        return format!("{end}Arrow=none;");
    }
    let kind = if open {
        MarkerKind::Open
    } else {
        marker.map_or(MarkerKind::Triangle, |marker| marker.kind)
    };
    let mut style = match kind {
        MarkerKind::Triangle => format!("{end}Arrow=block;{end}Fill=1;"),
        MarkerKind::Open => format!("{end}Arrow=open;{end}Fill=0;"),
        MarkerKind::Oval => format!("{end}Arrow=oval;{end}Fill=1;"),
        MarkerKind::Diamond => format!("{end}Arrow=diamond;{end}Fill=1;"),
    };
    if let Some(marker) = marker.filter(|marker| marker.recognised) {
        let size = (marker.length * line_width - line_width).max(1.0);
        style.push_str(&format!("{end}Size={};", (size * 100.0).round() / 100.0));
    }
    style
}

fn stroke_style(stroke: Option<&Stroke>) -> String {
    let Some(stroke) = stroke else {
        return "strokeColor=none;".into();
    };
    let color = stroke.paint.representative();
    let width = px(stroke.width).max(0.1);
    let mut style = format!("strokeColor=#{};strokeWidth={width};", color.hex());
    if color.a < 0.999 {
        style.push_str(&format!("strokeOpacity={};", (color.a * 100.0).round()));
    }
    if !stroke.dash.is_empty() {
        // draw.io measures dashes in multiples of the line width.
        let pattern = stroke
            .dash
            .iter()
            .map(|value| format!("{}", ((value / stroke.width) * 100.0).round() / 100.0))
            .collect::<Vec<_>>()
            .join(" ");
        style.push_str(&format!("dashed=1;dashPattern={pattern};"));
    }
    style
}

/// draw.io's shadow keys. draw.io blurs with the same Gaussian deviation SVG
/// gives, so the numbers carry over.
fn shadow_style(shadow: Option<&Shadow>) -> String {
    let Some(shadow) = shadow else {
        return String::new();
    };
    format!(
        "shadow=1;shadowColor=#{};shadowOpacity={};shadowOffsetX={};shadowOffsetY={};shadowBlur={};",
        shadow.color.hex(),
        (shadow.color.a * 100.0).round(),
        px(shadow.dx),
        px(shadow.dy),
        px(shadow.blur)
    )
}

/// draw.io, and other tools, draw a hard shadow as a flat copy of the shape
/// a few pixels down and right, just before it. That copy is the shape's
/// shadow; as a cell of its own it would also widen the page the diagram is
/// cropped to.
fn silhouette_shadow(copy: &Shape, shape: &Shape) -> Option<Shadow> {
    const MOST: f64 = 6.0;
    let Some(Paint::Solid(color)) = &copy.fill else {
        return None;
    };
    let flat = copy
        .stroke
        .as_ref()
        .is_none_or(|stroke| match &stroke.paint {
            Paint::Solid(edge) => edge.hex() == color.hex() && (edge.a - color.a).abs() < 0.01,
            _ => false,
        });
    let same_kind = match (copy.kind, shape.kind) {
        (ShapeKind::RoundRect(a), ShapeKind::RoundRect(b)) => (a - b).abs() < 0.1,
        (a, b) => a == b && !matches!(a, ShapeKind::Line),
    };
    let dx = copy.bounds.x0 - shape.bounds.x0;
    let dy = copy.bounds.y0 - shape.bounds.y0;
    let offset = dx.hypot(dy);
    (flat
        && same_kind
        && copy.shadow.is_none()
        && shape.shadow.is_none()
        && shape.fill.is_some()
        && copy.segments.len() == shape.segments.len()
        && (copy.bounds.width() - shape.bounds.width()).abs() < 0.1
        && (copy.bounds.height() - shape.bounds.height()).abs() < 0.1
        && offset > 0.1
        && offset <= MOST)
        .then_some(Shadow {
            dx,
            dy,
            blur: 0.0,
            color: *color,
        })
}

fn shape_cell(shape: &Shape, id: String) -> Cell {
    let fill = fill_style(shape.fill.as_ref());
    let stroke = format!(
        "{}{}",
        stroke_style(shape.stroke.as_ref()),
        shadow_style(shape.shadow.as_ref())
    );
    if let Some(route) = edge_points(shape) {
        return Cell::Edge(Edge {
            group: None,
            id,
            points: route.points,
            style: format!(
                "html=1;rounded={};edgeStyle=none;{stroke}",
                u8::from(route.rounded)
            ),
            curved: route.curved,
            arrow_start: shape
                .stroke
                .as_ref()
                .is_some_and(|stroke| stroke.arrow_start),
            arrow_end: shape.stroke.as_ref().is_some_and(|stroke| stroke.arrow_end),
            open_start: false,
            open_end: false,
            start_marker: shape
                .stroke
                .as_ref()
                .filter(|stroke| stroke.arrow_start)
                .map(|stroke| stroke.start_marker),
            end_marker: shape
                .stroke
                .as_ref()
                .filter(|stroke| stroke.arrow_end)
                .map(|stroke| stroke.end_marker),
            line_width: shape.stroke.as_ref().map_or(1.0, |stroke| px(stroke.width)),
        });
    }
    let base = match shape.kind {
        ShapeKind::Rect => "rounded=0;whiteSpace=wrap;html=1;".to_owned(),
        ShapeKind::RoundRect(radius) => format!(
            "rounded=1;absoluteArcSize=1;arcSize={};whiteSpace=wrap;html=1;",
            px(radius * 2.0)
        ),
        ShapeKind::Ellipse => "ellipse;whiteSpace=wrap;html=1;".to_owned(),
        ShapeKind::Line | ShapeKind::Path => format!(
            "shape=stencil({});whiteSpace=wrap;html=1;",
            stencil(
                &shape.segments,
                &shape.bounds,
                shape.fill.is_some(),
                shape.stroke.is_some()
            )
        ),
    };
    Cell::Vertex(Vertex {
        group: None,
        id,
        bounds: shape.bounds,
        style: format!("{base}{fill}{stroke}"),
        label: None,
        label_style: String::new(),
        corners: shape
            .segments
            .iter()
            .filter_map(|segment| match segment {
                Segment::Move(point) | Segment::Line(point) | Segment::Cubic(_, _, point) => {
                    Some(*point)
                }
                Segment::Close => None,
            })
            .collect(),
        attachable: matches!(
            shape.kind,
            ShapeKind::Rect | ShapeKind::RoundRect(_) | ShapeKind::Ellipse | ShapeKind::Path
        ) && shape.fill.is_some()
            && shape.bounds.width() > 2.0
            && shape.bounds.height() > 2.0,
    })
}

/// The points of an unfilled open outline that reads as a connector: straight
/// segments, or a run of curves, which draw.io draws through waypoints fitted
/// to them (see `curve_waypoints`).
struct Route {
    points: Vec<Point>,
    curved: bool,
    rounded: bool,
}

/// The longest chord a curve between two straight runs may span and still
/// be taken as a rounded corner of the route.
const CORNER_CHORD: f64 = 30.0;

fn edge_points(shape: &Shape) -> Option<Route> {
    if shape.fill.is_some() || shape.stroke.is_none() {
        return None;
    }
    let mut points = Vec::new();
    let mut curved = false;
    let mut rounded = false;
    let segments = &shape.segments;
    for (index, segment) in segments.iter().enumerate() {
        match segment {
            Segment::Move(point) if index == 0 => points.push(*point),
            Segment::Line(point) => points.push(*point),
            Segment::Cubic(first, second, end)
                if !curved
                    && index > 1
                    && matches!(segments.get(index + 1), Some(Segment::Line(_)))
                    && matches!(segments[index - 1], Segment::Line(_)) =>
            {
                // A quadratic corner between two straight runs, which is how
                // draw.io and others round a route's corners: its control
                // point is the corner the route turns at.
                let from = *points.last()?;
                let corner = Point {
                    x: from.x + (first.x - from.x) * 1.5,
                    y: from.y + (first.y - from.y) * 1.5,
                };
                let back = Point {
                    x: end.x + (second.x - end.x) * 1.5,
                    y: end.y + (second.y - end.y) * 1.5,
                };
                let chord = (end.x - from.x).hypot(end.y - from.y);
                if (corner.x - back.x).hypot(corner.y - back.y) > 0.5 || chord > CORNER_CHORD {
                    return None;
                }
                rounded = true;
                // The straight run's end is where the curve starts, on the
                // way to the corner: the corner alone is the waypoint.
                if points.len() >= 2 {
                    points.pop();
                }
                points.push(corner);
            }
            Segment::Cubic(..)
                if !curved
                    && !rounded
                    && index == 1
                    && segments[1..]
                        .iter()
                        .all(|segment| matches!(segment, Segment::Cubic(..))) =>
            {
                curved = true;
                let start = *points.last()?;
                let mut pieces = Vec::new();
                let mut from = start;
                for segment in &segments[1..] {
                    if let Segment::Cubic(first, second, end) = segment {
                        pieces.push([from, *first, *second, *end]);
                        from = *end;
                    }
                }
                points = curve_waypoints(&pieces);
                break;
            }
            _ => return None,
        }
    }
    (points.len() >= 2).then_some(Route {
        points,
        curved,
        rounded,
    })
}

/// How far, in points, draw.io's drawing of a curved connector may stray from
/// the curve it was fitted to: three quarters of a pixel.
const CURVE_TOLERANCE: f64 = 0.75 / PIXELS_PER_POINT;
/// The most waypoints a curve is given before it is left at the closest fit.
const MAX_CURVE_WAYPOINTS: usize = 16;

fn cubic_point(piece: &[Point; 4], t: f64) -> Point {
    let u = 1.0 - t;
    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    Point {
        x: a * piece[0].x + b * piece[1].x + c * piece[2].x + d * piece[3].x,
        y: a * piece[0].y + b * piece[1].y + c * piece[2].y + d * piece[3].y,
    }
}

/// A point of a run of cubic pieces, with `t` from 0 to 1 over the whole run.
fn run_point(pieces: &[[Point; 4]], t: f64) -> Point {
    let scaled = t.clamp(0.0, 1.0) * pieces.len() as f64;
    let index = (scaled.floor() as usize).min(pieces.len() - 1);
    cubic_point(&pieces[index], scaled - index as f64)
}

/// What draw.io draws for a curved connector through `points`: a quadratic
/// from the start to the midpoint of the first two waypoints, quadratics
/// between the midpoints of the following ones, and a straight end from the
/// last midpoint, sampled as a polyline.
fn drawio_curve(points: &[Point]) -> Vec<Point> {
    const STEPS: usize = 16;
    let mid = |a: Point, b: Point| Point {
        x: f64::midpoint(a.x, b.x),
        y: f64::midpoint(a.y, b.y),
    };
    let mut out = vec![points[0]];
    let mut current = points[0];
    for index in 1..points.len() - 1 {
        let (control, end) = (points[index], mid(points[index], points[index + 1]));
        for step in 1..=STEPS {
            let t = step as f64 / STEPS as f64;
            let u = 1.0 - t;
            out.push(Point {
                x: u * u * current.x + 2.0 * u * t * control.x + t * t * end.x,
                y: u * u * current.y + 2.0 * u * t * control.y + t * t * end.y,
            });
        }
        current = end;
    }
    out.push(points[points.len() - 1]);
    out
}

fn segment_distance(point: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        (((point.x - a.x) * dx + (point.y - a.y) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (point.x - a.x - t * dx).hypot(point.y - a.y - t * dy)
}

/// The farthest a sample of the curve lies from draw.io's drawing of it.
fn curve_error(pieces: &[[Point; 4]], points: &[Point]) -> f64 {
    let drawn = drawio_curve(points);
    let samples = 32 * pieces.len();
    (0..=samples)
        .map(|step| {
            let point = run_point(pieces, step as f64 / samples as f64);
            drawn
                .windows(2)
                .map(|pair| segment_distance(point, pair[0], pair[1]))
                .fold(f64::INFINITY, f64::min)
        })
        .fold(0.0, f64::max)
}

/// Waypoints for a curved draw.io connector that follows a run of cubic
/// pieces. draw.io does not draw a curved connector through its waypoints as
/// Bézier control points: each waypoint is the control point of a quadratic
/// between the midpoints of its neighbours, and the last half leg is
/// straight. So the waypoints are solved for, as the fewest that keep that
/// drawing within `CURVE_TOLERANCE` of the curve: the middle of each
/// quadratic, `(w[i-1] + 6 w[i] + w[i+1]) / 8`, is placed on the curve.
fn curve_waypoints(pieces: &[[Point; 4]]) -> Vec<Point> {
    let start = pieces[0][0];
    let end = pieces[pieces.len() - 1][3];
    let mut best = Vec::new();
    for count in 2..=MAX_CURVE_WAYPOINTS {
        let targets = (1..=count)
            .map(|index| run_point(pieces, (index as f64 - 0.5) / (count as f64 + 0.25)))
            .collect::<Vec<_>>();
        let mut waypoints = targets.clone();
        for _ in 0..200 {
            let previous = waypoints.clone();
            for index in 0..count {
                let target = targets[index];
                let right = previous.get(index + 1).copied().unwrap_or(end);
                waypoints[index] = if index == 0 {
                    Point {
                        x: (8.0 * target.x - 2.0 * start.x - right.x) / 5.0,
                        y: (8.0 * target.y - 2.0 * start.y - right.y) / 5.0,
                    }
                } else {
                    let left = previous[index - 1];
                    Point {
                        x: (8.0 * target.x - left.x - right.x) / 6.0,
                        y: (8.0 * target.y - left.y - right.y) / 6.0,
                    }
                };
            }
        }
        best = std::iter::once(start)
            .chain(waypoints)
            .chain(std::iter::once(end))
            .collect();
        if curve_error(pieces, &best) <= CURVE_TOLERANCE {
            break;
        }
    }
    best
}

/// A small filled triangle at the end of a connector is its arrowhead: draw
/// it as the connector's arrow rather than as a shape of its own.
fn merge_arrowheads(cells: &mut Vec<Cell>) {
    let mut remove = Vec::new();
    let triangles = cells
        .iter()
        .enumerate()
        .filter_map(|(index, cell)| match cell {
            Cell::Vertex(vertex)
                if vertex.style.starts_with("shape=stencil(")
                    && vertex.label.is_none()
                    && vertex.style.contains("fillColor=#") =>
            {
                let size = vertex.bounds.width().max(vertex.bounds.height());
                (size < 16.0).then(|| (index, vertex.bounds, vertex.corners.clone()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    for (index, bounds, corners) in triangles {
        let center = Point {
            x: (bounds.x0 + bounds.x1) / 2.0,
            y: (bounds.y0 + bounds.y1) / 2.0,
        };
        let reach = bounds.width().max(bounds.height());
        for cell in cells.iter_mut() {
            let Cell::Edge(edge) = cell else { continue };
            let end = edge.points[edge.points.len() - 1];
            let start = edge.points[0];
            let distance = |point: Point| (point.x - center.x).hypot(point.y - center.y);
            // The arrow's tip is the corner farthest back along the line,
            // measured from the point before its end.
            let tip = |from: Point| {
                corners
                    .iter()
                    .copied()
                    .max_by(|a, b| {
                        let da = (a.x - from.x).hypot(a.y - from.y);
                        let db = (b.x - from.x).hypot(b.y - from.y);
                        da.total_cmp(&db)
                    })
                    .unwrap_or(from)
            };
            if !edge.arrow_end && distance(end) <= reach {
                edge.arrow_end = true;
                let last = edge.points.len() - 1;
                edge.points[last] = tip(edge.points[last - 1]);
                remove.push(index);
                break;
            }
            if !edge.arrow_start && distance(start) <= reach {
                edge.arrow_start = true;
                edge.points[0] = tip(edge.points[1]);
                remove.push(index);
                break;
            }
        }
    }
    remove.sort_unstable();
    for index in remove.into_iter().rev() {
        cells.remove(index);
    }
}

/// A short two-stroke "V" whose point touches the end of a connector, in the
/// connector's colour, is that connector's open arrowhead.
fn merge_open_arrowheads(cells: &mut Vec<Cell>) {
    const REACH: f64 = 12.0;
    let colour = |style: &str| {
        style
            .split(';')
            .find(|part| part.starts_with("strokeColor="))
            .map(str::to_owned)
    };
    let heads = cells
        .iter()
        .enumerate()
        .filter_map(|(index, cell)| match cell {
            Cell::Edge(edge)
                if edge.points.len() == 3
                    && !edge.arrow_start
                    && !edge.arrow_end
                    && !edge.curved
                    && edge.points.windows(2).all(|pair| {
                        let length = (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y);
                        length > 0.5 && length < REACH
                    }) =>
            {
                Some((index, edge.points[1], colour(&edge.style)))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut remove = Vec::new();
    for (index, tip, head_colour) in heads {
        let close = |point: Point| (point.x - tip.x).hypot(point.y - tip.y) <= 1.5;
        for (other, cell) in cells.iter_mut().enumerate() {
            let Cell::Edge(edge) = cell else { continue };
            if other == index || remove.contains(&other) || colour(&edge.style) != head_colour {
                continue;
            }
            let last = edge.points.len() - 1;
            if !edge.arrow_end && close(edge.points[last]) {
                edge.arrow_end = true;
                edge.open_end = true;
                edge.points[last] = tip;
                remove.push(index);
                break;
            }
            if !edge.arrow_start && close(edge.points[0]) {
                edge.arrow_start = true;
                edge.open_start = true;
                edge.points[0] = tip;
                remove.push(index);
                break;
            }
        }
    }
    remove.sort_unstable();
    for index in remove.into_iter().rev() {
        cells.remove(index);
    }
}

/// Lines of one label that the drawing set as separate `<text>` elements,
/// one under the other on the same centre and in the same style, become one
/// text cell, so a shape takes the whole label rather than its first line.
fn merge_stacked_text(cells: &mut Vec<Cell>) {
    let centred = |vertex: &Vertex| {
        vertex.style.starts_with("text;")
            && vertex.style.contains("align=center")
            && !vertex.style.contains("rotation=")
    };
    let mut index = 1;
    while index < cells.len() {
        let joins = match (&cells[index - 1], &cells[index]) {
            (Cell::Vertex(above), Cell::Vertex(below)) => {
                let middle = |bounds: &Bounds| (bounds.x0 + bounds.x1) / 2.0;
                centred(above)
                    && centred(below)
                    && above.style == below.style
                    && (middle(&above.bounds) - middle(&below.bounds)).abs() <= 1.0
                    && (below.bounds.y0 - above.bounds.y1).abs() <= below.bounds.height() * 0.25
            }
            _ => false,
        };
        if !joins {
            index += 1;
            continue;
        }
        let Cell::Vertex(below) = cells.remove(index) else {
            unreachable!("checked above")
        };
        if let Cell::Vertex(above) = &mut cells[index - 1] {
            let label = above.label.get_or_insert_with(String::new);
            label.push_str("<br>");
            label.push_str(below.label.as_deref().unwrap_or(""));
            above.bounds = Bounds {
                x0: above.bounds.x0.min(below.bounds.x0),
                y0: above.bounds.y0,
                x1: above.bounds.x1.max(below.bounds.x1),
                y1: below.bounds.y1,
            };
        }
    }
}

/// Centred text that sits inside a shape becomes that shape's label, so it
/// moves and resizes with it.
fn attach_labels(cells: &mut Vec<Cell>) {
    let mut index = 0;
    while index < cells.len() {
        let Cell::Vertex(text) = &cells[index] else {
            index += 1;
            continue;
        };
        if !text.style.starts_with("text;") || !text.style.contains("align=center") {
            index += 1;
            continue;
        }
        let center = Point {
            x: (text.bounds.x0 + text.bounds.x1) / 2.0,
            y: (text.bounds.y0 + text.bounds.y1) / 2.0,
        };
        let height = text.bounds.height();
        // The topmost shape under the text whose middle the text sits on.
        let host = (0..index).rev().find(|candidate| match &cells[*candidate] {
            Cell::Vertex(vertex) => {
                let middle_x = (vertex.bounds.x0 + vertex.bounds.x1) / 2.0;
                let middle_y = (vertex.bounds.y0 + vertex.bounds.y1) / 2.0;
                vertex.attachable
                    && vertex.label.is_none()
                    && (center.x - middle_x).abs() <= vertex.bounds.width() * 0.1
                    && (center.y - middle_y).abs() <= vertex.bounds.height() * 0.2
                    && height <= vertex.bounds.height() * 1.2
            }
            Cell::Edge(_) => false,
        });
        let Some(host) = host else {
            index += 1;
            continue;
        };
        let Cell::Vertex(text) = cells.remove(index) else {
            unreachable!("checked above")
        };
        if let Cell::Vertex(vertex) = &mut cells[host] {
            // The drawing set the line breaks; keep them rather than rewrap
            // to the shape's width.
            vertex.style = vertex
                .style
                .replace("whiteSpace=wrap;", "whiteSpace=nowrap;");
            vertex.label = text.label;
            vertex.label_style = label_style(&text.style);
        }
    }
}

/// The font part of a text cell's style, for a shape that takes over its
/// label.
fn label_style(style: &str) -> String {
    style
        .split(';')
        .filter(|part| {
            [
                "fontSize=",
                "fontFamily=",
                "fontColor=",
                "fontStyle=",
                "textOpacity=",
            ]
            .iter()
            .any(|prefix| part.starts_with(prefix))
        })
        .map(|part| format!("{part};"))
        .collect()
}

fn attached_to(vertices: &[(String, Bounds)], point: Point) -> Option<String> {
    let tolerance = ATTACH_DISTANCE / PIXELS_PER_POINT;
    vertices
        .iter()
        .rev()
        .find(|(_, bounds)| {
            let inside_outer = point.x >= bounds.x0 - tolerance
                && point.x <= bounds.x1 + tolerance
                && point.y >= bounds.y0 - tolerance
                && point.y <= bounds.y1 + tolerance;
            let inside_inner = point.x > bounds.x0 + tolerance
                && point.x < bounds.x1 - tolerance
                && point.y > bounds.y0 + tolerance
                && point.y < bounds.y1 - tolerance;
            inside_outer && !inside_inner
        })
        .map(|(id, _)| id.clone())
}

fn text_vertex(text: &TextBlock, id: String) -> Vertex {
    let first = &text.lines[0];
    let size = text
        .lines
        .iter()
        .map(TextLine::max_size)
        .fold(1.0, f64::max);
    let width = text
        .lines
        .iter()
        .map(TextLine::estimated_width)
        .fold(0.0, f64::max)
        * 1.04
        + size * 0.2;
    let height = size * LINE_HEIGHT * text.lines.len() as f64;
    // With `spacing=0` draw.io sets the text at the box's own edge, so the
    // box starts (or ends) where the line does.
    let left = match first.anchor {
        Anchor::Start => 0.0,
        Anchor::Middle => -width / 2.0,
        Anchor::End => -width,
    };
    let top = -first.max_size() * BASELINE_OFFSET;
    let (sin, cos) = text.rotation.to_radians().sin_cos();
    let local = (left + width / 2.0, top + height / 2.0);
    let center = Point {
        x: first.origin.x + local.0 * cos - local.1 * sin,
        y: first.origin.y + local.0 * sin + local.1 * cos,
    };
    let bounds = Bounds {
        x0: center.x - width / 2.0,
        y0: center.y - height / 2.0,
        x1: center.x + width / 2.0,
        y1: center.y + height / 2.0,
    };
    let run = &first.runs[0];
    let align = match first.anchor {
        Anchor::Start => "left",
        Anchor::Middle => "center",
        Anchor::End => "right",
    };
    let font_style =
        u8::from(run.bold) | (u8::from(run.italic) << 1) | (u8::from(run.underline) << 2);
    let mut style = format!(
        "text;html=1;strokeColor=none;fillColor=none;align={align};verticalAlign=middle;whiteSpace=nowrap;overflow=visible;spacing=0;fontSize={};fontFamily={};fontColor=#{};fontStyle={font_style};",
        px(run.size),
        run.family.replace(';', ""),
        run.color.hex()
    );
    if run.color.a < 0.999 {
        style.push_str(&format!("textOpacity={};", (run.color.a * 100.0).round()));
    }
    if text.rotation.abs() > 0.01 {
        style.push_str(&format!(
            "rotation={};",
            (text.rotation * 100.0).round() / 100.0
        ));
    }
    let label = text
        .lines
        .iter()
        .map(|line| {
            line.runs
                .iter()
                .map(|part| {
                    let mut html = escape_text(&part.text);
                    if part.bold != run.bold {
                        html = if part.bold {
                            format!("<b>{html}</b>")
                        } else {
                            format!("<span style=\"font-weight:normal\">{html}</span>")
                        };
                    }
                    if part.italic != run.italic {
                        html = if part.italic {
                            format!("<i>{html}</i>")
                        } else {
                            format!("<span style=\"font-style:normal\">{html}</span>")
                        };
                    }
                    if part.color != run.color
                        || (part.size - run.size).abs() > 0.01
                        || part.family != run.family
                    {
                        html = format!(
                            "<span style=\"color:#{};font-size:{}px;font-family:{}\">{html}</span>",
                            part.color.hex(),
                            px(part.size),
                            escape_text(&part.family).replace('"', "'")
                        );
                    }
                    html
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("<br>");
    Vertex {
        group: None,
        id,
        bounds,
        style,
        label: Some(label),
        label_style: String::new(),
        attachable: false,
        corners: Vec::new(),
    }
}

fn image_vertex(image: &ImageItem, id: String) -> Vertex {
    let (data, format) = drawn_image(image);
    let encoded = base64::engine::general_purpose::STANDARD.encode(&data);
    let mut style = format!(
        "shape=image;html=1;imageAspect=0;image=data:{},{encoded};{}",
        format.mime(),
        shadow_style(image.shadow.as_ref())
    );
    if image.rotation.abs() > 0.01 {
        style.push_str(&format!(
            "rotation={};",
            (image.rotation * 100.0).round() / 100.0
        ));
    }
    if image.opacity < 0.999 {
        style.push_str(&format!("opacity={};", (image.opacity * 100.0).round()));
    }
    Vertex {
        group: None,
        id,
        bounds: Bounds {
            x0: image.center.x - image.width / 2.0,
            y0: image.center.y - image.height / 2.0,
            x1: image.center.x + image.width / 2.0,
            y1: image.center.y + image.height / 2.0,
        },
        style,
        label: None,
        label_style: String::new(),
        attachable: true,
        corners: Vec::new(),
    }
}

/// The outline a pattern-filled shape drew around its image, as a shape of
/// its own over the image cell.
fn image_outline(image: &ImageItem) -> Option<Shape> {
    let stroke = image.outline.as_deref()?.clone();
    Some(Shape {
        id: None,
        kind: match image.geometry {
            ImageGeometry::Rect => ShapeKind::Rect,
            ImageGeometry::RoundRect(radius) => ShapeKind::RoundRect(radius),
            ImageGeometry::Ellipse => ShapeKind::Ellipse,
        },
        segments: Vec::new(),
        bounds: image.bounds(),
        fill: None,
        stroke: Some(stroke),
        shadow: None,
    })
}

/// Images larger than this many pixels are placed uncropped rather than
/// decoded and cut.
const MAX_CUT_PIXELS: u64 = 40_000_000;

/// The pixels an image cell shows. A draw.io image cell has no crop and no
/// outline of its own, so a cropped image, or one cut to a rounded rectangle
/// or an ellipse, is cut here and stored as a PNG with the corners
/// transparent. An image that cannot be decoded is placed whole.
fn drawn_image(image: &ImageItem) -> (std::borrow::Cow<'_, [u8]>, ImageFormat) {
    use std::borrow::Cow;
    let whole = (Cow::Borrowed(image.data.as_slice()), image.format);
    if image.crop.is_none() && image.geometry == ImageGeometry::Rect {
        return whole;
    }
    let Ok(decoded) = image::load_from_memory(&image.data) else {
        return whole;
    };
    let (width, height) = (decoded.width(), decoded.height());
    if u64::from(width) * u64::from(height) > MAX_CUT_PIXELS || width == 0 || height == 0 {
        return whole;
    }
    let [left, top, right, bottom] = image.crop.unwrap_or([0.0; 4]);
    let x0 = ((left * f64::from(width)).round() as u32).min(width - 1);
    let y0 = ((top * f64::from(height)).round() as u32).min(height - 1);
    let x1 = (((1.0 - right) * f64::from(width)).round() as u32).clamp(x0 + 1, width);
    let y1 = (((1.0 - bottom) * f64::from(height)).round() as u32).clamp(y0 + 1, height);
    let mut cut = decoded.crop_imm(x0, y0, x1 - x0, y1 - y0).into_rgba8();
    let (cut_width, cut_height) = (f64::from(cut.width()), f64::from(cut.height()));
    // Distance outside the outline, in pixels; negative inside.
    let outside: Box<dyn Fn(f64, f64) -> f64> = match image.geometry {
        ImageGeometry::Rect => Box::new(|_, _| -1.0),
        ImageGeometry::Ellipse => {
            let (rx, ry) = (cut_width / 2.0, cut_height / 2.0);
            Box::new(move |x, y| {
                let (nx, ny) = ((x - rx) / rx, (y - ry) / ry);
                (nx.hypot(ny) - 1.0) * rx.min(ry)
            })
        }
        ImageGeometry::RoundRect(radius) => {
            let scale = cut_width / image.width.max(1e-9);
            let radius = (radius * scale).min(cut_width / 2.0).min(cut_height / 2.0);
            Box::new(move |x, y| {
                let dx = (radius - x).max(x - (cut_width - radius)).max(0.0);
                let dy = (radius - y).max(y - (cut_height - radius)).max(0.0);
                if dx > 0.0 && dy > 0.0 {
                    dx.hypot(dy) - radius
                } else {
                    -1.0
                }
            })
        }
    };
    for (x, y, pixel) in cut.enumerate_pixels_mut() {
        let coverage = (0.5 - outside(f64::from(x) + 0.5, f64::from(y) + 0.5)).clamp(0.0, 1.0);
        if coverage < 1.0 {
            pixel.0[3] = (f64::from(pixel.0[3]) * coverage).round() as u8;
        }
    }
    let mut png = Vec::new();
    if image::DynamicImage::ImageRgba8(cut)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .is_err()
    {
        return whole;
    }
    (Cow::Owned(png), ImageFormat::Png)
}

fn picture_vertex(picture: &Picture, id: String) -> Vertex {
    let encoded = base64::engine::general_purpose::STANDARD.encode(&picture.svg);
    Vertex {
        group: None,
        id,
        bounds: picture.bounds,
        style: format!("shape=image;html=1;imageAspect=0;image=data:image/svg+xml,{encoded};"),
        label: None,
        label_style: String::new(),
        attachable: false,
        corners: Vec::new(),
    }
}

/// An inline draw.io stencil tracing `segments` inside `bounds`, packed the
/// way draw.io packs one: URI-encoded, raw-deflated, base64.
fn stencil(segments: &[Segment], bounds: &Bounds, filled: bool, stroked: bool) -> String {
    let width = px(bounds.width()).max(0.01);
    let height = px(bounds.height()).max(0.01);
    let local = |point: &Point| {
        (
            ((px(point.x - bounds.x0)) * 100.0).round() / 100.0,
            ((px(point.y - bounds.y0)) * 100.0).round() / 100.0,
        )
    };
    let mut path = String::new();
    for segment in segments {
        match segment {
            Segment::Move(point) => {
                let (x, y) = local(point);
                path.push_str(&format!(r#"<move x="{x}" y="{y}"/>"#));
            }
            Segment::Line(point) => {
                let (x, y) = local(point);
                path.push_str(&format!(r#"<line x="{x}" y="{y}"/>"#));
            }
            Segment::Cubic(first, second, end) => {
                let (x1, y1) = local(first);
                let (x2, y2) = local(second);
                let (x3, y3) = local(end);
                path.push_str(&format!(
                    r#"<curve x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}" x3="{x3}" y3="{y3}"/>"#
                ));
            }
            Segment::Close => path.push_str("<close/>"),
        }
    }
    let paint = match (filled, stroked) {
        (true, true) => "<fillstroke/>",
        (true, false) => "<fill/>",
        _ => "<stroke/>",
    };
    let xml = format!(
        r#"<shape w="{width}" h="{height}" aspect="variable" strokewidth="inherit"><connections/><background><path>{path}</path></background><foreground>{paint}</foreground></shape>"#
    );
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    let encoded = uri_encode(&xml);
    // Writing to a vector cannot fail.
    encoder
        .write_all(encoded.as_bytes())
        .expect("deflate to memory");
    let packed = encoder.finish().expect("deflate to memory");
    base64::engine::general_purpose::STANDARD.encode(packed)
}

/// `encodeURIComponent`, which draw.io applies before it deflates.
fn uri_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len() * 2);
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn packs_stencils_the_way_drawio_unpacks_them() {
        let segments = [
            Segment::Move(Point { x: 0.0, y: 0.0 }),
            Segment::Line(Point { x: 3.0, y: 0.0 }),
            Segment::Close,
        ];
        let bounds = Bounds {
            x0: 0.0,
            y0: 0.0,
            x1: 3.0,
            y1: 3.0,
        };
        let packed = stencil(&segments, &bounds, true, false);
        let raw = base64::engine::general_purpose::STANDARD
            .decode(packed)
            .unwrap();
        let mut inflated = String::new();
        flate2::read::DeflateDecoder::new(raw.as_slice())
            .read_to_string(&mut inflated)
            .unwrap();
        let xml = crate::drawio::percent_decode(&inflated).unwrap();
        assert!(xml.starts_with(r#"<shape w="4" h="4""#), "{xml}");
        assert!(xml.contains(r#"<line x="4" y="0"/>"#), "{xml}");
    }
}
