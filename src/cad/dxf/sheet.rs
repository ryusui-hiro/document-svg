//! Draws collected items on a page.

use std::collections::HashMap;
use std::rc::Rc;

use super::collect::{Clip, Item, LineStyle, Shape, Width, mean_scale};
use super::curve::{Point, Subpath};
use super::geometry::{BBox, circle_path, fmt_coord};
use super::linetype::{self, Dashes};
use super::order::{self, LayerGroup};
use super::text::{Fonts, Layout, Piece, Run};
use super::types::{DxfDocument, HatchGradient, LineType};
use crate::ir::{
    ClipPath, GradientStop, IDENTITY, LineCap, LineJoin, LinearGradient, Matrix, Node, Paint,
    SourceMeta, Stroke, TextAnchor, TextRun, compose, transform_point,
};

/// A hairline, in points: AutoCAD draws weight 0 as thin as the device can.
const THINNEST: f64 = 0.25;
/// The texts and shapes drawn along one line of a complex line type.
const MAX_SYMBOLS: usize = 2_000;

/// How drawing units and millimetres of paper come out on the page.
pub(super) struct Scale {
    /// Drawing units to page points.
    pub matrix: Matrix,
    /// Points for one unit of a line type pattern.
    pub pattern: f64,
    /// Points for a millimetre of line weight.
    pub weight: f64,
    pub point_mode: i32,
    /// The size of point markers, in points.
    pub point_size: f64,
    /// What the page shows, in points, where infinite lines end.
    pub frame: [f64; 4],
}

pub(super) struct Painter<'a, 'f> {
    pub document: &'a DxfDocument,
    pub fonts: &'f mut Fonts<'a>,
    /// Shapes of line types that are not among those drawn here.
    pub unknown_shapes: bool,
    pub clips: Vec<ClipPath>,
    known_clips: Vec<(Rc<Clip>, String)>,
}

impl<'a, 'f> Painter<'a, 'f> {
    pub(super) fn new(document: &'a DxfDocument, fonts: &'f mut Fonts<'a>) -> Self {
        Self {
            document,
            fonts,
            unknown_shapes: false,
            clips: Vec::new(),
            known_clips: Vec::new(),
        }
    }
}

fn node_path(d: String, fill: Paint, stroke: Stroke) -> Node {
    Node::Path {
        id: String::new(),
        d,
        fill_rule: "nonzero".into(),
        fill,
        stroke,
        transform: IDENTITY,
        clip_id: None,
        meta: SourceMeta::default(),
    }
}

fn round_stroke(color: &str, width: f64) -> Stroke {
    Stroke {
        paint: Paint::solid(color),
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        miter_limit: 4.0,
        dash_array: Vec::new(),
        dash_offset: 0.0,
    }
}

