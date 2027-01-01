//! Outlines from SVG (through usvg, with every transform applied) and from
//! DXF (through the crate's DXF reader), in source units, with a reference
//! back to the element or entity each contour came from.

use std::collections::HashMap;
use std::path::Path;

use resvg::usvg;
use resvg::usvg::tiny_skia_path::PathSegment;

use super::geometry::{self, Bounds, Point};
use super::{CircleFit, Contour, Ignored, MAX_PROFILE_VERTICES, Outline, SourceFormat, SourceRef};
use crate::cad::dxf::types::{DxfDocument, Entity};
use crate::error::{Error, Result};

#[derive(Clone, Debug)]
pub(super) enum Seg {
    Line(Point),
    Quad(Point, Point),
    Cubic(Point, Point, Point),
    /// A circular arc from the current point, `sweep` radians about
    /// `center` (positive counter-clockwise in a y-up frame).
    Arc {
        center: Point,
        radius: f64,
        start: f64,
        sweep: f64,
        end: Point,
    },
    /// An elliptical arc by parameter: `center + major cos t + minor sin t`.
    Ellipse {
        center: Point,
        major: Point,
        minor: Point,
        t0: f64,
        t1: f64,
        end: Point,
    },
}

#[derive(Clone, Debug)]
pub(super) struct RawSubpath {
    pub start: Point,
    pub segs: Vec<Seg>,
    pub closed: bool,
    /// Known to be this circle (a DXF CIRCLE).
    pub circle: Option<CircleFit>,
}

#[derive(Clone, Debug)]
pub(super) struct RawPath {
    pub source: SourceRef,
    pub subpaths: Vec<RawSubpath>,
}

/// An outline before its curves are flattened.
#[derive(Clone, Debug, Default)]
pub(super) struct RawOutline {
    pub declared_unit: Option<String>,
    pub declared_millimetres_per_unit: Option<f64>,
    /// Millimetres per unit if the source's px, pt or unitless lengths are
    /// taken as CSS lengths.
    pub css_millimetres_per_unit: Option<f64>,
    pub unit_evidence: String,
    pub paths: Vec<RawPath>,
    /// Open DXF pieces (lines, arcs, open polylines) to be joined end to end.
    pub pieces: Vec<RawPath>,
    /// Ignored items, `accepted` meaning "an annotation".
    pub ignored: Vec<Ignored>,
    /// Coordinates come from single-precision numbers (usvg): round them.
    pub single_precision: bool,
    pub bounds: Bounds,
    /// SVG only: the root's map from user units to the canvas in CSS px,
    /// `px = user * scale + offset` per axis: `(sx, sy, tx, ty)`, and the
    /// canvas size in px.
    pub root_map: (f64, f64, f64, f64),
    pub canvas: (f64, f64),
}

impl RawOutline {
    pub fn extent(&self) -> f64 {
        if self.bounds.is_valid() {
            self.bounds.width().max(self.bounds.height())
        } else {
            1.0
        }
    }

    pub fn width(&self) -> f64 {
        if self.bounds.is_valid() {
            self.bounds.width()
        } else {
            1.0
        }
    }

    fn add_bounds(&mut self) {
        let mut bounds = Bounds::empty();
        for path in self.paths.iter().chain(&self.pieces) {
            for subpath in &path.subpaths {
                bounds.add(subpath.start);
                for seg in &subpath.segs {
                    match seg {
                        Seg::Line(p) => bounds.add(*p),
                        Seg::Quad(c, p) => {
                            bounds.add(*c);
                            bounds.add(*p);
                        }
                        Seg::Cubic(a, b, p) => {
                            bounds.add(*a);
                            bounds.add(*b);
                            bounds.add(*p);
                        }
                        Seg::Arc { center, radius, .. } => {
                            bounds.add([center[0] - radius, center[1] - radius]);
                            bounds.add([center[0] + radius, center[1] + radius]);
                        }
                        Seg::Ellipse {
                            center,
                            major,
                            minor,
                            ..
                        } => {
                            let r = major[0].hypot(major[1]).max(minor[0].hypot(minor[1]));
                            bounds.add([center[0] - r, center[1] - r]);
                            bounds.add([center[0] + r, center[1] + r]);
                        }
                    }
                }
            }
        }
        self.bounds = bounds;
    }
}

/// SVG or DXF, from the extension or the first bytes.
pub(super) fn detect(path: &Path, bytes: &[u8]) -> Result<SourceFormat> {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("svg") => return Ok(SourceFormat::Svg),
        Some("dxf") => return Ok(SourceFormat::Dxf),
        _ => {}
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]).to_ascii_lowercase();
    if head.contains("<svg") {
        Ok(SourceFormat::Svg)
    } else if head.starts_with("autocad binary dxf") || head.contains("section") {
        Ok(SourceFormat::Dxf)
    } else {
        Err(Error::Unsupported(format!(
            "{}: fabrication reads outlines from SVG or DXF; convert other drawings to SVG first with docsvg",
            path.display()
        )))
    }
}

// ---------------------------------------------------------------------------
// SVG.

struct RootSize {
    width: Option<svgtypes::Length>,
    height: Option<svgtypes::Length>,
    width_text: Option<String>,
    height_text: Option<String>,
    view_box: Option<svgtypes::ViewBox>,
    aspect: svgtypes::AspectRatio,
    has_text: bool,
}

