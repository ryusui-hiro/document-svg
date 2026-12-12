//! Reading the geometry of an SVG for work: every shape with its curves
//! kept (so they can be flattened to a physical tolerance later), its
//! transform applied, and named by the element id the element index
//! (`docsvg manifest`) gives it.
//!
//! The SVG reader behind `docsvg manifest` names elements by their kind
//! and place (`svg-line-1`, `svg-poly-3`), not by their `id`, and splits a
//! path into one element per subpath. This walk follows the same rules to
//! find the same names, keeps the input's own `id` beside them, and checks
//! each name against the index before using it.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use super::model::{SkippedItem, SourceRef};
use crate::error::{Error, Result};
use crate::svg::geometry::{Transform2D, parse_transform};

pub(crate) type P = [f64; 2];

/// One piece of a subpath, in the root's user units.
#[derive(Clone, Debug)]
pub(crate) enum Seg {
    Line(P),
    Quad(P, P),
    Cubic(P, P, P),
    /// `center + major cos t + minor sin t` for `t` from `t0` to `t1`.
    Ellipse {
        center: P,
        major: P,
        minor: P,
        t0: f64,
        t1: f64,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct Subpath {
    pub start: P,
    pub segs: Vec<Seg>,
    /// The SVG closes it (`Z`, or a closed shape).
    pub closed: bool,
}

impl Subpath {
    pub fn is_curved(&self) -> bool {
        self.segs.iter().any(|seg| !matches!(seg, Seg::Line(_)))
    }
}

/// One subpath of one element.
#[derive(Clone, Debug)]
pub(crate) struct Piece {
    pub source: SourceRef,
    pub subpath: Subpath,
}

/// What the root element says about size.
#[derive(Clone, Debug, Default)]
pub(crate) struct RootInfo {
    pub width: Option<svgtypes::Length>,
    pub height: Option<svgtypes::Length>,
    pub width_text: Option<String>,
    pub height_text: Option<String>,
    pub view_box: Option<[f64; 4]>,
}

impl RootInfo {
    /// Millimetres per user unit when the root gives its size in `mm`,
    /// `cm`, `in` or `Q` with the same scale both ways, the declared unit,
    /// the `viewBox` origin and a sentence on what was found.
    pub fn declared(&self) -> (Option<(f64, String, P)>, String) {
        let describe = |text: &Option<String>| text.clone().unwrap_or_else(|| "absent".into());
        let sizes = format!(
            "root width=\"{}\" height=\"{}\", {}",
            describe(&self.width_text),
            describe(&self.height_text),
            self.view_box
                .map(|v| format!("viewBox \"{} {} {} {}\"", v[0], v[1], v[2], v[3]))
                .unwrap_or_else(|| "no viewBox".into())
        );
        let (Some(width), Some(height)) = (&self.width, &self.height) else {
            return (
                None,
                format!("{sizes}: no physical size; give a scale or measured points"),
            );
        };
        let (Some(width_mm), Some(height_mm)) = (physical_mm(width), physical_mm(height)) else {
            return (
                None,
                format!(
                    "{sizes}: px, pt, em, % and unitless lengths are display units, not a physical size; give a scale or measured points"
                ),
            );
        };
        let (per_x, per_y, origin) = match self.view_box {
            Some([x, y, w, h]) => (width_mm / w, height_mm / h, [x, y]),
            None => (25.4 / 96.0, 25.4 / 96.0, [0.0, 0.0]),
        };
        if !per_x.is_finite() || !per_y.is_finite() || per_x <= 0.0 || per_y <= 0.0 {
            return (None, format!("{sizes}: the size cannot be read"));
        }
        if (per_x - per_y).abs() > 1e-9 * per_x.max(per_y) {
            return (
                None,
                format!(
                    "{sizes}: x and y are scaled differently ({per_x} and {per_y} mm per user unit)"
                ),
            );
        }
        let unit = format!("{:?}", width.unit).to_ascii_lowercase();
        (
            Some((per_x, unit, origin)),
            format!("{sizes}: 1 user unit = {per_x} mm"),
        )
    }
}

fn physical_mm(length: &svgtypes::Length) -> Option<f64> {
    use svgtypes::LengthUnit;
    let mm = match length.unit {
        LengthUnit::Mm => length.number,
        LengthUnit::Cm => length.number * 10.0,
        LengthUnit::In => length.number * 25.4,
        _ => return None,
    };
    (mm.is_finite() && mm > 0.0).then_some(mm)
}

/// The SVG as work sees it.
#[derive(Clone, Debug, Default)]
pub(crate) struct WorkSvg {
    pub root: RootInfo,
    pub pieces: Vec<Piece>,
    pub skipped: Vec<SkippedItem>,
    /// Elements that cannot be traced, with why.
    pub unsupported: Vec<SkippedItem>,
    /// Notes on names that did not match the element index.
    pub warnings: Vec<String>,
}

#[derive(Clone)]
struct Open {
    tag: String,
    transform: Transform2D,
    hidden: bool,
    not_rendered: bool,
    nested_svg: bool,
}

const NOT_RENDERED: [&str; 6] = ["defs", "clippath", "mask", "symbol", "marker", "pattern"];
const UNSUPPORTED: [&str; 4] = ["image", "use", "foreignobject", "switch"];

fn hidden_by(attributes: &[(String, String)]) -> bool {
    attributes.iter().any(|(key, value)| match key.as_str() {
        "display" => value.trim() == "none",
        "visibility" => matches!(value.trim(), "hidden" | "collapse"),
        "style" => value.split(';').any(|rule| {
            let mut parts = rule.splitn(2, ':');
            let name = parts.next().unwrap_or("").trim().to_ascii_lowercase();
            let value = parts.next().unwrap_or("").trim().to_ascii_lowercase();
            (name == "display" && value == "none")
                || (name == "visibility" && (value == "hidden" || value == "collapse"))
        }),
        _ => false,
    })
}

fn attributes_of(element: &BytesStart<'_>, reader: &Reader<&[u8]>) -> Vec<(String, String)> {
    let decoder = reader.decoder();
    element
        .attributes()
        .flatten()
        .map(|attribute| {
            let key = String::from_utf8_lossy(attribute.key.as_ref()).to_ascii_lowercase();
            let value = attribute
                .decoded_and_normalized_value(quick_xml::XmlVersion::Implicit1_0, decoder)
                .map(|v| v.into_owned())
                .unwrap_or_else(|_| String::from_utf8_lossy(&attribute.value).into_owned());
            (key, value)
        })
        .collect()
}

fn attribute<'a>(attributes: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attributes
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// A plain number attribute: `Ok(None)` when absent, `Err` when present
/// but not a plain number (a unit or a percentage).
fn number(attributes: &[(String, String)], name: &str) -> std::result::Result<Option<f64>, String> {
    match attribute(attributes, name) {
        None => Ok(None),
        Some(text) => text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map(Some)
            .ok_or_else(|| format!("{name}=\"{text}\" is not a plain number in user units")),
    }
}

fn apply(tf: &Transform2D, point: P) -> P {
    [
        tf.a * point[0] + tf.c * point[1] + tf.e,
        tf.b * point[0] + tf.d * point[1] + tf.f,
    ]
}

fn apply_vector(tf: &Transform2D, vector: P) -> P {
    [
        tf.a * vector[0] + tf.c * vector[1],
        tf.b * vector[0] + tf.d * vector[1],
    ]
}

fn transform_subpath(tf: &Transform2D, subpath: Subpath) -> Subpath {
    Subpath {
        start: apply(tf, subpath.start),
        segs: subpath
            .segs
            .into_iter()
            .map(|seg| match seg {
                Seg::Line(p) => Seg::Line(apply(tf, p)),
                Seg::Quad(c, p) => Seg::Quad(apply(tf, c), apply(tf, p)),
                Seg::Cubic(a, b, p) => Seg::Cubic(apply(tf, a), apply(tf, b), apply(tf, p)),
                Seg::Ellipse {
                    center,
                    major,
                    minor,
                    t0,
                    t1,
                } => Seg::Ellipse {
                    center: apply(tf, center),
                    major: apply_vector(tf, major),
                    minor: apply_vector(tf, minor),
                    t0,
                    t1,
                },
            })
            .collect(),
        closed: subpath.closed,
    }
}

fn ellipse_subpath(center: P, rx: f64, ry: f64) -> Subpath {
    Subpath {
        start: [center[0] + rx, center[1]],
        segs: vec![Seg::Ellipse {
            center,
            major: [rx, 0.0],
            minor: [0.0, ry],
            t0: 0.0,
            t1: std::f64::consts::TAU,
        }],
        closed: true,
    }
}

fn rect_subpath(x: f64, y: f64, w: f64, h: f64, rx: f64, ry: f64) -> Subpath {
    if rx <= 0.0 || ry <= 0.0 {
        return Subpath {
            start: [x, y],
            segs: vec![
                Seg::Line([x + w, y]),
                Seg::Line([x + w, y + h]),
                Seg::Line([x, y + h]),
                Seg::Line([x, y]),
            ],
            closed: true,
        };
    }
    use std::f64::consts::{FRAC_PI_2, PI};
    let corner = |cx: f64, cy: f64, from: f64| Seg::Ellipse {
        center: [cx, cy],
        major: [rx, 0.0],
        minor: [0.0, ry],
        t0: from,
        t1: from + FRAC_PI_2,
    };
    Subpath {
        start: [x + rx, y],
        segs: vec![
            Seg::Line([x + w - rx, y]),
            corner(x + w - rx, y + ry, -FRAC_PI_2),
            Seg::Line([x + w, y + h - ry]),
            corner(x + w - rx, y + h - ry, 0.0),
            Seg::Line([x + rx, y + h]),
            corner(x + rx, y + h - ry, FRAC_PI_2),
            Seg::Line([x, y + ry]),
            corner(x + rx, y + ry, PI),
        ],
        closed: true,
    }
}

/// The subpaths of path data. `Err` when the data does not parse to the
/// end: a part of a path is never worked as if it were the whole.
fn path_subpaths(d: &str) -> std::result::Result<Vec<Subpath>, String> {
    use svgtypes::SimplePathSegment as S;
    let mut subpaths: Vec<Subpath> = Vec::new();
    let mut current: Option<Subpath> = None;
    let mut position = [0.0, 0.0];
    for segment in svgtypes::SimplifyingPathParser::from(d) {
        let segment = segment.map_err(|problem| format!("path data does not parse: {problem}"))?;
        match segment {
            S::MoveTo { x, y } => {
                if let Some(done) = current.take() {
                    subpaths.push(done);
                }
                current = Some(Subpath {
                    start: [x, y],
                    segs: Vec::new(),
                    closed: false,
                });
                position = [x, y];
            }
            S::LineTo { x, y } => {
                let open = current.get_or_insert_with(|| Subpath {
                    start: position,
                    segs: Vec::new(),
                    closed: false,
                });
                open.segs.push(Seg::Line([x, y]));
                position = [x, y];
            }
            S::Quadratic { x1, y1, x, y } => {
                let open = current.get_or_insert_with(|| Subpath {
                    start: position,
                    segs: Vec::new(),
                    closed: false,
                });
                open.segs.push(Seg::Quad([x1, y1], [x, y]));
                position = [x, y];
            }
            S::CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                let open = current.get_or_insert_with(|| Subpath {
                    start: position,
                    segs: Vec::new(),
                    closed: false,
                });
                open.segs.push(Seg::Cubic([x1, y1], [x2, y2], [x, y]));
                position = [x, y];
            }
            S::ClosePath => {
                if let Some(mut done) = current.take() {
                    done.closed = true;
                    position = done.start;
                    subpaths.push(done);
                }
            }
        }
    }
    if let Some(done) = current.take() {
        subpaths.push(done);
    }
    Ok(subpaths)
}

fn points_of(text: &str) -> Vec<P> {
    let numbers: Vec<f64> = text
        .split([' ', ',', '\t', '\n', '\r'])
        .filter_map(|part| part.trim().parse().ok())
        .collect();
    numbers.chunks_exact(2).map(|c| [c[0], c[1]]).collect()
}

struct Walk<'a> {
    page_id: &'a str,
    out: WorkSvg,
    /// Elements the element index has counted so far (the reader's `i`).
    indexed: usize,
    ordinal: usize,
    roots: usize,
}