/// The items in groups named after their layers. `prefix` keeps the names
/// of several drawings on one page apart.
pub(super) fn layer_groups(
    items: &[Item],
    scale: &Scale,
    prefix: &str,
    painter: &mut Painter<'_, '_>,
) -> Vec<Node> {
    let mut parts: HashMap<Rc<str>, usize> = HashMap::new();
    let mut nodes = Vec::new();
    for LayerGroup { layer, items: own } in order::groups(items, mean_scale(scale.matrix)) {
        let mut contents = Vec::new();
        let mut clip: Option<(Rc<Clip>, Vec<Node>)> = None;
        for item in own.into_iter().map(|index| &items[index]) {
            // Items under one clip stay together.
            let is_same = match (&clip, &item.clip) {
                (Some((open, _)), Some(clip)) => Rc::ptr_eq(open, clip),
                (None, None) => true,
                _ => false,
            };
            if !is_same {
                painter.close_clip(clip.take(), scale, prefix, &mut contents);
                clip = item.clip.clone().map(|clip| (clip, Vec::new()));
            }
            let nodes = clip.as_mut().map_or(&mut contents, |(_, nodes)| nodes);
            painter.item(item, scale, nodes);
        }
        painter.close_clip(clip, scale, prefix, &mut contents);
        if contents.is_empty() {
            continue;
        }
        let part = parts.entry(layer.clone()).or_default();
        *part += 1;
        let mut id = format!("{prefix}layer-{}", sanitize_id(&layer));
        if *part > 1 {
            // No layer has a dot in its name here.
            id.push_str(&format!(".{part}"));
        }
        nodes.push(Node::Group {
            id,
            nodes: contents,
            transform: IDENTITY,
            opacity: 1.0,
            clip_id: None,
            meta: SourceMeta {
                semantic_role: format!("cad:layer:{layer}"),
                ..Default::default()
            },
        });
    }
    nodes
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

impl<'a> Painter<'a, '_> {
    /// Puts what was drawn under a clip in a group of its own.
    fn close_clip(
        &mut self,
        clipped: Option<(Rc<Clip>, Vec<Node>)>,
        scale: &Scale,
        prefix: &str,
        nodes: &mut Vec<Node>,
    ) {
        let Some((clip, contents)) = clipped.filter(|(_, contents)| !contents.is_empty()) else {
            return;
        };
        let clip_id = self.clip(&clip, scale, prefix);
        nodes.push(Node::Group {
            id: String::new(),
            nodes: contents,
            transform: IDENTITY,
            opacity: 1.0,
            clip_id: Some(clip_id),
            meta: SourceMeta::default(),
        });
    }

    fn clip(&mut self, clip: &Rc<Clip>, scale: &Scale, prefix: &str) -> String {
        if let Some((_, id)) = self
            .known_clips
            .iter()
            .find(|(known, _)| Rc::ptr_eq(known, clip))
        {
            return id.clone();
        }
        let parent_id = clip
            .parent
            .as_ref()
            .map(|parent| self.clip(parent, scale, prefix));
        let mut d = String::new();
        for path in &clip.paths {
            path.transformed(scale.matrix).write(&mut d);
        }
        let id = format!("clip-{prefix}{}", self.known_clips.len() + 1);
        self.known_clips.push((clip.clone(), id.clone()));
        self.clips.push(ClipPath {
            id: id.clone(),
            d,
            transform: IDENTITY,
            fill_rule: "evenodd".into(),
            parent_id,
            additional_paths: Vec::new(),
        });
        id
    }

    fn item(&mut self, item: &Item, scale: &Scale, nodes: &mut Vec<Node>) {
        match &item.shape {
            Shape::Stroke {
                paths,
                width,
                line,
                through_corners,
            } => {
                let paths: Vec<Subpath> = paths
                    .iter()
                    .filter(|path| !path.is_empty())
                    .map(|path| path.transformed(scale.matrix))
                    .collect();
                if paths.is_empty() {
                    return;
                }
                let mut stroke = self.stroke(&item.color, *width, scale);
                match line.as_ref().and_then(|line| self.pattern(line)) {
                    Some((pattern, linetype)) => {
                        let unit = scale.pattern * line.as_ref().map_or(1.0, |line| line.scale);
                        let pattern: Vec<f64> = pattern.iter().map(|part| part * unit).collect();
                        for path in &paths {
                            self.dashed(
                                path,
                                &pattern,
                                linetype,
                                unit,
                                *through_corners,
                                &mut stroke,
                                nodes,
                            );
                        }
                    }
                    None => {
                        let mut d = String::new();
                        for path in &paths {
                            path.write(&mut d);
                        }
                        nodes.push(node_path(d, Paint::None, stroke));
                    }
                }
            }
            Shape::Fill {
                paths,
                opacity,
                gradient,
            } => {
                let mut d = String::new();
                let mut bbox = BBox::new();
                for path in paths {
                    let path = path.transformed(scale.matrix);
                    path.add_to(&mut bbox);
                    path.write(&mut d);
                }
                if d.is_empty() {
                    return;
                }
                let fill = match gradient {
                    Some(gradient) => gradient_paint(gradient, &bbox),
                    None => Paint::Solid {
                        color: item.color.to_string(),
                        opacity: *opacity,
                    },
                };
                let mut node = node_path(d, fill, Stroke::default());
                if let Node::Path { fill_rule, .. } = &mut node
                    && paths.len() > 1
                {
                    *fill_rule = "evenodd".into();
                }
                nodes.push(node);
            }
            Shape::Hatch { dashes, weight } => {
                let mut d = String::new();
                for (start, end) in dashes {
                    let start = transform_point(scale.matrix, start.0, start.1);
                    let mut end = transform_point(scale.matrix, end.0, end.1);
                    if start == end {
                        // A dot: a round cap needs some length to show.
                        end.0 += 0.01;
                    }
                    Subpath::line(start, end).write(&mut d);
                }
                let stroke = self.stroke(&item.color, Width::Weight(*weight), scale);
                nodes.push(node_path(d, Paint::None, stroke));
            }
            Shape::Text {
                layout,
                matrix,
                weight,
            } => {
                push_text(layout, *matrix, &item.color, *weight, scale, nodes);
            }
            Shape::Picture {
                href,
                size,
                matrix,
                opacity,
            } => nodes.push(picture(
                href,
                *size,
                compose(scale.matrix, *matrix),
                *opacity,
            )),
            Shape::Marker { at, weight } => {
                let at = transform_point(scale.matrix, at.0, at.1);
                self.marker(at, &item.color, *weight, scale, nodes);
            }
            Shape::Ray {
                start,
                direction,
                both_ways,
                weight,
                line,
            } => {
                let start = transform_point(scale.matrix, start.0, start.1);
                let direction = (
                    scale.matrix[0] * direction.0 + scale.matrix[2] * direction.1,
                    scale.matrix[1] * direction.0 + scale.matrix[3] * direction.1,
                );
                let Some((from, to)) = clip_ray(start, direction, *both_ways, scale.frame) else {
                    return;
                };
                let path = Subpath::line(from, to);
                let mut stroke = self.stroke(&item.color, Width::Weight(*weight), scale);
                if let Some((line, (pattern, linetype))) = line
                    .as_ref()
                    .and_then(|line| Some((line, self.pattern(line)?)))
                {
                    let unit = scale.pattern * line.scale;
                    let pattern: Vec<f64> = pattern.iter().map(|part| part * unit).collect();
                    self.dashed(&path, &pattern, linetype, unit, true, &mut stroke, nodes);
                } else {
                    let mut d = String::new();
                    path.write(&mut d);
                    nodes.push(node_path(d, Paint::None, stroke));
                }
            }
        }
    }

    fn stroke(&self, color: &str, width: Width, scale: &Scale) -> Stroke {
        match width {
            Width::Weight(weight) => round_stroke(color, (weight * scale.weight).max(THINNEST)),
            Width::Units(units) => Stroke {
                line_cap: LineCap::Butt,
                line_join: LineJoin::Miter,
                ..round_stroke(color, (units * mean_scale(scale.matrix)).max(THINNEST))
            },
        }
    }

    /// The pattern of a line type, in its own units.
    fn pattern(&self, line: &LineStyle) -> Option<(Vec<f64>, Option<&'a LineType>)> {
        let document = self.document;
        match document.find_linetype(&line.name) {
            Some(linetype) => (!linetype.pattern.is_empty()).then(|| {
                (
                    linetype.pattern.clone(),
                    Some(linetype).filter(|linetype| !linetype.symbols.is_empty()),
                )
            }),
            None => linetype::standard_pattern(&line.name.to_ascii_uppercase()).map(|p| (p, None)),
        }
    }

    /// Draws one line with a pattern in points. The pattern starts anew at
    /// every corner, unless it runs through them.
    #[allow(clippy::too_many_arguments)]
    fn dashed(
        &mut self,
        path: &Subpath,
        pattern: &[f64],
        linetype: Option<&LineType>,
        unit: f64,
        through_corners: bool,
        stroke: &mut Stroke,
        nodes: &mut Vec<Node>,
    ) {
        let is_curve = path.segments.len() == 1 && path.closed;
        let length_of = |path: &Subpath| {
            let mut from = path.start;
            let mut length = 0.0;
            for segment in &path.segments {
                length += segment.length(from);
                from = segment.end();
            }
            if path.closed {
                length += (path.start.0 - from.0).hypot(path.start.1 - from.1);
            }
            length
        };
        let mut draw = |path: &Subpath, dashes: Dashes, nodes: &mut Vec<Node>| {
            let mut d = String::new();
            path.write(&mut d);
            stroke.dash_array = dashes
                .array
                .iter()
                // A dot is a dash with no length but for its round ends.
                .map(|part| part.max(0.01))
                .collect();
            stroke.dash_offset = dashes.offset;
            nodes.push(node_path(d, Paint::None, stroke.clone()));
            if let Some(linetype) = linetype {
                self.symbols(path, pattern, linetype, unit, &dashes, stroke, nodes);
            }
        };
        if is_curve || (path.closed && through_corners) {
            draw(path, linetype::around(pattern, length_of(path)), nodes);
            return;
        }
        if through_corners || path.segments.len() == 1 {
            draw(path, linetype::along_line(pattern, length_of(path)), nodes);
            return;
        }
        // Neighbouring segments that are too short for a gap stay together.
        let mut solid = Subpath::default();
        let mut from = path.start;
        let closing = path
            .closed
            .then_some(super::curve::Segment::Line(path.start));
        for segment in path.segments.iter().chain(closing.iter()) {
            let end = segment.end();
            if from == end && segment.length(from) == 0.0 {
                continue;
            }
            let dashes = linetype::along_line(pattern, segment.length(from));
            if dashes.array.is_empty() {
                if solid.is_empty() {
                    solid.start = from;
                }
                solid.segments.push(*segment);
            } else {
                if !solid.is_empty() {
                    let solid = std::mem::take(&mut solid);
                    draw(&solid, linetype::along_line(&[], 0.0), nodes);
                }
                let piece = Subpath {
                    start: from,
                    segments: vec![*segment],
                    closed: false,
                };
                draw(&piece, dashes, nodes);
            }
            from = end;
        }
        if !solid.is_empty() {
            draw(&solid, linetype::along_line(&[], 0.0), nodes);
        }
    }

    /// The letters and the shapes a complex line type repeats.
    #[allow(clippy::too_many_arguments)]
    fn symbols(
        &mut self,
        path: &Subpath,
        pattern: &[f64],
        linetype: &LineType,
        unit: f64,
        dashes: &Dashes,
        stroke: &Stroke,
        nodes: &mut Vec<Node>,
    ) {
        let points = path.flattened();
        let mut solid = stroke.clone();
        solid.dash_array.clear();
        solid.dash_offset = 0.0;
        let color = match &stroke.paint {
            Paint::Solid { color, .. } => color.clone(),
            _ => "#000000".into(),
        };
        let mut shapes = String::new();
        for start in dashes.repeats.iter().take(MAX_SYMBOLS) {
            for symbol in &linetype.symbols {
                let into: f64 = pattern
                    .iter()
                    .take(symbol.element + 1)
                    .map(|part| part.abs())
                    .sum();
                let Some((at, (dx, dy))) = point_along(&points, start + into * dashes.stretch)
                else {
                    continue;
                };
                // Along the line, and to its left with y down.
                let mut along = (dx, dy);
                if symbol.text.is_some() && !symbol.absolute_rotation && dx < -1e-6 {
                    // Letters are kept upright on lines drawn to the left.
                    along = (-dx, -dy);
                }
                let axes = |(x, y): Point, along: Point| {
                    (x * along.0 + y * along.1, x * along.1 - y * along.0)
                };
                let offset = (symbol.offset.0 * unit, symbol.offset.1 * unit);
                let turned = if symbol.absolute_rotation {
                    (1.0, 0.0)
                } else {
                    along
                };
                let shift = axes(offset, along);
                let origin = (at.0 + shift.0, at.1 + shift.1);
                let (sin, cos) = symbol.rotation_deg.to_radians().sin_cos();
                let direction = (
                    turned.0 * cos + turned.1 * sin,
                    turned.1 * cos - turned.0 * sin,
                );
                let size = symbol.scale * unit;
                if let Some(text) = &symbol.text {
                    let font = self.fonts.of_style(&symbol.style);
                    let layout = super::text::layout_text(text, font, size, 0, 0, None);
                    let matrix = [
                        direction.0,
                        direction.1,
                        direction.1,
                        -direction.0,
                        origin.0,
                        origin.1,
                    ];
                    let scale = Scale {
                        matrix: IDENTITY,
                        pattern: 1.0,
                        weight: 1.0,
                        point_mode: 0,
                        point_size: 0.0,
                        frame: [0.0; 4],
                    };
                    push_text(&layout, matrix, &color, stroke.width, &scale, nodes);
                } else if let Some(outline) = self
                    .fonts
                    .symbol(&symbol.style, symbol.shape)
                    .or_else(|| standard_shape(symbol.shape))
                {
                    let matrix = [
                        direction.0 * size,
                        direction.1 * size,
                        direction.1 * size,
                        -direction.0 * size,
                        origin.0,
                        origin.1,
                    ];
                    for path in outline {
                        path.transformed(matrix).write(&mut shapes);
                    }
                } else {
                    self.unknown_shapes = true;
                }
            }
        }
        if !shapes.is_empty() {
            nodes.push(node_path(shapes, Paint::None, solid));
        }
    }

    fn marker(&self, at: Point, color: &str, weight: f64, scale: &Scale, nodes: &mut Vec<Node>) {
        let half = scale.point_size / 2.0;
        let mode = scale.point_mode;
        if mode == 0 || half <= 0.0 {
            let radius = (weight * scale.weight * 0.75).max(0.75);
            nodes.push(node_path(
                circle_path(at.0, at.1, radius),
                Paint::solid(color),
                Stroke::default(),
            ));
            return;
        }
        let mut d = String::new();
        let mut line = |x0: f64, y0: f64, x1: f64, y1: f64| {
            Subpath::line((at.0 + x0, at.1 + y0), (at.0 + x1, at.1 + y1)).write(&mut d);
        };
        match mode & 7 {
            0 => line(0.0, 0.0, 0.01, 0.0),
            2 => {
                line(-half * 2.0, 0.0, half * 2.0, 0.0);
                line(0.0, -half * 2.0, 0.0, half * 2.0);
            }
            3 => {
                line(-half * 2.0, -half * 2.0, half * 2.0, half * 2.0);
                line(-half * 2.0, half * 2.0, half * 2.0, -half * 2.0);
            }
            4 => line(0.0, 0.0, 0.0, -half),
            _ => {}
        }
        if mode & 32 != 0 {
            d.push(' ');
            d.push_str(&circle_path(at.0, at.1, half));
        }
        if mode & 64 != 0 {
            let (x, y) = at;
            Subpath::polygon(
                &[
                    (x - half, y - half),
                    (x + half, y - half),
                    (x + half, y + half),
                    (x - half, y + half),
                ],
                true,
            )
            .write(&mut d);
        }
        let d = d.trim().to_owned();
        if !d.is_empty() {
            let width = (weight * scale.weight).max(THINNEST);
            nodes.push(node_path(d, Paint::None, round_stroke(color, width)));
        }
    }
}

