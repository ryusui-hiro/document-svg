//! A hand-edited overlay read back as a typed patch on the sketch it was
//! drawn from. The sketch in the SVG's metadata (or the one given) is the
//! canonical form; geometry read from the shapes only proposes edits to it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::model::{Primitive, PrimitiveKind, ProvenanceKind, RobotSketch};
use super::patch::{PatchOp, SketchPatch, apply_patch};
use super::render::{SKETCH_METADATA_ID, VIEW_GROUP_ID};
use super::validate::{ValidateOptions, validate_text};
use crate::ir::{IDENTITY, Matrix};
use crate::sdk::geometry::{apply, path_bounds, then};
use crate::sdk::manifest::sha256_hex;

/// How far a coordinate read from a shape may differ from the sketch's
/// before it counts as an edit, in the sketch's unit.
pub const EDIT_TOLERANCE: f64 = 1e-6;

/// One difference found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportChange {
    pub id: String,
    /// `moved`, `added`, `deleted` or `ignored`.
    pub change: String,
    pub detail: String,
}

/// What an SVG said.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SvgImport {
    /// `metadata` when the sketch came from the SVG, `base` when it was
    /// given.
    pub sketch_from: String,
    pub base: RobotSketch,
    /// The edits, when there are any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<SketchPatch>,
    /// The base with the patch applied, or the base itself.
    pub sketch: RobotSketch,
    pub changes: Vec<ImportChange>,
    pub warnings: Vec<String>,
}

struct Shape {
    element: String,
    kind: Option<PrimitiveKind>,
    attributes: BTreeMap<String, String>,
    /// From the view group's space (canonical coordinates) to the
    /// element's.
    matrix: Matrix,
}