impl Walk<'_> {
    fn source(
        &self,
        tag: &str,
        svg_id: Option<&str>,
        element_id: Option<String>,
        segment: usize,
    ) -> SourceRef {
        SourceRef {
            page_id: self.page_id.to_string(),
            element_id,
            svg_id: svg_id.filter(|id| !id.is_empty()).map(str::to_string),
            tag: tag.to_string(),
            ordinal: self.ordinal,
            segment,
        }
    }

    /// The next name the element index gives, `svg-<kind>-<n>`.
    fn next_index_id(&mut self, kind: &str) -> String {
        self.indexed += 1;
        format!("svg-{kind}-{}", self.indexed)
    }

    fn skip(&mut self, source: SourceRef, reason: &str, message: String) {
        self.out.skipped.push(SkippedItem {
            source,
            reason: reason.into(),
            message,
            duplicate_of: None,
        });
    }

    fn unsupported(&mut self, source: SourceRef, message: String) {
        self.out.unsupported.push(SkippedItem {
            source,
            reason: "unsupported_element".into(),
            message,
            duplicate_of: None,
        });
    }

    /// One shape element, as the index names it and as work draws it.
    fn shape(&mut self, tag: &str, attributes: &[(String, String)], stack: &[Open]) {
        let mut transform = stack
            .last()
            .map_or(Transform2D::identity(), |open| open.transform);
        let own = attribute(attributes, "transform")
            .map(parse_transform)
            .unwrap_or_else(Transform2D::identity);
        transform = transform.multiply(&own);
        let svg_id = attribute(attributes, "id").map(str::to_string);
        let svg_id = svg_id.as_deref();
        let hidden = stack.last().is_some_and(|open| open.hidden) || hidden_by(attributes);
        let not_rendered = stack.last().is_some_and(|open| open.not_rendered);
        let nested = stack.last().is_some_and(|open| open.nested_svg);

        // What the element index counts, and what it calls the element.
        let mut index_ids: Vec<Option<String>> = Vec::new();
        let mut shapes: std::result::Result<Vec<Subpath>, String> = Ok(Vec::new());
        let lenient = |name: &str| -> f64 {
            attribute(attributes, name)
                .and_then(|text| text.parse::<f64>().ok())
                .unwrap_or(0.0)
        };
        let get = |name: &str| number(attributes, name).map(|value| value.unwrap_or(0.0));
        match tag {
            "line" => {
                index_ids.push(Some(self.next_index_id("line")));
                shapes = (|| {
                    let (x1, y1, x2, y2) = (get("x1")?, get("y1")?, get("x2")?, get("y2")?);
                    Ok(vec![Subpath {
                        start: [x1, y1],
                        segs: vec![Seg::Line([x2, y2])],
                        closed: false,
                    }])
                })();
            }
            "rect" => {
                let (w, h) = (lenient("width"), lenient("height"));
                if w > 0.0 && h > 0.0 {
                    let axis_aligned = transform.b.abs() < 1e-9
                        && transform.c.abs() < 1e-9
                        && transform.a > 0.0
                        && transform.d > 0.0;
                    let kind = if axis_aligned { "rect" } else { "poly" };
                    index_ids.push(Some(self.next_index_id(kind)));
                }
                shapes = (|| {
                    let (x, y, w, h) = (get("x")?, get("y")?, get("width")?, get("height")?);
                    if w <= 0.0 || h <= 0.0 {
                        return Ok(Vec::new());
                    }
                    let rx = number(attributes, "rx")?;
                    let ry = number(attributes, "ry")?;
                    let (rx, ry) = match (rx, ry) {
                        (None, None) => (0.0, 0.0),
                        (Some(r), None) | (None, Some(r)) => (r, r),
                        (Some(rx), Some(ry)) => (rx, ry),
                    };
                    Ok(vec![rect_subpath(
                        x,
                        y,
                        w,
                        h,
                        rx.clamp(0.0, w / 2.0),
                        ry.clamp(0.0, h / 2.0),
                    )])
                })();
            }
            "circle" => {
                if lenient("r") > 0.0 {
                    let uniform = transform.b.abs() < 1e-9
                        && transform.c.abs() < 1e-9
                        && (transform.a.abs() - transform.d.abs()).abs() < 1e-6;
                    index_ids.push(Some(self.next_index_id(if uniform {
                        "circle"
                    } else {
                        "poly"
                    })));
                }
                shapes = (|| {
                    let (cx, cy, r) = (get("cx")?, get("cy")?, get("r")?);
                    if r <= 0.0 {
                        return Ok(Vec::new());
                    }
                    Ok(vec![ellipse_subpath([cx, cy], r, r)])
                })();
            }
            "ellipse" => {
                // The element index does not list ellipses.
                index_ids.push(None);
                shapes = (|| {
                    let (cx, cy) = (get("cx")?, get("cy")?);
                    let rx = number(attributes, "rx")?;
                    let ry = number(attributes, "ry")?;
                    let (rx, ry) = match (rx, ry) {
                        (Some(rx), Some(ry)) => (rx, ry),
                        (Some(r), None) | (None, Some(r)) => (r, r),
                        (None, None) => (0.0, 0.0),
                    };
                    if rx <= 0.0 || ry <= 0.0 {
                        return Ok(Vec::new());
                    }
                    Ok(vec![ellipse_subpath([cx, cy], rx, ry)])
                })();
            }
            "polyline" | "polygon" => {
                let points = attribute(attributes, "points")
                    .map(points_of)
                    .unwrap_or_default();
                if !points.is_empty() {
                    index_ids.push(Some(self.next_index_id("poly")));
                }
                if let Some((first, rest)) = points.split_first() {
                    shapes = Ok(vec![Subpath {
                        start: *first,
                        segs: rest.iter().map(|p| Seg::Line(*p)).collect(),
                        closed: tag == "polygon",
                    }]);
                }
            }
            "path" => {
                let d = attribute(attributes, "d").unwrap_or("");
                if !d.is_empty() {
                    let counted = crate::svg::reader::decompose_svg_path(d)
                        .into_iter()
                        .filter(|(points, _)| !points.is_empty())
                        .count();
                    let first = self.indexed;
                    self.indexed += counted;
                    shapes = path_subpaths(d);
                    let mine = shapes.as_ref().map_or(0, Vec::len);
                    if mine == counted {
                        index_ids = (1..=counted)
                            .map(|k| Some(format!("svg-poly-{}", first + k)))
                            .collect();
                    } else {
                        self.out.warnings.push(format!(
                            "<path> {} splits into {mine} subpath(s) here and {counted} in the element index; its subpaths carry no element id",
                            svg_id.map_or_else(|| format!("#{}", self.ordinal), |id| format!("id=\"{id}\""))
                        ));
                    }
                }
            }
            _ => {}
        }
        let shapes = match shapes {
            Ok(shapes) => shapes,
            Err(problem) => {
                let element_id = index_ids.first().cloned().flatten();
                let source = self.source(tag, svg_id, element_id, 0);
                self.unsupported(source, format!("<{tag}>: {problem}"));
                self.ordinal += 1;
                return;
            }
        };
        for (segment, subpath) in shapes.into_iter().enumerate() {
            let element_id = index_ids.get(segment).cloned().flatten();
            let source = self.source(tag, svg_id, element_id, segment);
            if nested {
                self.unsupported(
                    source,
                    format!("<{tag}> inside a nested <svg>, whose viewport is not read"),
                );
            } else if not_rendered {
                self.skip(
                    source,
                    "not_rendered",
                    format!(
                        "<{tag}> inside <{}> is a definition, not drawn",
                        stack
                            .iter()
                            .rev()
                            .find(|open| NOT_RENDERED.contains(&open.tag.as_str()))
                            .map_or("defs", |open| open.tag.as_str())
                    ),
                );
            } else if hidden {
                self.skip(source, "hidden", format!("<{tag}> is not displayed"));
            } else if subpath.segs.is_empty() {
                self.skip(
                    source,
                    "degenerate",
                    format!("<{tag}> subpath {segment} has a start and nothing to trace"),
                );
            } else {
                let subpath = transform_subpath(&transform, subpath);
                self.out.pieces.push(Piece { source, subpath });
            }
        }
        self.ordinal += 1;
    }
}