/// A picture whose pixels, with y down, `matrix` puts on the page.
fn picture(href: &str, (columns, rows): Point, matrix: Matrix, opacity: f64) -> Node {
    let [a, b, c, d, e, f] = matrix;
    let is_upright = a > 0.0 && d > 0.0 && (b.abs() + c.abs()) < 1e-6 * (a + d);
    // An upright picture needs no transform, which every viewer and every
    // way back to another format deals with.
    let (x, y, width, height, transform) = if is_upright {
        (e, f, a * columns, d * rows, IDENTITY)
    } else {
        (0.0, 0.0, columns, rows, matrix)
    };
    Node::Image {
        id: String::new(),
        href: href.to_owned(),
        x,
        y,
        width,
        height,
        transform,
        opacity,
        clip_id: None,
        meta: SourceMeta {
            semantic_role: "cad:image".into(),
            ..Default::default()
        },
    }
}

/// The point at a distance along a chain of points, and the direction there.
fn point_along(points: &[Point], distance: f64) -> Option<(Point, Point)> {
    let mut left = distance;
    if left < 0.0 {
        return None;
    }
    for pair in points.windows(2) {
        let (dx, dy) = (pair[1].0 - pair[0].0, pair[1].1 - pair[0].1);
        let length = dx.hypot(dy);
        if length > 0.0 && left <= length {
            let (ux, uy) = (dx / length, dy / length);
            return Some(((pair[0].0 + ux * left, pair[0].1 + uy * left), (ux, uy)));
        }
        left -= length;
    }
    None
}

