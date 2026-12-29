//! Decoding of one DXF entity record into the entities that draw it.
//!
//! The reader collects the group code pairs of a record; the functions here
//! turn them into [`Entity`] values. Compound entities (a multileader, a
//! tolerance frame, a multiline) become the lines, arrowheads and texts
//! AutoCAD shows for them.

use std::collections::{BTreeMap, HashMap};

use crate::cad::dxf::acis;
use crate::cad::dxf::geometry::parse_cad_float;
use crate::cad::dxf::plot_style::{full_color, numbered_color};
use crate::cad::dxf::polyline::{ClassicPolyline, ClassicVertex, expand_classic_polyline};
use crate::cad::dxf::proxy;
use crate::cad::dxf::reader::{DxfPair, MAX_VERTICES_PER_POLYLINE, text_anchor_point};
use crate::cad::dxf::types::{
    BY_BLOCK, Entity, HatchBoundary, HatchGradient, HatchLine, InsertGrid, LINE_WEIGHT_BY_BLOCK,
    LwVertex, TextBox, TextFormat, Viewport,
};

/// Upper bound on the lines of one hatch pattern and on the dashes of a line.
const MAX_PATTERN_ITEMS: usize = 1_000;

/// What the decoders need to know of the drawing, and what they find out.
#[derive(Default)]
pub(super) struct Context {
    /// Names by the handle of their table record, for blocks.
    pub block_handles: HashMap<String, String>,
    /// The arrow length of each dimension style, by upper-case name.
    pub arrow_sizes: HashMap<String, f64>,
    /// The text height of each dimension style, by upper-case name.
    pub text_sizes: HashMap<String, f64>,
    /// The attribute definitions of blocks, by handle.
    pub attribute_definitions: HashMap<String, Entity>,
    pub names: proxy::Names,
    /// Solids, regions and surfaces by handle: their type, and their edges
    /// once known.
    pub bodies: BTreeMap<String, (String, Option<Vec<Entity>>)>,
    /// How often each shape is used, by its upper-case name.
    pub shapes: BTreeMap<String, usize>,
    pub not_drawn: BTreeMap<String, usize>,
    pub warnings: Vec<String>,
    /// Inside a block definition rather than among the entities.
    pub in_block: bool,
}

impl Context {
    pub(super) fn skip(&mut self, kind: &str) {
        *self.not_drawn.entry(kind.to_owned()).or_default() += 1;
    }

    fn warn(&mut self, message: String) {
        if !self.warnings.contains(&message) {
            self.warnings.push(message);
        }
    }
}

fn number(pair: &DxfPair) -> f64 {
    parse_cad_float(&pair.value).unwrap_or(0.0)
}

fn integer(pair: &DxfPair) -> i64 {
    pair.value.trim().parse().unwrap_or(0)
}

/// The properties every entity has.
#[derive(Clone)]
struct Common {
    layer: String,
    color: Option<String>,
    line_weight: Option<f64>,
    linetype: Option<String>,
    linetype_scale: f64,
}

impl Common {
    /// Reads them from the part of the record that holds them. Entities
    /// whose own data uses the same group codes say so with `strict`.
    fn read(record: &[DxfPair], strict: bool) -> Self {
        let mut common = Self {
            layer: "0".into(),
            color: None,
            line_weight: None,
            linetype: None,
            linetype_scale: 1.0,
        };
        let mut true_color = None;
        for pair in record {
            match pair.code {
                100 if strict && !pair.value.trim().eq_ignore_ascii_case("AcDbEntity") => break,
                8 => common.layer.clone_from(&pair.value),
                62 => common.color = indexed_color(integer(pair)),
                420 => {
                    true_color = u32::try_from(integer(pair)).ok().map(full_color);
                }
                370 => {
                    common.line_weight = match integer(pair) {
                        weight @ 0..=1_000 => Some(weight as f64 / 100.0),
                        -2 => Some(LINE_WEIGHT_BY_BLOCK),
                        _ => None,
                    };
                }
                6 => {
                    let name = pair.value.trim().to_ascii_uppercase();
                    common.linetype = (name != "BYLAYER" && !name.is_empty()).then_some(name);
                }
                48 => {
                    common.linetype_scale = Some(number(pair))
                        .filter(|scale| *scale > 0.0)
                        .unwrap_or(1.0);
                }
                _ => {}
            }
        }
        common.color = true_color.or(common.color);
        common
    }
}

/// An AutoCAD color index; `None` for the color of the layer.
fn indexed_color(index: i64) -> Option<String> {
    match index {
        0 => Some(BY_BLOCK.into()),
        256 | 257 => None,
        index => Some(numbered_color(
            i16::try_from(index.unsigned_abs()).unwrap_or(7),
        )),
    }
}

/// A color packed with its kind in the top byte, as multileaders store it.
fn packed_color(value: i64, entity: &Option<String>) -> Option<String> {
    let value = value as u32;
    match value >> 24 {
        0xc0 => None,
        0xc2 => Some(full_color(value & 0x00ff_ffff)),
        0xc3 => indexed_color(i64::from(value & 0xff)),
        // "By block" on an entity that stands on its own means its color.
        _ => entity.clone(),
    }
}

// Only the planar OCS cases are exact in this XY preview. Autodesk's arbitrary
// axis rule gives local axes (-X, +Y) when the extrusion points down -Z.
// Do not apply this to WCS coordinates such as LINE endpoints or MTEXT.
struct Extrusion([f64; 3]);

impl Extrusion {
    fn read(record: &[DxfPair]) -> Self {
        let mut extrusion = [0.0, 0.0, 1.0];
        for pair in record {
            if let 210 | 220 | 230 = pair.code {
                extrusion[((pair.code - 210) / 10) as usize] =
                    parse_cad_float(&pair.value).unwrap_or(f64::NAN);
            }
        }
        Self(extrusion)
    }

    fn reflect_x(self, kind: &str, context: &mut Context) -> bool {
        let [x, y, z] = self.0;
        if x == 0.0 && y == 0.0 && z.is_finite() && z != 0.0 {
            return z < 0.0;
        }
        context.warn(format!(
            "DXF {kind}: tilted or invalid extrusion is unsupported; raw XY coordinates were used"
        ));
        false
    }

    /// As [`Self::reflect_x`], letting pass the roundoff that some exporters
    /// leave in the normal of a flat entity. Only at zero elevation: a
    /// nonzero one could turn even a tiny tilt into a visible move.
    fn reflect_x_nearly(self, kind: &str, elevation: f64, context: &mut Context) -> bool {
        let [x, y, z] = self.0;
        if elevation == 0.0 && z.is_finite() && x.hypot(y) <= f64::EPSILON * z.abs() {
            Self([0.0, 0.0, z]).reflect_x(kind, context)
        } else {
            self.reflect_x(kind, context)
        }
    }
}

/// The first value of a group code, as a number.
pub(super) fn first(record: &[DxfPair], code: i32) -> Option<f64> {
    record
        .iter()
        .find(|pair| pair.code == code)
        .and_then(|pair| parse_cad_float(&pair.value))
}

fn last(record: &[DxfPair], code: i32) -> Option<f64> {
    record
        .iter()
        .rev()
        .find(|pair| pair.code == code)
        .and_then(|pair| parse_cad_float(&pair.value))
}

pub(super) fn flag(record: &[DxfPair], code: i32) -> i64 {
    record
        .iter()
        .find(|pair| pair.code == code)
        .map_or(0, integer)
}

pub(super) fn text_of(record: &[DxfPair], code: i32) -> Option<&str> {
    record
        .iter()
        .find(|pair| pair.code == code)
        .map(|pair| pair.value.as_str())
}

/// The point whose X has group `code` and whose Y has `code + 10`.
fn point(record: &[DxfPair], code: i32) -> Option<(f64, f64)> {
    let x = last(record, code);
    let y = last(record, code + 10);
    (x.is_some() || y.is_some()).then(|| (x.unwrap_or(0.0), y.unwrap_or(0.0)))
}

