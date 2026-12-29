//! Expands the entities of a drawing, block references included, into what
//! is drawn: outlines, areas and texts in drawing units, each with the
//! layer, color, line type and weight it ends up with.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::f64::consts::TAU;
use std::rc::Rc;
use std::sync::Arc;

use super::curve::{Point, Segment, Subpath, bulge_segment};
use super::geometry::{BBox, deg_to_rad};
use super::hatch;
use super::plot_style::{PlotTable, printed, split_index};
use super::text::{Fonts, Layout, Setting, layout_mtext, layout_text};
use super::types::{
    BY_BLOCK, BlockClip, DxfDocument, Entity, HatchBoundary, HatchGradient, HatchLine,
    LINE_WEIGHT_BY_BLOCK, Layer, LwVertex, Viewport,
};
use crate::cad::nurbs::{NurbsCurve, Point3};
use crate::ir::{IDENTITY, Matrix, compose, transform_point};

pub(super) const MAX_BLOCK_RECURSION: usize = 16;
/// Entities drawn from block definitions, counted over every INSERT. Nested
/// blocks multiply: ten inserts per level over eight levels is 10^8 entities
/// from a file of a few kilobytes, so expansion stops at this budget.
pub(super) const MAX_BLOCK_EXPANSIONS: usize = 1_000_000;
/// The weight AutoCAD gives a line whose weight is "Default", in millimetres.
const DEFAULT_LINE_WEIGHT: f64 = 0.25;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Width {
    /// A line weight, in millimetres on paper whatever the scale.
    Weight(f64),
    /// The width of a polyline, in drawing units.
    Units(f64),
}

/// A line type as one entity uses it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct LineStyle {
    pub name: Rc<str>,
    pub scale: f64,
}

pub(super) enum Shape {
    Stroke {
        paths: Vec<Subpath>,
        width: Width,
        line: Option<LineStyle>,
        /// The pattern runs through the corners.
        through_corners: bool,
    },
    Fill {
        paths: Vec<Subpath>,
        opacity: f64,
        gradient: Option<HatchGradient>,
    },
    /// The dashes of a hatch pattern.
    Hatch {
        dashes: Vec<(Point, Point)>,
        weight: f64,
    },
    Text {
        layout: Layout,
        /// From the text's own axes to drawing units.
        matrix: Matrix,
        /// Of the strokes of a shape font.
        weight: f64,
    },
    Marker {
        at: Point,
        weight: f64,
    },
    Picture {
        href: Arc<str>,
        /// In pixels.
        size: (f64, f64),
        /// From pixels, with y down, to drawing units.
        matrix: Matrix,
        opacity: f64,
    },
    Ray {
        start: Point,
        direction: Point,
        both_ways: bool,
        weight: f64,
        line: Option<LineStyle>,
    },
}

/// The part of a block reference or of a picture that is shown.
pub(super) struct Clip {
    /// In drawing units. What lies in an odd number of them is shown.
    pub paths: Vec<Subpath>,
    /// Cuts away more.
    pub parent: Option<Rc<Clip>>,
}

impl Clip {
    fn narrow(&self, bbox: &mut BBox) {
        let mut own = BBox::new();
        for path in &self.paths {
            path.add_to(&mut own);
        }
        bbox.min_x = bbox.min_x.max(own.min_x);
        bbox.min_y = bbox.min_y.max(own.min_y);
        bbox.max_x = bbox.max_x.min(own.max_x);
        bbox.max_y = bbox.max_y.min(own.max_y);
        if let Some(parent) = &self.parent {
            parent.narrow(bbox);
        }
    }
}

pub(super) struct Item {
    pub layer: Rc<str>,
    pub color: Rc<str>,
    pub shape: Shape,
    pub clip: Option<Rc<Clip>>,
}

impl Item {
    /// Where the item shows, in drawing units; not valid when it does not.
    pub(super) fn bounds(&self) -> BBox {
        let mut bbox = BBox::new();
        self.add_shape_to(&mut bbox);
        if let Some(clip) = &self.clip {
            clip.narrow(&mut bbox);
        }
        bbox
    }

    pub(super) fn add_to(&self, bbox: &mut BBox) {
        let own = self.bounds();
        if own.is_valid() {
            bbox.update(own.min_x, own.min_y);
            bbox.update(own.max_x, own.max_y);
        }
    }

    fn add_shape_to(&self, bbox: &mut BBox) {
        match &self.shape {
            Shape::Stroke { paths, .. } | Shape::Fill { paths, .. } => {
                for path in paths {
                    path.add_to(bbox);
                }
            }
            // The area a pattern fills is the outline that is drawn as well,
            // or at least where its dashes end.
            Shape::Hatch { dashes, .. } => {
                for (start, end) in dashes {
                    bbox.update(start.0, start.1);
                    bbox.update(end.0, end.1);
                }
            }
            Shape::Text { layout, matrix, .. } => {
                let [left, bottom, right, top] = layout.bounds;
                for (x, y) in [(left, bottom), (right, bottom), (right, top), (left, top)] {
                    let (x, y) = transform_point(*matrix, x, y);
                    bbox.update(x, y);
                }
            }
            Shape::Picture { size, matrix, .. } => {
                for (x, y) in [(0.0, 0.0), (size.0, 0.0), *size, (0.0, size.1)] {
                    let (x, y) = transform_point(*matrix, x, y);
                    bbox.update(x, y);
                }
            }
            Shape::Marker { at, .. } => bbox.update(at.0, at.1),
            Shape::Ray { start, .. } => bbox.update(start.0, start.1),
        }
    }