/// The shapes of AutoCAD's `ltypeshp.shx`, which its own complex line types
/// use, at size 1 with y up: a tick across the line, a zigzag, a box, a
/// circle and the loop of batting insulation.
pub(super) fn standard_shape(number: i32) -> Option<Vec<Subpath>> {
    use std::f64::consts::{PI, TAU};
    Some(match number {
        130 => vec![Subpath::line((0.0, -1.0), (0.0, 1.0))],
        131 => vec![Subpath::polygon(
            &[(0.0, 0.0), (1.0, 1.0), (2.0, 0.0)],
            false,
        )],
        132 => vec![Subpath::polygon(
            &[(0.0, -1.0), (2.0, -1.0), (2.0, 1.0), (0.0, 1.0)],
            true,
        )],
        133 => vec![Subpath::arc((1.0, 0.0), (1.0, 0.0), (0.0, 1.0), 0.0, TAU)],
        134 => vec![
            Subpath::line((0.0, 0.0), (0.0, 2.0)),
            Subpath::arc((1.0, 2.0), (1.0, 0.0), (0.0, 1.0), PI, 0.0),
            Subpath::line((2.0, 2.0), (2.0, 0.0)),
        ],
        _ => return None,
    })
}

/// The part of an infinite line that lies on the page.
fn clip_ray(
    start: Point,
    direction: Point,
    both_ways: bool,
    [x0, y0, x1, y1]: [f64; 4],
) -> Option<(Point, Point)> {
    let mut low = if both_ways { f64::NEG_INFINITY } else { 0.0 };
    let mut high = f64::INFINITY;
    for (at, step, min, max) in [
        (start.0, direction.0, x0, x1),
        (start.1, direction.1, y0, y1),
    ] {
        if step.abs() < 1e-12 {
            if at < min || at > max {
                return None;
            }
            continue;
        }
        let (a, b) = ((min - at) / step, (max - at) / step);
        low = low.max(a.min(b));
        high = high.min(a.max(b));
    }
    (low < high && low.is_finite() && high.is_finite()).then(|| {
        let at = |t: f64| (start.0 + direction.0 * t, start.1 + direction.1 * t);
        (at(low), at(high))
    })
}