/// Every point of a group code, in order.
pub(super) fn points(record: &[DxfPair], code: i32) -> Vec<(f64, f64)> {
    let mut result = Vec::new();
    let mut x = None;
    for pair in record {
        if pair.code == code {
            x = Some(number(pair));
        } else if pair.code == code + 10
            && let Some(x) = x.take()
        {
            result.push((x, number(pair)));
        }
    }
    result
}

/// The entity types that never show in a drawing, so that leaving them out
/// is no loss.
fn draws_nothing(kind: &str) -> bool {
    matches!(
        kind,
        "SEQEND" | "VERTEX" | "LIGHT" | "SUN" | "CAMERA" | "ENDBLK" | "LAYOUTPRINTCONFIG"
    )
}

/// Turns one record into entities, appended to `out`. `vertices` holds the
/// VERTEX records that followed a POLYLINE.
pub(super) fn decode(
    kind: &str,
    record: &[DxfPair],
    vertices: &[Vec<DxfPair>],
    context: &mut Context,
    out: &mut Vec<Entity>,
) {
    // Extended data repeats no group code of the entity itself.
    let end = record
        .iter()
        .position(|pair| pair.code >= 1_000)
        .unwrap_or(record.len());
    let record = &record[..end];
    // An entity marked invisible is kept in the file but never shown.
    if flag(record, 60) == 1 && !matches!(kind, "MULTILEADER" | "ACAD_TABLE") {
        return;
    }
    match kind {
        "LINE" => decode_line(record, out),
        "POINT" => decode_point(record, out),
        "CIRCLE" => decode_circle(record, context, out),
        "ARC" => decode_arc(record, context, out),
        "ELLIPSE" => decode_ellipse(record, out),
        "LWPOLYLINE" => decode_lwpolyline(record, context, out),
        "POLYLINE" => decode_polyline(record, vertices, context, out),
        "SOLID" | "TRACE" => decode_solid(record, context, out),
        "3DFACE" => decode_face(record, out),
        "TEXT" => {
            if let Some(text) = decode_text(record, 1, 73, "TEXT", context) {
                out.push(text);
            }
        }
        "ATTRIB" => {
            if flag(record, 70) & 1 == 0
                && let Some(text) = decode_text(record, 1, 74, "ATTRIB", context)
            {
                out.push(text);
            }
        }
        "ATTDEF" => decode_attribute_definition(record, context, out),
        "MTEXT" => decode_mtext(record, out),
        "INSERT" => decode_insert(record, context, out),
        "SPLINE" | "HELIX" => decode_spline(record, out),
        "HATCH" | "MPOLYGON" => decode_hatch(record, context, out),
        "DIMENSION" | "ARC_DIMENSION" | "LARGE_RADIAL_DIMENSION" => decode_dimension(record, out),
        "LEADER" => annotation("LEADER", record, out, |out| {
            decode_leader(record, context, out);
        }),
        "MULTILEADER" | "MLEADER" => annotation("MULTILEADER", record, out, |out| {
            decode_multileader(record, context, out);
        }),
        "MLINE" => decode_mline(record, out),
        "ACAD_TABLE" => decode_table(record, context, out),
        "TOLERANCE" => annotation("TOLERANCE", record, out, |out| {
            decode_tolerance(record, context, out);
        }),
        "WIPEOUT" => decode_wipeout(record, out),
        "IMAGE" => decode_image(record, out),
        "3DSOLID" | "BODY" | "REGION" | "SURFACE" | "EXTRUDEDSURFACE" | "LOFTEDSURFACE"
        | "NURBSURFACE" | "PLANESURFACE" | "REVOLVEDSURFACE" | "SWEPTSURFACE" => {
            decode_body(kind, record, context, out);
        }
        "SHAPE" => decode_shape(record, context, out),
        "VIEWPORT" => decode_viewport(record, out),
        "RAY" | "XLINE" => {
            let common = Common::read(record, false);
            if let (Some(start), Some(direction)) = (point(record, 10), point(record, 11)) {
                out.push(Entity::Ray {
                    start,
                    direction,
                    both_ways: kind == "XLINE",
                    layer: common.layer,
                    color: common.color,
                    line_weight: common.line_weight,
                    linetype: common.linetype,
                });
            }
        }
        kind if draws_nothing(kind) => {}
        kind => decode_unknown(kind, record, context, out),
    }
}

/// A solid, a region or a surface: a reference to a block of its edges,
/// which the newer files give only at their end.
fn decode_body(kind: &str, record: &[DxfPair], context: &mut Context, out: &mut Vec<Entity>) {
    let common = Common::read(record, true);
    let Some(handle) = text_of(record, 5) else {
        context.skip(kind);
        return;
    };
    let handle = handle.trim().to_ascii_uppercase();
    let edges = acis::text_of(record)
        .as_deref()
        .and_then(|text| acis::edges(acis::Source::Text(text)));
    out.push(Entity::Insert {
        block_name: body_block(&handle),
        insert: (0.0, 0.0),
        scale: (1.0, 1.0),
        rotation_deg: 0.0,
        grid: InsertGrid::default(),
        layer: common.layer,
        color: common.color,
        line_weight: common.line_weight,
        linetype: common.linetype,
        dictionary: None,
    });
    context.bodies.insert(handle, (kind.to_owned(), edges));
}

/// A symbol of a shape file, drawn by a block that is filled once the file
/// has been read.
fn decode_shape(record: &[DxfPair], context: &mut Context, out: &mut Vec<Entity>) {
    let common = Common::read(record, false);
    let (Some(name), Some(insert)) = (text_of(record, 2), point(record, 10)) else {
        context.skip("SHAPE");
        return;
    };
    let name = name.trim().to_uppercase();
    let size = first(record, 40).unwrap_or(1.0);
    out.push(Entity::Insert {
        block_name: shape_block(&name),
        insert,
        scale: (size * first(record, 41).unwrap_or(1.0), size),
        rotation_deg: first(record, 50).unwrap_or(0.0),
        grid: InsertGrid::default(),
        layer: common.layer,
        color: common.color,
        line_weight: common.line_weight,
        linetype: common.linetype,
        dictionary: None,
    });
    *context.shapes.entry(name).or_default() += 1;
}

/// The name of the block of a shape.
pub(super) fn shape_block(name: &str) -> String {
    format!("*SHAPE {name}")
}

/// The name of the block of the edges of a body. No drawing has such a name.
pub(super) fn body_block(handle: &str) -> String {
    format!("*BODY {handle}")
}

/// An object of another program, or one that is not known here: drawn by the
/// picture it leaves in the file, if there is one.
fn decode_unknown(kind: &str, record: &[DxfPair], context: &mut Context, out: &mut Vec<Entity>) {
    let common = Common::read(record, true);
    let mut parts = proxy::picture(record).map_or_else(Vec::new, |bytes| {
        proxy::decode(
            &bytes,
            &context.names,
            &common.layer,
            &common.color,
            common.line_weight,
        )
    });
    if parts.is_empty() && kind == "MESH" {
        let edges = proxy::mesh_edges(record);
        parts.extend(edges.into_iter().map(|(start, end)| Entity::Line {
            start,
            end,
            layer: common.layer.clone(),
            color: common.color.clone(),
            line_weight: common.line_weight,
            linetype: common.linetype.clone(),
            linetype_scale: common.linetype_scale,
        }));
    }
    if parts.is_empty() {
        context.skip(kind);
    } else {
        out.push(Entity::Annotation {
            kind: "PICTURE",
            parts,
            layer: common.layer,
        });
    }
}