    pub(super) fn is_area(&self) -> bool {
        matches!(self.shape, Shape::Fill { .. } | Shape::Picture { .. })
    }

    /// Gives the item the color and the weight it is printed with.
    fn print(&mut self, table: Option<&PlotTable>) {
        let (color, own_weight) = printed(table, &self.color);
        if *color != *self.color {
            self.color = color.into();
        }
        match &mut self.shape {
            Shape::Stroke {
                width: Width::Weight(weight),
                ..
            }
            | Shape::Hatch { weight, .. }
            | Shape::Marker { weight, .. }
            | Shape::Ray { weight, .. } => *weight = own_weight.unwrap_or(*weight),
            Shape::Fill {
                gradient: Some(gradient),
                ..
            } => {
                for color in &mut gradient.colors {
                    color.truncate(split_index(color).0.len());
                }
            }
            Shape::Text { layout, weight, .. } => {
                *weight = own_weight.unwrap_or(*weight);
                for run in layout.pieces.iter_mut().flat_map(|piece| &mut piece.runs) {
                    if let Some(color) = &mut run.color {
                        *color = printed(table, color).0;
                    }
                }
            }
            _ => {}
        }
    }
}

/// What the contents of a block take over from the reference to it.
#[derive(Clone)]
struct Frame {
    matrix: Matrix,
    /// The layer of the reference, for what lies on layer 0 of the block.
    layer: Option<Rc<LayerInfo>>,
    color: Rc<str>,
    weight: f64,
    linetype: Option<Rc<str>>,
    clip: Option<Rc<Clip>>,
    depth: usize,
}

struct LayerInfo {
    name: Rc<str>,
    layer: Layer,
    color: Rc<str>,
    linetype: Option<Rc<str>>,
}

/// Remarks for the reader of the drawing, gathered over all entities.
#[derive(Default)]
pub(super) struct Findings {
    pub nested_too_deep: bool,
    pub out_of_budget: bool,
    pub dense_hatches: usize,
    pub undefined_hatches: BTreeSet<String>,
    pub bare_dimensions: usize,
    pub external_blocks: BTreeSet<String>,
    pub missing_pictures: BTreeSet<String>,
    pub unplotted_layers: BTreeSet<String>,
    pub gradients: bool,
    pub malformed_stack: bool,
}

pub(super) struct Collector<'a> {
    document: &'a DxfDocument,
    pub fonts: Fonts<'a>,
    layers: HashMap<String, Rc<LayerInfo>>,
    /// Layers a viewport does not show, in upper case.
    hidden: HashSet<String>,
    open_blocks: Vec<String>,
    budget: usize,
    /// The plot styles the page is printed with.
    plot_table: Option<&'a PlotTable>,
    pub findings: Findings,
    pub items: Vec<Item>,
}

fn linetype_name(name: &str) -> Option<Rc<str>> {
    (!name.is_empty() && !name.eq_ignore_ascii_case("CONTINUOUS")).then(|| Rc::from(name))
}

impl<'a> Collector<'a> {
    pub(super) fn new(document: &'a DxfDocument, plot_style: Option<&str>) -> Self {
        Self {
            plot_table: plot_style
                .and_then(|name| document.plot_tables.get(name))
                .and_then(Option::as_ref),
            document,
            fonts: Fonts::new(document),
            layers: HashMap::new(),
            hidden: HashSet::new(),
            open_blocks: Vec::new(),
            budget: MAX_BLOCK_EXPANSIONS,
            findings: Findings::default(),
            items: Vec::new(),
        }
    }

    /// Expands entities that stand in a space of the drawing.
    pub(super) fn collect(&mut self, entities: &[Entity]) {
        let frame = Frame {
            matrix: IDENTITY,
            layer: None,
            color: "#000000".into(),
            weight: DEFAULT_LINE_WEIGHT,
            linetype: None,
            clip: None,
            depth: 0,
        };
        let before = self.items.len();
        for entity in entities {
            self.entity(entity, &frame);
        }
        for item in &mut self.items[before..] {
            item.print(self.plot_table);
        }
    }

    /// What a viewport shows of model space.
    pub(super) fn collect_for(&mut self, window: &Viewport) -> Vec<Item> {
        let document = self.document;
        self.hidden = window
            .frozen_layers
            .iter()
            .filter_map(|handle| document.layer_handles.get(handle))
            .map(|name| name.to_ascii_uppercase())
            .collect();
        let before = std::mem::take(&mut self.items);
        self.collect(&document.entities);
        self.hidden.clear();
        std::mem::replace(&mut self.items, before)
    }