fn root_size(bytes: &[u8]) -> Result<RootSize> {
    use quick_xml::Reader;
    use quick_xml::events::Event;
    let mut reader = Reader::from_reader(bytes);
    let mut buffer = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start) if start.local_name().as_ref() == b"svg" => {
                let mut root = RootSize {
                    width: None,
                    height: None,
                    width_text: None,
                    height_text: None,
                    view_box: None,
                    aspect: svgtypes::AspectRatio::default(),
                    has_text: false,
                };
                let decoder = reader.decoder();
                for attribute in start.attributes().flatten() {
                    let value = attribute
                        .decoded_and_normalized_value(quick_xml::XmlVersion::Implicit1_0, decoder)
                        .map(|v| v.into_owned())
                        .unwrap_or_default();
                    match attribute.key.local_name().as_ref() {
                        b"width" => {
                            root.width = value.parse().ok();
                            root.width_text = Some(value);
                        }
                        b"height" => {
                            root.height = value.parse().ok();
                            root.height_text = Some(value);
                        }
                        b"viewBox" => {
                            root.view_box = value
                                .parse::<svgtypes::ViewBox>()
                                .ok()
                                .filter(|v| v.w > 0.0 && v.h > 0.0)
                        }
                        b"preserveAspectRatio" => {
                            root.aspect = value.parse().unwrap_or_default();
                        }
                        _ => {}
                    }
                }
                return Ok(root);
            }
            Event::Eof => {
                return Err(Error::InvalidInput("no SVG root element".into()));
            }
            _ => {}
        }
        buffer.clear();
    }
}

fn physical_mm(length: &svgtypes::Length) -> Option<f64> {
    use svgtypes::LengthUnit;
    match length.unit {
        LengthUnit::Mm => Some(length.number),
        LengthUnit::Cm => Some(length.number * 10.0),
        LengthUnit::In => Some(length.number * 25.4),
        _ => None,
    }
}

/// The root's map from user units to canvas pixels, as usvg applies it:
/// (sx, sy, tx, ty).
fn root_map(root: &RootSize, width: f64, height: f64) -> (f64, f64, f64, f64) {
    let Some(view_box) = root.view_box else {
        return (1.0, 1.0, 0.0, 0.0);
    };
    let (mut sx, mut sy) = (width / view_box.w, height / view_box.h);
    if root.aspect.align != svgtypes::Align::None {
        let s = if root.aspect.slice {
            sx.max(sy)
        } else {
            sx.min(sy)
        };
        (sx, sy) = (s, s);
    }
    let (spare_w, spare_h) = (width - view_box.w * sx, height - view_box.h * sy);
    use svgtypes::Align;
    let (fx, fy) = match root.aspect.align {
        Align::None | Align::XMinYMin => (0.0, 0.0),
        Align::XMidYMin => (0.5, 0.0),
        Align::XMaxYMin => (1.0, 0.0),
        Align::XMinYMid => (0.0, 0.5),
        Align::XMidYMid => (0.5, 0.5),
        Align::XMaxYMid => (1.0, 0.5),
        Align::XMinYMax => (0.0, 1.0),
        Align::XMidYMax => (0.5, 1.0),
        Align::XMaxYMax => (1.0, 1.0),
    };
    (
        sx,
        sy,
        -view_box.x * sx + spare_w * fx,
        -view_box.y * sy + spare_h * fy,
    )
}

pub(super) fn read_svg(bytes: &[u8]) -> Result<RawOutline> {
    crate::reverse::validate_svg_document(bytes, 0)?;
    let mut root = root_size(bytes)?;
    root.has_text = svg_has_text(bytes);
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default())
        .map_err(|problem| Error::InvalidInput(format!("SVG parse failed: {problem}")))?;
    let size = tree.size();
    let (width, height) = canvas_size(&root, f64::from(size.width()), f64::from(size.height()));
    let (sx, sy, tx, ty) = root_map(&root, width, height);
    let uniform = (sx - sy).abs() <= 1e-9 * sx.abs().max(sy.abs());
    let px_mm = 25.4 / 96.0;
    let mut outline = RawOutline {
        single_precision: true,
        root_map: (sx, sy, tx, ty),
        canvas: (width, height),
        ..RawOutline::default()
    };
    let describe = |text: &Option<String>| text.clone().unwrap_or_else(|| "absent".into());
    let view_box = root
        .view_box
        .map(|v| format!("viewBox \"{} {} {} {}\"", v.x, v.y, v.w, v.h))
        .unwrap_or_else(|| "no viewBox".to_string());
    let lengths = [root.width.as_ref(), root.height.as_ref()];
    let given: Vec<_> = lengths.iter().flatten().collect();
    let all_physical = !given.is_empty() && given.iter().all(|l| physical_mm(l).is_some());
    if all_physical && uniform {
        let mm = significant(px_mm * sx);
        outline.declared_millimetres_per_unit = Some(mm);
        outline.declared_unit = given
            .first()
            .map(|l| format!("{:?}", l.unit).to_ascii_lowercase());
        outline.unit_evidence = format!(
            "root width=\"{}\" height=\"{}\" over {view_box}: 1 user unit = {} mm",
            describe(&root.width_text),
            describe(&root.height_text),
            round_display(mm)
        );
    } else {
        let reason = if all_physical {
            "the root scales x and y differently (preserveAspectRatio=\"none\")".to_string()
        } else if given.is_empty() {
            format!("the root has no width or height ({view_box})")
        } else {
            format!(
                "root width=\"{}\" height=\"{}\" ({view_box}) are not in mm, cm or in; px, pt and unitless lengths are screen or page units, not a physical size",
                describe(&root.width_text),
                describe(&root.height_text)
            )
        };
        outline.unit_evidence = reason;
        let relative = given
            .iter()
            .any(|l| l.unit == svgtypes::LengthUnit::Percent);
        if uniform && !relative {
            outline.css_millimetres_per_unit = Some(px_mm * sx);
        }
    }

    let mut index = 0usize;
    let mut groups = Vec::new();
    walk_svg(
        tree.root(),
        (sx, sy, tx, ty),
        &mut groups,
        &mut index,
        &mut outline,
    );
    if root.has_text
        && !outline
            .ignored
            .iter()
            .any(|i| i.source.entity.as_deref() == Some("text"))
    {
        outline.ignored.push(Ignored {
            source: SourceRef {
                kind: "svg-element".into(),
                entity: Some("text".into()),
                ..SourceRef::default()
            },
            reason: "text is not outlined: convert text to paths in the drawing first".into(),
            accepted: false,
        });
    }
    outline.add_bounds();
    Ok(outline)
}