/// Keeps what an explaining entity is drawn with together.
fn annotation(
    kind: &'static str,
    record: &[DxfPair],
    out: &mut Vec<Entity>,
    decode: impl FnOnce(&mut Vec<Entity>),
) {
    let mut parts = Vec::new();
    decode(&mut parts);
    if !parts.is_empty() {
        out.push(Entity::Annotation {
            kind,
            parts,
            layer: Common::read(record, true).layer,
        });
    }
}

fn decode_line(record: &[DxfPair], out: &mut Vec<Entity>) {
    let common = Common::read(record, false);
    out.push(Entity::Line {
        start: point(record, 10).unwrap_or_default(),
        end: point(record, 11).unwrap_or_default(),
        layer: common.layer,
        color: common.color,
        line_weight: common.line_weight,
        linetype: common.linetype,
        linetype_scale: common.linetype_scale,
    });
}

fn decode_point(record: &[DxfPair], out: &mut Vec<Entity>) {
    let common = Common::read(record, false);
    out.push(Entity::Point {
        pt: point(record, 10).unwrap_or_default(),
        layer: common.layer,
        color: common.color,
    });
}

fn decode_circle(record: &[DxfPair], context: &mut Context, out: &mut Vec<Entity>) {
    let common = Common::read(record, false);
    let mut center = point(record, 10).unwrap_or_default();
    if Extrusion::read(record).reflect_x("CIRCLE", context) {
        center.0 = -center.0;
    }
    out.push(Entity::Circle {
        center,
        radius: last(record, 40).unwrap_or(0.0),
        layer: common.layer,
        color: common.color,
        line_weight: common.line_weight,
        linetype: common.linetype,
        linetype_scale: common.linetype_scale,
    });
}

fn decode_arc(record: &[DxfPair], context: &mut Context, out: &mut Vec<Entity>) {
    let common = Common::read(record, false);
    let mut center = point(record, 10).unwrap_or_default();
    let mut start_deg = last(record, 50).unwrap_or(0.0);
    let mut end_deg = last(record, 51).unwrap_or(0.0);
    if Extrusion::read(record).reflect_x("ARC", context) {
        // The reflection turns the arc round, so its ends change places.
        center.0 = -center.0;
        (start_deg, end_deg) = (180.0 - end_deg, 180.0 - start_deg);
    }
    out.push(Entity::Arc {
        center,
        radius: last(record, 40).unwrap_or(0.0),
        start_deg,
        end_deg,
        layer: common.layer,
        color: common.color,
        line_weight: common.line_weight,
        linetype: common.linetype,
        linetype_scale: common.linetype_scale,
    });
}

fn decode_ellipse(record: &[DxfPair], out: &mut Vec<Entity>) {
    let common = Common::read(record, false);
    let mut start_param = last(record, 41).unwrap_or(0.0);
    let mut end_param = last(record, 42).unwrap_or(std::f64::consts::TAU);
    // Center and axis are world coordinates; the normal only says which way
    // round the parameter runs.
    let [x, y, z] = Extrusion::read(record).0;
    if x == 0.0 && y == 0.0 && z < 0.0 {
        (start_param, end_param) = (-end_param, -start_param);
    }
    out.push(Entity::Ellipse {
        center: point(record, 10).unwrap_or_default(),
        major_axis: point(record, 11).unwrap_or((1.0, 0.0)),
        axis_ratio: last(record, 40).unwrap_or(1.0),
        start_param,
        end_param,
        layer: common.layer,
        color: common.color,
        line_weight: common.line_weight,
        linetype: common.linetype,
        linetype_scale: common.linetype_scale,
    });
}

fn decode_lwpolyline(record: &[DxfPair], context: &mut Context, out: &mut Vec<Entity>) {
    let common = Common::read(record, false);
    let mut vertices: Vec<LwVertex> = Vec::new();
    let mut widths: Vec<(f64, f64)> = Vec::new();
    let constant = last(record, 43).filter(|width| *width > 0.0);
    let mut x = None;
    let mut in_vertices = false;
    for pair in record {
        match pair.code {
            10 => {
                x = Some(number(pair));
                in_vertices = true;
            }
            20 => {
                if let Some(x) = x.take()
                    && vertices.len() < MAX_VERTICES_PER_POLYLINE
                {
                    vertices.push(LwVertex {
                        x,
                        y: number(pair),
                        bulge: 0.0,
                    });
                    widths.push((constant.unwrap_or(0.0), constant.unwrap_or(0.0)));
                }
            }
            42 => {
                if let Some(vertex) = vertices.last_mut() {
                    vertex.bulge = number(pair);
                }
            }
            40 if in_vertices => {
                if let Some(width) = widths.last_mut() {
                    width.0 = number(pair).max(0.0);
                }
            }
            41 if in_vertices => {
                if let Some(width) = widths.last_mut() {
                    width.1 = number(pair).max(0.0);
                }
            }
            _ => {}
        }
    }
    let elevation = record
        .iter()
        .find(|pair| pair.code == 38)
        .map_or(0.0, |pair| parse_cad_float(&pair.value).unwrap_or(f64::NAN));
    if Extrusion::read(record).reflect_x_nearly("LWPOLYLINE", elevation, context) {
        // Reflection reverses the signed sweep, not vertex order. The last
        // vertex owns the closing edge, so transform it exactly once too.
        for v in &mut vertices {
            v.x = -v.x;
            v.bulge = -v.bulge;
        }
    }
    let flags = flag(record, 70);
    out.push(Entity::LwPolyline {
        vertices,
        is_closed: flags & 1 != 0,
        layer: common.layer,
        color: common.color,
        line_weight: common.line_weight,
        linetype: common.linetype,
        linetype_scale: common.linetype_scale,
        widths: used_widths(widths),
        continuous_linetype: flags & 128 != 0,
    });
}

/// Widths, or nothing when they are all zero.
fn used_widths(widths: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    if widths.iter().any(|(start, end)| *start > 0.0 || *end > 0.0) {
        widths
    } else {
        Vec::new()
    }
}

fn decode_polyline(
    record: &[DxfPair],
    vertices: &[Vec<DxfPair>],
    context: &mut Context,
    out: &mut Vec<Entity>,
) {
    let common = Common::read(record, false);
    let count = |code| flag(record, code).clamp(0, 65_535) as usize;
    let flags = flag(record, 70).clamp(0, 65_535) as u16;
    // 3D polylines and meshes are in world coordinates.
    let is_flat = flags & (8 | 16 | 64) == 0;
    let mirrored = is_flat
        && Extrusion::read(record).reflect_x_nearly(
            "POLYLINE",
            last(record, 30).unwrap_or(0.0),
            context,
        );
    let default_width = (
        last(record, 40).unwrap_or(0.0).max(0.0),
        last(record, 41).unwrap_or(0.0).max(0.0),
    );
    let mut widths = Vec::with_capacity(vertices.len());
    let mut decoded = Vec::with_capacity(vertices.len());
    for vertex in vertices.iter().take(MAX_VERTICES_PER_POLYLINE) {
        let mut result = ClassicVertex {
            x: last(vertex, 10).unwrap_or(0.0),
            y: last(vertex, 20).unwrap_or(0.0),
            bulge: last(vertex, 42).unwrap_or(0.0),
            flags: flag(vertex, 70).clamp(0, 255) as u8,
            face: None,
        };
        if vertex.iter().any(|pair| (71..=74).contains(&pair.code)) {
            result.face =
                Some([71, 72, 73, 74].map(|code| flag(vertex, code).clamp(-32_768, 32_767) as i16));
        }
        if mirrored {
            result.x = -result.x;
            result.bulge = -result.bulge;
        }
        decoded.push(result);
        widths.push((
            last(vertex, 40).unwrap_or(default_width.0).max(0.0),
            last(vertex, 41).unwrap_or(default_width.1).max(0.0),
        ));
    }
    expand_classic_polyline(
        ClassicPolyline {
            flags,
            m_count: count(71),
            n_count: count(72),
            vertices: decoded,
            layer: common.layer,
            color: common.color,
            line_weight: common.line_weight,
            linetype: common.linetype,
            linetype_scale: common.linetype_scale,
            widths: used_widths(widths),
        },
        out,
    );
}