fn number(attributes: &BTreeMap<String, String>, key: &str) -> Option<f64> {
    let text = attributes.get(key)?;
    let trimmed = text.trim().trim_end_matches("px");
    trimmed.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn parse_transform(text: &str) -> Option<Matrix> {
    let t: svgtypes::Transform = text.parse().ok()?;
    Some([t.a, t.b, t.c, t.d, t.e, t.f])
}

fn parse_points(text: &str) -> Option<Vec<[f64; 2]>> {
    let numbers: Vec<f64> = text
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    if !numbers.len().is_multiple_of(2) {
        return None;
    }
    Some(numbers.chunks(2).map(|pair| [pair[0], pair[1]]).collect())
}

/// The metadata text, the view group's transform and its recorded
/// `data-image-to-view`, the shapes and warnings of an overlay SVG.
type ReadOverlay = (
    Option<String>,
    Option<Matrix>,
    Option<Matrix>,
    Vec<Shape>,
    Vec<String>,
);

fn read_svg(svg: &[u8]) -> Result<ReadOverlay, String> {
    use quick_xml::Reader;
    use quick_xml::events::Event;
    let mut reader = Reader::from_reader(svg);
    let mut metadata: Option<String> = None;
    let mut in_metadata = false;
    let mut view_attr: Option<Matrix> = None;
    let mut view_transform: Option<Matrix> = None;
    // (matrix, inside the view group) per open element.
    let mut stack: Vec<(Matrix, bool)> = Vec::new();
    let mut shapes = Vec::new();
    let mut warnings = Vec::new();
    loop {
        let mut buffer = Vec::new();
        let event = reader
            .read_event_into(&mut buffer)
            .map_err(|e| format!("the SVG does not parse: {e}"))?;
        match event {
            Event::Eof => break,
            Event::Start(ref start) | Event::Empty(ref start) => {
                let opens = matches!(event, Event::Start(_));
                let name = String::from_utf8_lossy(start.local_name().as_ref()).into_owned();
                let mut attributes = BTreeMap::new();
                for attribute in start.attributes().flatten() {
                    let value = attribute
                        .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        .map(|v| v.into_owned())
                        .unwrap_or_default();
                    attributes.insert(
                        String::from_utf8_lossy(attribute.key.local_name().as_ref()).into_owned(),
                        value,
                    );
                }
                let (parent, inside) = stack.last().copied().unwrap_or((IDENTITY, false));
                let own = attributes
                    .get("transform")
                    .and_then(|t| parse_transform(t))
                    .unwrap_or(IDENTITY);
                let is_view = attributes.get("id").map(String::as_str) == Some(VIEW_GROUP_ID);
                let (matrix, now_inside) = if is_view {
                    view_attr = attributes
                        .get("data-image-to-view")
                        .and_then(|t| parse_transform(&format!("matrix({t})")));
                    view_transform = Some(own);
                    (IDENTITY, true)
                } else {
                    (then(own, parent), inside)
                };
                if name == "metadata"
                    && attributes.get("id").map(String::as_str) == Some(SKETCH_METADATA_ID)
                {
                    in_metadata = true;
                    metadata = Some(String::new());
                }
                if let Some(id) = attributes.get("data-sketch-id").cloned() {
                    if now_inside && !is_view {
                        let kind = attributes
                            .get("data-sketch-kind")
                            .and_then(|k| PrimitiveKind::from_name(k));
                        shapes.push(Shape {
                            element: name.clone(),
                            kind,
                            attributes: attributes.clone(),
                            matrix,
                        });
                    } else if !is_view && name != "svg" {
                        warnings.push(format!(
                            "{id} is outside the sketch's view group and is not read"
                        ));
                    }
                }
                // An empty element closes at once; only a start opens.
                if opens {
                    stack.push((matrix, now_inside));
                }
            }
            Event::End(end) => {
                if end.local_name().as_ref() == b"metadata" {
                    in_metadata = false;
                }
                stack.pop();
            }
            Event::Text(text) if in_metadata => {
                let raw = String::from_utf8_lossy(&text).into_owned();
                let decoded = quick_xml::escape::unescape(&raw)
                    .map(|v| v.into_owned())
                    .unwrap_or(raw);
                if let Some(meta) = metadata.as_mut() {
                    meta.push_str(&decoded);
                }
            }
            Event::GeneralRef(reference) if in_metadata => {
                let name = String::from_utf8_lossy(&reference).into_owned();
                let resolved = quick_xml::escape::unescape(&format!("&{name};"))
                    .map(|v| v.into_owned())
                    .unwrap_or_default();
                if let Some(meta) = metadata.as_mut() {
                    meta.push_str(&resolved);
                }
            }
            Event::CData(text) if in_metadata => {
                if let Some(meta) = metadata.as_mut() {
                    meta.push_str(&String::from_utf8_lossy(&text));
                }
            }
            _ => {}
        }
    }
    Ok((metadata, view_attr, view_transform, shapes, warnings))
}

/// The geometry a shape shows, as a primitive of `kind` with id `id`.
fn geometry(shape: &Shape, id: &str, kind: PrimitiveKind) -> Result<Primitive, String> {
    let a = &shape.attributes;
    let m = shape.matrix;
    let mut primitive = Primitive::new(id, kind);
    let need = |key: &str| {
        number(a, key).ok_or_else(|| format!("{id}: <{}> has no usable {key}", shape.element))
    };
    match (kind, shape.element.as_str()) {
        (PrimitiveKind::Box, "rect") => {
            let (x, y, w, h) = (need("x")?, need("y")?, need("width")?, need("height")?);
            let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|p| apply(m, p));
            let xs = corners.iter().map(|p| p[0]);
            let ys = corners.iter().map(|p| p[1]);
            primitive.xyxy = Some([
                xs.clone().fold(f64::INFINITY, f64::min),
                ys.clone().fold(f64::INFINITY, f64::min),
                xs.fold(f64::NEG_INFINITY, f64::max),
                ys.fold(f64::NEG_INFINITY, f64::max),
            ]);
        }
        (PrimitiveKind::Box, "path") => {
            let d = a.get("d").ok_or_else(|| format!("{id}: <path> has no d"))?;
            let (rect, _) =
                path_bounds(d, m).ok_or_else(|| format!("{id}: the path draws nothing"))?;
            primitive.xyxy = Some([rect.x, rect.y, rect.right(), rect.bottom()]);
        }
        (PrimitiveKind::Point, "circle" | "ellipse") => {
            primitive.xy = Some(apply(m, [need("cx")?, need("cy")?]));
        }
        (PrimitiveKind::TranslationArrow, "line") => {
            primitive.from = Some(apply(m, [need("x1")?, need("y1")?]));
            primitive.to = Some(apply(m, [need("x2")?, need("y2")?]));
        }
        (PrimitiveKind::Path, "polyline" | "polygon") => {
            let points = parse_points(a.get("points").map_or("", String::as_str))
                .ok_or_else(|| format!("{id}: the points do not parse"))?;
            primitive.points = Some(points.into_iter().map(|p| apply(m, p)).collect());
            primitive.closed = (shape.element == "polygon").then_some(true);
        }
        (PrimitiveKind::RotationCue, _) => {
            primitive.center = Some(apply(m, [need("data-cx")?, need("data-cy")?]));
        }
        (kind, element) => {
            return Err(format!(
                "{id}: a {} is not read from <{element}>",
                kind.name()
            ));
        }
    }
    Ok(primitive)
}