fn svg_has_text(bytes: &[u8]) -> bool {
    use quick_xml::Reader;
    use quick_xml::events::Event;
    let mut reader = Reader::from_reader(bytes);
    let mut buffer = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(start) | Event::Empty(start))
                if start.local_name().as_ref() == b"text" =>
            {
                return true;
            }
            Ok(Event::Eof) | Err(_) => return false,
            _ => {}
        }
        buffer.clear();
    }
}

fn walk_svg(
    group: &usvg::Group,
    map: (f64, f64, f64, f64),
    groups: &mut Vec<String>,
    index: &mut usize,
    outline: &mut RawOutline,
) {
    for node in group.children() {
        match node {
            usvg::Node::Group(child) => {
                let named = !child.id().is_empty();
                if named {
                    groups.push(child.id().to_string());
                }
                walk_svg(child, map, groups, index, outline);
                if named {
                    groups.pop();
                }
            }
            usvg::Node::Path(path) => {
                let source = SourceRef {
                    kind: "svg-path".into(),
                    index: *index,
                    element_id: (!path.id().is_empty()).then(|| path.id().to_string()),
                    groups: groups.clone(),
                    ..SourceRef::default()
                };
                *index += 1;
                let ts = path.abs_transform();
                let (sx, sy, tx, ty) = map;
                let to_user = |p: usvg::tiny_skia_path::Point| -> Point {
                    let (x, y) = (f64::from(p.x), f64::from(p.y));
                    let cx = f64::from(ts.sx) * x + f64::from(ts.kx) * y + f64::from(ts.tx);
                    let cy = f64::from(ts.ky) * x + f64::from(ts.sy) * y + f64::from(ts.ty);
                    [(cx - tx) / sx, (cy - ty) / sy]
                };
                let mut subpaths = Vec::new();
                let mut current: Option<RawSubpath> = None;
                let mut last_move = [0.0, 0.0];
                for segment in path.data().segments() {
                    match segment {
                        PathSegment::MoveTo(p) => {
                            if let Some(done) = current.take()
                                && !done.segs.is_empty()
                            {
                                subpaths.push(done);
                            }
                            last_move = to_user(p);
                            current = Some(RawSubpath {
                                start: last_move,
                                segs: Vec::new(),
                                closed: false,
                                circle: None,
                            });
                        }
                        PathSegment::Close => {
                            if let Some(mut done) = current.take() {
                                done.closed = true;
                                if !done.segs.is_empty() {
                                    subpaths.push(done);
                                }
                            }
                        }
                        other => {
                            let open = current.get_or_insert_with(|| RawSubpath {
                                start: last_move,
                                segs: Vec::new(),
                                closed: false,
                                circle: None,
                            });
                            open.segs.push(match other {
                                PathSegment::LineTo(p) => Seg::Line(to_user(p)),
                                PathSegment::QuadTo(c, p) => Seg::Quad(to_user(c), to_user(p)),
                                PathSegment::CubicTo(a, b, p) => {
                                    Seg::Cubic(to_user(a), to_user(b), to_user(p))
                                }
                                _ => unreachable!(),
                            });
                        }
                    }
                }
                if let Some(done) = current.take()
                    && !done.segs.is_empty()
                {
                    subpaths.push(done);
                }
                if !subpaths.is_empty() {
                    outline.paths.push(RawPath { source, subpaths });
                }
            }
            usvg::Node::Image(image) => outline.ignored.push(Ignored {
                source: SourceRef {
                    kind: "svg-element".into(),
                    element_id: (!image.id().is_empty()).then(|| image.id().to_string()),
                    groups: groups.clone(),
                    entity: Some("image".into()),
                    ..SourceRef::default()
                },
                reason: "a raster image has no outline: trace it to SVG paths first (docsvg traces PNG and JPEG)".into(),
                accepted: false,
            }),
            usvg::Node::Text(text) => outline.ignored.push(Ignored {
                source: SourceRef {
                    kind: "svg-element".into(),
                    element_id: (!text.id().is_empty()).then(|| text.id().to_string()),
                    groups: groups.clone(),
                    entity: Some("text".into()),
                    ..SourceRef::default()
                },
                reason: "text is not outlined: convert text to paths in the drawing first".into(),
                accepted: false,
            }),
        }
    }
}

fn round_display(value: f64) -> f64 {
    (value * 1e9).round() / 1e9
}