    fn layer(&mut self, name: &str) -> Rc<LayerInfo> {
        if let Some(info) = self.layers.get(name) {
            return info.clone();
        }
        let layer = self.document.find_layer(name).cloned().unwrap_or_default();
        let info = Rc::new(LayerInfo {
            name: name.into(),
            color: layer.color_hex.as_str().into(),
            linetype: linetype_name(&layer.linetype),
            layer,
        });
        self.layers.insert(name.to_owned(), info.clone());
        info
    }

    /// Whether what lies on a layer is drawn. `as_reference` asks for a
    /// block reference, which a layer that is merely off does not hide:
    /// the block's contents on other layers stay visible.
    fn is_shown(&mut self, info: &LayerInfo, as_reference: bool) -> bool {
        if info.layer.is_frozen
            || (info.layer.is_off && !as_reference)
            || (!self.hidden.is_empty() && self.hidden.contains(&info.name.to_ascii_uppercase()))
        {
            return false;
        }
        if as_reference || info.name.eq_ignore_ascii_case("Defpoints") {
            // AutoCAD never prints this layer, whatever its setting.
            return as_reference;
        }
        if info.layer.is_not_plotted {
            self.findings.unplotted_layers.insert(info.name.to_string());
            return false;
        }
        true
    }

    fn entity(&mut self, entity: &Entity, frame: &Frame) {
        let own = self.layer(entity.layer());
        let info = match &frame.layer {
            Some(reference) if &*own.name == "0" => reference.clone(),
            _ => own,
        };
        let is_reference = matches!(entity, Entity::Insert { .. } | Entity::Dimension { .. });
        if !self.is_shown(&info, is_reference) {
            return;
        }
        let color_of = |color: &Option<String>| -> Rc<str> {
            match color.as_deref() {
                None => info.color.clone(),
                Some(BY_BLOCK) => frame.color.clone(),
                Some(color) => color.into(),
            }
        };
        let weight_of = |weight: &Option<f64>| match *weight {
            Some(LINE_WEIGHT_BY_BLOCK) => frame.weight,
            weight => weight
                .or(info.layer.line_weight)
                .unwrap_or(DEFAULT_LINE_WEIGHT),
        };
        let line_of = |linetype: &Option<String>| match linetype.as_deref() {
            None => info.linetype.clone(),
            Some(BY_BLOCK) => frame.linetype.clone(),
            Some(name) => linetype_name(name),
        };
        let style_of = |linetype: &Option<String>, scale: f64| {
            line_of(linetype).map(|name| LineStyle { name, scale })
        };
        let layer = info.name.clone();
        let stroke = |paths: Vec<Subpath>,
                      color: &Option<String>,
                      weight: &Option<f64>,
                      line: Option<LineStyle>| Item {
            layer: layer.clone(),
            color: color_of(color),
            shape: Shape::Stroke {
                paths: paths
                    .iter()
                    .map(|path| path.transformed(frame.matrix))
                    .collect(),
                width: Width::Weight(weight_of(weight)),
                line,
                through_corners: false,
            },
            clip: frame.clip.clone(),
        };
        let fill = |paths: Vec<Subpath>, color: Rc<str>| Item {
            layer: layer.clone(),
            color,
            shape: Shape::Fill {
                paths: paths
                    .iter()
                    .map(|path| path.transformed(frame.matrix))
                    .collect(),
                opacity: 1.0,
                gradient: None,
            },
            clip: frame.clip.clone(),
        };
        match entity {
            Entity::Line {
                start,
                end,
                color,
                line_weight,
                linetype,
                linetype_scale,
                ..
            } => {
                let item = stroke(
                    vec![Subpath::line(*start, *end)],
                    color,
                    line_weight,
                    style_of(linetype, *linetype_scale),
                );
                self.items.push(item);
            }
            Entity::Circle {
                color,
                line_weight,
                linetype,
                linetype_scale,
                ..
            }
            | Entity::Arc {
                color,
                line_weight,
                linetype,
                linetype_scale,
                ..
            }
            | Entity::Ellipse {
                color,
                line_weight,
                linetype,
                linetype_scale,
                ..
            }
            | Entity::Spline {
                color,
                line_weight,
                linetype,
                linetype_scale,
                ..
            } => {
                if let Some(path) = curve_path(entity) {
                    let item = stroke(
                        vec![path],
                        color,
                        line_weight,
                        style_of(linetype, *linetype_scale),
                    );
                    self.items.push(item);
                }
            }
            Entity::LwPolyline {
                vertices,
                is_closed,
                color,
                line_weight,
                linetype,
                linetype_scale,
                widths,
                continuous_linetype,
                ..
            } => {
                if vertices.len() < 2 {
                    return;
                }
                let path = polyline_path(vertices, *is_closed);
                let mut item = stroke(
                    vec![path],
                    color,
                    line_weight,
                    style_of(linetype, *linetype_scale),
                );
                let Shape::Stroke {
                    width,
                    through_corners,
                    ..
                } = &mut item.shape
                else {
                    return;
                };
                *through_corners = *continuous_linetype;
                let count = if *is_closed {
                    vertices.len()
                } else {
                    vertices.len() - 1
                };
                let used = &widths[..count.min(widths.len())];
                match used.first() {
                    None => {}
                    Some(&(first, _)) if used.iter().all(|w| *w == (first, first)) => {
                        if first > 0.0 {
                            *width = Width::Units(first * mean_scale(frame.matrix));
                        }
                    }
                    Some(_) => {
                        let areas = tapered_segments(vertices, used);
                        self.items.push(fill(areas, color_of(color)));
                        return;
                    }
                }
                self.items.push(item);
            }
            Entity::Leader {
                vertices,
                color,
                line_weight,
                linetype,
                ..
            } => {
                let item = stroke(
                    vec![Subpath::polygon(vertices, false)],
                    color,
                    line_weight,
                    style_of(linetype, 1.0),
                );
                self.items.push(item);
            }
            Entity::Face {
                points,
                visible,
                color,
                ..
            } => {
                let edges = (0..4)
                    .filter(|index| visible[*index] && points[*index] != points[(index + 1) % 4])
                    .map(|index| Subpath::line(points[index], points[(index + 1) % 4]))
                    .collect::<Vec<_>>();
                if !edges.is_empty() {
                    let item = stroke(edges, color, &None, None);
                    self.items.push(item);
                }
            }
            Entity::Solid { points, color, .. } => {
                // The third and the fourth corner are swapped in the file.
                let [a, b, c, d] = *points;
                let area = Subpath::polygon(&[a, b, d, c], true);
                self.items.push(fill(vec![area], color_of(color)));
            }
            Entity::Wipeout {
                vertices, color, ..
            } => {
                let area = || vec![Subpath::polygon(vertices, true)];
                // The color of the paper, which no pen changes.
                self.items.push(fill(area(), "#ffffff@0".into()));
                if self.document.wipeout_frames {
                    let item = stroke(area(), color, &None, None);
                    self.items.push(item);
                }
            }
            Entity::Image {
                definition,
                insert,
                u,
                v,
                size,
                outline,
                is_inverted,
                opacity,
                color,
                line_weight,
                ..
            } => {
                let document = self.document;
                let file = document.pictures.get(definition);
                let place = [
                    u.0,
                    u.1,
                    -v.0,
                    -v.1,
                    insert.0 + v.0 * size.1,
                    insert.1 + v.1 * size.1,
                ];
                if let Some(href) = file.and_then(|file| file.href.clone()) {
                    let corners = [(0.0, 0.0), (size.0, 0.0), *size, (0.0, size.1)]
                        .map(|(x, y)| transform_point(place, x, y));
                    let is_whole = outline.len() == 4
                        && corners.iter().all(|corner| {
                            outline.iter().any(|point| {
                                (point.0 - corner.0).hypot(point.1 - corner.1)
                                    < 1e-3 * (u.0.hypot(u.1) + v.0.hypot(v.1))
                            })
                        });
                    let mut paths = vec![Subpath::polygon(outline, true)];
                    if *is_inverted {
                        paths.push(Subpath::polygon(&corners, true));
                    }
                    let clip = if is_whole {
                        frame.clip.clone()
                    } else {
                        Some(Rc::new(Clip {
                            paths: paths
                                .iter()
                                .map(|path| path.transformed(frame.matrix))
                                .collect(),
                            parent: frame.clip.clone(),
                        }))
                    };
                    self.items.push(Item {
                        layer: layer.clone(),
                        color: "#000000@0".into(),
                        shape: Shape::Picture {
                            href,
                            size: *size,
                            matrix: compose(frame.matrix, place),
                            opacity: *opacity,
                        },
                        clip,
                    });
                } else if !definition.is_empty() {
                    self.findings.missing_pictures.insert(match file {
                        Some(file) if !file.path.is_empty() => file.path.clone(),
                        _ => definition.clone(),
                    });
                }
                if document.image_frames {
                    let frame = vec![Subpath::polygon(outline, true)];
                    let item = stroke(frame, color, line_weight, None);
                    self.items.push(item);
                }
            }
            Entity::Point { pt, color, .. } => {
                let at = transform_point(frame.matrix, pt.0, pt.1);
                self.items.push(Item {
                    layer: layer.clone(),
                    color: color_of(color),
                    shape: Shape::Marker {
                        at,
                        weight: weight_of(&None),
                    },
                    clip: frame.clip.clone(),
                });
            }
            Entity::Ray {
                start,
                direction,
                both_ways,
                color,
                line_weight,
                linetype,
                ..
            } => {
                let tip = (start.0 + direction.0, start.1 + direction.1);
                let start = transform_point(frame.matrix, start.0, start.1);
                let tip = transform_point(frame.matrix, tip.0, tip.1);
                self.items.push(Item {
                    layer: layer.clone(),
                    color: color_of(color),
                    shape: Shape::Ray {
                        start,
                        direction: (tip.0 - start.0, tip.1 - start.1),
                        both_ways: *both_ways,
                        weight: weight_of(line_weight),
                        line: style_of(linetype, 1.0),
                    },
                    clip: frame.clip.clone(),
                });
            }
            Entity::Annotation { parts, .. } => {
                for part in parts {
                    self.entity(part, frame);
                }
            }
            Entity::Viewport { window, .. } => {
                // Its frame; what it shows is drawn by the sheet.
                let (w, h) = (window.width / 2.0, window.height / 2.0);
                let (x, y) = window.center;
                let corners = [
                    (x - w, y - h),
                    (x + w, y - h),
                    (x + w, y + h),
                    (x - w, y + h),
                ];
                let item = stroke(vec![Subpath::polygon(&corners, true)], &None, &None, None);
                self.items.push(item);
            }
            Entity::Text {
                text,
                insert,
                height,
                rotation_deg,
                color,
                h_align,
                v_align,
                format,
                line_weight,
                ..
            } => {
                let font = self.fonts.of_style(&format.style);
                let layout = layout_text(text, font, *height, *h_align, *v_align, format.span);
                let (sin, cos) = deg_to_rad(*rotation_deg).sin_cos();
                // The letters are widened, slanted, then turned.
                let width = if format.span.is_some() {
                    1.0
                } else {
                    format.width_factor
                };
                let width = if format.backward { -width } else { width };
                let rise = if format.upside_down { -1.0 } else { 1.0 };
                let slant = deg_to_rad(format.oblique_deg.clamp(-85.0, 85.0)).tan();
                let shape = [width, 0.0, slant * rise, rise, 0.0, 0.0];
                let place = [cos, sin, -sin, cos, insert.0, insert.1];
                self.push_text(
                    layout,
                    compose(frame.matrix, compose(place, shape)),
                    weight_of(line_weight),
                    layer.clone(),
                    color_of(color),
                    frame.clip.clone(),
                );
            }
            Entity::MText {
                text,
                insert,
                height,
                rotation_deg,
                color,
                attachment,
                style,
                width,
                line_spacing,
                text_box,
                line_weight,
                ..
            } => {
                let font = self.fonts.of_style(style);
                let layout = layout_mtext(
                    text,
                    font,
                    &Setting {
                        height: *height,
                        width: *width,
                        line_spacing: *line_spacing,
                        attachment: (*attachment).clamp(1, 9),
                    },
                    &mut self.fonts,
                );
                let (sin, cos) = deg_to_rad(*rotation_deg).sin_cos();
                let place = [cos, sin, -sin, cos, insert.0, insert.1];
                if let Some(text_box) = text_box {
                    let [left, bottom, right, top] = layout.bounds;
                    let margin = text_box.margin;
                    let corners = [
                        (left - margin, bottom - margin),
                        (right + margin, bottom - margin),
                        (right + margin, top + margin),
                        (left - margin, top + margin),
                    ]
                    .map(|(x, y)| transform_point(place, x, y));
                    let outline = || vec![Subpath::polygon(&corners, true)];
                    if let Some(color) = &text_box.fill {
                        self.items.push(fill(outline(), color.as_str().into()));
                    }
                    if text_box.has_frame {
                        let item = stroke(outline(), color, &None, None);
                        self.items.push(item);
                    }
                }
                self.push_text(
                    layout,
                    compose(frame.matrix, place),
                    weight_of(line_weight),
                    layer.clone(),
                    color_of(color),
                    frame.clip.clone(),
                );
            }
            Entity::Insert {
                block_name,
                insert,
                scale,
                rotation_deg,
                grid,
                color,
                line_weight,
                linetype,
                dictionary,
                ..
            } => {
                let (sin, cos) = deg_to_rad(*rotation_deg).sin_cos();
                let document = self.document;
                let block_clip = dictionary
                    .as_ref()
                    .and_then(|handle| document.block_clips.get(handle));
                let inner = Frame {
                    matrix: IDENTITY,
                    color: color_of(color),
                    weight: weight_of(line_weight),
                    linetype: line_of(linetype),
                    clip: frame.clip.clone(),
                    layer: Some(info.clone()),
                    depth: frame.depth + 1,
                };
                let placement = [
                    cos * scale.0,
                    sin * scale.0,
                    -sin * scale.1,
                    cos * scale.1,
                    insert.0,
                    insert.1,
                ];
                let mut places = Vec::new();
                for row in 0..grid.row_count() {
                    for column in 0..grid.column_count() {
                        places.push(grid.offset(column, row, cos, sin));
                        if places.len() > self.budget {
                            break;
                        }
                    }
                }
                self.block(block_name, inner, &places, block_clip, |base, (dx, dy)| {
                    let mut place = placement;
                    place[4] += dx;
                    place[5] += dy;
                    compose(
                        frame.matrix,
                        compose(place, [1.0, 0.0, 0.0, 1.0, -base.0, -base.1]),
                    )
                });
            }
            Entity::Dimension {
                block_name,
                text,
                insert,
                color,
                ..
            } => {
                let inner = Frame {
                    matrix: IDENTITY,
                    color: color_of(color),
                    weight: weight_of(&None),
                    linetype: line_of(&None),
                    clip: frame.clip.clone(),
                    layer: Some(info.clone()),
                    depth: frame.depth + 1,
                };
                let drawn = block_name.as_ref().is_some_and(|name| {
                    self.block(name, inner, &[(0.0, 0.0)], None, |_, _| frame.matrix)
                });
                if !drawn {
                    self.findings.bare_dimensions += 1;
                    if !text.is_empty() && text != "<>" {
                        let font = self.fonts.of_style("");
                        let layout = layout_mtext(
                            text,
                            font,
                            &Setting {
                                height: 2.5,
                                width: 0.0,
                                line_spacing: 1.0,
                                attachment: 5,
                            },
                            &mut self.fonts,
                        );
                        let place = [1.0, 0.0, 0.0, 1.0, insert.0, insert.1];
                        self.push_text(
                            layout,
                            compose(frame.matrix, place),
                            weight_of(&None),
                            layer.clone(),
                            color_of(color),
                            frame.clip.clone(),
                        );
                    }
                }
            }
            Entity::Hatch {
                boundaries,
                is_solid,
                pattern_name,
                color,
                lines,
                style,
                gradient,
                ..
            } => {
                let area = Area {
                    boundaries,
                    is_solid: *is_solid,
                    pattern_name,
                    lines,
                    style: *style,
                    gradient: gradient.as_ref(),
                };
                let item = Item {
                    layer: layer.clone(),
                    color: color_of(color),
                    shape: Shape::Marker {
                        at: (0.0, 0.0),
                        weight: weight_of(&None),
                    },
                    clip: frame.clip.clone(),
                };
                self.hatch(&area, item, frame.matrix);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_text(
        &mut self,
        layout: Layout,
        matrix: Matrix,
        weight: f64,
        layer: Rc<str>,
        color: Rc<str>,
        clip: Option<Rc<Clip>>,
    ) {
        self.findings.malformed_stack |= layout.malformed_stack;
        if !layout.pieces.is_empty() {
            self.items.push(Item {
                layer,
                color,
                shape: Shape::Text {
                    layout,
                    matrix,
                    weight,
                },
                clip,
            });
        }
    }

    /// Draws a block at each of `places`; false when there is none to draw.
    fn block(
        &mut self,
        name: &str,
        frame: Frame,
        places: &[Point],
        clip: Option<&BlockClip>,
        matrix: impl Fn(Point, Point) -> Matrix,
    ) -> bool {
        let document = self.document;
        let Some(block) = document.find_block(name) else {
            return false;
        };
        if let Some(path) = &block.external_path {
            self.findings.external_blocks.insert(if path.is_empty() {
                block.name.clone()
            } else {
                path.clone()
            });
        }
        if frame.depth > MAX_BLOCK_RECURSION {
            self.findings.nested_too_deep = true;
            return true;
        }
        if self.open_blocks.iter().any(|open| open == &block.name) {
            return true;
        }
        self.open_blocks.push(block.name.clone());
        'places: for place in places {
            let matrix = matrix(block.base_point, *place);
            let clip = clip.map(|clip| {
                Rc::new(Clip {
                    paths: vec![Subpath::polygon(&clip.outline, true).transformed(matrix)],
                    parent: frame.clip.clone(),
                })
            });
            let frame = Frame {
                matrix,
                clip: clip.or_else(|| frame.clip.clone()),
                ..frame.clone()
            };
            for entity in &block.entities {
                if self.budget == 0 {
                    self.findings.out_of_budget = true;
                    break 'places;
                }
                self.budget -= 1;
                self.entity(entity, &frame);
            }
        }
        self.open_blocks.pop();
        true
    }

    fn hatch(&mut self, area: &Area<'_>, mut item: Item, matrix: Matrix) {
        let Shape::Marker { weight, .. } = item.shape else {
            return;
        };
        let mut loops: Vec<Vec<Point>> = Vec::new();
        for boundary in area.boundaries {
            match boundary {
                HatchBoundary::Polyline { vertices, .. } if vertices.len() > 1 => {
                    loops.push(polyline_path(vertices, true).flattened());
                }
                HatchBoundary::Polyline { .. } => {}
                HatchBoundary::Edges(edges) => {
                    loops.extend(hatch::join_edges(
                        edges
                            .iter()
                            .filter_map(curve_path)
                            .map(|path| path.flattened())
                            .collect(),
                    ));
                }
            }
        }
        keep_hatched(&mut loops, area.style);
        if loops.is_empty() {
            return;
        }
        let outline = |loops: &[Vec<Point>]| {
            loops
                .iter()
                .map(|points| Subpath::polygon(points, true).transformed(matrix))
                .collect::<Vec<_>>()
        };
        if area.is_solid || area.gradient.is_some() {
            self.findings.gradients |= area.gradient.is_some();
            item.shape = Shape::Fill {
                paths: outline(&loops),
                opacity: 1.0,
                gradient: area
                    .gradient
                    .filter(|gradient| !gradient.colors.is_empty())
                    .cloned(),
            };
        } else if area.lines.is_empty() {
            self.findings
                .undefined_hatches
                .insert(area.pattern_name.to_owned());
            return;
        } else if let Some(dashes) = hatch::dashes(&loops, area.lines) {
            if dashes.is_empty() {
                return;
            }
            let place = |p: Point| transform_point(matrix, p.0, p.1);
            item.shape = Shape::Hatch {
                dashes: dashes
                    .into_iter()
                    .map(|(start, end)| (place(start), place(end)))
                    .collect(),
                weight,
            };
        } else {
            self.findings.dense_hatches += 1;
            item.shape = Shape::Fill {
                paths: outline(&loops),
                opacity: 0.5,
                gradient: None,
            };
        }
        self.items.push(item);
    }
}

struct Area<'a> {
    boundaries: &'a [HatchBoundary],
    is_solid: bool,
    pattern_name: &'a str,
    lines: &'a [HatchLine],
    style: u8,
    gradient: Option<&'a HatchGradient>,
}

/// Drops the loops the hatch style does not count: style 1 stops at the
/// first island, style 2 pays no heed to islands.
fn keep_hatched(loops: &mut Vec<Vec<Point>>, style: u8) {
    if style == 0 || loops.len() < 2 || loops.len() > 2_000 {
        return;
    }
    let contains = |area: &[Point], p: Point| {
        let mut inside = false;
        let mut before = area[area.len() - 1];
        for &corner in area {
            if (corner.1 > p.1) != (before.1 > p.1)
                && p.0 < (before.0 - corner.0) * (p.1 - corner.1) / (before.1 - corner.1) + corner.0
            {
                inside = !inside;
            }
            before = corner;
        }
        inside
    };
    let depth: Vec<usize> = (0..loops.len())
        .map(|index| {
            (0..loops.len())
                .filter(|other| *other != index && contains(&loops[*other], loops[index][0]))
                .count()
        })
        .collect();
    let deepest = if style == 1 { 1 } else { 0 };
    let mut index = 0;
    loops.retain(|_| {
        index += 1;
        depth[index - 1] <= deepest
    });
}

/// How much a matrix enlarges, on the average of its directions.
pub(super) fn mean_scale(matrix: Matrix) -> f64 {
    (matrix[0] * matrix[3] - matrix[1] * matrix[2]).abs().sqrt()
}

/// The outline of an entity that is one curve.
fn curve_path(entity: &Entity) -> Option<Subpath> {
    match entity {
        Entity::Line { start, end, .. } => Some(Subpath::line(*start, *end)),
        Entity::Circle { center, radius, .. } => {
            (*radius > 0.0).then(|| Subpath::arc(*center, (*radius, 0.0), (0.0, *radius), 0.0, TAU))
        }
        Entity::Arc {
            center,
            radius,
            start_deg,
            end_deg,
            ..
        } => {
            if *radius <= 0.0 {
                return None;
            }
            // `rem_euclid` rather than adding 360 in a loop: at 1e308
            // degrees an addition no longer changes the value.
            let mut sweep = (end_deg - start_deg).rem_euclid(360.0);
            if sweep <= 1e-9 {
                sweep = 360.0;
            }
            let start = deg_to_rad(start_deg.rem_euclid(360.0));
            Some(Subpath::arc(
                *center,
                (*radius, 0.0),
                (0.0, *radius),
                start,
                start + deg_to_rad(sweep),
            ))
        }
        Entity::Ellipse {
            center,
            major_axis,
            axis_ratio,
            start_param,
            end_param,
            ..
        } => {
            let (x, y) = *major_axis;
            if x.hypot(y) <= 0.0 {
                return None;
            }
            let mut sweep = (end_param - start_param).rem_euclid(TAU);
            if sweep <= 1e-9 {
                sweep = TAU;
            }
            let start = start_param.rem_euclid(TAU);
            Some(Subpath::arc(
                *center,
                (x, y),
                (-y * axis_ratio, x * axis_ratio),
                start,
                start + sweep,
            ))
        }
        Entity::Spline {
            degree,
            control_points,
            knots,
            is_closed,
            weights,
            fit_points,
            ..
        } => spline_path(
            *degree,
            control_points,
            knots,
            weights,
            fit_points,
            *is_closed,
        ),
        _ => None,
    }
}

fn polyline_path(vertices: &[LwVertex], closed: bool) -> Subpath {
    let point = |v: &LwVertex| (v.x, v.y);
    let mut segments: Vec<Segment> = vertices
        .windows(2)
        .map(|pair| bulge_segment(point(&pair[0]), point(&pair[1]), pair[0].bulge))
        .collect();
    if closed
        && let (Some(first), Some(last)) = (vertices.first(), vertices.last())
        && let arc @ Segment::Arc { .. } = bulge_segment(point(last), point(first), last.bulge)
    {
        segments.push(arc);
    }
    Subpath {
        start: vertices.first().map(point).unwrap_or_default(),
        segments,
        closed,
    }
}

/// The areas of a polyline whose width changes, such as an arrow.
fn tapered_segments(vertices: &[LwVertex], widths: &[(f64, f64)]) -> Vec<Subpath> {
    let mut areas = Vec::new();
    for (index, (start_width, end_width)) in widths.iter().enumerate() {
        let from = &vertices[index];
        let to = &vertices[(index + 1) % vertices.len()];
        let path = Subpath {
            start: (from.x, from.y),
            segments: vec![bulge_segment((from.x, from.y), (to.x, to.y), from.bulge)],
            closed: false,
        };
        let points = path.flattened();
        let steps = points.len() - 1;
        let mut left = Vec::with_capacity(points.len() * 2);
        let mut right = Vec::with_capacity(points.len());
        for (step, point) in points.iter().enumerate() {
            let before = points[step.saturating_sub(1)];
            let after = points[(step + 1).min(steps)];
            let (dx, dy) = (after.0 - before.0, after.1 - before.1);
            let length = dx.hypot(dy);
            if length <= 0.0 {
                continue;
            }
            let share = step as f64 / steps as f64;
            let half = (start_width + (end_width - start_width) * share) / 2.0;
            let (nx, ny) = (-dy / length * half, dx / length * half);
            left.push((point.0 + nx, point.1 + ny));
            right.push((point.0 - nx, point.1 - ny));
        }
        left.extend(right.into_iter().rev());
        if left.len() > 2 {
            areas.push(Subpath::polygon(&left, true));
        }
    }
    areas
}

/// Points along a spline, close enough to look smooth.
fn spline_path(
    degree: usize,
    control_points: &[Point],
    knots: &[f64],
    weights: &[f64],
    fit_points: &[Point],
    closed: bool,
) -> Option<Subpath> {
    if control_points.len() >= 2 {
        let curve = NurbsCurve {
            degree,
            control_points: control_points
                .iter()
                .map(|(x, y)| Point3 {
                    x: *x,
                    y: *y,
                    z: 0.0,
                })
                .collect(),
            weights: if weights.is_empty() {
                vec![1.0; control_points.len()]
            } else {
                weights.to_vec()
            },
            knots: knots.to_vec(),
        };
        if degree == 1 || !curve.is_valid() {
            return Some(Subpath::polygon(control_points, closed));
        }
        let spans = control_points.len() - degree;
        let steps = (spans * 16).clamp(48, 4_000);
        let points: Vec<Point> = curve
            .tessellate(steps)
            .into_iter()
            .map(|p| (p.x, p.y))
            .collect();
        return (points.len() > 1).then(|| Subpath::polygon(&points, closed));
    }
    if fit_points.len() < 2 {
        return None;
    }
    Some(Subpath::polygon(
        &through_points(fit_points, closed),
        closed,
    ))
}

/// A smooth curve through points: the natural cubic spline over the lengths
/// of the chords, which is what AutoCAD draws where nothing else is given.
fn through_points(points: &[Point], closed: bool) -> Vec<Point> {
    let mut points = points.to_vec();
    points.dedup();
    if closed && points.first() != points.last() {
        points.push(points[0]);
    }
    let n = points.len();
    if n < 3 {
        return points;
    }
    let spans: Vec<f64> = points
        .windows(2)
        .map(|pair| (pair[1].0 - pair[0].0).hypot(pair[1].1 - pair[0].1))
        .collect();
    // The second derivatives, from the usual tridiagonal system.
    let solve = |value: &dyn Fn(usize) -> f64| -> Vec<f64> {
        let mut upper = vec![0.0; n];
        let mut result = vec![0.0; n];
        for i in 1..n - 1 {
            let (before, after) = (spans[i - 1], spans[i]);
            let slope = (value(i + 1) - value(i)) / after - (value(i) - value(i - 1)) / before;
            let pivot = 2.0 * (before + after) - before * upper[i - 1];
            upper[i] = after / pivot;
            result[i] = (6.0 * slope - before * result[i - 1]) / pivot;
        }
        for i in (1..n - 1).rev() {
            result[i] -= upper[i] * result[i + 1];
        }
        result
    };
    let bend_x = solve(&|i| points[i].0);
    let bend_y = solve(&|i| points[i].1);
    let steps = (4_000 / n).clamp(2, 24);
    let mut curve = vec![points[0]];
    for i in 0..n - 1 {
        let h = spans[i];
        for step in 1..=steps {
            let b = step as f64 / steps as f64;
            let a = 1.0 - b;
            let bend = |m: &[f64]| ((a * a * a - a) * m[i] + (b * b * b - b) * m[i + 1]) * h * h;
            curve.push((
                a * points[i].0 + b * points[i + 1].0 + bend(&bend_x) / 6.0,
                a * points[i].1 + b * points[i + 1].1 + bend(&bend_y) / 6.0,
            ));
        }
    }
    curve
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_curve_through_points_passes_each_of_them() {
        let points = [(0.0, 0.0), (10.0, 5.0), (20.0, 0.0), (30.0, 5.0)];
        let curve = through_points(&points, false);
        for point in points {
            assert!(
                curve
                    .iter()
                    .any(|p| (p.0 - point.0).hypot(p.1 - point.1) < 1e-9)
            );
        }
        assert!(curve.len() > 50);
    }

    #[test]
    fn hatch_styles_count_islands_as_autocad_does() {
        let square = |at: f64, size: f64| {
            vec![
                (at, at),
                (at + size, at),
                (at + size, at + size),
                (at, at + size),
            ]
        };
        let nested = vec![square(0.0, 10.0), square(2.0, 6.0), square(4.0, 2.0)];
        for (style, kept) in [(0, 3), (1, 2), (2, 1)] {
            let mut loops = nested.clone();
            keep_hatched(&mut loops, style);
            assert_eq!(loops.len(), kept, "style {style}");
        }
    }
}
