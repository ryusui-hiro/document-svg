//! Conditions read from SVG elements, and the check that the drawing has
//! not changed since.

use super::model::{
    Condition, ConditionKind, Contract, Geometry, Point, Refusal, ScaleStatus, YAxis,
};
use crate::ConvertOptions;
use crate::fabrication::{Contour, SvgOutline, svg_outline};
use crate::sdk::geometry::CoordinateSpace;
use crate::sdk::manifest::{OptionsSummary, rendition_id_for, sha256_hex};
use crate::sdk::selector::{Frame, PointSelector, PolygonSelector, PolylineSelector, Selector};

/// An SDK selector in the drawing's own user space, as JSON.
fn source_selector(selector: Selector) -> serde_json::Value {
    serde_json::to_value(selector).unwrap_or(serde_json::Value::Null)
}

/// Choices for [`bind`].
#[derive(Clone, Debug, Default)]
pub struct BindOptions {
    /// Frame units per SVG user unit. Without it the drawing must declare
    /// its size in mm, cm or in, or the draft must already carry a
    /// specified scale.
    pub scale: Option<f64>,
    /// The drawing's file name, recorded as `source.path`.
    pub file_name: Option<String>,
}

/// The document revision (SHA-256 of the bytes) and the display revision
/// (the SDK rendition id with the default conversion options) of an SVG.
#[must_use]
pub fn display_revision(svg: &[u8]) -> (String, String) {
    let sha256 = sha256_hex(svg);
    let digest = OptionsSummary::from_options(&ConvertOptions::default()).digest();
    let rendition = rendition_id_for(&sha256, &digest);
    (sha256, rendition)
}

/// Fills a draft contract from the drawing: each condition's geometry from
/// the element its `source.element_id` names, in frame units; an SDK
/// selector for the same geometry in the drawing's source space; the frame
/// scale; and the drawing's document and display revisions.
///
/// Region and keep-out elements must be closed shapes, a target a circle or
/// closed shape (its centre), a path any line; each must be one subpath.
///
/// # Errors
///
/// Every refusal: an element that is missing, open where a closed shape is
/// needed, or made of several subpaths; a drawing that declares no size
/// when no scale is given; a malformed SVG.
pub fn bind(draft: &Contract, svg: &[u8], options: &BindOptions) -> Result<Contract, Vec<Refusal>> {
    let outline = svg_outline(svg, None).map_err(|error| {
        vec![Refusal::new(
            "invalid_source",
            None,
            format!("the drawing cannot be read: {error}"),
        )]
    })?;
    let mut contract = draft.clone();
    let unit = contract.frame.unit;
    let (scale, status) = if let Some(scale) = options.scale {
        (scale, ScaleStatus::Specified)
    } else if let (Some(scale), Some(ScaleStatus::Specified)) =
        (draft.frame.scale, draft.frame.scale_status)
    {
        (scale, ScaleStatus::Specified)
    } else if let Some(mm) = outline.declared_millimetres_per_unit {
        (mm / unit.millimetres(), ScaleStatus::Declared)
    } else {
        return Err(vec![Refusal::new(
            "scale_required",
            Some("frame.scale"),
            format!(
                "{}; give the scale in {} per SVG user unit",
                outline.unit_evidence,
                unit.name()
            ),
        )]);
    };
    if !(scale.is_finite() && scale > 0.0) {
        return Err(vec![Refusal::new(
            "invalid_contract",
            Some("frame.scale"),
            "the scale must be a positive number",
        )]);
    }
    contract.frame.scale = Some(scale);
    contract.frame.scale_status = Some(status);
    let mut refusals = Vec::new();
    for condition in &mut contract.conditions {
        match condition_geometry(&outline, condition, scale, contract.frame.y_axis) {
            Ok((geometry, selector)) => {
                condition.geometry = Some(geometry);
                condition.source.selector = Some(selector);
            }
            Err(refusal) => refusals.push(refusal),
        }
    }
    if !refusals.is_empty() {
        return Err(refusals);
    }
    let (sha256, rendition) = display_revision(svg);
    contract.source.sha256 = Some(sha256);
    contract.source.rendition = Some(rendition);
    if let Some(name) = &options.file_name {
        contract.source.path = Some(name.clone());
    }
    Ok(contract)
}