/// `value` to 12 significant digits, so 25.4 / 96 * 96 / 25.4 is 1.
fn significant(value: f64) -> f64 {
    if value == 0.0 || !value.is_finite() {
        return value;
    }
    let scale = 10f64.powi(11 - value.abs().log10().floor() as i32);
    (value * scale).round() / scale
}

/// CSS pixels per inch.
const PX_PER_INCH: f64 = 96.0;

fn length_px(length: &svgtypes::Length) -> Option<f64> {
    use svgtypes::LengthUnit;
    let n = length.number;
    Some(match length.unit {
        LengthUnit::None | LengthUnit::Px => n,
        LengthUnit::In => n * PX_PER_INCH,
        LengthUnit::Cm => n * PX_PER_INCH / 2.54,
        LengthUnit::Mm => n * PX_PER_INCH / 25.4,
        LengthUnit::Pt => n * PX_PER_INCH / 72.0,
        LengthUnit::Pc => n * PX_PER_INCH / 6.0,
        _ => return None,
    })
}

/// The canvas size in CSS pixels, in double precision; usvg's own
/// (single-precision) size where the root's lengths do not give it.
fn canvas_size(root: &RootSize, fallback_w: f64, fallback_h: f64) -> (f64, f64) {
    let w = root.width.as_ref().and_then(length_px);
    let h = root.height.as_ref().and_then(length_px);
    let aspect = root.view_box.map(|v| v.w / v.h);
    match (w, h, aspect) {
        (Some(w), Some(h), _) => (w, h),
        (Some(w), None, Some(a)) => (w, w / a),
        (None, Some(h), Some(a)) => (h * a, h),
        (None, None, Some(_)) if root.width.is_none() && root.height.is_none() => {
            let v = root.view_box.expect("checked above");
            (v.w, v.h)
        }
        _ => (fallback_w, fallback_h),
    }
}

// ---------------------------------------------------------------------------
// DXF.

/// `$INSUNITS` codes with a length: name and millimetres per unit.
fn insunits(code: u16) -> Option<(&'static str, f64)> {
    Some(match code {
        1 => ("in", 25.4),
        2 => ("ft", 304.8),
        4 => ("mm", 1.0),
        5 => ("cm", 10.0),
        6 => ("m", 1000.0),
        8 => ("microinch", 25.4e-6),
        9 => ("mil", 0.0254),
        10 => ("yd", 914.4),
        13 => ("micron", 0.001),
        14 => ("dm", 100.0),
        _ => return None,
    })
}

pub(super) fn read_dxf(bytes: &[u8]) -> Result<RawOutline> {
    let document = crate::cad::dxf::reader::parse_dxf(std::io::Cursor::new(bytes))?;
    let mut outline = RawOutline::default();
    match insunits(document.ins_units) {
        Some((name, mm)) => {
            outline.declared_unit = Some(name.to_string());
            outline.declared_millimetres_per_unit = Some(mm);
            outline.unit_evidence = format!(
                "$INSUNITS {} declares the drawing unit as {name} ({mm} mm)",
                document.ins_units
            );
        }
        None => {
            outline.unit_evidence = format!(
                "$INSUNITS is {} (unitless or absent): the drawing does not say what one unit is",
                document.ins_units
            );
        }
    }
    for (index, entity) in document.entities.iter().enumerate() {
        read_entity(&document, index, entity, &mut outline);
    }
    outline.add_bounds();
    Ok(outline)
}

fn layer_visible(document: &DxfDocument, layer: &str) -> bool {
    document
        .layers
        .get(layer)
        .map(|l| !l.is_off && !l.is_frozen)
        .unwrap_or(true)
}