fn close(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() <= EDIT_TOLERANCE && (a[1] - b[1]).abs() <= EDIT_TOLERANCE
}

/// Reads an overlay [`super::render`] wrote, possibly edited by hand.
///
/// The sketch comes from the SVG's metadata or from `base`; when both are
/// there they must be the same revision and content. Shapes are compared
/// with it: a moved or reshaped shape becomes `set-geometry`, a shape with
/// a new `data-sketch-id` and `data-sketch-kind` becomes `add`, a missing
/// one `delete` (with the relations and arrows that name it). Arrows drawn
/// between points and cues centred on a point follow their points; edits
/// to them are reported and ignored. Labels, colours and the view group's
/// transform are not semantics and are not read.
///
/// # Errors
///
/// An SVG that does not parse, carries no sketch when no base is given,
/// was drawn from another revision than `base`, or whose edits make the
/// sketch invalid (the rejection is in the message).
pub fn import_svg(
    svg: &[u8],
    base: Option<&RobotSketch>,
    actor: Option<&str>,
) -> Result<SvgImport, String> {
    let (metadata, view_attr, view_transform, shapes, mut warnings) = read_svg(svg)?;
    let embedded = match metadata {
        Some(text) => {
            let (sketch, report) = validate_text(&text, &ValidateOptions::default());
            match sketch {
                Some(sketch) => {
                    if !report.is_valid() {
                        warnings.push(format!(
                            "the sketch in the metadata is invalid: {}",
                            report.codes().join(", ")
                        ));
                    }
                    Some(sketch)
                }
                None => {
                    return Err(format!(
                        "missing_sketch_metadata: the metadata does not read: {}",
                        report.codes().join(", ")
                    ));
                }
            }
        }
        None => None,
    };
    let (base, from) = match (embedded, base) {
        (Some(embedded), Some(given)) => {
            if embedded.sketch_id != given.sketch_id
                || embedded.plan_revision != given.plan_revision
                || super::content_hash(&embedded) != super::content_hash(given)
            {
                return Err(format!(
                    "revision_conflict: the SVG was drawn from {} revision {}, the base is {} revision {}",
                    embedded.sketch_id,
                    embedded.plan_revision,
                    given.sketch_id,
                    given.plan_revision
                ));
            }
            (given.clone(), "base")
        }
        (Some(embedded), None) => (embedded, "metadata"),
        (None, Some(given)) => (given.clone(), "base"),
        (None, None) => {
            return Err("missing_sketch_metadata: the SVG carries no sketch; give the sketch it was drawn from".into());
        }
    };
    match (view_attr, view_transform) {
        (Some(recorded), Some(shown)) if !super::transform::matrices_agree(recorded, shown) => warnings.push(
            "the view group was moved or scaled in the editor; the sketch's coordinates are read inside it and imageToView is unchanged".into(),
        ),
        (None, _) if !shapes.is_empty() => warnings.push("the view group was not found; shapes are read as canonical coordinates".into()),
        _ => {}
    }
    let mut ops = Vec::new();
    let mut changes = Vec::new();
    let mut seen = Vec::new();
    for shape in &shapes {
        let id = shape
            .attributes
            .get("data-sketch-id")
            .cloned()
            .unwrap_or_default();
        seen.push(id.clone());
        let existing = base.primitive(&id);
        let kind = match (existing, shape.kind) {
            (Some(primitive), _) => primitive.kind,
            (None, Some(kind)) => kind,
            (None, None) => {
                changes.push(ImportChange {
                    id,
                    change: "ignored".into(),
                    detail: "a new shape without a known data-sketch-kind".into(),
                });
                continue;
            }
        };
        if let (Some(primitive), Some(declared)) = (existing, shape.kind)
            && declared != primitive.kind
        {
            warnings.push(format!(
                "{id}: data-sketch-kind says {}, the sketch {}; kinds do not change",
                declared.name(),
                primitive.kind.name()
            ));
        }
        let read = match geometry(shape, &id, kind) {
            Ok(read) => read,
            Err(problem) => {
                changes.push(ImportChange {
                    id,
                    change: "ignored".into(),
                    detail: problem,
                });
                continue;
            }
        };
        let Some(primitive) = existing else {
            changes.push(ImportChange {
                id: id.clone(),
                change: "added".into(),
                detail: format!("a new {}", kind.name()),
            });
            let mut added = read;
            added.origin = Some(super::model::PrimitiveOrigin::Human);
            ops.push(PatchOp::Add { primitive: added });
            continue;
        };
        let derived_arrow = kind == PrimitiveKind::TranslationArrow
            && (primitive.from_point_id.is_some() || primitive.to_point_id.is_some());
        let derived_cue = kind == PrimitiveKind::RotationCue && primitive.center_point_id.is_some();
        let differs = match kind {
            PrimitiveKind::Box => {
                let (a, b) = (
                    primitive.xyxy.unwrap_or_default(),
                    read.xyxy.unwrap_or_default(),
                );
                !(close([a[0], a[1]], [b[0], b[1]]) && close([a[2], a[3]], [b[2], b[3]]))
            }
            PrimitiveKind::Point => !close(
                primitive.xy.unwrap_or_default(),
                read.xy.unwrap_or_default(),
            ),
            PrimitiveKind::TranslationArrow => match base.arrow_ends(primitive) {
                Some((from, to)) => {
                    !(close(from, read.from.unwrap_or_default())
                        && close(to, read.to.unwrap_or_default()))
                }
                None => true,
            },
            PrimitiveKind::Path => {
                let (a, b) = (
                    primitive.points.clone().unwrap_or_default(),
                    read.points.clone().unwrap_or_default(),
                );
                a.len() != b.len()
                    || a.iter().zip(&b).any(|(p, q)| !close(*p, *q))
                    || primitive.closed.unwrap_or(false) != read.closed.unwrap_or(false)
            }
            PrimitiveKind::RotationCue => !close(
                base.cue_center(primitive).unwrap_or_default(),
                read.center.unwrap_or_default(),
            ),
        };
        if !differs {
            continue;
        }
        if derived_arrow || derived_cue {
            changes.push(ImportChange {
                id,
                change: "ignored".into(),
                detail: "it is drawn from points it names; move the points instead".into(),
            });
            continue;
        }
        let mut updated = primitive.clone();
        updated.xyxy = read.xyxy.or(updated.xyxy);
        updated.xy = read.xy.or(updated.xy);
        if kind == PrimitiveKind::TranslationArrow {
            updated.from = read.from;
            updated.to = read.to;
        }
        if kind == PrimitiveKind::Path {
            updated.points = read.points;
            updated.closed = read.closed.or(primitive.closed.map(|_| false));
        }
        if kind == PrimitiveKind::RotationCue {
            updated.center = read.center;
        }
        changes.push(ImportChange {
            id,
            change: "moved".into(),
            detail: "its shape differs from the sketch".into(),
        });
        ops.push(PatchOp::SetGeometry { primitive: updated });
    }
    // Deletions: arrows and cues first, so the points they name can go.
    let mut missing: Vec<&Primitive> = base
        .primitives
        .iter()
        .filter(|p| !seen.contains(&p.id))
        .collect();
    missing.sort_by_key(|p| {
        !matches!(
            p.kind,
            PrimitiveKind::TranslationArrow | PrimitiveKind::RotationCue
        )
    });
    for primitive in missing {
        changes.push(ImportChange {
            id: primitive.id.clone(),
            change: "deleted".into(),
            detail: "its shape is no longer in the SVG".into(),
        });
        ops.push(PatchOp::Delete {
            id: primitive.id.clone(),
            cascade: true,
        });
    }
    // A cascade may already have removed a later deletion's target.
    let mut kept = Vec::new();
    let mut gone: Vec<String> = Vec::new();
    for op in ops {
        if let PatchOp::Delete { id, .. } = &op {
            if gone.contains(id) {
                continue;
            }
            gone.push(id.clone());
            gone.extend(
                base.primitives
                    .iter()
                    .filter(|p| {
                        p.from_point_id.as_deref() == Some(id)
                            || p.to_point_id.as_deref() == Some(id)
                            || p.center_point_id.as_deref() == Some(id)
                    })
                    .map(|p| p.id.clone()),
            );
        }
        kept.push(op);
    }
    if kept.is_empty() {
        return Ok(SvgImport {
            sketch_from: from.into(),
            sketch: base.clone(),
            base,
            patch: None,
            changes,
            warnings,
        });
    }
    let mut patch = SketchPatch::on(&base, format!("svg-import-{}", &sha256_hex(svg)[..12]));
    patch.actor = actor.map(str::to_string);
    patch.ops = kept;
    let applied = apply_patch(&base, &patch).map_err(|rejection| {
        format!(
            "{}: {} ({})",
            rejection.code,
            rejection.message,
            rejection
                .issues
                .iter()
                .map(|i| i.code.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    })?;
    let mut sketch = applied.sketch;
    sketch.provenance.kind = ProvenanceKind::ImportedSvg;
    Ok(SvgImport {
        sketch_from: from.into(),
        base,
        patch: Some(patch),
        sketch,
        changes,
        warnings,
    })
}