fn four_points(record: &[DxfPair]) -> [(f64, f64); 4] {
    let mut corners = [10, 11, 12, 13].map(|code| point(record, code));
    // A triangle may leave the fourth corner out.
    if corners[3].is_none() {
        corners[3] = corners[2];
    }
    corners.map(Option::unwrap_or_default)
}

fn decode_solid(record: &[DxfPair], context: &mut Context, out: &mut Vec<Entity>) {
    let common = Common::read(record, false);
    let mut points = four_points(record);
    if Extrusion::read(record).reflect_x_nearly("SOLID", 0.0, context) {
        for point in &mut points {
            point.0 = -point.0;
        }
    }
    out.push(Entity::Solid {
        points,
        layer: common.layer,
        color: common.color,
    });
}

fn decode_face(record: &[DxfPair], out: &mut Vec<Entity>) {
    let common = Common::read(record, false);
    let hidden = flag(record, 70);
    out.push(Entity::Face {
        points: four_points(record),
        visible: [1, 2, 4, 8].map(|edge| hidden & edge == 0),
        layer: common.layer,
        color: common.color,
    });
}

/// Reads the text of a TEXT, ATTRIB or ATTDEF: its string has group `value`,
/// its vertical justification group `vertical`.
fn decode_text(
    record: &[DxfPair],
    value: i32,
    vertical: i32,
    kind: &str,
    context: &mut Context,
) -> Option<Entity> {
    let common = Common::read(record, false);
    let text = text_of(record, value)?.to_owned();
    if text.is_empty() {
        return None;
    }
    let insert = (
        first(record, 10).unwrap_or(0.0),
        first(record, 20).unwrap_or(0.0),
    );
    let align_pt = (first(record, 11).is_some() || first(record, 21).is_some()).then(|| {
        (
            first(record, 11).unwrap_or(0.0),
            first(record, 21).unwrap_or(0.0),
        )
    });
    let mut h_align = flag(record, 72).clamp(0, 5) as u8;
    let v_align = flag(record, vertical).clamp(0, 3) as u8;
    let mut rotation_deg = first(record, 50).unwrap_or(0.0);
    let mut anchor = text_anchor_point(insert, align_pt, h_align, v_align);
    let span = align_pt
        .filter(|_| matches!(h_align, 3 | 5))
        .map(|end| (end.0 - insert.0, end.1 - insert.1))
        .filter(|(dx, dy)| dx.hypot(*dy) > 0.0);
    if let Some((dx, dy)) = span {
        rotation_deg = dy.atan2(dx).to_degrees();
    }
    if Extrusion::read(record).reflect_x(kind, context) {
        // Reflect the selected OCS anchor (not necessarily group 10). Keep
        // glyphs readable, approximating the reflected baseline and anchor.
        anchor.0 = -anchor.0;
        rotation_deg = -rotation_deg;
        h_align = match h_align {
            0 => 2,
            2 => 0,
            other => other,
        };
        context.warn("DXF TEXT: negative-Z anchors were reflected, but glyphs are not mirrored; text layout is approximate".into());
    }
    let generation = flag(record, 71);
    Some(Entity::Text {
        text,
        insert: anchor,
        height: first(record, 40).filter(|h| *h > 0.0).unwrap_or(2.5),
        rotation_deg,
        layer: common.layer,
        color: common.color,
        h_align,
        v_align,
        format: TextFormat {
            style: text_of(record, 7).unwrap_or_default().to_owned(),
            width_factor: first(record, 41).filter(|w| *w > 0.0).unwrap_or(1.0),
            oblique_deg: first(record, 51).unwrap_or(0.0),
            backward: generation & 2 != 0,
            upside_down: generation & 4 != 0,
            span: span.map(|(dx, dy)| dx.hypot(dy)),
        },
        line_weight: common.line_weight,
    })
}

/// An attribute definition shows its tag where it stands on its own. In a
/// block it is a blank for the attributes of each reference, unless it is
/// constant.
fn decode_attribute_definition(record: &[DxfPair], context: &mut Context, out: &mut Vec<Entity>) {
    let flags = flag(record, 70);
    let constant = flags & 2 != 0;
    if context.in_block {
        if let Some(handle) = text_of(record, 5)
            && let Some(text) = decode_text(record, 2, 74, "ATTDEF", context)
        {
            context
                .attribute_definitions
                .insert(handle.trim().to_owned(), text);
        }
        if !constant {
            return;
        }
    }
    if flags & 1 != 0 {
        return;
    }
    let value = if constant { 1 } else { 2 };
    if let Some(text) = decode_text(record, value, 74, "ATTDEF", context) {
        out.push(text);
    }
}

fn decode_mtext(record: &[DxfPair], out: &mut Vec<Entity>) {
    // An embedded object repeats the group codes of a column setting.
    let end = record
        .iter()
        .position(|pair| pair.code == 101)
        .unwrap_or(record.len());
    let record = &record[..end];
    let common = Common::read(record, false);
    let mut text = String::new();
    for pair in record {
        if let 1 | 3 = pair.code {
            text.push_str(&pair.value);
        }
    }
    let mut rotation_deg = last(record, 50).unwrap_or(0.0);
    if let Some((x, y)) = point(record, 11).filter(|(x, y)| x.hypot(*y) > 0.0) {
        // Whichever of the angle and the direction comes last counts.
        let position = |code| record.iter().rposition(|pair| pair.code == code);
        if position(11) > position(50) {
            rotation_deg = y.atan2(x).to_degrees();
        }
    }
    // 1 fills with a color, 2 with that of the paper, 16 adds a frame.
    let kinds = flag(record, 90);
    let height = first(record, 40).filter(|h| *h > 0.0).unwrap_or(2.5);
    let text_box = (kinds & 0b1_0011 != 0).then(|| TextBox {
        fill: if kinds & 1 != 0 {
            let own = record.iter().find(|pair| pair.code == 421);
            own.and_then(|pair| u32::try_from(integer(pair)).ok())
                .map(full_color)
                .or_else(|| indexed_color(flag(record, 63)))
        } else {
            (kinds & 2 != 0).then(|| full_color(0x00ff_ffff))
        },
        has_frame: kinds & 16 != 0,
        margin: (first(record, 45).unwrap_or(1.5).clamp(1.0, 5.0) - 1.0) * height,
    });
    out.push(Entity::MText {
        text,
        insert: point(record, 10).unwrap_or_default(),
        height,
        rotation_deg,
        layer: common.layer,
        color: common.color,
        attachment: flag(record, 71).clamp(1, 9) as u8,
        style: text_of(record, 7).unwrap_or_default().to_owned(),
        width: first(record, 41).unwrap_or(0.0).max(0.0),
        line_spacing: first(record, 44).filter(|s| *s > 0.0).unwrap_or(1.0),
        text_box,
        line_weight: common.line_weight,
    });
}