fn gradient_paint(gradient: &HatchGradient, bbox: &BBox) -> Paint {
    let colors = &gradient.colors;
    let first = colors.first().cloned().unwrap_or_else(|| "#000000".into());
    let last = colors.last().cloned().unwrap_or_else(|| "#ffffff".into());
    let stop = |offset: f64, color: &str| GradientStop {
        offset,
        color: color.to_owned(),
        opacity: 1.0,
    };
    let name = gradient.name.to_ascii_uppercase();
    // A cylinder is lit in its middle; spheres and curves are drawn as if
    // they were one, since only their directions differ.
    let stops = if name == "LINEAR" {
        vec![stop(0.0, &first), stop(1.0, &last)]
    } else {
        vec![stop(0.0, &first), stop(0.5, &last), stop(1.0, &first)]
    };
    let (sin, cos) = gradient.angle_deg.to_radians().sin_cos();
    let center = (
        (bbox.min_x + bbox.max_x) / 2.0,
        (bbox.min_y + bbox.max_y) / 2.0,
    );
    let half = (bbox.width() * cos.abs() + bbox.height() * sin.abs()) / 2.0;
    Paint::LinearGradient(Box::new(LinearGradient {
        x1: center.0 - cos * half,
        y1: center.1 + sin * half,
        x2: center.0 + cos * half,
        y2: center.1 - sin * half,
        stops,
    }))
}