fn read_entity(document: &DxfDocument, index: usize, entity: &Entity, outline: &mut RawOutline) {
    let layer = entity.layer().to_string();
    let name = match entity {
        Entity::Line { .. } => "LINE",
        Entity::Point { .. } => "POINT",
        Entity::Circle { .. } => "CIRCLE",
        Entity::Arc { .. } => "ARC",
        Entity::Ellipse { .. } => "ELLIPSE",
        Entity::LwPolyline { .. } => "LWPOLYLINE",
        Entity::Spline { .. } => "SPLINE",
        Entity::Solid { .. } => "SOLID",
        Entity::Text { .. } => "TEXT",
        Entity::MText { .. } => "MTEXT",
        Entity::Insert { .. } => "INSERT",
        Entity::Hatch { .. } => "HATCH",
        Entity::Dimension { .. } => "DIMENSION",
        Entity::Leader { .. } => "LEADER",
        Entity::Annotation { kind, .. } => kind,
        Entity::Face { .. } => "3DFACE",
        Entity::Wipeout { .. } => "WIPEOUT",
        Entity::Image { .. } => "IMAGE",
        Entity::Viewport { .. } => "VIEWPORT",
        Entity::Ray { .. } => "RAY",
    };
    let source = SourceRef {
        kind: "dxf-entity".into(),
        index,
        entity: Some(name.to_string()),
        layer: Some(layer.clone()),
        ..SourceRef::default()
    };
    let ignore = |outline: &mut RawOutline, reason: &str, accepted: bool| {
        outline.ignored.push(Ignored {
            source: source.clone(),
            reason: reason.to_string(),
            accepted,
        });
    };
    if !layer_visible(document, &layer) {
        ignore(outline, "on a layer that is off or frozen", true);
        return;
    }
    let deg = |d: f64| d.to_radians();
    match entity {
        Entity::Line { start, end, .. } => outline.pieces.push(RawPath {
            source,
            subpaths: vec![RawSubpath {
                start: [start.0, start.1],
                segs: vec![Seg::Line([end.0, end.1])],
                closed: false,
                circle: None,
            }],
        }),
        Entity::Arc {
            center,
            radius,
            start_deg,
            end_deg,
            ..
        } => {
            let mut sweep = (end_deg - start_deg).rem_euclid(360.0);
            if sweep == 0.0 {
                sweep = 360.0;
            }
            let (start, sweep) = (deg(*start_deg), deg(sweep));
            let at = |a: f64| [center.0 + radius * a.cos(), center.1 + radius * a.sin()];
            outline.pieces.push(RawPath {
                source,
                subpaths: vec![RawSubpath {
                    start: at(start),
                    segs: vec![Seg::Arc {
                        center: [center.0, center.1],
                        radius: *radius,
                        start,
                        sweep,
                        end: at(start + sweep),
                    }],
                    closed: false,
                    circle: None,
                }],
            });
        }
        Entity::Circle { center, radius, .. } => {
            let start = [center.0 + radius, center.1];
            outline.paths.push(RawPath {
                source,
                subpaths: vec![RawSubpath {
                    start,
                    segs: vec![Seg::Arc {
                        center: [center.0, center.1],
                        radius: *radius,
                        start: 0.0,
                        sweep: std::f64::consts::TAU,
                        end: start,
                    }],
                    closed: true,
                    circle: Some(CircleFit {
                        center: [center.0, center.1],
                        radius: *radius,
                    }),
                }],
            });
        }
        Entity::Ellipse {
            center,
            major_axis,
            axis_ratio,
            start_param,
            end_param,
            ..
        } => {
            let major = [major_axis.0, major_axis.1];
            let minor = [-major[1] * axis_ratio, major[0] * axis_ratio];
            let mut t1 = *end_param;
            while t1 <= *start_param {
                t1 += std::f64::consts::TAU;
            }
            let full = (t1 - start_param - std::f64::consts::TAU).abs() < 1e-9;
            let at = |t: f64| {
                [
                    center.0 + major[0] * t.cos() + minor[0] * t.sin(),
                    center.1 + major[1] * t.cos() + minor[1] * t.sin(),
                ]
            };
            let subpath = RawSubpath {
                start: at(*start_param),
                segs: vec![Seg::Ellipse {
                    center: [center.0, center.1],
                    major,
                    minor,
                    t0: *start_param,
                    t1,
                    end: at(t1),
                }],
                closed: full,
                circle: None,
            };
            let path = RawPath {
                source,
                subpaths: vec![subpath],
            };
            if full {
                outline.paths.push(path);
            } else {
                outline.pieces.push(path);
            }
        }
        Entity::LwPolyline {
            vertices,
            is_closed,
            ..
        } => {
            if vertices.len() < 2 {
                ignore(outline, "a polyline with fewer than two vertices", true);
                return;
            }
            let n = vertices.len();
            let count = if *is_closed { n } else { n - 1 };
            let mut segs = Vec::with_capacity(count);
            for i in 0..count {
                let a = &vertices[i];
                let b = &vertices[(i + 1) % n];
                segs.push(bulge_segment([a.x, a.y], [b.x, b.y], a.bulge));
            }
            let path = RawPath {
                source,
                subpaths: vec![RawSubpath {
                    start: [vertices[0].x, vertices[0].y],
                    segs,
                    closed: *is_closed,
                    circle: None,
                }],
            };
            if *is_closed {
                outline.paths.push(path);
            } else {
                outline.pieces.push(path);
            }
        }
        Entity::Spline { .. } => ignore(
            outline,
            "splines are not read for fabrication yet: convert them to polylines in the CAD program",
            false,
        ),
        Entity::Insert { .. } => ignore(
            outline,
            "blocks (INSERT) are not expanded for fabrication: explode them in the CAD program",
            false,
        ),
        Entity::Solid { .. } => ignore(
            outline,
            "SOLID fills are not outlines: draw their boundary as a polyline",
            false,
        ),
        Entity::Face { .. } => ignore(
            outline,
            "3DFACE surfaces are not outlines: draw their boundary as a polyline",
            false,
        ),
        Entity::Hatch { .. } => ignore(
            outline,
            "hatch fills are not used: the outline comes from boundary entities",
            true,
        ),
        Entity::Text { .. }
        | Entity::MText { .. }
        | Entity::Dimension { .. }
        | Entity::Leader { .. }
        | Entity::Annotation { .. }
        | Entity::Wipeout { .. }
        | Entity::Image { .. }
        | Entity::Viewport { .. }
        | Entity::Ray { .. }
        | Entity::Point { .. } => ignore(outline, "an annotation, not an outline", true),
    }
}

/// The segment from `a` to `b` of a polyline vertex with `bulge`.
fn bulge_segment(a: Point, b: Point, bulge: f64) -> Seg {
    if bulge.abs() < 1e-12 || !bulge.is_finite() {
        return Seg::Line(b);
    }
    let theta = 4.0 * bulge.atan();
    let chord = geometry::distance(a, b);
    if chord == 0.0 {
        return Seg::Line(b);
    }
    let (dx, dy) = ((b[0] - a[0]) / chord, (b[1] - a[1]) / chord);
    let offset = (chord / 2.0) / (theta / 2.0).tan();
    let center = [
        (a[0] + b[0]) / 2.0 - dy * offset,
        (a[1] + b[1]) / 2.0 + dx * offset,
    ];
    Seg::Arc {
        center,
        radius: geometry::distance(a, center),
        start: (a[1] - center[1]).atan2(a[0] - center[0]),
        sweep: theta,
        end: b,
    }
}