/// Refusals when `svg` is not the drawing the contract was bound to: another
/// document revision (`stale_document`), another display revision
/// (`stale_display`, such as a new converter version), or an element whose
/// geometry now reads differently (`stale_geometry`). A contract that was
/// never bound is `unbound`.
#[must_use]
pub fn check_source(contract: &Contract, svg: &[u8]) -> Vec<Refusal> {
    let Some(recorded) = &contract.source.sha256 else {
        return vec![Refusal::new(
            "unbound",
            Some("source.sha256"),
            "the contract records no drawing revision; bind it to the drawing first",
        )];
    };
    let (sha256, rendition) = display_revision(svg);
    if *recorded != sha256 {
        return vec![Refusal::new(
            "stale_document",
            Some("source.sha256"),
            format!(
                "the drawing is revision {sha256}, the contract was bound to {recorded}; bind it again and review the conditions"
            ),
        )];
    }
    let mut refusals = Vec::new();
    if let Some(recorded) = &contract.source.rendition
        && *recorded != rendition
    {
        refusals.push(Refusal::new(
            "stale_display",
            Some("source.rendition"),
            format!(
                "the drawing displays as {rendition} with this build, the contract was bound to {recorded}; bind it again"
            ),
        ));
    }
    let Some(scale) = contract.frame.scale else {
        refusals.push(Refusal::new(
            "unbound",
            Some("frame.scale"),
            "the frame has no scale; bind the contract to the drawing first",
        ));
        return refusals;
    };
    let outline = match svg_outline(svg, None) {
        Ok(outline) => outline,
        Err(error) => {
            refusals.push(Refusal::new(
                "invalid_source",
                None,
                format!("the drawing cannot be read: {error}"),
            ));
            return refusals;
        }
    };
    for condition in &contract.conditions {
        let now = condition_geometry(&outline, condition, scale, contract.frame.y_axis);
        let same = match (&now, &condition.geometry) {
            (Ok((now, _)), Some(recorded)) => same_geometry(now, recorded, scale),
            _ => false,
        };
        if !same {
            refusals.push(Refusal::new(
                "stale_geometry",
                Some(&condition.id),
                format!(
                    "element {:?} no longer gives the geometry the contract records{}",
                    condition.source.element_id,
                    now.err()
                        .map(|r| format!(": {}", r.message))
                        .unwrap_or_default()
                ),
            ));
        }
    }
    refusals
}

fn same_geometry(a: &Geometry, b: &Geometry, scale: f64) -> bool {
    let (pa, pb) = (a.points(), b.points());
    std::mem::discriminant(a) == std::mem::discriminant(b)
        && pa.len() == pb.len()
        && pa.iter().zip(&pb).all(|(p, q)| {
            let slack = 1e-9 * (1.0 + p[0].abs().max(p[1].abs())) + 1e-12 * scale;
            (p[0] - q[0]).abs() <= slack && (p[1] - q[1]).abs() <= slack
        })
}

fn condition_geometry(
    outline: &SvgOutline,
    condition: &Condition,
    scale: f64,
    y_axis: YAxis,
) -> Result<(Geometry, serde_json::Value), Refusal> {
    let id = condition.source.element_id.as_str();
    let found: Vec<&Contour> = outline
        .outline
        .contours
        .iter()
        .filter(|contour| {
            contour.source.element_id.as_deref() == Some(id)
                || contour.source.groups.iter().any(|group| group == id)
        })
        .collect();
    let refuse = |code: &str, message: String| Refusal::new(code, Some(&condition.id), message);
    let contour = match found.as_slice() {
        [] => {
            return Err(refuse(
                "missing_element",
                format!("the drawing has no drawn path or shape with id {id:?}"),
            ));
        }
        [one] => *one,
        more => {
            return Err(refuse(
                "ambiguous_element",
                format!(
                    "element {id:?} draws {} subpaths; give the one this condition means its own id",
                    more.len()
                ),
            ));
        }
    };
    let to_frame = |[x, y]: Point| -> Point {
        match y_axis {
            YAxis::Down => [x * scale, y * scale],
            YAxis::Up => [x * scale, -(y * scale)],
        }
    };
    let user_points = contour.points.clone();
    let (geometry, selector) = match condition.kind {
        ConditionKind::Region | ConditionKind::KeepOut => {
            if !contour.closed || user_points.len() < 3 {
                return Err(refuse(
                    "open_region",
                    format!(
                        "element {id:?} is not a closed shape, so it does not enclose a {}",
                        condition.kind.name()
                    ),
                ));
            }
            (
                Geometry::Polygon {
                    points: user_points.iter().copied().map(to_frame).collect(),
                },
                source_selector(Selector::Polygon(PolygonSelector {
                    frame: Frame::of(CoordinateSpace::Source),
                    points: user_points,
                })),
            )
        }
        ConditionKind::Path => {
            let mut points = user_points.clone();
            if contour.closed
                && let Some(first) = points.first().copied()
            {
                points.push(first);
            }
            if points.len() < 2 {
                return Err(refuse(
                    "invalid_path",
                    format!("element {id:?} has fewer than two points"),
                ));
            }
            (
                Geometry::Polyline {
                    points: points.iter().copied().map(to_frame).collect(),
                },
                source_selector(Selector::Polyline(PolylineSelector {
                    frame: Frame::of(CoordinateSpace::Source),
                    points,
                })),
            )
        }
        ConditionKind::Target => {
            let centre = if let Some(circle) = &contour.circle {
                circle.center
            } else if contour.closed && user_points.len() >= 3 {
                crate::fabrication::geometry::centroid(&user_points)
            } else {
                return Err(refuse(
                    "open_region",
                    format!("element {id:?} is not a circle or closed shape with a centre"),
                ));
            };
            (
                Geometry::Point {
                    point: to_frame(centre),
                },
                source_selector(Selector::Point(PointSelector {
                    frame: Frame::of(CoordinateSpace::Source),
                    x: centre[0],
                    y: centre[1],
                })),
            )
        }
    };
    Ok((geometry, selector))
}