/// Writes the pieces of a text. `matrix` takes the text's own axes, with y
/// up, to drawing units.
///
/// The letters of a shape font are drawn as its strokes, of the line weight
/// `weight`. The text itself lies over them unseen, so that it can still be
/// found and copied.
fn push_text(
    layout: &Layout,
    matrix: Matrix,
    color: &str,
    weight: f64,
    scale: &Scale,
    nodes: &mut Vec<Node>,
) {
    let whole = compose(scale.matrix, matrix);
    // To the right along the baseline, and down from it.
    let right = (whole[0], whole[1]);
    let down = (-whole[2], -whole[3]);
    let across = right.0.hypot(right.1);
    let size = if across > 0.0 {
        (right.0 * down.1 - right.1 * down.0).abs() / across
    } else {
        0.0
    };
    if size <= 0.0 || !size.is_finite() {
        return;
    }
    // What is left once the letters have their size: a turn, for most
    // texts, and the widening and the slant of the others.
    let linear = [right.0 / size, right.1 / size, down.0 / size, down.1 / size];
    let is_plain = linear
        .iter()
        .zip([1.0, 0.0, 0.0, 1.0])
        .all(|(a, b)| (a - b).abs() < 1e-6);
    for piece in &layout.pieces {
        push_strokes(piece, whole, color, weight, scale, nodes);
        let (x, y) = transform_point(whole, piece.x, piece.y);
        let [a, b, c, d] = linear;
        let transform = if is_plain {
            IDENTITY
        } else {
            [a, b, c, d, x - a * x - c * y, y - b * x - d * y]
        };
        nodes.push(Node::Text {
            id: String::new(),
            x,
            y,
            runs: piece
                .runs
                .iter()
                .map(|run| text_run(run, size, color))
                .collect(),
            anchor: match piece.anchor {
                1 => TextAnchor::Middle,
                2 => TextAnchor::End,
                _ => TextAnchor::Start,
            },
            transform,
            opacity: 1.0,
            stroke: Stroke::default(),
            clip_id: None,
            meta: SourceMeta::default(),
        });
    }
}