// ---------------------------------------------------------------------------
// Flattening.

pub(super) fn flatten_subpath(subpath: &RawSubpath, tolerance: f64, out: &mut Vec<Point>) {
    out.push(subpath.start);
    let mut current = subpath.start;
    for seg in &subpath.segs {
        match seg {
            Seg::Line(p) => {
                out.push(*p);
                current = *p;
            }
            Seg::Quad(c, p) => {
                let d = geometry::distance(
                    [
                        current[0] - 2.0 * c[0] + p[0],
                        current[1] - 2.0 * c[1] + p[1],
                    ],
                    [0.0, 0.0],
                );
                let n = ((d / (4.0 * tolerance)).sqrt().ceil() as usize).clamp(1, 4096);
                for k in 1..=n {
                    let t = k as f64 / n as f64;
                    let u = 1.0 - t;
                    out.push([
                        u * u * current[0] + 2.0 * u * t * c[0] + t * t * p[0],
                        u * u * current[1] + 2.0 * u * t * c[1] + t * t * p[1],
                    ]);
                }
                current = *p;
            }
            Seg::Cubic(a, b, p) => {
                let d1 = geometry::distance(
                    [
                        current[0] - 2.0 * a[0] + b[0],
                        current[1] - 2.0 * a[1] + b[1],
                    ],
                    [0.0, 0.0],
                );
                let d2 = geometry::distance(
                    [a[0] - 2.0 * b[0] + p[0], a[1] - 2.0 * b[1] + p[1]],
                    [0.0, 0.0],
                );
                let d = d1.max(d2);
                let n = ((3.0 * d / (4.0 * tolerance)).sqrt().ceil() as usize).clamp(1, 4096);
                for k in 1..=n {
                    let t = k as f64 / n as f64;
                    let u = 1.0 - t;
                    let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    out.push([
                        w0 * current[0] + w1 * a[0] + w2 * b[0] + w3 * p[0],
                        w0 * current[1] + w1 * a[1] + w2 * b[1] + w3 * p[1],
                    ]);
                }
                current = *p;
            }
            Seg::Arc {
                center,
                radius,
                start,
                sweep,
                end,
            } => {
                let step = 2.0 * (1.0 - (tolerance / radius).min(1.0)).acos();
                let n = if step > 0.0 {
                    ((sweep.abs() / step).ceil() as usize).clamp(1, 4096)
                } else {
                    4096
                };
                for k in 1..n {
                    let angle = start + sweep * k as f64 / n as f64;
                    out.push([
                        center[0] + radius * angle.cos(),
                        center[1] + radius * angle.sin(),
                    ]);
                }
                out.push(*end);
                current = *end;
            }
            Seg::Ellipse {
                center,
                major,
                minor,
                t0,
                t1,
                end,
            } => {
                let radius = major[0].hypot(major[1]).max(minor[0].hypot(minor[1]));
                let step = 2.0 * (1.0 - (tolerance / radius).min(1.0)).acos();
                let n = if step > 0.0 {
                    (((t1 - t0).abs() / step).ceil() as usize).clamp(1, 4096)
                } else {
                    4096
                };
                for k in 1..n {
                    let t = t0 + (t1 - t0) * k as f64 / n as f64;
                    out.push([
                        center[0] + major[0] * t.cos() + minor[0] * t.sin(),
                        center[1] + major[1] * t.cos() + minor[1] * t.sin(),
                    ]);
                }
                out.push(*end);
                current = *end;
            }
        }
    }
}

/// Remove repeated points (within `epsilon`) and, for a closed ring, a last
/// point equal to the first.
fn dedupe(points: &mut Vec<Point>, epsilon: f64) {
    points.dedup_by(|b, a| geometry::distance(*a, *b) <= epsilon);
}

/// A circle the ring lies on, within `tolerance`, if it has enough points.
pub(super) fn fit_circle(points: &[Point], tolerance: f64) -> Option<CircleFit> {
    if points.len() < 8 {
        return None;
    }
    let center = geometry::centroid(points);
    let radii: Vec<f64> = points
        .iter()
        .map(|p| geometry::distance(*p, center))
        .collect();
    let mean = radii.iter().sum::<f64>() / radii.len() as f64;
    if mean <= 0.0 {
        return None;
    }
    let spread = radii.iter().map(|r| (r - mean).abs()).fold(0.0, f64::max);
    // Also require the points to go round: a polygon on a circle with few
    // sides is not a circle.
    let max_gap = (0..points.len())
        .map(|i| geometry::distance(points[i], points[(i + 1) % points.len()]))
        .fold(0.0, f64::max);
    (spread <= tolerance / 2.0 && max_gap <= mean * 0.8).then_some(CircleFit {
        center,
        radius: mean,
    })
}