fn decode_insert(record: &[DxfPair], context: &mut Context, out: &mut Vec<Entity>) {
    let Some(block_name) = text_of(record, 2).filter(|name| !name.is_empty()) else {
        return;
    };
    let common = Common::read(record, false);
    let mut insert = point(record, 10).unwrap_or_default();
    let mut scale = (
        first(record, 41).unwrap_or(1.0),
        first(record, 42).unwrap_or(1.0),
    );
    let mut rotation_deg = first(record, 50).unwrap_or(0.0);
    let count = |code| {
        record
            .iter()
            .find(|pair| pair.code == code)
            .map_or(1, |pair| {
                pair.value.trim().parse::<i16>().unwrap_or(1).max(1)
            }) as u16
    };
    let mut grid = InsertGrid {
        columns: count(70),
        rows: count(71),
        column_spacing: first(record, 44).unwrap_or(0.0),
        row_spacing: first(record, 45).unwrap_or(0.0),
    };
    if Extrusion::read(record).reflect_x_nearly("INSERT", 0.0, context) {
        // Mirroring after the turn is turning the other way after mirroring.
        insert.0 = -insert.0;
        scale.0 = -scale.0;
        rotation_deg = -rotation_deg;
        grid.column_spacing = -grid.column_spacing;
    }
    out.push(Entity::Insert {
        block_name: block_name.to_owned(),
        insert,
        scale,
        rotation_deg,
        grid,
        layer: common.layer,
        color: common.color,
        line_weight: common.line_weight,
        linetype: common.linetype,
        dictionary: extension_dictionary(record),
    });
}

/// The handle of the dictionary that holds what else is known of an entity.
fn extension_dictionary(record: &[DxfPair]) -> Option<String> {
    let start = record
        .iter()
        .position(|pair| pair.code == 102 && pair.value.trim() == "{ACAD_XDICTIONARY")?;
    record[start..]
        .iter()
        .take_while(|pair| pair.code != 102 || pair.value.trim() != "}")
        .find(|pair| pair.code == 360)
        .map(|pair| pair.value.trim().to_owned())
}

fn decode_spline(record: &[DxfPair], out: &mut Vec<Entity>) {
    let end = record
        .iter()
        .position(|pair| pair.code == 100 && pair.value.trim() == "AcDbHelix")
        .unwrap_or(record.len());
    let record = &record[..end];
    let common = Common::read(record, false);
    let values = |code: i32| -> Vec<f64> {
        record
            .iter()
            .filter(|pair| pair.code == code)
            .filter_map(|pair| parse_cad_float(&pair.value))
            .collect()
    };
    let control_points = points(record, 10);
    let weights = values(41);
    out.push(Entity::Spline {
        degree: flag(record, 71).clamp(1, 25) as usize,
        knots: values(40),
        is_closed: flag(record, 70) & 1 != 0,
        weights: if weights.len() == control_points.len() {
            weights
        } else {
            Vec::new()
        },
        control_points,
        fit_points: points(record, 11),
        layer: common.layer,
        color: common.color,
        line_weight: common.line_weight,
        linetype: common.linetype,
        linetype_scale: common.linetype_scale,
    });
}

/// Walks the pairs of a hatch, whose group codes mean something else in each
/// part of it.
struct Walk<'a> {
    pairs: &'a [DxfPair],
    at: usize,
}

impl Walk<'_> {
    fn peek(&self) -> Option<i32> {
        self.pairs.get(self.at).map(|pair| pair.code)
    }

    /// The value of the next pair if it has this code.
    fn take(&mut self, code: i32) -> Option<f64> {
        let pair = self.pairs.get(self.at).filter(|pair| pair.code == code)?;
        self.at += 1;
        Some(number(pair))
    }

    fn take_count(&mut self, code: i32, most: usize) -> usize {
        self.take(code).unwrap_or(0.0).clamp(0.0, most as f64) as usize
    }

    fn take_point(&mut self, code: i32) -> Option<(f64, f64)> {
        let x = self.take(code)?;
        let y = self.take(code + 10)?;
        self.take(code + 20);
        Some((x, y))
    }
}

fn plain_edge_line(start: (f64, f64), end: (f64, f64)) -> Entity {
    Entity::Line {
        start,
        end,
        layer: String::new(),
        color: None,
        line_weight: None,
        linetype: None,
        linetype_scale: 1.0,
    }
}

fn hatch_edge(walk: &mut Walk<'_>) -> Option<Entity> {
    let layer = String::new();
    match walk.take(72)? as i64 {
        1 => Some(plain_edge_line(walk.take_point(10)?, walk.take_point(11)?)),
        2 => {
            let center = walk.take_point(10)?;
            let radius = walk.take(40)?;
            let start = walk.take(50)?;
            let end = walk.take(51)?;
            let (start_deg, end_deg) = if walk.take(73).unwrap_or(1.0) == 0.0 {
                (-end, -start)
            } else {
                (start, end)
            };
            Some(Entity::Arc {
                center,
                radius,
                start_deg,
                end_deg,
                layer,
                color: None,
                line_weight: None,
                linetype: None,
                linetype_scale: 1.0,
            })
        }
        3 => {
            let center = walk.take_point(10)?;
            let major_axis = walk.take_point(11)?;
            let axis_ratio = walk.take(40)?;
            let start = walk.take(50)?.to_radians();
            let end = walk.take(51)?.to_radians();
            let (start_param, end_param) = if walk.take(73).unwrap_or(1.0) == 0.0 {
                (-end, -start)
            } else {
                (start, end)
            };
            Some(Entity::Ellipse {
                center,
                major_axis,
                axis_ratio,
                start_param,
                end_param,
                layer,
                color: None,
                line_weight: None,
                linetype: None,
                linetype_scale: 1.0,
            })
        }
        4 => {
            let degree = walk.take_count(94, 25).max(1);
            walk.take(73);
            walk.take(74);
            let knot_count = walk.take_count(95, MAX_VERTICES_PER_POLYLINE);
            let control_count = walk.take_count(96, MAX_VERTICES_PER_POLYLINE);
            let mut knots = Vec::new();
            while knots.len() < knot_count {
                knots.push(walk.take(40)?);
            }
            let mut control_points = Vec::new();
            let mut weights = Vec::new();
            while control_points.len() < control_count {
                control_points.push(walk.take_point(10)?);
                if let Some(weight) = walk.take(42) {
                    weights.push(weight);
                }
            }
            let mut fit_points = Vec::new();
            // The same code counts the source objects of the path, so it is
            // only the spline's when points follow it.
            if walk.peek() == Some(97)
                && walk
                    .pairs
                    .get(walk.at + 1)
                    .is_some_and(|pair| matches!(pair.code, 11 | 12 | 97 | 72))
            {
                walk.at += 1;
                while let Some(point) = walk.take_point(11) {
                    fit_points.push(point);
                }
                walk.take_point(12);
                walk.take_point(13);
            }
            Some(Entity::Spline {
                degree,
                weights: if weights.len() == control_points.len() {
                    weights
                } else {
                    Vec::new()
                },
                control_points,
                knots,
                is_closed: false,
                fit_points,
                layer,
                color: None,
                line_weight: None,
                linetype: None,
                linetype_scale: 1.0,
            })
        }
        _ => None,
    }
}

fn hatch_boundary(walk: &mut Walk<'_>) -> Option<HatchBoundary> {
    let kind = walk.take(92)? as i64;
    let boundary = if kind & 2 != 0 {
        walk.take(72);
        let is_closed = walk.take(73).unwrap_or(1.0) != 0.0;
        let count = walk.take_count(93, MAX_VERTICES_PER_POLYLINE);
        let mut vertices = Vec::new();
        while vertices.len() < count {
            let (x, y) = walk.take_point(10)?;
            vertices.push(LwVertex {
                x,
                y,
                bulge: walk.take(42).unwrap_or(0.0),
            });
        }
        HatchBoundary::Polyline {
            vertices,
            is_closed,
        }
    } else {
        let count = walk.take_count(93, MAX_VERTICES_PER_POLYLINE);
        let mut edges = Vec::new();
        while edges.len() < count {
            edges.push(hatch_edge(walk)?);
        }
        HatchBoundary::Edges(edges)
    };
    // The handles of the entities the boundary was picked from.
    while let Some(97 | 330) = walk.peek() {
        walk.at += 1;
    }
    Some(boundary)
}