fn push_strokes(
    piece: &Piece,
    whole: Matrix,
    color: &str,
    weight: f64,
    scale: &Scale,
    nodes: &mut Vec<Node>,
) {
    let width_of = |run: &Run| run.advance.unwrap_or(0.0);
    let total: f64 = piece.runs.iter().map(width_of).sum();
    let mut at = piece.x - total * f64::from(piece.anchor) / 2.0;
    for run in &piece.runs {
        let start = at;
        at += width_of(run);
        let Some(strokes) = &run.strokes else {
            continue;
        };
        let height = run.size * run.font.capital_height();
        let line = |y: f64| Subpath::line((0.0, y * height), (width_of(run), y * height));
        let lines = [
            run.underline.then(|| line(-0.2)),
            run.line_through.then(|| line(0.5)),
        ];
        let place = compose(whole, [1.0, 0.0, 0.0, 1.0, start, piece.y + run.shift]);
        let mut d = String::new();
        for path in strokes.iter().chain(lines.iter().flatten()) {
            path.transformed(place).write(&mut d);
        }
        if d.is_empty() {
            continue;
        }
        let color = run.color.as_deref().unwrap_or(color);
        let stroke = round_stroke(color, (weight * scale.weight).max(THINNEST));
        let mut node = node_path(d, Paint::None, stroke);
        if let Node::Path { meta, .. } = &mut node {
            meta.semantic_role = "cad:letters".into();
        }
        nodes.push(node);
    }
}

fn text_run(run: &Run, size: f64, color: &str) -> TextRun {
    TextRun {
        text: run.text.clone(),
        font_family: run.font.family.clone(),
        font_size: run.size * size,
        bold: run.font.bold,
        italic: run.font.italic,
        fill: Paint::Solid {
            color: run.color.as_deref().unwrap_or(color).to_owned(),
            opacity: if run.strokes.is_some() { 0.0 } else { 1.0 },
        },
        baseline_shift: run.shift * size,
        glyph_x_offsets: Vec::new(),
        target_advance: run.advance.map(|advance| advance * size),
        underline: run.underline,
        line_through: run.line_through,
        ..TextRun::default()
    }
}

/// The border of a viewport as path data, for clipping.
pub(super) fn rectangle_path([x0, y0, x1, y1]: [f64; 4]) -> String {
    let [x0, y0, x1, y1] = [x0, y0, x1, y1].map(fmt_coord);
    format!("M {x0} {y0} L {x1} {y0} L {x1} {y1} L {x0} {y1} Z")
}