/// The circle a curved subpath was drawn as: its on-curve points (where
/// segments meet, exact in SVG) are equidistant from their centre, and every
/// flattened point stays within the tolerance of that circle, or within the
/// error of a four-arc Bezier circle (under 0.03 % of the radius).
fn on_curve_circle(subpath: &RawSubpath, flat: &[Point], tolerance: f64) -> Option<CircleFit> {
    if !subpath.closed
        || !subpath
            .segs
            .iter()
            .any(|seg| matches!(seg, Seg::Quad(..) | Seg::Cubic(..)))
    {
        return None;
    }
    let mut on_curve = vec![subpath.start];
    for seg in &subpath.segs {
        let end = match seg {
            Seg::Line(p) | Seg::Quad(_, p) | Seg::Cubic(_, _, p) => *p,
            Seg::Arc { end, .. } | Seg::Ellipse { end, .. } => *end,
        };
        on_curve.push(end);
    }
    dedupe(&mut on_curve, tolerance * 1e-3);
    if on_curve.len() > 1
        && geometry::distance(on_curve[0], on_curve[on_curve.len() - 1]) <= tolerance * 1e-3
    {
        on_curve.pop();
    }
    if on_curve.len() < 3 {
        return None;
    }
    let center = geometry::centroid(&on_curve);
    let radius = on_curve
        .iter()
        .map(|p| geometry::distance(*p, center))
        .sum::<f64>()
        / on_curve.len() as f64;
    if radius <= 0.0 {
        return None;
    }
    let exact = on_curve
        .iter()
        .all(|p| (geometry::distance(*p, center) - radius).abs() <= tolerance / 2.0);
    let slack = (tolerance / 2.0).max(5e-4 * radius);
    let round = flat
        .iter()
        .all(|p| (geometry::distance(*p, center) - radius).abs() <= slack);
    (exact && round).then_some(CircleFit { center, radius })
}

/// Flatten every path and join the open DXF pieces end to end.
pub(super) fn flatten(raw: &RawOutline, tolerance: f64, skip_unusable: bool) -> Outline {
    flatten_with(raw, tolerance, skip_unusable, false)
}

/// [`flatten`], joining DXF pieces only with pieces on the same layer when
/// `by_layer` is set: a wall line on one layer is never continued by a door
/// line on another.
pub(super) fn flatten_with(
    raw: &RawOutline,
    tolerance: f64,
    skip_unusable: bool,
    by_layer: bool,
) -> Outline {
    // Coordinates are rounded to a power of ten a millionth (single
    // precision, from usvg) or a billionth (DXF) of the drawing's extent,
    // dividing by an exact power of ten so each value is the double nearest
    // a short decimal: fabrication.json then reads back bit for bit.
    let digits = if raw.single_precision { 6 } else { 9 };
    let extent = raw.extent().max(f64::MIN_POSITIVE);
    let per_unit = 10f64.powi(digits - extent.log10().floor() as i32);
    let quantize = |v: f64| -> f64 {
        let rounded = (v * per_unit).round() / per_unit;
        if rounded == 0.0 { 0.0 } else { rounded }
    };
    let round = |p: Point| -> Point { [quantize(p[0]), quantize(p[1])] };
    let epsilon = tolerance * 1e-3;
    let mut contours = Vec::new();
    let mut total = 0usize;
    let mut push = |contours: &mut Vec<Contour>,
                    source: SourceRef,
                    mut points: Vec<Point>,
                    closed_flag: bool,
                    known: Option<CircleFit>| {
        for p in &mut points {
            *p = round(*p);
        }
        dedupe(&mut points, epsilon);
        let mut closed = closed_flag;
        let mut gap_closed = None;
        if points.len() > 1 {
            // A closed ring ending at its start drops the repeated point; one
            // ending further away gets a closing segment. An open one whose
            // ends are within the tolerance is closed, and that is recorded.
            let gap = geometry::distance(points[0], points[points.len() - 1]);
            if gap <= epsilon {
                points.pop();
                closed |= points.len() > 2;
            } else if gap <= tolerance {
                points.pop();
                closed = true;
                gap_closed = Some(gap);
            }
        }
        total += points.len();
        if total > MAX_PROFILE_VERTICES {
            return false;
        }
        let circle = known.or_else(|| {
            if closed {
                fit_circle(&points, tolerance)
            } else {
                None
            }
        });
        contours.push(Contour {
            id: format!("c{}", contours.len() + 1),
            source,
            closed,
            gap_closed,
            points,
            circle,
        });
        true
    };
    let mut ignored = raw.ignored.clone();
    let mut over_limit = false;
    'paths: for path in &raw.paths {
        for (k, subpath) in path.subpaths.iter().enumerate() {
            let mut points = Vec::new();
            flatten_subpath(subpath, tolerance, &mut points);
            let mut source = path.source.clone();
            if path.source.kind == "svg-path" {
                source.subpath = Some(k);
            }
            let circle = subpath
                .circle
                .clone()
                .or_else(|| {
                    on_curve_circle(subpath, &points, tolerance).map(|fit| CircleFit {
                        center: round(fit.center),
                        radius: quantize(fit.radius),
                    })
                })
                .map(|fit| CircleFit {
                    center: round(fit.center),
                    radius: quantize(fit.radius),
                });
            if !push(&mut contours, source, points, subpath.closed, circle) {
                over_limit = true;
                break 'paths;
            }
        }
    }
    // Join DXF pieces whose ends meet within the tolerance.
    let pieces: Vec<(SourceRef, Vec<Point>)> = raw
        .pieces
        .iter()
        .map(|piece| {
            let mut points = Vec::new();
            for subpath in &piece.subpaths {
                flatten_subpath(subpath, tolerance, &mut points);
            }
            (piece.source.clone(), points)
        })
        .collect();
    let chains: Vec<Chain> = if by_layer {
        let mut layers: Vec<Option<String>> = Vec::new();
        for (source, _) in &pieces {
            if !layers.contains(&source.layer) {
                layers.push(source.layer.clone());
            }
        }
        layers
            .iter()
            .flat_map(|layer| {
                let group: Vec<(SourceRef, Vec<Point>)> = pieces
                    .iter()
                    .filter(|(source, _)| &source.layer == layer)
                    .cloned()
                    .collect();
                chain(&group, tolerance)
            })
            .collect()
    } else if over_limit {
        Vec::new()
    } else {
        chain(&pieces, tolerance)
    };
    if !over_limit {
        for (sources, points, closed) in chains {
            let source = if sources.len() == 1 {
                sources[0].clone()
            } else {
                SourceRef {
                    kind: "dxf-chain".into(),
                    index: sources[0].index,
                    layer: sources[0].layer.clone(),
                    entities: sources.iter().map(|s| s.index).collect(),
                    ..SourceRef::default()
                }
            };
            if !push(&mut contours, source, points, closed, None) {
                over_limit = true;
                break;
            }
        }
    }
    if over_limit {
        ignored.push(Ignored {
            source: SourceRef {
                kind: "outline".into(),
                ..SourceRef::default()
            },
            reason: format!(
                "the outline has more than {MAX_PROFILE_VERTICES} vertices at this tolerance; the rest was not read: raise the tolerance or simplify the drawing"
            ),
            accepted: false,
        });
    }
    for item in &mut ignored {
        if skip_unusable && !item.accepted {
            item.accepted = true;
            item.reason = format!("left out on request: {}", item.reason);
        }
    }
    Outline {
        flatten_tolerance: tolerance,
        contours,
        ignored,
    }
}