fn decode_hatch(record: &[DxfPair], context: &mut Context, out: &mut Vec<Entity>) {
    let common = Common::read(record, true);
    let path_count_at = record
        .iter()
        .position(|pair| pair.code == 91)
        .unwrap_or(record.len());
    let (head, body) = record.split_at(path_count_at);
    let mut walk = Walk { pairs: body, at: 0 };
    let count = walk.take_count(91, MAX_VERTICES_PER_POLYLINE);
    let mut boundaries = Vec::new();
    let mut complete = true;
    while boundaries.len() < count {
        match hatch_boundary(&mut walk) {
            Some(boundary) => boundaries.push(boundary),
            None => {
                complete = false;
                break;
            }
        }
    }
    if !complete {
        context.warn(
            "DXF HATCH: a boundary could not be read; the hatch is drawn without that part".into(),
        );
    }
    let tail = &body[walk.at.min(body.len())..];
    let mut lines: Vec<HatchLine> = Vec::new();
    if let Some(at) = tail.iter().position(|pair| pair.code == 78) {
        let mut walk = Walk {
            pairs: tail,
            at: at + 1,
        };
        while let Some(angle_deg) = walk.take(53) {
            let mut line = HatchLine {
                angle_deg,
                base: (walk.take(43).unwrap_or(0.0), walk.take(44).unwrap_or(0.0)),
                offset: (walk.take(45).unwrap_or(0.0), walk.take(46).unwrap_or(0.0)),
                dashes: Vec::new(),
            };
            walk.take(79);
            while let Some(dash) = walk.take(49) {
                if line.dashes.len() < MAX_PATTERN_ITEMS {
                    line.dashes.push(dash);
                }
            }
            if lines.len() < MAX_PATTERN_ITEMS {
                lines.push(line);
            }
        }
    }
    let gradient = (flag(tail, 450) == 1).then(|| {
        let mut colors: Vec<String> = tail
            .iter()
            .filter(|pair| pair.code == 421)
            .filter_map(|pair| u32::try_from(integer(pair)).ok())
            .map(full_color)
            .collect();
        if colors.is_empty() {
            colors = tail
                .iter()
                .filter(|pair| pair.code == 63)
                .filter_map(|pair| indexed_color(integer(pair)))
                .collect();
        }
        HatchGradient {
            name: text_of(tail, 470).unwrap_or("LINEAR").to_owned(),
            angle_deg: first(tail, 460).unwrap_or(0.0).to_degrees(),
            colors,
        }
    });
    if Extrusion::read(head).reflect_x_nearly("HATCH", 0.0, context) {
        for boundary in &mut boundaries {
            mirror_boundary(boundary);
        }
        for line in &mut lines {
            line.angle_deg = 180.0 - line.angle_deg;
            line.base.0 = -line.base.0;
            line.offset.0 = -line.offset.0;
        }
    }
    out.push(Entity::Hatch {
        boundaries,
        is_solid: flag(head, 70) & 1 != 0,
        pattern_name: text_of(head, 2).unwrap_or_default().to_owned(),
        layer: common.layer,
        color: common.color,
        lines,
        style: flag(tail, 75).clamp(0, 2) as u8,
        gradient,
    });
}