/// Reads `svg` (one page, `page_id`) for work.
pub(crate) fn read(svg: &str, page_id: &str) -> Result<WorkSvg> {
    crate::reverse::validate_svg_document(svg.as_bytes(), 0)?;
    let mut reader = Reader::from_str(svg);
    reader.config_mut().trim_text(true);
    let mut walk = Walk {
        page_id,
        out: WorkSvg::default(),
        indexed: 0,
        ordinal: 0,
        roots: 0,
    };
    let mut stack: Vec<Open> = Vec::new();
    // `<text>` open: its id, attributes and text so far.
    let mut text: Option<(Option<String>, String, bool)> = None;
    let mut buffer = Vec::new();
    loop {
        let event = reader
            .read_event_into(&mut buffer)
            .map_err(|problem| Error::InvalidInput(format!("SVG does not parse: {problem}")))?;
        match event {
            Event::Start(ref element) | Event::Empty(ref element) => {
                let empty = matches!(event, Event::Empty(_));
                let tag = String::from_utf8_lossy(element.name().as_ref()).to_ascii_lowercase();
                let attributes = attributes_of(element, &reader);
                let parent = stack.last().cloned();
                let inherited_hidden = parent.as_ref().is_some_and(|open| open.hidden);
                let inherited_not_rendered = parent.as_ref().is_some_and(|open| open.not_rendered);
                let inherited_nested = parent.as_ref().is_some_and(|open| open.nested_svg);
                let base = parent
                    .as_ref()
                    .map_or(Transform2D::identity(), |o| o.transform);
                match tag.as_str() {
                    "svg" => {
                        walk.roots += 1;
                        if walk.roots == 1 {
                            let root = &mut walk.out.root;
                            root.width_text = attribute(&attributes, "width").map(str::to_string);
                            root.height_text = attribute(&attributes, "height").map(str::to_string);
                            root.width = root.width_text.as_deref().and_then(|t| t.parse().ok());
                            root.height = root.height_text.as_deref().and_then(|t| t.parse().ok());
                            root.view_box = attribute(&attributes, "viewbox")
                                .and_then(|t| t.parse::<svgtypes::ViewBox>().ok())
                                .filter(|v| v.w > 0.0 && v.h > 0.0)
                                .map(|v| [v.x, v.y, v.w, v.h]);
                        }
                        if !empty {
                            stack.push(Open {
                                tag,
                                transform: base,
                                hidden: inherited_hidden || hidden_by(&attributes),
                                not_rendered: inherited_not_rendered,
                                nested_svg: inherited_nested || walk.roots > 1,
                            });
                        }
                    }
                    "text" => {
                        text = Some((
                            attribute(&attributes, "id").map(str::to_string),
                            String::new(),
                            inherited_not_rendered,
                        ));
                        if !empty {
                            stack.push(Open {
                                tag,
                                transform: base,
                                hidden: inherited_hidden,
                                not_rendered: inherited_not_rendered,
                                nested_svg: inherited_nested,
                            });
                        }
                    }
                    "line" | "rect" | "circle" | "ellipse" | "polyline" | "polygon" | "path" => {
                        walk.shape(&tag, &attributes, &stack);
                        if !empty {
                            stack.push(Open {
                                tag,
                                transform: base,
                                hidden: inherited_hidden,
                                not_rendered: inherited_not_rendered,
                                nested_svg: inherited_nested,
                            });
                        }
                    }
                    other => {
                        if UNSUPPORTED.contains(&other) && !inherited_not_rendered {
                            let source = walk.source(other, attribute(&attributes, "id"), None, 0);
                            let message = match other {
                                "use" => {
                                    "<use> copies another element; it is not expanded".to_string()
                                }
                                "image" => "<image> is a picture, not lines".to_string(),
                                _ => format!("<{other}> is not read"),
                            };
                            walk.unsupported(source, message);
                            walk.ordinal += 1;
                        }
                        if !empty {
                            let transform = if other == "g" {
                                base.multiply(
                                    &attribute(&attributes, "transform")
                                        .map(parse_transform)
                                        .unwrap_or_else(Transform2D::identity),
                                )
                            } else {
                                base
                            };
                            stack.push(Open {
                                tag: other.to_string(),
                                transform,
                                hidden: inherited_hidden || hidden_by(&attributes),
                                not_rendered: inherited_not_rendered
                                    || NOT_RENDERED.contains(&other),
                                nested_svg: inherited_nested,
                            });
                        }
                    }
                }
            }
            Event::Text(ref content) => {
                if let Some((_, collected, _)) = text.as_mut() {
                    collected.push_str(&String::from_utf8_lossy(content));
                }
            }
            Event::End(_) => {
                if let Some(open) = stack.pop()
                    && open.tag == "text"
                    && let Some((svg_id, collected, not_rendered)) = text.take()
                    && !collected.trim().is_empty()
                {
                    let element_id = Some(walk.next_index_id("text"));
                    let source = walk.source("text", svg_id.as_deref(), element_id, 0);
                    if !not_rendered {
                        walk.unsupported(
                            source,
                            "<text> has no single-stroke outline to trace; convert it to paths first"
                                .into(),
                        );
                    }
                    walk.ordinal += 1;
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    if walk.roots == 0 {
        return Err(Error::InvalidInput("no SVG root element".into()));
    }
    Ok(walk.out)
}

/// Keeps the element ids the element index really has, with a box close to
/// the piece's, and drops the rest with a warning.
pub(crate) fn check_against_index(
    svg: &mut WorkSvg,
    index: &crate::sdk::ElementIndex,
    user_to_page: crate::ir::Matrix,
) {
    use std::collections::BTreeMap;
    let mut boxes: BTreeMap<String, [f64; 4]> = BTreeMap::new();
    for piece in &svg.pieces {
        let Some(id) = &piece.source.element_id else {
            continue;
        };
        let points = super::geometry::sample(&piece.subpath, crate::ir::IDENTITY, 32);
        let entry = boxes.entry(id.clone()).or_insert([
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ]);
        for point in points {
            let [x, y] = crate::sdk::geometry::apply(user_to_page, point);
            entry[0] = entry[0].min(x);
            entry[1] = entry[1].min(y);
            entry[2] = entry[2].max(x);
            entry[3] = entry[3].max(y);
        }
    }
    let mut dropped = Vec::new();
    for (id, mine) in &boxes {
        let matches = index
            .element(id)
            .and_then(|entry| entry.bbox)
            .is_some_and(|bbox| {
                let extent = (mine[2] - mine[0]).max(mine[3] - mine[1]).max(1.0);
                let slack = (0.05 * extent).max(1.0);
                (bbox.x - mine[0]).abs() <= slack
                    && (bbox.y - mine[1]).abs() <= slack
                    && (bbox.x + bbox.width - mine[2]).abs() <= slack
                    && (bbox.y + bbox.height - mine[3]).abs() <= slack
            });
        if !matches {
            dropped.push(id.clone());
        }
    }
    for id in &dropped {
        svg.warnings.push(format!(
            "{id} is not an element of the element index with this geometry; the operation carries the SVG id and position only"
        ));
    }
    for piece in svg
        .pieces
        .iter_mut()
        .map(|piece| &mut piece.source)
        .chain(svg.skipped.iter_mut().map(|item| &mut item.source))
        .chain(svg.unsupported.iter_mut().map(|item| &mut item.source))
    {
        if piece
            .element_id
            .as_ref()
            .is_some_and(|id| dropped.contains(id) || index.element(id).is_none())
        {
            piece.element_id = None;
        }
    }
}