type Chain = (Vec<SourceRef>, Vec<Point>, bool);

/// Join pieces end to end, greedily: a chain grows from either end until
/// it closes or nothing meets it.
fn chain(pieces: &[(SourceRef, Vec<Point>)], tolerance: f64) -> Vec<Chain> {
    let cell = tolerance.max(f64::MIN_POSITIVE) * 2.0;
    let key = |p: Point| ((p[0] / cell).floor() as i64, (p[1] / cell).floor() as i64);
    let mut ends: HashMap<(i64, i64), Vec<(usize, bool)>> = HashMap::new();
    for (i, (_, points)) in pieces.iter().enumerate() {
        if points.len() < 2 {
            continue;
        }
        ends.entry(key(points[0])).or_default().push((i, false));
        ends.entry(key(points[points.len() - 1]))
            .or_default()
            .push((i, true));
    }
    let mut used = vec![false; pieces.len()];
    let find = |p: Point,
                used: &[bool],
                ends: &HashMap<(i64, i64), Vec<(usize, bool)>>,
                pieces: &[(SourceRef, Vec<Point>)]| {
        let (kx, ky) = key(p);
        let mut best: Option<(usize, bool, f64)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(list) = ends.get(&(kx + dx, ky + dy)) {
                    for &(i, at_end) in list {
                        if used[i] {
                            continue;
                        }
                        let points = &pieces[i].1;
                        let q = if at_end {
                            points[points.len() - 1]
                        } else {
                            points[0]
                        };
                        let d = geometry::distance(p, q);
                        if d <= tolerance && best.is_none_or(|b| d < b.2) {
                            best = Some((i, at_end, d));
                        }
                    }
                }
            }
        }
        best
    };
    let mut chains = Vec::new();
    for start in 0..pieces.len() {
        if used[start] || pieces[start].1.len() < 2 {
            continue;
        }
        used[start] = true;
        let mut sources = vec![pieces[start].0.clone()];
        let mut points = pieces[start].1.clone();
        let mut closed = false;
        loop {
            let head = points[0];
            let tail = points[points.len() - 1];
            if points.len() > 2 && geometry::distance(head, tail) <= tolerance {
                closed = true;
                break;
            }
            if let Some((i, at_end, _)) = find(tail, &used, &ends, pieces) {
                used[i] = true;
                let mut next = pieces[i].1.clone();
                if at_end {
                    next.reverse();
                }
                points.extend_from_slice(&next[1..]);
                sources.push(pieces[i].0.clone());
                continue;
            }
            if let Some((i, at_end, _)) = find(head, &used, &ends, pieces) {
                used[i] = true;
                let mut next = pieces[i].1.clone();
                if !at_end {
                    next.reverse();
                }
                next.pop();
                next.extend_from_slice(&points);
                points = next;
                sources.insert(0, pieces[i].0.clone());
                continue;
            }
            break;
        }
        chains.push((sources, points, closed));
    }
    chains
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bulge_of_one_is_a_half_circle() {
        let Seg::Arc {
            center,
            radius,
            sweep,
            ..
        } = bulge_segment([0.0, 0.0], [2.0, 0.0], 1.0)
        else {
            panic!("not an arc");
        };
        assert!((center[0] - 1.0).abs() < 1e-12 && center[1].abs() < 1e-12);
        assert!((radius - 1.0).abs() < 1e-12);
        assert!((sweep - std::f64::consts::PI).abs() < 1e-12);
    }

    #[test]
    fn lines_meeting_end_to_end_close() {
        let pieces = vec![
            (SourceRef::default(), vec![[0.0, 0.0], [1.0, 0.0]]),
            (SourceRef::default(), vec![[1.0, 1.0], [1.0, 0.0]]),
            (SourceRef::default(), vec![[1.0, 1.0], [0.0, 1.0]]),
            (SourceRef::default(), vec![[0.0, 1.0], [0.0, 0.0]]),
        ];
        let chains = chain(&pieces, 1e-6);
        assert_eq!(chains.len(), 1);
        assert!(chains[0].2);
        assert_eq!(chains[0].1.len(), 5);
    }
}