fn mirror_boundary(boundary: &mut HatchBoundary) {
    match boundary {
        HatchBoundary::Polyline { vertices, .. } => {
            for vertex in vertices {
                vertex.x = -vertex.x;
                vertex.bulge = -vertex.bulge;
            }
        }
        HatchBoundary::Edges(edges) => {
            for edge in edges {
                match edge {
                    Entity::Line { start, end, .. } => {
                        start.0 = -start.0;
                        end.0 = -end.0;
                    }
                    Entity::Arc {
                        center,
                        start_deg,
                        end_deg,
                        ..
                    } => {
                        center.0 = -center.0;
                        (*start_deg, *end_deg) = (180.0 - *end_deg, 180.0 - *start_deg);
                    }
                    Entity::Ellipse {
                        center,
                        major_axis,
                        start_param,
                        end_param,
                        ..
                    } => {
                        center.0 = -center.0;
                        major_axis.0 = -major_axis.0;
                        (*start_param, *end_param) = (-*end_param, -*start_param);
                    }
                    Entity::Spline {
                        control_points,
                        fit_points,
                        ..
                    } => {
                        for point in control_points.iter_mut().chain(fit_points) {
                            point.0 = -point.0;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn decode_dimension(record: &[DxfPair], out: &mut Vec<Entity>) {
    let common = Common::read(record, false);
    out.push(Entity::Dimension {
        block_name: text_of(record, 2)
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
        text: text_of(record, 1).unwrap_or_default().to_owned(),
        // The middle of the text, where the file gives it.
        insert: point(record, 11)
            .or_else(|| point(record, 10))
            .unwrap_or_default(),
        layer: common.layer,
        color: common.color,
    });
}

/// The usual arrowhead: a filled triangle, a third as wide as it is long.
/// AutoCAD leaves it out where the line is too short to hold it.
fn arrowhead(tip: (f64, f64), towards: (f64, f64), length: f64) -> Option<[(f64, f64); 4]> {
    let (dx, dy) = (towards.0 - tip.0, towards.1 - tip.1);
    let distance = dx.hypot(dy);
    if length <= 0.0 || distance < length * 2.0 || !distance.is_finite() {
        return None;
    }
    let (ux, uy) = (dx / distance * length, dy / distance * length);
    let base = (tip.0 + ux, tip.1 + uy);
    let left = (base.0 - uy / 6.0, base.1 + ux / 6.0);
    let right = (base.0 + uy / 6.0, base.1 - ux / 6.0);
    Some([tip, left, right, right])
}

fn decode_leader(record: &[DxfPair], context: &mut Context, out: &mut Vec<Entity>) {
    let common = Common::read(record, false);
    let vertices = points(record, 10);
    if vertices.len() < 2 {
        return;
    }
    let style = text_of(record, 3).unwrap_or_default().to_ascii_uppercase();
    let has_arrow = record
        .iter()
        .find(|pair| pair.code == 71)
        .is_none_or(|pair| integer(pair) != 0);
    if has_arrow
        && let Some(points) = arrowhead(
            vertices[0],
            vertices[1],
            context.arrow_sizes.get(&style).copied().unwrap_or(0.0),
        )
    {
        out.push(Entity::Solid {
            points,
            layer: common.layer.clone(),
            color: common.color.clone(),
        });
    }
    if flag(record, 72) == 1 && vertices.len() > 2 {
        out.push(Entity::Spline {
            degree: 3,
            control_points: Vec::new(),
            knots: Vec::new(),
            is_closed: false,
            weights: Vec::new(),
            fit_points: vertices,
            layer: common.layer,
            color: common.color,
            line_weight: common.line_weight,
            linetype: common.linetype,
            linetype_scale: common.linetype_scale,
        });
        return;
    }
    out.push(Entity::Leader {
        vertices,
        layer: common.layer,
        color: common.color,
        line_weight: common.line_weight,
        linetype: common.linetype,
    });
}

/// One leader of a multileader: where it meets the text, and its lines.
#[derive(Default)]
struct LeaderBranch {
    landing: Option<(f64, f64)>,
    dogleg: (f64, f64),
    dogleg_length: f64,
    lines: Vec<Vec<(f64, f64)>>,
}

fn decode_multileader(record: &[DxfPair], context: &mut Context, out: &mut Vec<Entity>) {
    let common = Common::read(record, true);
    let find = |text: &str| {
        record
            .iter()
            .position(|pair| pair.code >= 300 && pair.value.trim() == text)
    };
    let Some(start) = find("CONTEXT_DATA{") else {
        context.skip("MULTILEADER");
        return;
    };
    let end = record
        .iter()
        .rposition(|pair| pair.code == 301 && pair.value.trim() == "}")
        .unwrap_or(record.len());
    let first_leader = find("LEADER{").unwrap_or(end).clamp(start, end);
    let content = &record[start..first_leader];
    let tail = &record[end..];

    let mut branches: Vec<LeaderBranch> = Vec::new();
    let mut in_line = false;
    let mut x = 0.0;
    for pair in &record[first_leader..end] {
        match (pair.code, pair.value.trim()) {
            (302, "LEADER{") => {
                branches.push(LeaderBranch::default());
                in_line = false;
            }
            (304, "LEADER_LINE{") => {
                in_line = true;
                if let Some(branch) = branches.last_mut() {
                    branch.lines.push(Vec::new());
                }
            }
            (305, _) => in_line = false,
            (10 | 11, _) => x = number(pair),
            (20, _) => {
                let y = number(pair);
                if let Some(branch) = branches.last_mut() {
                    if !in_line {
                        branch.landing = Some((x, y));
                    } else if let Some(line) = branch.lines.last_mut() {
                        line.push((x, y));
                    }
                }
            }
            (21, _) if !in_line => {
                if let Some(branch) = branches.last_mut() {
                    branch.dogleg = (x, number(pair));
                }
            }
            (40, _) if !in_line => {
                if let Some(branch) = branches.last_mut() {
                    branch.dogleg_length = number(pair);
                }
            }
            _ => {}
        }
    }

    let line_color = packed_color(
        tail.iter()
            .find(|pair| pair.code == 91)
            .map_or(-1_056_964_608, integer),
        &common.color,
    );
    // 0 draws no leader, 2 a curved one.
    let line_kind = tail.iter().find(|pair| pair.code == 170).map_or(1, integer);
    let has_dogleg = flag(tail, 291) != 0;
    let arrow_block = text_of(tail, 342)
        .and_then(|handle| context.block_handles.get(handle.trim()))
        .map(|name| name.to_ascii_uppercase());
    let arrow_length = if arrow_block.as_deref() == Some("_NONE") {
        0.0
    } else {
        first(content, 140).unwrap_or(0.0)
    };
    let line_weight = match tail.iter().find(|pair| pair.code == 171).map(integer) {
        Some(weight @ 0..=1_000) => Some(weight as f64 / 100.0),
        Some(-1) => None,
        _ => common.line_weight,
    };
    if line_kind != 0 {
        for branch in &branches {
            let end = branch.landing.map(|(x, y)| {
                (
                    x + branch.dogleg.0 * branch.dogleg_length,
                    y + branch.dogleg.1 * branch.dogleg_length,
                )
            });
            for line in &branch.lines {
                let mut vertices = line.clone();
                vertices.extend(branch.landing);
                if vertices.len() < 2 {
                    continue;
                }
                if let Some(points) = arrowhead(vertices[0], vertices[1], arrow_length) {
                    out.push(Entity::Solid {
                        points,
                        layer: common.layer.clone(),
                        color: line_color.clone(),
                    });
                }
                if line_kind == 2 && vertices.len() > 2 {
                    out.push(Entity::Spline {
                        degree: 3,
                        control_points: Vec::new(),
                        knots: Vec::new(),
                        is_closed: false,
                        weights: Vec::new(),
                        fit_points: vertices,
                        layer: common.layer.clone(),
                        color: line_color.clone(),
                        line_weight,
                        linetype: common.linetype.clone(),
                        linetype_scale: common.linetype_scale,
                    });
                    continue;
                }
                if has_dogleg && line_kind == 1 {
                    vertices.extend(end);
                }
                out.push(Entity::Leader {
                    vertices,
                    layer: common.layer.clone(),
                    color: line_color.clone(),
                    line_weight,
                    linetype: common.linetype.clone(),
                });
            }
        }
    }

    if flag(content, 290) != 0
        && let Some(text) = text_of(content, 304).filter(|text| !text.is_empty())
    {
        let direction = point(content, 13).unwrap_or((1.0, 0.0));
        out.push(Entity::MText {
            text: text.to_owned(),
            insert: point(content, 12).unwrap_or_default(),
            height: first(content, 41).filter(|h| *h > 0.0).unwrap_or(2.5),
            rotation_deg: direction.1.atan2(direction.0).to_degrees(),
            layer: common.layer.clone(),
            color: packed_color(
                content
                    .iter()
                    .find(|pair| pair.code == 90)
                    .map_or(-1_056_964_608, integer),
                &common.color,
            ),
            // Left, center or right, always hanging from the top.
            attachment: flag(content, 171).clamp(1, 3) as u8,
            style: text_of(content, 340).unwrap_or_default().trim().to_owned(),
            width: first(content, 43).unwrap_or(0.0).max(0.0),
            line_spacing: first(content, 45).filter(|s| *s > 0.0).unwrap_or(1.0),
            text_box: (flag(tail, 292) != 0).then(|| TextBox {
                fill: None,
                has_frame: true,
                margin: first(content, 145).unwrap_or(0.0).max(0.0),
            }),
            line_weight: common.line_weight,
        });
    }
    if flag(content, 296) != 0
        && let Some(block_name) = text_of(content, 341)
            .and_then(|handle| context.block_handles.get(handle.trim()))
            .cloned()
    {
        let insert = point(content, 15).unwrap_or_default();
        let scale = (
            first(content, 16).unwrap_or(1.0),
            first(content, 26).unwrap_or(1.0),
        );
        let rotation = first(content, 46).unwrap_or(0.0);
        out.push(Entity::Insert {
            block_name,
            insert,
            scale,
            rotation_deg: rotation.to_degrees(),
            grid: InsertGrid::default(),
            layer: common.layer.clone(),
            color: common.color.clone(),
            line_weight: common.line_weight,
            linetype: common.linetype.clone(),
            dictionary: None,
        });
        decode_leader_attributes(tail, insert, scale, rotation, context, out);
    }
}

/// The values a multileader gives the attributes of its block, such as the
/// number in a balloon.
fn decode_leader_attributes(
    tail: &[DxfPair],
    insert: (f64, f64),
    scale: (f64, f64),
    rotation: f64,
    context: &Context,
    out: &mut Vec<Entity>,
) {
    let mut handle = None;
    for pair in tail {
        if pair.code == 330 {
            handle = Some(pair.value.trim());
        } else if pair.code == 302
            && let Some(definition) =
                handle.and_then(|handle| context.attribute_definitions.get(handle))
            && !pair.value.is_empty()
        {
            let mut text = definition.clone();
            if let Entity::Text {
                text,
                insert: at,
                height,
                rotation_deg,
                ..
            } = &mut text
            {
                text.clone_from(&pair.value);
                let (x, y) = (at.0 * scale.0, at.1 * scale.1);
                let (sin, cos) = rotation.sin_cos();
                *at = (insert.0 + x * cos - y * sin, insert.1 + x * sin + y * cos);
                *height *= scale.1.abs();
                *rotation_deg += rotation.to_degrees();
            }
            out.push(text);
        }
    }
}

fn decode_mline(record: &[DxfPair], out: &mut Vec<Entity>) {
    let common = Common::read(record, false);
    let is_closed = flag(record, 71) & 2 != 0;
    let element_count = flag(record, 73).clamp(0, 16) as usize;
    let mut elements: Vec<Vec<LwVertex>> = vec![Vec::new(); element_count];
    let mut vertex = (0.0, 0.0);
    let mut miter = (0.0, 0.0);
    let mut element = 0;
    let mut takes_offset = false;
    for pair in record {
        match pair.code {
            11 => {
                vertex.0 = number(pair);
                element = 0;
            }
            21 => vertex.1 = number(pair),
            13 => miter.0 = number(pair),
            23 => miter.1 = number(pair),
            // The first parameter of each element is its distance along the
            // miter; the others say where it is cut.
            74 => {
                takes_offset = integer(pair) > 0;
                if !takes_offset {
                    element += 1;
                }
            }
            41 if takes_offset => {
                takes_offset = false;
                if let Some(line) = elements.get_mut(element)
                    && line.len() < MAX_VERTICES_PER_POLYLINE
                {
                    line.push(LwVertex {
                        x: vertex.0 + miter.0 * number(pair),
                        y: vertex.1 + miter.1 * number(pair),
                        bulge: 0.0,
                    });
                }
                element += 1;
            }
            _ => {}
        }
    }
    for vertices in elements.into_iter().filter(|line| line.len() > 1) {
        out.push(Entity::LwPolyline {
            vertices,
            is_closed,
            layer: common.layer.clone(),
            color: common.color.clone(),
            line_weight: common.line_weight,
            linetype: common.linetype.clone(),
            linetype_scale: common.linetype_scale,
            widths: Vec::new(),
            continuous_linetype: false,
        });
    }
}

/// A table is drawn from the block AutoCAD keeps of its lines and texts.
fn decode_table(record: &[DxfPair], context: &mut Context, out: &mut Vec<Entity>) {
    let common = Common::read(record, true);
    let Some(block_name) = text_of(record, 2).filter(|name| !name.is_empty()) else {
        context.skip("ACAD_TABLE");
        return;
    };
    let rotation_deg = match (first(record, 11), first(record, 21)) {
        (Some(x), Some(y)) if x.hypot(y) > 0.0 => y.atan2(x).to_degrees(),
        _ => 0.0,
    };
    out.push(Entity::Insert {
        block_name: block_name.to_owned(),
        insert: (
            first(record, 10).unwrap_or(0.0),
            first(record, 20).unwrap_or(0.0),
        ),
        scale: (1.0, 1.0),
        rotation_deg,
        grid: InsertGrid::default(),
        layer: common.layer,
        color: common.color,
        line_weight: common.line_weight,
        linetype: common.linetype,
        dictionary: None,
    });
}

/// A geometric tolerance: its frame of boxes, one row to a line.
fn decode_tolerance(record: &[DxfPair], context: &mut Context, out: &mut Vec<Entity>) {
    let common = Common::read(record, false);
    let Some(text) = text_of(record, 1) else {
        return;
    };
    let style = text_of(record, 3).unwrap_or_default().to_ascii_uppercase();
    let height = context
        .text_sizes
        .get(&style)
        .copied()
        .filter(|height| *height > 0.0)
        .unwrap_or(2.5);
    let insert = point(record, 10).unwrap_or_default();
    let direction = point(record, 11).unwrap_or((1.0, 0.0));
    let (sin, cos) = direction.1.atan2(direction.0).sin_cos();
    let place = |x: f64, y: f64| (insert.0 + x * cos - y * sin, insert.1 + x * sin + y * cos);
    let box_height = height * 2.0;
    for (row, line) in text.replace("\\P", "^J").split("^J").enumerate() {
        let middle = -(row as f64) * box_height;
        let mut left = 0.0;
        for cell in line.split("%%v").filter(|cell| !cell.trim().is_empty()) {
            let shown = super::text::plain_text(cell);
            let width = crate::svg::estimate_text_width(&shown, height * 1.4) + height;
            let corners = [
                (left, middle - height),
                (left + width, middle - height),
                (left + width, middle + height),
                (left, middle + height),
            ];
            out.push(Entity::LwPolyline {
                vertices: corners
                    .map(|(x, y)| {
                        let (x, y) = place(x, y);
                        LwVertex { x, y, bulge: 0.0 }
                    })
                    .to_vec(),
                is_closed: true,
                layer: common.layer.clone(),
                color: common.color.clone(),
                line_weight: common.line_weight,
                linetype: None,
                linetype_scale: 1.0,
                widths: Vec::new(),
                continuous_linetype: false,
            });
            out.push(Entity::MText {
                text: cell.to_owned(),
                insert: place(left + width / 2.0, middle),
                height,
                rotation_deg: sin.atan2(cos).to_degrees(),
                layer: common.layer.clone(),
                color: common.color.clone(),
                attachment: 5,
                style: String::new(),
                width: 0.0,
                line_spacing: 1.0,
                text_box: None,
                line_weight: common.line_weight,
            });
            left += width;
        }
    }
}

/// The corners of a picture or of its clipping boundary.
fn image_outline(record: &[DxfPair]) -> Option<Vec<(f64, f64)>> {
    let insert = point(record, 10)?;
    let u = point(record, 11)?;
    let v = point(record, 12)?;
    let (columns, rows) = point(record, 13)?;
    let clip = points(record, 14);
    // Pixels are counted from the upper left, at their middles.
    let at = |x: f64, y: f64| {
        let (x, y) = (x + 0.5, rows - (y + 0.5));
        (insert.0 + u.0 * x + v.0 * y, insert.1 + u.1 * x + v.1 * y)
    };
    Some(match clip.as_slice() {
        [] => vec![
            at(-0.5, -0.5),
            at(columns - 0.5, -0.5),
            at(columns - 0.5, rows - 0.5),
            at(-0.5, rows - 0.5),
        ],
        [a, b] => vec![at(a.0, a.1), at(b.0, a.1), at(b.0, b.1), at(a.0, b.1)],
        corners => corners.iter().map(|(x, y)| at(*x, *y)).collect(),
    })
}

fn decode_wipeout(record: &[DxfPair], out: &mut Vec<Entity>) {
    if let Some(vertices) = image_outline(record) {
        let common = Common::read(record, false);
        out.push(Entity::Wipeout {
            vertices,
            layer: common.layer,
            color: common.color,
        });
    }
}

fn decode_image(record: &[DxfPair], out: &mut Vec<Entity>) {
    let common = Common::read(record, false);
    let (Some(outline), Some(insert), Some(u), Some(v), Some(size)) = (
        image_outline(record),
        point(record, 10),
        point(record, 11),
        point(record, 12),
        point(record, 13),
    ) else {
        return;
    };
    let is_shown = first(record, 70).is_none() || flag(record, 70) & 1 != 0;
    out.push(Entity::Image {
        definition: if is_shown {
            text_of(record, 340).unwrap_or_default().trim().to_owned()
        } else {
            String::new()
        },
        insert,
        u,
        v,
        size,
        outline,
        is_inverted: flag(record, 280) != 0 && flag(record, 290) != 0,
        // Fading lets the paper through.
        opacity: 1.0 - flag(record, 283).clamp(0, 100) as f64 / 100.0,
        layer: common.layer,
        color: common.color,
        line_weight: common.line_weight,
    });
}

fn decode_viewport(record: &[DxfPair], out: &mut Vec<Entity>) {
    // Number 1 is the sheet itself; one with status 0 is switched off.
    if flag(record, 69) == 1 || flag(record, 68) == 0 && first(record, 68).is_some() {
        return;
    }
    let (Some(center), Some(width), Some(height)) =
        (point(record, 10), first(record, 40), first(record, 41))
    else {
        return;
    };
    let Some(view_height) = first(record, 45) else {
        return;
    };
    let direction = (
        first(record, 16).unwrap_or(0.0),
        first(record, 26).unwrap_or(0.0),
        first(record, 36).unwrap_or(1.0),
    );
    let twist_deg = first(record, 51).unwrap_or(0.0);
    let view = point(record, 12).unwrap_or_default();
    let target = point(record, 17).unwrap_or_default();
    // The view center is measured from the target, along the turned axes.
    let (sin, cos) = (-twist_deg).to_radians().sin_cos();
    out.push(Entity::Viewport {
        window: Viewport {
            center,
            width,
            height,
            view_center: (
                target.0 + view.0 * cos - view.1 * sin,
                target.1 + view.0 * sin + view.1 * cos,
            ),
            view_height,
            twist_deg,
            frozen_layers: record
                .iter()
                .filter(|pair| matches!(pair.code, 331 | 341))
                .map(|pair| pair.value.trim().to_owned())
                .collect(),
            is_tilted: direction.0.hypot(direction.1) > 1e-6 * direction.2.abs()
                || direction.2 <= 0.0,
        },
        layer: Common::read(record, false).layer,
    });
}
