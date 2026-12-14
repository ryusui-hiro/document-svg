//! AP202 (associative draughting) drawings as pages.
//!
//! A sheet is a `DRAWING_SHEET_REVISION` or `PRESENTATION_AREA` that a
//! `PRESENTATION_SIZE` gives a `PLANAR_BOX`; its representation context gives
//! the paper unit. Views are `MAPPED_ITEM`s on the sheet whose
//! `REPRESENTATION_MAP` maps a `DRAUGHTING_MODEL` or `PRESENTATION_VIEW` (in
//! its own context and length unit) through an `AXIS2_PLACEMENT_2D` or a
//! `CARTESIAN_TRANSFORMATION_OPERATOR_2D` (origin, rotation, uniform scale).
//! Typed subfigure occurrences use the same composition, with a
//! SYMBOL_REPRESENTATION_MAP and a uniformly scaled 2D SYMBOL_TARGET.
//! Lines, polylines, circles, arcs and text are drawn from styled items
//! (`ANNOTATION_CURVE_OCCURRENCE`, `ANNOTATION_TEXT_OCCURRENCE` and other
//! `STYLED_ITEM`s) with their `CURVE_STYLE` and text style; layers come from
//! `PRESENTATION_LAYER_ASSIGNMENT` and `INVISIBILITY`.
//!
//! Every coordinate goes through one matrix per view, composed once: model
//! units to the parent's units, the mapping, the sheet's box placement and
//! the paper unit in millimetres, then the fixed turn from paper (y up) to
//! page points (y down). Anything else is counted by entity type and the
//! sheet is marked partial instead of guessed at.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;

mod callouts;
mod dimensions;
use callouts::CalloutText;

use super::geometry::{self as g, IDENTITY};
use super::part21::{Exchange, Instance, Param};
use super::strings;
use crate::ir::{Matrix, Node, Page, Paint, SourceMeta, SourceSpace, Stroke, TextAnchor, TextRun};

/// Mapped items, composite curves and texts, and unit conversions nested
/// deeper than this are not followed.
pub(crate) const MAX_REFERENCE_DEPTH: usize = 16;
/// Elements drawn from one file.
pub(crate) const MAX_DRAWN_ELEMENTS: usize = 200_000;
/// Points drawn from one file.
pub(crate) const MAX_POINTS: usize = 2_000_000;
/// Mapped items expanded in one file: each placement of a view or subfigure
/// counts, so a representation mapped many times cannot multiply without end.
pub(crate) const MAX_MAPPED_EXPANSIONS: usize = 100_000;
const MAX_REPORTED_TEXTS: usize = 1_000;
const MAX_REPORTED_REFERENCES: usize = 50;
const MM_TO_PT: f64 = 72.0 / 25.4;
/// Paper height of text whose style and extent give none.
const FALLBACK_TEXT_HEIGHT_MM: f64 = 2.5;
const DEFAULT_LINE_WIDTH_MM: f64 = 0.25;

/// What this reader has checked, stated in every sheet report.
pub(crate) const VERIFIED_SCOPE: &str = "checked against hand-written fixtures; local CALS/EC checks cover sheet size and selected placements and vertices, not CAD visual fidelity, SXF conformance or OCF test data: sheet size from PRESENTATION_SIZE/PLANAR_BOX, SI and conversion-based length units, views as MAPPED_ITEM with AXIS2_PLACEMENT_2D or CARTESIAN_TRANSFORMATION_OPERATOR_2D, subfigures with uniform 2D SYMBOL_TARGET, layers, INVISIBILITY, POLYLINE, LINE and CIRCLE trimmed by points or parameters, CIRCLE, COMPOSITE_CURVE, TEXT_LITERAL and COMPOSITE_TEXT with box height, alignment and Part 21 string escapes, dimension and leader callouts with one owner or a unique primary linear/angular/radius dimension and its structured value in the same placement (pre-defined terminators approximated)";

const REPRESENTATIONS: &[&str] = &[
    "DRAWING_SHEET_REVISION",
    "PRESENTATION_AREA",
    "PRESENTATION_VIEW",
    "DRAUGHTING_MODEL",
    "DRAUGHTING_SUBFIGURE_REPRESENTATION",
    "DRAUGHTING_SYMBOL_REPRESENTATION",
    "SYMBOL_REPRESENTATION",
    "PRESENTATION_REPRESENTATION",
    "SHAPE_REPRESENTATION",
    "REPRESENTATION",
];
const SHEETS: &[&str] = &["DRAWING_SHEET_REVISION", "PRESENTATION_AREA"];
const STYLED_ITEMS: &[&str] = &[
    "STYLED_ITEM",
    "OVER_RIDING_STYLED_ITEM",
    "ANNOTATION_OCCURRENCE",
    "ANNOTATION_CURVE_OCCURRENCE",
    "ANNOTATION_SUBFIGURE_OCCURRENCE",
    "ANNOTATION_TEXT_OCCURRENCE",
    "DRAUGHTING_ANNOTATION_OCCURRENCE",
];
/// Styled items this reader recognises but does not draw.
const UNSUPPORTED_STYLED: &[&str] = &[
    "ANNOTATION_SYMBOL_OCCURRENCE",
    "ANNOTATION_FILL_AREA_OCCURRENCE",
    "ANNOTATION_PLACEHOLDER_OCCURRENCE",
    "TERMINATOR_SYMBOL",
    "LEADER_TERMINATOR",
    "DIMENSION_CURVE_TERMINATOR",
    "DIMENSION_CURVE",
    "LEADER_CURVE",
    "PROJECTION_CURVE",
    "DRAUGHTING_ELEMENTS",
];
const CALLOUTS: &[&str] = &[
    "DRAUGHTING_CALLOUT",
    "DIMENSION_CURVE_DIRECTED_CALLOUT",
    "LEADER_DIRECTED_CALLOUT",
    "PROJECTION_DIRECTED_CALLOUT",
    "DATUM_FEATURE_CALLOUT",
    "DATUM_TARGET_CALLOUT",
    "GEOMETRICAL_TOLERANCE_CALLOUT",
    "STRUCTURED_DIMENSION_CALLOUT",
    "ANGULAR_DIMENSION",
    "CURVE_DIMENSION",
    "DIAMETER_DIMENSION",
    "LINEAR_DIMENSION",
    "ORDINATE_DIMENSION",
    "RADIUS_DIMENSION",
];
const TEXT_LITERALS: &[&str] = &[
    "TEXT_LITERAL",
    "TEXT_LITERAL_WITH_EXTENT",
    "TEXT_LITERAL_WITH_DELINEATION",
    "TEXT_LITERAL_WITH_BLANKING_BOX",
    "TEXT_LITERAL_WITH_ASSOCIATED_CURVES",
];
const COMPOSITE_TEXTS: &[&str] = &[
    "COMPOSITE_TEXT",
    "COMPOSITE_TEXT_WITH_EXTENT",
    "COMPOSITE_TEXT_WITH_DELINEATION",
    "COMPOSITE_TEXT_WITH_BLANKING_BOX",
    "COMPOSITE_TEXT_WITH_ASSOCIATED_CURVES",
];
const CURVES: &[&str] = &[
    "POLYLINE",
    "TRIMMED_CURVE",
    "CIRCLE",
    "COMPOSITE_CURVE",
    "LINE",
    "ELLIPSE",
    "B_SPLINE_CURVE",
    "B_SPLINE_CURVE_WITH_KNOTS",
    "BEZIER_CURVE",
    "UNIFORM_CURVE",
    "QUASI_UNIFORM_CURVE",
    "RATIONAL_B_SPLINE_CURVE",
    "OFFSET_CURVE_2D",
    "CURVE_REPLICA",
    "HYPERBOLA",
    "PARABOLA",
    "CLOTHOID",
];
/// Items a representation lists that are not drawn by design.
const NOT_DRAWN: &[&str] = &[
    "AXIS2_PLACEMENT_2D",
    "AXIS2_PLACEMENT_3D",
    "CARTESIAN_POINT",
    "DIRECTION",
    "PLANAR_BOX",
    "PLANAR_EXTENT",
];

#[derive(Clone, Debug, Serialize)]
pub(crate) struct SheetInfo {
    pub(crate) id: String,
    pub(crate) entity: String,
    pub(crate) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) drawing_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sheet_number: Option<String>,
    pub(crate) paper_unit: String,
    pub(crate) paper_unit_mm: f64,
    pub(crate) width_mm: f64,
    pub(crate) height_mm: f64,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ViewReport {
    pub(crate) id: String,
    pub(crate) entity: String,
    pub(crate) name: String,
    pub(crate) mapped_item: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) subfigure_occurrence: Option<String>,
    pub(crate) model_unit: String,
    pub(crate) model_unit_mm: f64,
    /// The mapping's own scale (1 for an `AXIS2_PLACEMENT_2D` target).
    pub(crate) scale: f64,
    /// `1:100` when the paper length of one model unit makes a whole ratio.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) scale_ratio: Option<String>,
    /// Paper millimetres per model millimetre, units and scale together.
    pub(crate) paper_per_model: f64,
    pub(crate) rotation_degrees: f64,
    /// Where the view's mapping origin lands, in paper millimetres.
    pub(crate) origin_mm: [f64; 2],
    pub(crate) mirrored: bool,
    pub(crate) elements: usize,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct LayerReport {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) visible: bool,
    pub(crate) elements: usize,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Counts {
    pub(crate) lines: usize,
    pub(crate) polylines: usize,
    pub(crate) circles: usize,
    pub(crate) arcs: usize,
    pub(crate) composite_curves: usize,
    pub(crate) texts: usize,
    /// Pre-defined terminator symbols of drawn callouts (approximate).
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) terminators: usize,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

impl Counts {
    fn total(&self) -> usize {
        self.lines + self.polylines + self.circles + self.arcs + self.composite_curves + self.texts
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct TextReport {
    pub(crate) id: String,
    pub(crate) text: String,
    pub(crate) x_mm: f64,
    pub(crate) y_mm: f64,
    pub(crate) rotation_degrees: f64,
    pub(crate) height_mm: f64,
    pub(crate) alignment: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) layer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) view: Option<String>,
    /// The dimension or leader callout that owns this text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) callout: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct UnsupportedReport {
    pub(crate) entity: String,
    pub(crate) count: usize,
    pub(crate) sheet: String,
}

/// The facts of one sheet, written into `conversion.json` beside the page.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct SheetReport {
    pub(crate) kind: &'static str,
    pub(crate) schema: &'static str,
    pub(crate) verified_scope: &'static str,
    /// Something on the sheet was not drawn; see `unsupported`,
    /// `unresolved_references` and `limits_reached`.
    pub(crate) partial: bool,
    pub(crate) coordinates: &'static str,
    pub(crate) sheet: SheetInfo,
    pub(crate) views: Vec<ViewReport>,
    pub(crate) layers: Vec<LayerReport>,
    pub(crate) drawn: Counts,
    pub(crate) hidden_elements: usize,
    pub(crate) texts: Vec<TextReport>,
    pub(crate) texts_truncated: bool,
    /// Source links only; not drawn text, dimensions, or measurements.
    #[serde(skip_serializing_if = "CalloutText::is_empty")]
    callout_text_references: CalloutText,
    /// Dimension and leader callouts: drawn (one logical owner) or why not.
    #[serde(skip_serializing_if = "dimensions::Callouts::is_empty")]
    callouts: dimensions::Callouts,
    pub(crate) unsupported: Vec<UnsupportedReport>,
    /// First 50 distinct problems with occurrence and, when known, definition ids.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) subfigure_issues: Vec<String>,
    pub(crate) unresolved_references: Vec<String>,
    pub(crate) unresolved_count: usize,
    pub(crate) limits_reached: Vec<String>,
    /// Approximations that do not leave anything out: substitute fonts,
    /// string encodings, default styles.
    pub(crate) notes: Vec<String>,
}

/// Why something was not drawn.
enum Issue {
    Unsupported(String),
    Unresolved(String),
    Limit(String),
}

type Found<T> = std::result::Result<T, Issue>;

struct Units {
    length_mm: f64,
    length_name: String,
    angle_rad: Option<f64>,
}

struct Layer {
    id: u64,
    name: String,
    visible: bool,
}

/// File-wide lookups built once.
struct Index {
    sizes: HashMap<u64, u64>,
    layer_of: HashMap<u64, usize>,
    layers: Vec<Layer>,
    invisible: HashSet<u64>,
    usage: HashMap<u64, (Option<String>, Option<u64>)>,
    styled: Vec<u64>,
    ownership: dimensions::Ownership,
    sxf_dimension_factors: bool,
}

fn name_in(instance: &Instance, names: &[&'static str]) -> Option<&'static str> {
    names.iter().find(|name| instance.has(name)).copied()
}

fn string_param(param: Option<&Param>) -> String {
    param
        .and_then(Param::string)
        .map(|bytes| strings::decode(bytes).text)
        .unwrap_or_default()
}

fn ref_list(param: Option<&Param>) -> Vec<u64> {
    param
        .and_then(Param::list)
        .map(|items| items.iter().filter_map(Param::reference).collect())
        .unwrap_or_default()
}

fn number_text(value: f64) -> String {
    let rounded = (value * 10_000.0).round() / 10_000.0;
    let rounded = if rounded == 0.0 { 0.0 } else { rounded };
    let mut text = format!("{rounded:.4}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    text
}

fn round(value: f64, places: i32) -> f64 {
    let factor = 10f64.powi(places);
    let rounded = (value * factor).round() / factor;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn si_prefix(param: Option<&Param>) -> Option<f64> {
    let Some(param) = param else {
        return Some(1.0);
    };
    if matches!(param, Param::Unset) {
        return Some(1.0);
    }
    Some(match param.enumeration()? {
        "EXA" => 1e18,
        "PETA" => 1e15,
        "TERA" => 1e12,
        "GIGA" => 1e9,
        "MEGA" => 1e6,
        "KILO" => 1e3,
        "HECTO" => 1e2,
        "DECA" => 1e1,
        "DECI" => 1e-1,
        "CENTI" => 1e-2,
        "MILLI" => 1e-3,
        "MICRO" => 1e-6,
        "NANO" => 1e-9,
        "PICO" => 1e-12,
        "FEMTO" => 1e-15,
        "ATTO" => 1e-18,
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq)]
enum UnitKind {
    Length,
    Angle,
    Other,
}

struct Resolver<'a> {
    ex: &'a Exchange,
}

impl<'a> Resolver<'a> {
    fn get(&self, id: u64) -> Found<&'a Instance> {
        self.ex
            .instances
            .get(&id)
            .ok_or_else(|| Issue::Unresolved(format!("#{id} is referenced but not defined")))
    }

    /// `(entity, name, items, context)` of a representation.
    fn representation(&self, instance: &'a Instance) -> Option<(String, &'a [Param])> {
        if let Some(record) = instance.simple() {
            return (REPRESENTATIONS.contains(&record.name.as_str()) && record.params.len() >= 3)
                .then(|| (record.name.clone(), record.params.as_slice()));
        }
        let record = instance.record("REPRESENTATION")?;
        let entity = REPRESENTATIONS
            .iter()
            .find(|name| instance.has(name))
            .copied()
            .unwrap_or("REPRESENTATION");
        (record.params.len() >= 3).then(|| (entity.to_string(), record.params.as_slice()))
    }

    fn unit(&self, id: u64, depth: usize) -> Found<(UnitKind, f64, String)> {
        if depth > MAX_REFERENCE_DEPTH {
            return Err(Issue::Limit(format!(
                "unit conversions nested deeper than {MAX_REFERENCE_DEPTH}"
            )));
        }
        let instance = self.get(id)?;
        let mut kind = if instance.has("LENGTH_UNIT") {
            UnitKind::Length
        } else if instance.has("PLANE_ANGLE_UNIT") {
            UnitKind::Angle
        } else {
            UnitKind::Other
        };
        if let Some(si) = instance.record("SI_UNIT") {
            // Complex: SI_UNIT(prefix, name); simple: SI_UNIT(dimensions, prefix, name).
            let offset = usize::from(!instance.complex);
            let prefix = si_prefix(si.params.get(offset))
                .ok_or_else(|| Issue::Unsupported(format!("SI prefix in #{id}")))?;
            let name = si
                .params
                .get(offset + 1)
                .and_then(Param::enumeration)
                .unwrap_or("");
            let prefix_name = si
                .params
                .get(offset)
                .and_then(Param::enumeration)
                .map(|p| p.to_ascii_lowercase())
                .unwrap_or_default();
            return match name {
                "METRE" => {
                    kind = UnitKind::Length;
                    Ok((kind, prefix * 1000.0, format!("{prefix_name}metre")))
                }
                "RADIAN" => Ok((UnitKind::Angle, prefix, format!("{prefix_name}radian"))),
                _ => Ok((kind, prefix, name.to_ascii_lowercase())),
            };
        }
        if let Some(conversion) = instance.record("CONVERSION_BASED_UNIT") {
            let offset = usize::from(!instance.complex);
            let name = string_param(conversion.params.get(offset));
            let measure = conversion
                .params
                .get(offset + 1)
                .and_then(Param::reference)
                .ok_or_else(|| Issue::Unresolved(format!("conversion factor of #{id}")))?;
            let (value, unit) = self.measure(measure)?;
            let (unit_kind, factor, _) = self.unit(unit, depth + 1)?;
            let kind = if kind == UnitKind::Other {
                unit_kind
            } else {
                kind
            };
            return Ok((kind, value * factor, name));
        }
        Err(Issue::Unsupported(format!(
            "unit #{id} {}",
            instance.type_name()
        )))
    }

    /// `(value, unit)` of a measure with unit, simple or complex.
    fn measure(&self, id: u64) -> Found<(f64, u64)> {
        let instance = self.get(id)?;
        let params = if let Some(record) = instance.record("MEASURE_WITH_UNIT") {
            &record.params
        } else if let Some(record) = instance
            .simple()
            .filter(|r| r.name.ends_with("MEASURE_WITH_UNIT"))
        {
            &record.params
        } else {
            return Err(Issue::Unsupported(format!(
                "measure #{id} {}",
                instance.type_name()
            )));
        };
        let value = params
            .first()
            .and_then(Param::number)
            .ok_or_else(|| Issue::Unresolved(format!("value of measure #{id}")))?;
        let unit = params
            .get(1)
            .and_then(Param::reference)
            .ok_or_else(|| Issue::Unresolved(format!("unit of measure #{id}")))?;
        Ok((value, unit))
    }

    fn context_units(&self, id: u64) -> Found<Units> {
        let instance = self.get(id)?;
        if let Some(geometric) = instance.record("GEOMETRIC_REPRESENTATION_CONTEXT") {
            let offset = if instance.complex { 0 } else { 2 };
            if let Some(dimension) = geometric.params.get(offset).and_then(Param::number)
                && dimension != 2.0
            {
                return Err(Issue::Unsupported(format!(
                    "{dimension}-dimensional representation context #{id}"
                )));
            }
        }
        let units = if let Some(record) = instance.record("GLOBAL_UNIT_ASSIGNED_CONTEXT") {
            let offset = if instance.complex { 0 } else { 2 };
            ref_list(record.params.get(offset))
        } else {
            Vec::new()
        };
        let mut length = None;
        let mut angle = None;
        for unit in units {
            match self.unit(unit, 0) {
                Ok((UnitKind::Length, factor, name)) => {
                    if length.is_some() {
                        return Err(Issue::Unresolved(format!(
                            "context #{id} assigns multiple length units"
                        )));
                    }
                    length = Some((factor, name));
                }
                Ok((UnitKind::Angle, factor, _)) => angle = Some(factor),
                Ok(_) => {}
                Err(issue) => return Err(issue),
            }
        }
        let (length_mm, length_name) = length
            .ok_or_else(|| Issue::Unresolved(format!("context #{id} assigns no length unit")))?;
        if !(length_mm.is_finite() && length_mm > 0.0) {
            return Err(Issue::Unresolved(format!(
                "context #{id} has a length unit of {length_mm} mm"
            )));
        }
        Ok(Units {
            length_mm,
            length_name,
            angle_rad: angle.filter(|value: &f64| value.is_finite() && *value > 0.0),
        })
    }

    fn point(&self, id: u64) -> Found<(f64, f64)> {
        let instance = self.get(id)?;
        let record = instance
            .simple()
            .filter(|record| record.name == "CARTESIAN_POINT")
            .ok_or_else(|| Issue::Unsupported(format!("point {}", instance.type_name())))?;
        let coordinates = record
            .params
            .get(1)
            .and_then(Param::list)
            .ok_or_else(|| Issue::Unresolved(format!("coordinates of #{id}")))?;
        let values: Vec<f64> = coordinates.iter().filter_map(Param::number).collect();
        match values.as_slice() {
            [x, y] => Ok((*x, *y)),
            [x, y, z] if *z == 0.0 => Ok((*x, *y)),
            [_, _, _] => Err(Issue::Unsupported("3D CARTESIAN_POINT".into())),
            _ => Err(Issue::Unresolved(format!("coordinates of #{id}"))),
        }
    }

    fn direction(&self, id: u64) -> Found<(f64, f64)> {
        let instance = self.get(id)?;
        let record = instance
            .simple()
            .filter(|record| record.name == "DIRECTION")
            .ok_or_else(|| Issue::Unsupported(format!("direction {}", instance.type_name())))?;
        let ratios: Vec<f64> = record
            .params
            .get(1)
            .and_then(Param::list)
            .map(|items| items.iter().filter_map(Param::number).collect())
            .unwrap_or_default();
        let vector = match ratios.as_slice() {
            [x, y] => (*x, *y),
            [x, y, z] if *z == 0.0 => (*x, *y),
            [_, _, _] => return Err(Issue::Unsupported("3D DIRECTION".into())),
            _ => return Err(Issue::Unresolved(format!("ratios of #{id}"))),
        };
        g::normalize(vector).ok_or_else(|| Issue::Unresolved(format!("zero DIRECTION #{id}")))
    }

    /// An `AXIS2_PLACEMENT_2D` as the map from its local frame to the parent.
    fn placement(&self, id: u64) -> Found<Matrix> {
        let instance = self.get(id)?;
        let record = instance
            .simple()
            .filter(|record| record.name == "AXIS2_PLACEMENT_2D")
            .ok_or_else(|| Issue::Unsupported(instance.type_name()))?;
        let (x, y) = self.point(
            record
                .params
                .get(1)
                .and_then(Param::reference)
                .ok_or_else(|| Issue::Unresolved(format!("location of #{id}")))?,
        )?;
        let (dx, dy) = match record.params.get(2) {
            Some(Param::Ref(direction)) => self.direction(*direction)?,
            Some(Param::Unset) | None => (1.0, 0.0),
            _ => {
                return Err(Issue::Unresolved(format!(
                    "direction of AXIS2_PLACEMENT_2D #{id}"
                )));
            }
        };
        Ok([dx, dy, -dy, dx, x, y])
    }

    /// A placement or a `CARTESIAN_TRANSFORMATION_OPERATOR_2D`, with the
    /// operator's own scale.
    fn transformation(&self, id: u64) -> Found<(Matrix, f64)> {
        let instance = self.get(id)?;
        if instance.has("AXIS2_PLACEMENT_2D") {
            return Ok((self.placement(id)?, 1.0));
        }
        if instance.has("CARTESIAN_TRANSFORMATION_OPERATOR_2D_NON_UNIFORM")
            || instance.has("CARTESIAN_TRANSFORMATION_OPERATOR_3D")
        {
            return Err(Issue::Unsupported(instance.type_name()));
        }
        let params: &[Param] =
            if let Some(record) = instance.record("CARTESIAN_TRANSFORMATION_OPERATOR") {
                &record.params
            } else if let Some(record) = instance
                .simple()
                .filter(|record| record.name == "CARTESIAN_TRANSFORMATION_OPERATOR_2D")
            {
                // name(s) and description come first; the last four are
                // axis1, axis2, local_origin and scale.
                record
                    .params
                    .get(record.params.len().saturating_sub(4)..)
                    .unwrap_or(&[])
            } else {
                return Err(Issue::Unsupported(instance.type_name()));
            };
        if params.len() != 4 {
            return Err(Issue::Unresolved(format!("attributes of #{id}")));
        }
        let axis1 = match params[0].reference() {
            Some(direction) => self.direction(direction)?,
            None => (1.0, 0.0),
        };
        let mut axis2 = (-axis1.1, axis1.0);
        if let Some(direction) = params[1].reference() {
            let given = self.direction(direction)?;
            if given.0 * axis2.0 + given.1 * axis2.1 < 0.0 {
                axis2 = (-axis2.0, -axis2.1);
            }
        }
        let origin = self.point(
            params[2]
                .reference()
                .ok_or_else(|| Issue::Unresolved(format!("local origin of #{id}")))?,
        )?;
        let scale = match &params[3] {
            Param::Unset => 1.0,
            other => other
                .number()
                .ok_or_else(|| Issue::Unresolved(format!("scale of #{id}")))?,
        };
        if !(scale.is_finite() && scale > 0.0) {
            return Err(Issue::Unresolved(format!("scale {scale} of #{id}")));
        }
        Ok((
            [
                scale * axis1.0,
                scale * axis1.1,
                scale * axis2.0,
                scale * axis2.1,
                origin.0,
                origin.1,
            ],
            scale,
        ))
    }

    /// A subfigure's target is not a generic transformation operator.
    /// SYMBOL_TARGET requires two positive ratios (ISO 10303-46). Only the
    /// uniform case preserves circles; reflections may come from a parent.
    fn symbol_target(&self, id: u64) -> Found<(Matrix, f64)> {
        let instance = self.get(id)?;
        let record = instance
            .simple()
            .filter(|r| r.name == "SYMBOL_TARGET")
            .ok_or_else(|| {
                Issue::Unsupported(format!("subfigure target {}", instance.type_name()))
            })?;
        let [_, Param::Ref(axis), x, y] = record.params.as_slice() else {
            return Err(Issue::Unresolved(format!(
                "attributes of SYMBOL_TARGET #{id}"
            )));
        };
        let (Some(x), Some(y)) = (x.number(), y.number()) else {
            return Err(Issue::Unresolved(format!("scale of SYMBOL_TARGET #{id}")));
        };
        if !x.is_finite() || x <= 0.0 || x != y {
            return Err(Issue::Unsupported(
                "non-positive or non-uniform SYMBOL_TARGET".into(),
            ));
        }
        Ok((g::compose(self.placement(*axis)?, g::scale(x)), x))
    }

    fn colour(&self, param: Option<&Param>, notes: &mut Vec<String>) -> String {
        let Some(id) = param.and_then(Param::reference) else {
            return "#000000".into();
        };
        let Ok(instance) = self.get(id) else {
            push_unique(notes, format!("colour #{id} is not defined; drawn black"));
            return "#000000".into();
        };
        if let Some(record) = instance.simple() {
            match record.name.as_str() {
                "COLOUR_RGB" => {
                    let channel = |index: usize| {
                        record
                            .params
                            .get(index)
                            .and_then(Param::number)
                            .map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8)
                    };
                    if let (Some(r), Some(g), Some(b)) = (channel(1), channel(2), channel(3)) {
                        return format!("#{r:02X}{g:02X}{b:02X}");
                    }
                }
                "DRAUGHTING_PRE_DEFINED_COLOUR" | "PRE_DEFINED_COLOUR" => {
                    let name = string_param(record.params.first()).to_ascii_lowercase();
                    let hex = match name.as_str() {
                        "black" => Some("#000000"),
                        "red" => Some("#FF0000"),
                        "green" => Some("#00FF00"),
                        "blue" => Some("#0000FF"),
                        "yellow" => Some("#FFFF00"),
                        "magenta" => Some("#FF00FF"),
                        "cyan" => Some("#00FFFF"),
                        "white" => {
                            push_unique(
                                notes,
                                "pre-defined colour 'white' is drawn black on the white sheet"
                                    .into(),
                            );
                            Some("#000000")
                        }
                        _ => None,
                    };
                    if let Some(hex) = hex {
                        return hex.into();
                    }
                    push_unique(
                        notes,
                        format!("pre-defined colour {name:?} is not known; drawn black"),
                    );
                    return "#000000".into();
                }
                _ => {}
            }
        }
        push_unique(
            notes,
            format!("colour {} is not read; drawn black", instance.type_name()),
        );
        "#000000".into()
    }
}

/// Dash pattern in paper millimetres for an SXF pre-defined line type name
/// that AP202 does not name itself: long dash 6, dash 3, dot 0.5, gap 1.
fn sxf_line_type(name: &str) -> Option<Vec<f64>> {
    const LONG: [f64; 2] = [6.0, 1.0];
    const DASH: [f64; 2] = [3.0, 1.0];
    const DOT: [f64; 2] = [0.5, 1.0];
    let parts: &[[f64; 2]] = match name {
        "dashed spaced" => &[[3.0, 3.0]],
        "long dashed dotted" => &[LONG, DOT],
        "long dashed double-dotted" => &[LONG, DOT, DOT],
        "long dashed triplicate-dotted" => &[LONG, DOT, DOT, DOT],
        "dashed dotted" => &[DASH, DOT],
        "double-dashed dotted" => &[DASH, DASH, DOT],
        "dashed double-dotted" => &[DASH, DOT, DOT],
        "double-dashed double-dotted" => &[DASH, DASH, DOT, DOT],
        "dashed triplicate-dotted" => &[DASH, DOT, DOT, DOT],
        "double-dashed triplicate-dotted" => &[DASH, DASH, DOT, DOT, DOT],
        _ => return None,
    };
    Some(parts.iter().flatten().copied().collect())
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if !list.contains(&value) {
        list.push(value);
    }
}

fn build_index(ex: &Exchange, notes: &mut Vec<String>) -> Index {
    let mut index = Index {
        sizes: HashMap::new(),
        layer_of: HashMap::new(),
        layers: Vec::new(),
        invisible: HashSet::new(),
        usage: HashMap::new(),
        styled: Vec::new(),
        ownership: dimensions::ownership(ex),
        sxf_dimension_factors: dimensions::sxf_dimension_factors(ex),
    };
    let mut invisible_lists = Vec::new();
    for &id in &ex.order {
        let instance = &ex.instances[&id];
        if instance.has("STYLED_ITEM")
            || instance
                .simple()
                .is_some_and(|record| STYLED_ITEMS.contains(&record.name.as_str()))
        {
            index.styled.push(id);
        }
        let Some(record) = instance.simple() else {
            continue;
        };
        match record.name.as_str() {
            "PRESENTATION_SIZE" => {
                if let (Some(unit), Some(size)) = (
                    record.params.first().and_then(Param::reference),
                    record.params.get(1).and_then(Param::reference),
                ) {
                    index.sizes.insert(unit, size);
                }
            }
            "PRESENTATION_LAYER_ASSIGNMENT" => {
                let decoded = record
                    .params
                    .first()
                    .and_then(Param::string)
                    .map(strings::decode)
                    .unwrap_or_default();
                for warning in decoded.warnings {
                    push_unique(notes, format!("layer #{id}: {warning}"));
                }
                let layer = index.layers.len();
                index.layers.push(Layer {
                    id,
                    name: decoded.text,
                    visible: true,
                });
                for item in ref_list(record.params.get(2)) {
                    index.layer_of.entry(item).or_insert(layer);
                }
            }
            "INVISIBILITY" => invisible_lists.push(ref_list(record.params.first())),
            "DRAWING_SHEET_REVISION_USAGE" => {
                if let Some(area) = record.params.first().and_then(Param::reference) {
                    let number = record
                        .params
                        .get(2)
                        .and_then(Param::string)
                        .map(|bytes| strings::decode(bytes).text);
                    let revision = record.params.get(1).and_then(Param::reference);
                    index.usage.insert(area, (number, revision));
                }
            }
            "CONTEXT_DEPENDENT_INVISIBILITY" => push_unique(
                notes,
                format!("CONTEXT_DEPENDENT_INVISIBILITY #{id} is not applied; its items are drawn"),
            ),
            _ => {}
        }
    }
    for list in invisible_lists {
        for item in list {
            if let Some(layer) = index.layers.iter_mut().find(|layer| layer.id == item) {
                layer.visible = false;
            } else {
                index.invisible.insert(item);
            }
        }
    }
    index
}

/// Paint style of a curve, in paper millimetres.
struct CurveStyle {
    colour: String,
    width_mm: f64,
    dash_mm: Vec<f64>,
}

struct TextStyle {
    colour: String,
    height: Option<f64>,
}

struct Bucket {
    view: Option<usize>,
    groups: Vec<(Option<usize>, Vec<Node>)>,
}

/// State while one sheet is drawn.
#[derive(Clone, Copy)]
struct Subfigure {
    occurrence: u64,
    definition: Option<u64>,
}

struct Walk<'a> {
    r: Resolver<'a>,
    index: &'a Index,
    sheet_id: u64,
    sheet_unit_mm: f64,
    /// Paper millimetres per unit of a pre-defined symbol size in the
    /// representation being drawn: the sheet unit times every view
    /// mapping's scale, but no subfigure scale. SXF Ver.3.1 AP202 subset
    /// 3-2-23(B): a pre-defined terminator's size is not affected by the
    /// subfigure scale.
    symbol_mm: f64,
    /// Box millimetres (y up) to page points (y down).
    to_page: Matrix,
    buckets: Vec<Bucket>,
    views: Vec<ViewReport>,
    layer_counts: HashMap<usize, usize>,
    drawn: Counts,
    hidden: usize,
    texts: Vec<TextReport>,
    texts_truncated: bool,
    callout_text: CalloutText,
    callouts: dimensions::Callouts,
    callout_warnings: Vec<String>,
    /// Semantic role of the nodes drawn for a callout member.
    role: Option<&'static str>,
    /// The callout whose text is being drawn, and the strings it drew.
    callout_owner: Option<u64>,
    captured: Option<Vec<String>>,
    unsupported: BTreeMap<String, usize>,
    subfigure: Option<Subfigure>,
    subfigure_issues: Vec<String>,
    unresolved: Vec<String>,
    unresolved_count: usize,
    limits: Vec<String>,
    notes: Vec<String>,
    encoding: BTreeMap<String, Vec<u64>>,
    stack: Vec<u64>,
    /// Mapped representations being drawn, outermost first; kept apart from
    /// `stack`, which is the item path callouts report as a placement.
    representations: Vec<u64>,
    budget: &'a mut Budget,
    visited: &'a mut HashSet<u64>,
    next_id: usize,
}

/// Limits shared by every sheet of a file.
pub(crate) struct Budget {
    drawn: usize,
    points: usize,
    expansions: usize,
    callout_members: usize,
    callout_links: usize,
}

/// The literal definition-name forms used by SXF P21 and SFC. The
/// figure id points to external attributes, not necessarily a picture.
/// Read only a bounded ASCII id; never look up a file or scan sheet text.
fn is_atrf_definition(name: &[u8]) -> bool {
    let name = name.strip_prefix(b"$$SXF_G_").unwrap_or(name);
    let Some(id) = name.strip_prefix(b"$$ATRF$$") else {
        return false;
    };
    (1..=20).contains(&id.len())
        && id.iter().all(u8::is_ascii_digit)
        && id.iter().any(|&b| b != b'0')
}

impl<'a> Walk<'a> {
    fn issue(&mut self, issue: Issue) {
        if let Some(sub) = self.subfigure
            && self.subfigure_issues.len() < MAX_REPORTED_REFERENCES
        {
            let definition = sub
                .definition
                .map(|id| format!(" → mapped representation #{id}"))
                .unwrap_or_default();
            let message = match &issue {
                Issue::Unsupported(kind) | Issue::Unresolved(kind) | Issue::Limit(kind) => kind,
            };
            push_unique(
                &mut self.subfigure_issues,
                format!(
                    "ANNOTATION_SUBFIGURE_OCCURRENCE #{}{definition}: {message}",
                    sub.occurrence
                ),
            );
        }
        match issue {
            Issue::Unsupported(entity) => *self.unsupported.entry(entity).or_insert(0) += 1,
            Issue::Unresolved(what) => {
                self.unresolved_count += 1;
                if self.unresolved.len() < MAX_REPORTED_REFERENCES {
                    push_unique(&mut self.unresolved, what);
                }
            }
            Issue::Limit(what) => push_unique(&mut self.limits, what),
        }
    }

    fn decode(&mut self, id: u64, param: Option<&Param>) -> String {
        let Some(bytes) = param.and_then(Param::string) else {
            return String::new();
        };
        let decoded = strings::decode(bytes);
        for warning in decoded.warnings {
            let ids = self.encoding.entry(warning).or_default();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        decoded.text
    }

    fn layer_for(&self, ids: &[u64], inherited: Option<usize>) -> Option<usize> {
        ids.iter()
            .find_map(|id| self.index.layer_of.get(id).copied())
            .or(inherited)
    }

    fn hidden_by(&self, ids: &[u64], layer: Option<usize>) -> bool {
        ids.iter().any(|id| self.index.invisible.contains(id))
            || layer.is_some_and(|layer| !self.index.layers[layer].visible)
    }

    fn push(&mut self, bucket: usize, layer: Option<usize>, node: Node) {
        let groups = &mut self.buckets[bucket].groups;
        if let Some((_, nodes)) = groups.iter_mut().find(|(key, _)| *key == layer) {
            nodes.push(node);
        } else {
            groups.push((layer, vec![node]));
        }
        if let Some(layer) = layer {
            *self.layer_counts.entry(layer).or_insert(0) += 1;
        }
        if let Some(view) = self.buckets[bucket].view {
            self.views[view].elements += 1;
        }
    }

    fn take_budget(&mut self, points: usize) -> Found<()> {
        if self.budget.drawn >= MAX_DRAWN_ELEMENTS {
            return Err(Issue::Limit(format!(
                "more than {MAX_DRAWN_ELEMENTS} elements; later elements are not drawn"
            )));
        }
        if self.budget.points + points > MAX_POINTS {
            return Err(Issue::Limit(format!(
                "more than {MAX_POINTS} points; later elements are not drawn"
            )));
        }
        self.budget.drawn += 1;
        self.budget.points += points;
        Ok(())
    }

    fn node_id(&mut self) -> String {
        self.next_id += 1;
        format!("sxf-{}-{}", self.sheet_id, self.next_id)
    }

    /// Draws a representation's items. `to_mm` takes its coordinates to box
    /// millimetres.
    #[allow(clippy::too_many_arguments)]
    fn walk(
        &mut self,
        rep: u64,
        to_mm: Matrix,
        units: &Units,
        bucket: usize,
        inherited: Option<usize>,
        depth: usize,
    ) {
        let Ok(instance) = self.r.get(rep) else {
            return;
        };
        let Some((_, params)) = self.r.representation(instance) else {
            return;
        };
        let items = ref_list(params.get(1));
        // A structured and a directed callout can own the same text.
        // This index lives for one placement, never a whole definition.
        let mut placed = HashMap::new();
        let mut dimensions = self.dimension_placement(&items, units, inherited);
        for item in items {
            if self.stack.contains(&item) {
                self.issue(Issue::Unresolved(format!(
                    "reference cycle through #{item}"
                )));
                continue;
            }
            self.stack.push(item);
            let parent = self.subfigure;
            if let Err(issue) = self.item(
                item,
                to_mm,
                units,
                bucket,
                inherited,
                depth,
                &mut placed,
                &mut dimensions,
            ) {
                self.issue(issue);
            }
            self.subfigure = parent;
            self.stack.pop();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn item(
        &mut self,
        id: u64,
        to_mm: Matrix,
        units: &Units,
        bucket: usize,
        inherited: Option<usize>,
        depth: usize,
        placed: &mut HashMap<u64, usize>,
        dimensions: &mut dimensions::Placement,
    ) -> Found<()> {
        let instance = self.r.get(id)?;
        if let Some(name) = name_in(instance, CALLOUTS) {
            self.callout_links(id, instance, inherited, placed);
            return self.callout(
                id, instance, name, to_mm, units, bucket, inherited, depth, dimensions,
            );
        }
        // A complex occurrence also contains ANNOTATION_SYMBOL_OCCURRENCE.
        // Enter only this subtype, never arbitrary annotation symbols.
        if instance.has("ANNOTATION_SUBFIGURE_OCCURRENCE") {
            self.visited.insert(id);
            self.subfigure = Some(Subfigure {
                occurrence: id,
                definition: None,
            });
            let item = if instance.complex {
                instance.record("STYLED_ITEM").and_then(|r| r.params.get(1))
            } else {
                instance.simple().and_then(|r| r.params.get(2))
            };
            let symbol = item
                .and_then(Param::reference)
                .ok_or_else(|| Issue::Unresolved(format!("item of subfigure occurrence #{id}")))?;
            let layer = self.layer_for(&[id, symbol], inherited);
            if self.hidden_by(&[id, symbol], layer) {
                self.hidden += 1;
                return Ok(());
            }
            let annotation = self.r.get(symbol)?;
            if !annotation.has("ANNOTATION_SYMBOL")
                || annotation
                    .records
                    .iter()
                    .any(|r| r.name.starts_with("CAMERA_IMAGE"))
            {
                return Err(Issue::Unsupported(format!(
                    "subfigure item {}",
                    annotation.type_name()
                )));
            }
            return self.mapped(symbol, annotation, to_mm, units, bucket, layer, depth);
        }
        if let Some(name) = name_in(instance, UNSUPPORTED_STYLED) {
            self.visited.insert(id);
            return Err(Issue::Unsupported(name.into()));
        }
        if name_in(instance, &["ANNOTATION_SYMBOL", "CAMERA_IMAGE"]).is_some()
            || instance
                .records
                .iter()
                .any(|record| record.name.starts_with("CAMERA_IMAGE"))
        {
            return Err(Issue::Unsupported(instance.type_name()));
        }
        if instance.has("MAPPED_ITEM") {
            return self.mapped(id, instance, to_mm, units, bucket, inherited, depth);
        }
        let styled =
            if let Some(record) = instance.record("STYLED_ITEM").filter(|_| instance.complex) {
                Some((record.params.first(), record.params.get(1)))
            } else {
                instance
                    .simple()
                    .filter(|record| STYLED_ITEMS.contains(&record.name.as_str()))
                    .map(|record| (record.params.get(1), record.params.get(2)))
            };
        if let Some((styles, geometry)) = styled {
            self.visited.insert(id);
            let geometry = geometry
                .and_then(Param::reference)
                .ok_or_else(|| Issue::Unresolved(format!("item of styled item #{id}")))?;
            let layer = self.layer_for(&[id, geometry], inherited);
            if self.hidden_by(&[id, geometry], layer) {
                self.hidden += 1;
                return Ok(());
            }
            // Sheet-level callouts may be wrapped in a STYLED_ITEM.
            if let Ok(child) = self.r.get(geometry)
                && child.has("DRAUGHTING_CALLOUT")
            {
                self.callout_links(geometry, child, layer, placed);
                let name = name_in(child, CALLOUTS).unwrap_or("DRAUGHTING_CALLOUT");
                return self.callout(
                    geometry, child, name, to_mm, units, bucket, layer, depth, dimensions,
                );
            }
            let style_ids = self.style_ids(styles);
            return self.geometry(geometry, &style_ids, to_mm, units, bucket, layer, depth, id);
        }
        if let Some(record) = instance.simple() {
            let name = record.name.as_str();
            if NOT_DRAWN.contains(&name) {
                return Ok(());
            }
            if CURVES.contains(&name)
                || TEXT_LITERALS.contains(&name)
                || COMPOSITE_TEXTS.contains(&name)
            {
                push_unique(
                    &mut self.notes,
                    "geometry listed without a style is drawn black at 0.25 mm".into(),
                );
                let layer = self.layer_for(&[id], inherited);
                if self.hidden_by(&[id], layer) {
                    self.hidden += 1;
                    return Ok(());
                }
                return self.geometry(id, &[], to_mm, units, bucket, layer, depth, id);
            }
        }
        Err(Issue::Unsupported(instance.type_name()))
    }

    #[allow(clippy::too_many_arguments)]
    fn mapped(
        &mut self,
        id: u64,
        instance: &Instance,
        to_mm: Matrix,
        units: &Units,
        bucket: usize,
        inherited: Option<usize>,
        depth: usize,
    ) -> Found<()> {
        let symbol = instance.has("ANNOTATION_SYMBOL");
        if depth + 1 > MAX_REFERENCE_DEPTH {
            return Err(Issue::Limit(format!(
                "mapped items nested deeper than {MAX_REFERENCE_DEPTH} are not drawn"
            )));
        }
        self.budget.expansions += 1;
        if self.budget.expansions > MAX_MAPPED_EXPANSIONS {
            return Err(Issue::Limit(format!(
                "more than {MAX_MAPPED_EXPANSIONS} mapped item placements; later ones are not drawn"
            )));
        }
        let record = if symbol && !instance.complex {
            instance.record("ANNOTATION_SYMBOL")
        } else {
            instance.record("MAPPED_ITEM")
        }
        .ok_or_else(|| Issue::Unresolved(format!("MAPPED_ITEM of #{id}")))?;
        let offset = usize::from(!instance.complex);
        let name = if instance.complex {
            instance
                .record("REPRESENTATION_ITEM")
                .map(|r| self.decode(id, r.params.first()))
                .unwrap_or_default()
        } else {
            self.decode(id, record.params.first())
        };
        let source = record
            .params
            .get(offset)
            .and_then(Param::reference)
            .ok_or_else(|| Issue::Unresolved(format!("mapping source of #{id}")))?;
        let target = record
            .params
            .get(offset + 1)
            .and_then(Param::reference)
            .ok_or_else(|| Issue::Unresolved(format!("mapping target of #{id}")))?;
        let map = self.r.get(source)?;
        let expected = if symbol {
            "SYMBOL_REPRESENTATION_MAP"
        } else {
            "REPRESENTATION_MAP"
        };
        let map_record = map
            .simple()
            .filter(|record| record.name == expected)
            .ok_or_else(|| Issue::Unsupported(format!("mapping source {}", map.type_name())))?;
        let origin = map_record
            .params
            .first()
            .and_then(Param::reference)
            .ok_or_else(|| Issue::Unresolved(format!("mapping origin of #{source}")))?;
        let child = map_record
            .params
            .get(1)
            .and_then(Param::reference)
            .ok_or_else(|| Issue::Unresolved(format!("mapped representation of #{source}")))?;
        if symbol && let Some(sub) = &mut self.subfigure {
            sub.definition = Some(child);
        }
        // A representation placed inside itself, through any chain of
        // occurrences, is cut off before its items are drawn a second time.
        if self.representations.contains(&child) {
            return Err(Issue::Unresolved(format!(
                "reference cycle: #{child} is placed inside itself"
            )));
        }
        let child_instance = self.r.get(child)?;
        let (entity, child_params) = self
            .r
            .representation(child_instance)
            .ok_or_else(|| Issue::Unsupported(format!("mapped {}", child_instance.type_name())))?;
        if symbol && entity != "DRAUGHTING_SUBFIGURE_REPRESENTATION" {
            return Err(Issue::Unsupported(format!("subfigure definition {entity}")));
        }
        if symbol {
            // An origin alone (or a malformed list silently filtered to
            // one) is not evidence that a drawing body was imported.
            let items = child_params[1].list().unwrap_or_default();
            if items.iter().any(|p| p.reference().is_none())
                || !items.iter().any(|p| p.reference() == Some(origin))
                || !items.iter().any(|p| p.reference() != Some(origin))
            {
                return Err(Issue::Unresolved(format!(
                    "subfigure #{child} needs its mapping origin and referenced items"
                )));
            }
        }
        let context = child_params
            .get(2)
            .and_then(Param::reference)
            .ok_or_else(|| Issue::Unresolved(format!("context of #{child}")))?;
        let child_units = self.r.context_units(context).map_err(|issue| match issue {
            Issue::Unresolved(what) => Issue::Unresolved(if symbol {
                format!("subfigure #{child}: {what}")
            } else {
                format!("view #{child}: {what}")
            }),
            other => other,
        })?;
        let (origin_matrix, (target_matrix, scale)) = if symbol {
            (self.r.placement(origin)?, self.r.symbol_target(target)?)
        } else {
            (
                self.r.transformation(origin)?.0,
                self.r.transformation(target)?,
            )
        };
        let inverse_origin = g::invert(origin_matrix)
            .ok_or_else(|| Issue::Unresolved(format!("mapping origin #{origin} is singular")))?;
        let child_to_parent = g::compose(
            target_matrix,
            g::compose(
                g::scale(child_units.length_mm / units.length_mm),
                inverse_origin,
            ),
        );
        let child_to_mm = g::compose(to_mm, child_to_parent);
        if !child_to_mm.iter().all(|n| n.is_finite()) {
            return Err(Issue::Unsupported("non-finite mapping".into()));
        }
        let paper_per_unit = g::similarity_scale(child_to_mm)
            .ok_or_else(|| Issue::Unsupported("non-uniform or sheared mapping".to_string()))?;
        // A subfigure moves, turns and mirrors pre-defined symbols but does
        // not resize them; a view's scale still applies.
        let symbol_mm = if symbol {
            self.symbol_mm
        } else {
            self.symbol_mm
                * g::similarity_scale(child_to_parent).ok_or_else(|| {
                    Issue::Unsupported("non-uniform or sheared mapping".to_string())
                })?
        };
        let layer = self.layer_for(&[id], inherited);
        if self.hidden_by(&[id], layer) {
            self.hidden += 1;
            return Ok(());
        }
        // Count visible placements only, including those inside a view.
        // Keep drawing the subfigure's own geometry (e.g. the frame).
        if symbol
            && child_params
                .first()
                .and_then(Param::string)
                .is_some_and(is_atrf_definition)
        {
            *self
                .unsupported
                .entry("ATRF_ATTRIBUTE_REFERENCE".into())
                .or_default() += 1;
            push_unique(
                &mut self.notes,
                "placed ATRF attributes: the SAF sidecar is not read; any images referenced by those attributes are not rendered".into(),
            );
        }
        let child_bucket = if depth == 0 {
            let view_name = self.decode(child, child_params.first());
            let origin_mm = g::apply(to_mm, g::apply(target_matrix, (0.0, 0.0)));
            let axis = g::apply_vector(child_to_mm, (1.0, 0.0));
            let paper_per_model = paper_per_unit / child_units.length_mm;
            let ratio = 1.0 / paper_per_model;
            let scale_ratio =
                if (ratio - ratio.round()).abs() < 1e-6 * ratio.max(1.0) && ratio >= 1.0 {
                    Some(format!("1:{}", ratio.round()))
                } else if paper_per_model >= 1.0
                    && (paper_per_model - paper_per_model.round()).abs() < 1e-6 * paper_per_model
                {
                    Some(format!("{}:1", paper_per_model.round()))
                } else {
                    None
                };
            self.views.push(ViewReport {
                id: format!("#{child}"),
                entity,
                name: if name.is_empty() { view_name } else { name },
                mapped_item: format!("#{id}"),
                subfigure_occurrence: self.subfigure.map(|s| format!("#{}", s.occurrence)),
                model_unit: child_units.length_name.clone(),
                model_unit_mm: child_units.length_mm,
                scale: round(scale, 9),
                scale_ratio,
                paper_per_model: round(paper_per_model, 9),
                rotation_degrees: round(axis.1.atan2(axis.0).to_degrees(), 6),
                origin_mm: [round(origin_mm.0, 4), round(origin_mm.1, 4)],
                mirrored: g::determinant(child_to_mm) < 0.0,
                elements: 0,
            });
            self.buckets.push(Bucket {
                view: Some(self.views.len() - 1),
                groups: Vec::new(),
            });
            self.buckets.len() - 1
        } else {
            bucket
        };
        self.representations.push(child);
        let parent_symbol_mm = std::mem::replace(&mut self.symbol_mm, symbol_mm);
        self.walk(
            child,
            child_to_mm,
            &child_units,
            child_bucket,
            layer,
            depth + 1,
        );
        self.symbol_mm = parent_symbol_mm;
        self.representations.pop();
        Ok(())
    }

    fn style_ids(&self, styles: Option<&Param>) -> Vec<u64> {
        let mut found = Vec::new();
        for assignment in ref_list(styles) {
            let Ok(instance) = self.r.get(assignment) else {
                continue;
            };
            if let Some(record) = instance.simple()
                && (record.name == "PRESENTATION_STYLE_ASSIGNMENT"
                    || record.name == "PRESENTATION_STYLE_BY_CONTEXT")
            {
                found.extend(ref_list(record.params.first()));
            } else {
                found.push(assignment);
            }
        }
        found
    }

    fn curve_style(&mut self, styles: &[u64]) -> CurveStyle {
        let mut style = CurveStyle {
            colour: "#000000".into(),
            width_mm: DEFAULT_LINE_WIDTH_MM,
            dash_mm: Vec::new(),
        };
        let Some(record) = styles.iter().find_map(|id| {
            self.r
                .ex
                .instances
                .get(id)
                .and_then(Instance::simple)
                .filter(|record| record.name == "CURVE_STYLE")
        }) else {
            if !styles.is_empty() {
                push_unique(
                    &mut self.notes,
                    "a curve without a CURVE_STYLE is drawn black at 0.25 mm".into(),
                );
            }
            return style;
        };
        style.colour = self.r.colour(record.params.get(3), &mut self.notes);
        match record.params.get(2) {
            Some(Param::Ref(measure)) => {
                match self.r.measure(*measure).and_then(|(value, unit)| {
                    self.r.unit(unit, 0).map(|(_, factor, _)| value * factor)
                }) {
                    Ok(width) if width.is_finite() && width >= 0.0 => style.width_mm = width,
                    _ => push_unique(
                        &mut self.notes,
                        "a curve width is not readable; drawn at 0.25 mm".into(),
                    ),
                }
            }
            Some(param) if param.number().is_some() => {
                let width = param.number().unwrap_or(0.0) * self.sheet_unit_mm;
                if width.is_finite() && width >= 0.0 {
                    style.width_mm = width;
                }
            }
            _ => push_unique(
                &mut self.notes,
                "a curve style without a width is drawn at 0.25 mm".into(),
            ),
        }
        if let Some(font) = record.params.get(1).and_then(Param::reference)
            && let Some(font_instance) = self.r.ex.instances.get(&font)
            && let Some(font_record) = font_instance.simple()
        {
            match font_record.name.as_str() {
                "DRAUGHTING_PRE_DEFINED_CURVE_FONT" | "PRE_DEFINED_CURVE_FONT" => {
                    let name = string_param(font_record.params.first()).to_ascii_lowercase();
                    style.dash_mm = match name.as_str() {
                        "continuous" => Vec::new(),
                        "dashed" => vec![3.0, 1.0],
                        "chain" => vec![6.0, 1.0, 0.5, 1.0],
                        "chain double dash" => vec![6.0, 1.0, 0.5, 1.0, 0.5, 1.0],
                        "dotted" => vec![0.5, 1.0],
                        // The other SXF pre-defined line type names, built
                        // from the same 6 (long dash), 3 (dash), 0.5 (dot)
                        // and 1 mm (gap) pieces.
                        other => match sxf_line_type(other) {
                            Some(pattern) => pattern,
                            None => {
                                push_unique(
                                    &mut self.notes,
                                    format!("curve font {other:?} is not known; drawn continuous"),
                                );
                                Vec::new()
                            }
                        },
                    };
                    if !style.dash_mm.is_empty() {
                        push_unique(
                            &mut self.notes,
                            "pre-defined curve fonts are drawn with fixed dash lengths (dashed 3/1 mm, chain 6/1/0.5/1 mm, dotted 0.5/1 mm), not the producer's".into(),
                        );
                    }
                }
                "CURVE_STYLE_FONT" => {
                    let mut dashes = Vec::new();
                    for pattern in ref_list(font_record.params.get(1)) {
                        if let Some(pattern) = self
                            .r
                            .ex
                            .instances
                            .get(&pattern)
                            .and_then(Instance::simple)
                            .filter(|r| r.name == "CURVE_STYLE_FONT_PATTERN")
                        {
                            for value in pattern.params.iter().filter_map(Param::number) {
                                dashes.push(value * self.sheet_unit_mm);
                            }
                        }
                    }
                    if dashes
                        .iter()
                        .all(|value| value.is_finite() && *value >= 0.0)
                        && dashes.iter().any(|value| *value > 0.0)
                    {
                        style.dash_mm = dashes;
                    }
                }
                other => push_unique(
                    &mut self.notes,
                    format!("curve font {other} is not read; drawn continuous"),
                ),
            }
        }
        style
    }

    fn text_style(&mut self, styles: &[u64]) -> TextStyle {
        let mut style = TextStyle {
            colour: "#000000".into(),
            height: None,
        };
        let Some(record) = styles.iter().find_map(|id| {
            self.r
                .ex
                .instances
                .get(id)
                .and_then(Instance::simple)
                .filter(|record| record.name.starts_with("TEXT_STYLE"))
        }) else {
            return style;
        };
        if let Some(appearance) = record.params.get(1).and_then(Param::reference)
            && let Some(instance) = self.r.ex.instances.get(&appearance)
        {
            match instance.simple() {
                Some(inner) if inner.name == "TEXT_STYLE_FOR_DEFINED_FONT" => {
                    style.colour = self.r.colour(inner.params.first(), &mut self.notes);
                }
                _ => push_unique(
                    &mut self.notes,
                    format!(
                        "character appearance {} (glyph outlines or strokes) is not read; text is drawn black with a substitute font",
                        instance.type_name()
                    ),
                ),
            }
        }
        if record.name == "TEXT_STYLE_WITH_BOX_CHARACTERISTICS"
            && let Some(characteristics) = record.params.get(2).and_then(Param::list)
        {
            for characteristic in characteristics {
                if let Param::Typed(name, value) = characteristic {
                    match name.as_str() {
                        "BOX_HEIGHT" => style.height = value.number().filter(|h| *h > 0.0),
                        "BOX_WIDTH" => {}
                        "BOX_SLANT_ANGLE" | "BOX_ROTATE_ANGLE"
                            if value.number().is_some_and(|angle| angle != 0.0) =>
                        {
                            push_unique(
                                &mut self.notes,
                                format!("{name} is not drawn; characters are upright"),
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
        style
    }

    #[allow(clippy::too_many_arguments)]
    fn geometry(
        &mut self,
        id: u64,
        styles: &[u64],
        to_mm: Matrix,
        units: &Units,
        bucket: usize,
        layer: Option<usize>,
        depth: usize,
        source: u64,
    ) -> Found<()> {
        let instance = self.r.get(id)?;
        let name = instance
            .simple()
            .map(|record| record.name.clone())
            .unwrap_or_else(|| instance.type_name());
        if TEXT_LITERALS.contains(&name.as_str())
            || COMPOSITE_TEXTS.contains(&name.as_str())
            || instance.has("TEXT_LITERAL")
        {
            let style = self.text_style(styles);
            return self.text(id, &style, to_mm, bucket, layer, depth, source);
        }
        let style = self.curve_style(styles);
        let to_page = g::compose(self.to_page, to_mm);
        let mut path = String::new();
        let mut points = 0;
        let kind = self.curve(id, to_page, units, depth, &mut path, &mut points)?;
        self.take_budget(points)?;
        match kind {
            CurveKind::Line => self.drawn.lines += 1,
            CurveKind::Polyline => self.drawn.polylines += 1,
            CurveKind::Circle => self.drawn.circles += 1,
            CurveKind::Arc => self.drawn.arcs += 1,
            CurveKind::Composite => self.drawn.composite_curves += 1,
        }
        let stroke = Stroke {
            paint: Paint::solid(style.colour),
            width: style.width_mm * MM_TO_PT,
            dash_array: style.dash_mm.iter().map(|v| v * MM_TO_PT).collect(),
            ..Stroke::default()
        };
        let node = Node::Path {
            id: self.node_id(),
            d: path,
            fill_rule: String::new(),
            fill: Paint::None,
            stroke,
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta {
                source_id: format!("#{source}"),
                semantic_role: self
                    .role
                    .map_or_else(|| format!("sxf:{}", kind.role()), str::to_string),
                ..SourceMeta::default()
            },
        };
        self.push(bucket, layer, node);
        Ok(())
    }

    /// Appends a curve's path data in page points.
    fn curve(
        &mut self,
        id: u64,
        to_page: Matrix,
        units: &Units,
        depth: usize,
        path: &mut String,
        points: &mut usize,
    ) -> Found<CurveKind> {
        if depth > MAX_REFERENCE_DEPTH {
            return Err(Issue::Limit(format!(
                "curves nested deeper than {MAX_REFERENCE_DEPTH} are not drawn"
            )));
        }
        let instance = self.r.get(id)?;
        let Some(record) = instance.simple() else {
            return Err(Issue::Unsupported(instance.type_name()));
        };
        let point_text = |(x, y): (f64, f64)| format!("{} {}", number_text(x), number_text(y));
        match record.name.as_str() {
            "POLYLINE" => {
                let ids = ref_list(record.params.get(1));
                if ids.len() < 2 {
                    return Err(Issue::Unresolved(format!(
                        "POLYLINE #{id} has fewer than 2 points"
                    )));
                }
                if *points + ids.len() > MAX_POINTS {
                    return Err(Issue::Limit(format!(
                        "more than {MAX_POINTS} points; later elements are not drawn"
                    )));
                }
                for (index, point) in ids.iter().enumerate() {
                    let page = g::apply(to_page, self.r.point(*point)?);
                    path.push_str(if index == 0 { "M" } else { "L" });
                    path.push_str(&point_text(page));
                }
                *points += ids.len();
                Ok(if ids.len() == 2 {
                    CurveKind::Line
                } else {
                    CurveKind::Polyline
                })
            }
            "CIRCLE" => {
                let (frame, radius) = self.circle(record.params.as_slice(), id)?;
                let radius_pt = radius
                    * g::similarity_scale(to_page)
                        .ok_or_else(|| Issue::Unsupported("non-uniform mapping".into()))?;
                let start = g::apply(to_page, g::apply(frame, (radius, 0.0)));
                let opposite = g::apply(to_page, g::apply(frame, (-radius, 0.0)));
                let r = number_text(radius_pt);
                path.push_str(&format!(
                    "M{}A{r} {r} 0 1 0 {}A{r} {r} 0 1 0 {}Z",
                    point_text(start),
                    point_text(opposite),
                    point_text(start)
                ));
                *points += 3;
                Ok(CurveKind::Circle)
            }
            "TRIMMED_CURVE" => {
                self.trimmed(id, record.params.as_slice(), to_page, units, path, points)
            }
            "COMPOSITE_CURVE" => {
                let segments = ref_list(record.params.get(1));
                if segments.is_empty() {
                    return Err(Issue::Unresolved(format!(
                        "COMPOSITE_CURVE #{id} has no segments"
                    )));
                }
                for segment in segments {
                    let segment_instance = self.r.get(segment)?;
                    let parent = segment_instance
                        .simple()
                        .filter(|r| {
                            r.name == "COMPOSITE_CURVE_SEGMENT"
                                || r.name == "REPARAMETRISED_COMPOSITE_CURVE_SEGMENT"
                        })
                        .and_then(|r| r.params.get(2))
                        .and_then(Param::reference)
                        .ok_or_else(|| {
                            Issue::Unsupported(format!(
                                "composite segment {}",
                                segment_instance.type_name()
                            ))
                        })?;
                    self.curve(parent, to_page, units, depth + 1, path, points)?;
                }
                Ok(CurveKind::Composite)
            }
            "LINE" => Err(Issue::Unsupported("LINE (unbounded)".into())),
            other => Err(Issue::Unsupported(other.into())),
        }
    }

    /// A circle's placement frame (model units) and radius.
    fn circle(&self, params: &[Param], id: u64) -> Found<(Matrix, f64)> {
        let placement = params
            .get(1)
            .and_then(Param::reference)
            .ok_or_else(|| Issue::Unresolved(format!("position of #{id}")))?;
        let frame = self.r.placement(placement)?;
        let radius = params
            .get(2)
            .and_then(Param::number)
            .filter(|r| r.is_finite() && *r > 0.0)
            .ok_or_else(|| Issue::Unresolved(format!("radius of #{id}")))?;
        Ok((frame, radius))
    }

    fn trimmed(
        &self,
        id: u64,
        params: &[Param],
        to_page: Matrix,
        units: &Units,
        path: &mut String,
        points: &mut usize,
    ) -> Found<CurveKind> {
        let basis = params
            .get(1)
            .and_then(Param::reference)
            .ok_or_else(|| Issue::Unresolved(format!("basis of #{id}")))?;
        let sense = params.get(4).and_then(Param::enumeration) != Some("F");
        let trims = [params.get(2), params.get(3)].map(|trim| {
            let items = trim.and_then(Param::list).unwrap_or(&[]);
            let point = items.iter().find_map(Param::reference);
            let parameter = items.iter().find_map(|item| match item {
                Param::Typed(name, value) if name == "PARAMETER_VALUE" => value.number(),
                _ => None,
            });
            (point, parameter)
        });
        let basis_instance = self.r.get(basis)?;
        let basis_record = basis_instance
            .simple()
            .ok_or_else(|| Issue::Unsupported(format!("trimmed {}", basis_instance.type_name())))?;
        let point_text = |(x, y): (f64, f64)| format!("{} {}", number_text(x), number_text(y));
        match basis_record.name.as_str() {
            "LINE" => {
                let mut ends = [(0.0, 0.0); 2];
                for (index, (point, parameter)) in trims.iter().enumerate() {
                    ends[index] = if let Some(point) = point {
                        self.r.point(*point)?
                    } else if let Some(t) = parameter {
                        let origin = self.r.point(
                            basis_record
                                .params
                                .get(1)
                                .and_then(Param::reference)
                                .ok_or_else(|| {
                                    Issue::Unresolved(format!("point of LINE #{basis}"))
                                })?,
                        )?;
                        let vector = basis_record
                            .params
                            .get(2)
                            .and_then(Param::reference)
                            .ok_or_else(|| Issue::Unresolved(format!("vector of LINE #{basis}")))?;
                        let vector_record = self
                            .r
                            .get(vector)?
                            .simple()
                            .filter(|r| r.name == "VECTOR")
                            .ok_or_else(|| Issue::Unsupported("LINE direction".into()))?;
                        let direction = self.r.direction(
                            vector_record
                                .params
                                .get(1)
                                .and_then(Param::reference)
                                .ok_or_else(|| {
                                    Issue::Unresolved(format!("orientation of #{vector}"))
                                })?,
                        )?;
                        let magnitude = vector_record
                            .params
                            .get(2)
                            .and_then(Param::number)
                            .ok_or_else(|| Issue::Unresolved(format!("magnitude of #{vector}")))?;
                        (
                            origin.0 + t * magnitude * direction.0,
                            origin.1 + t * magnitude * direction.1,
                        )
                    } else {
                        return Err(Issue::Unresolved(format!("trim of #{id}")));
                    };
                }
                let start = g::apply(to_page, ends[0]);
                let end = g::apply(to_page, ends[1]);
                path.push_str(&format!("M{}L{}", point_text(start), point_text(end)));
                *points += 2;
                Ok(CurveKind::Line)
            }
            "CIRCLE" => {
                let (frame, radius) = self.circle(basis_record.params.as_slice(), basis)?;
                let inverse = g::invert(frame)
                    .ok_or_else(|| Issue::Unresolved(format!("placement of #{basis}")))?;
                let mut angles = [0.0f64; 2];
                for (index, (point, parameter)) in trims.iter().enumerate() {
                    angles[index] = if let Some(point) = point {
                        let local = g::apply(inverse, self.r.point(*point)?);
                        local.1.atan2(local.0)
                    } else if let Some(value) = parameter {
                        let unit = units.angle_rad.ok_or_else(|| {
                            Issue::Unresolved(format!(
                                "plane angle unit for the PARAMETER_VALUE trims of #{id}"
                            ))
                        })?;
                        value * unit
                    } else {
                        return Err(Issue::Unresolved(format!("trim of #{id}")));
                    };
                }
                let tau = std::f64::consts::TAU;
                let span = if sense {
                    (angles[1] - angles[0]).rem_euclid(tau)
                } else {
                    (angles[0] - angles[1]).rem_euclid(tau)
                };
                let radius_pt = radius
                    * g::similarity_scale(to_page)
                        .ok_or_else(|| Issue::Unsupported("non-uniform mapping".into()))?;
                let r = number_text(radius_pt);
                let at = |angle: f64| {
                    g::apply(
                        to_page,
                        g::apply(frame, (radius * angle.cos(), radius * angle.sin())),
                    )
                };
                let start = at(angles[0]);
                if span < 1e-9 {
                    let opposite = at(angles[0] + std::f64::consts::PI);
                    path.push_str(&format!(
                        "M{}A{r} {r} 0 1 0 {}A{r} {r} 0 1 0 {}Z",
                        point_text(start),
                        point_text(opposite),
                        point_text(start)
                    ));
                    *points += 3;
                    return Ok(CurveKind::Circle);
                }
                let end = at(angles[1]);
                // Counter-clockwise in the model is clockwise on a page whose
                // y axis points down, unless the mapping mirrors.
                let sweep = sense ^ (g::determinant(to_page) < 0.0);
                let large = span > std::f64::consts::PI;
                path.push_str(&format!(
                    "M{}A{r} {r} 0 {} {} {}",
                    point_text(start),
                    u8::from(large),
                    u8::from(sweep),
                    point_text(end)
                ));
                *points += 2;
                Ok(CurveKind::Arc)
            }
            other => Err(Issue::Unsupported(format!("TRIMMED_CURVE of {other}"))),
        }
    }

    /// AP202 subset §§2-1-9, 3-2-9: item_id names the font, not
    /// the referenced source. This is metadata only, never a font lookup.
    fn external_text_font(&mut self, id: u64, params: &[Param]) -> Option<String> {
        let (item, source) = match params {
            [Param::Typed(kind, value), source] if kind == "IDENTIFIER" => {
                (Some(value.as_ref()), source.reference())
            }
            // Earlier hand-written input (partial.p21) used the reverse order.
            [Param::Ref(source), name @ Param::Str(_)] => (Some(name), Some(*source)),
            [_, source] => (None, source.reference()),
            _ => (None, None),
        };
        if !source.is_some_and(|source| {
            self.r
                .ex
                .instances
                .get(&source)
                .is_some_and(|s| s.has("EXTERNAL_SOURCE"))
        }) {
            push_unique(
                &mut self.notes,
                "external text font has a missing or invalid EXTERNAL_SOURCE reference".into(),
            );
        }
        let name = self.decode(id, item);
        if name.trim().is_empty() {
            push_unique(
                &mut self.notes,
                "external text font name is unknown; drawn with a substitute font".into(),
            );
            None
        } else {
            Some(format!("external {name}"))
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        id: u64,
        style: &TextStyle,
        to_mm: Matrix,
        bucket: usize,
        layer: Option<usize>,
        depth: usize,
        source: u64,
    ) -> Found<()> {
        if depth > MAX_REFERENCE_DEPTH {
            return Err(Issue::Limit(format!(
                "texts nested deeper than {MAX_REFERENCE_DEPTH} are not drawn"
            )));
        }
        let instance = self.r.get(id)?;
        if let Some(record) = instance
            .simple()
            .filter(|record| COMPOSITE_TEXTS.contains(&record.name.as_str()))
        {
            let parts = ref_list(record.params.get(1));
            if parts.is_empty() {
                return Err(Issue::Unresolved(format!(
                    "COMPOSITE_TEXT #{id} has no text"
                )));
            }
            for part in parts {
                if self.stack.contains(&part) {
                    self.issue(Issue::Unresolved(format!(
                        "reference cycle through #{part}"
                    )));
                    continue;
                }
                self.stack.push(part);
                let part_instance = self.r.get(part);
                let result = match part_instance {
                    Ok(part_instance)
                        if part_instance.has("TEXT_LITERAL")
                            || part_instance.simple().is_some_and(|r| {
                                TEXT_LITERALS.contains(&r.name.as_str())
                                    || COMPOSITE_TEXTS.contains(&r.name.as_str())
                            }) =>
                    {
                        self.text(part, style, to_mm, bucket, layer, depth + 1, source)
                    }
                    Ok(part_instance) => Err(Issue::Unsupported(part_instance.type_name())),
                    Err(issue) => Err(issue),
                };
                self.stack.pop();
                if let Err(issue) = result {
                    self.issue(issue);
                }
            }
            return Ok(());
        }
        // Simple: (name, literal, placement, alignment, path, font, ...);
        // complex: the TEXT_LITERAL partial without the name.
        let (params, offset, entity): (&[Param], usize, String) =
            if let Some(record) = instance.simple() {
                if !TEXT_LITERALS.contains(&record.name.as_str()) {
                    return Err(Issue::Unsupported(record.name.clone()));
                }
                (&record.params, 1, record.name.clone())
            } else {
                let record = instance
                    .record("TEXT_LITERAL")
                    .ok_or_else(|| Issue::Unsupported(instance.type_name()))?;
                (&record.params, 0, instance.type_name())
            };
        let literal = self.decode(id, params.get(offset));
        let placement = params
            .get(offset + 1)
            .and_then(Param::reference)
            .ok_or_else(|| Issue::Unresolved(format!("placement of #{id}")))?;
        let frame = self.r.placement(placement)?;
        let alignment = string_param(params.get(offset + 2)).to_ascii_lowercase();
        let direction = params
            .get(offset + 3)
            .and_then(Param::enumeration)
            .unwrap_or("RIGHT");
        if direction != "RIGHT" {
            self.issue(Issue::Unsupported(format!(
                "text path .{direction}. (drawn left to right)"
            )));
        }
        let font = params
            .get(offset + 4)
            .and_then(Param::reference)
            .and_then(|font| {
                let Ok(instance) = self.r.get(font) else {
                    push_unique(
                        &mut self.notes,
                        "text font reference is not defined; drawn with a substitute font".into(),
                    );
                    return None;
                };
                let record = instance.simple()?;
                match record.name.as_str() {
                    "DRAUGHTING_PRE_DEFINED_TEXT_FONT" | "PRE_DEFINED_TEXT_FONT" => {
                        Some(string_param(record.params.first()))
                    }
                    "EXTERNALLY_DEFINED_TEXT_FONT" => self.external_text_font(font, &record.params),
                    other => Some(other.to_string()),
                }
            });
        if let Some(font) = &font
            && !font.is_empty()
        {
            push_unique(
                &mut self.notes,
                format!("text font {font:?} is drawn with a substitute font"),
            );
        }
        let mut height = style.height;
        if height.is_none() {
            // TEXT_LITERAL_WITH_EXTENT: the extent's height.
            let extent = if instance.complex {
                instance
                    .record("TEXT_LITERAL_WITH_EXTENT")
                    .and_then(|r| r.params.first())
                    .and_then(Param::reference)
            } else if entity == "TEXT_LITERAL_WITH_EXTENT" {
                params.get(6).and_then(Param::reference)
            } else {
                None
            };
            if let Some(extent) = extent
                && let Some(record) = self.r.ex.instances.get(&extent).and_then(Instance::simple)
                && record.name == "PLANAR_EXTENT"
            {
                height = record
                    .params
                    .get(2)
                    .and_then(Param::number)
                    .filter(|h| *h > 0.0);
            }
        }
        let paper_per_unit = g::similarity_scale(to_mm)
            .ok_or_else(|| Issue::Unsupported("non-uniform mapping".into()))?;
        let height_mm = match height {
            Some(height) => height * paper_per_unit,
            None => {
                push_unique(
                    &mut self.notes,
                    format!(
                        "text without a box height or extent is drawn {FALLBACK_TEXT_HEIGHT_MM} mm high"
                    ),
                );
                FALLBACK_TEXT_HEIGHT_MM
            }
        };
        let model_height = height_mm / paper_per_unit;
        let words: Vec<&str> = alignment.split_whitespace().collect();
        let (horizontal, vertical) = match words.as_slice() {
            [vertical, horizontal] => (*horizontal, *vertical),
            [single] => (*single, "baseline"),
            _ => ("left", "baseline"),
        };
        let anchor = match horizontal {
            "left" => TextAnchor::Start,
            "centre" | "center" => TextAnchor::Middle,
            "right" => TextAnchor::End,
            other => {
                push_unique(
                    &mut self.notes,
                    format!("text alignment {other:?} is drawn left-aligned"),
                );
                TextAnchor::Start
            }
        };
        let rise = match vertical {
            "baseline" | "bottom" => 0.0,
            "centre" | "center" | "middle" => -0.5,
            "top" => -1.0,
            other => {
                push_unique(
                    &mut self.notes,
                    format!("text alignment {other:?} is drawn on the baseline"),
                );
                0.0
            }
        };
        // Move from the alignment point to the baseline along the text's up
        // direction, in model units.
        let anchor_model = g::apply(frame, (0.0, rise * model_height));
        let along = g::apply_vector(g::compose(to_mm, frame), (1.0, 0.0));
        let paper = g::apply(to_mm, anchor_model);
        let angle = along.1.atan2(along.0);
        if g::determinant(to_mm) < 0.0 {
            push_unique(
                &mut self.notes,
                "text in a mirrored view is drawn unmirrored, along the mirrored direction".into(),
            );
        }
        self.take_budget(1)?;
        self.drawn.texts += 1;
        let page = g::apply(self.to_page, paper);
        let (sin, cos) = angle.sin_cos();
        let layer_name = layer.map(|l| self.index.layers[l].name.clone());
        let view_name = self.buckets[bucket]
            .view
            .map(|view| self.views[view].id.clone());
        if self.texts.len() < MAX_REPORTED_TEXTS {
            self.texts.push(TextReport {
                id: format!("#{id}"),
                text: literal.clone(),
                x_mm: round(paper.0, 4),
                y_mm: round(paper.1, 4),
                rotation_degrees: round(angle.to_degrees(), 6),
                height_mm: round(height_mm, 6),
                alignment: if alignment.is_empty() {
                    "baseline left".into()
                } else {
                    alignment.clone()
                },
                font: font.filter(|f| !f.is_empty()),
                layer: layer_name,
                view: view_name,
                callout: self.callout_owner.map(|id| format!("#{id}")),
            });
        } else {
            self.texts_truncated = true;
        }
        if let Some(captured) = self.captured.as_mut() {
            captured.push(literal.clone());
        }
        let node = Node::Text {
            id: self.node_id(),
            x: 0.0,
            y: 0.0,
            runs: vec![TextRun {
                text: literal,
                font_size: height_mm * MM_TO_PT,
                fill: Paint::solid(style.colour.clone()),
                ..TextRun::default()
            }],
            anchor,
            transform: [cos, -sin, sin, cos, page.0, page.1],
            opacity: 1.0,
            stroke: Stroke::default(),
            clip_id: None,
            meta: SourceMeta {
                source_id: format!("#{source}"),
                semantic_role: self.role.unwrap_or("sxf:text").into(),
                ..SourceMeta::default()
            },
        };
        self.push(bucket, layer, node);
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum CurveKind {
    Line,
    Polyline,
    Circle,
    Arc,
    Composite,
}

impl CurveKind {
    fn role(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Polyline => "polyline",
            Self::Circle => "circle",
            Self::Arc => "arc",
            Self::Composite => "composite-curve",
        }
    }
}

/// The pages of a drawing, the document warnings, or why it cannot be shown.
pub(crate) struct Drawing {
    pub(crate) pages: Vec<Page>,
    pub(crate) warnings: Vec<String>,
}

/// Draws every sheet. `Err` names the information that could not be
/// resolved, so that nothing is written.
pub(crate) fn draw(ex: &Exchange) -> std::result::Result<Drawing, String> {
    let mut warnings = Vec::new();
    let index = build_index(ex, &mut warnings);
    let r = Resolver { ex };
    let mut budget = Budget {
        drawn: 0,
        points: 0,
        expansions: 0,
        callout_members: 0,
        callout_links: 0,
    };
    let mut visited = HashSet::new();
    let mut pages = Vec::new();
    let mut skipped = Vec::new();
    let mut candidates = 0;
    for &id in &ex.order {
        let instance = &ex.instances[&id];
        let Some(kind) = name_in(instance, SHEETS) else {
            continue;
        };
        let Some((entity, params)) = r.representation(instance) else {
            continue;
        };
        let Some(&size) = index.sizes.get(&id) else {
            if kind == "DRAWING_SHEET_REVISION" {
                candidates += 1;
                skipped.push(format!("sheet #{id} has no PRESENTATION_SIZE"));
            }
            continue;
        };
        candidates += 1;
        match draw_sheet(
            &r,
            &index,
            id,
            entity,
            params,
            size,
            pages.len() + 1,
            &mut budget,
            &mut visited,
        ) {
            Ok(Some(page)) => pages.push(page),
            Ok(None) => skipped.push(format!("sheet #{id} has nothing this reader draws")),
            Err(reason) => skipped.push(format!("sheet #{id}: {reason}")),
        }
    }
    if candidates == 0 {
        return Err(
            "no drawing sheet: no DRAWING_SHEET_REVISION or PRESENTATION_AREA with a PRESENTATION_SIZE"
                .into(),
        );
    }
    if pages.is_empty() {
        return Err(format!("no sheet could be drawn ({})", skipped.join("; ")));
    }
    for reason in skipped {
        warnings.push(format!(
            "SXF {reason}; it is not drawn, so the document is partial"
        ));
    }
    let orphans = index
        .styled
        .iter()
        .filter(|id| !visited.contains(id))
        .count();
    if orphans > 0 {
        warnings.push(format!(
            "{orphans} styled item(s) are not reached from a drawn sheet (inside an unsupported callout or symbol, or not placed on a sheet) and are not drawn"
        ));
    }
    Ok(Drawing { pages, warnings })
}

#[allow(clippy::too_many_arguments)]
fn draw_sheet(
    r: &Resolver<'_>,
    index: &Index,
    id: u64,
    entity: String,
    params: &[Param],
    size: u64,
    number: usize,
    budget: &mut Budget,
    visited: &mut HashSet<u64>,
) -> std::result::Result<Option<Page>, String> {
    let describe = |issue: Issue| match issue {
        Issue::Unsupported(what) => format!("{what} is not supported"),
        Issue::Unresolved(what) | Issue::Limit(what) => what,
    };
    let context = params
        .get(2)
        .and_then(Param::reference)
        .ok_or_else(|| "no representation context".to_string())?;
    let units = r
        .context_units(context)
        .map_err(|issue| format!("paper unit: {}", describe(issue)))?;
    let box_instance = r.get(size).map_err(describe)?;
    let (width, height, placement) = if let Some(record) = box_instance
        .simple()
        .filter(|record| record.name == "PLANAR_BOX")
    {
        (
            record.params.get(1).and_then(Param::number),
            record.params.get(2).and_then(Param::number),
            record.params.get(3).and_then(Param::reference),
        )
    } else if let (Some(extent), Some(planar)) = (
        box_instance.record("PLANAR_EXTENT"),
        box_instance.record("PLANAR_BOX"),
    ) {
        (
            extent.params.first().and_then(Param::number),
            extent.params.get(1).and_then(Param::number),
            planar.params.first().and_then(Param::reference),
        )
    } else {
        return Err(format!(
            "presentation size #{size} is a {}, not a PLANAR_BOX",
            box_instance.type_name()
        ));
    };
    let (Some(width), Some(height)) = (width, height) else {
        return Err(format!("PLANAR_BOX #{size} has no size"));
    };
    let width_mm = width * units.length_mm;
    let height_mm = height * units.length_mm;
    if !(width_mm.is_finite() && height_mm.is_finite() && width_mm > 0.0 && height_mm > 0.0) {
        return Err(format!(
            "sheet size {width_mm} x {height_mm} mm is not drawable"
        ));
    }
    if width_mm.max(height_mm) > 100_000.0 {
        return Err(format!(
            "sheet size {width_mm} x {height_mm} mm is larger than 100 m"
        ));
    }
    let box_frame = match placement {
        Some(placement) => r.placement(placement).map_err(describe)?,
        None => IDENTITY,
    };
    let to_box =
        g::invert(box_frame).ok_or_else(|| "sheet box placement is singular".to_string())?;
    let sheet_to_mm = g::compose(g::scale(units.length_mm), to_box);
    let page_width = width_mm * MM_TO_PT;
    let page_height = height_mm * MM_TO_PT;
    let to_page = [MM_TO_PT, 0.0, 0.0, -MM_TO_PT, 0.0, page_height];

    let revision =
        r.ex.instances
            .get(&id)
            .and_then(Instance::simple)
            .filter(|record| record.name == "DRAWING_SHEET_REVISION")
            .and_then(|record| record.params.get(3))
            .and_then(Param::string)
            .map(|bytes| strings::decode(bytes).text);
    let (sheet_number, drawing_number) = match index.usage.get(&id) {
        Some((number, revision)) => {
            let drawing_number = revision
                .and_then(|revision| r.ex.instances.get(&revision))
                .and_then(Instance::simple)
                .filter(|record| record.name == "DRAWING_REVISION")
                .and_then(|record| record.params.get(1))
                .and_then(Param::reference)
                .and_then(|definition| r.ex.instances.get(&definition))
                .and_then(Instance::simple)
                .filter(|record| record.name == "DRAWING_DEFINITION")
                .map(|record| string_param(record.params.first()));
            (number.clone(), drawing_number)
        }
        None => (None, None),
    };

    let mut walk = Walk {
        r: Resolver { ex: r.ex },
        index,
        sheet_id: id,
        sheet_unit_mm: units.length_mm,
        symbol_mm: g::similarity_scale(sheet_to_mm).unwrap_or(units.length_mm),
        to_page,
        buckets: vec![Bucket {
            view: None,
            groups: Vec::new(),
        }],
        views: Vec::new(),
        layer_counts: HashMap::new(),
        drawn: Counts::default(),
        hidden: 0,
        texts: Vec::new(),
        texts_truncated: false,
        callout_text: CalloutText::default(),
        callouts: dimensions::Callouts::default(),
        callout_warnings: Vec::new(),
        role: None,
        callout_owner: None,
        captured: None,
        unsupported: BTreeMap::new(),
        subfigure: None,
        subfigure_issues: Vec::new(),
        unresolved: Vec::new(),
        unresolved_count: 0,
        limits: Vec::new(),
        notes: Vec::new(),
        encoding: BTreeMap::new(),
        stack: vec![id],
        representations: vec![id],
        budget,
        visited,
        next_id: 0,
    };
    let sheet_name = walk.decode(id, params.first());
    walk.walk(id, sheet_to_mm, &units, 0, None, 0);
    if walk.drawn.total() == 0 {
        return Ok(None);
    }

    let partial =
        !walk.unsupported.is_empty() || walk.unresolved_count > 0 || !walk.limits.is_empty();
    let mut page = Page::new(number, page_width, page_height, "sxf");
    let label = drawing_number
        .clone()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| sheet_name.clone());
    page.title = if partial {
        format!("SXF sheet {label} (partial preview)")
    } else {
        format!("SXF sheet {label}")
    };
    page.description = format!(
        "SXF (P21) / AP202 sheet #{id}, {} x {} mm; {}",
        number_text(width_mm),
        number_text(height_mm),
        if partial {
            "partial preview: some items were not drawn (see conversion.json)"
        } else {
            "every item on the sheet was drawn"
        }
    );
    page.source_space = Some(SourceSpace {
        name: "sxf-paper-space".into(),
        unit: "mm".into(),
        to_page,
        visible_box: Some([0.0, 0.0, width_mm, height_mm]),
        rotation: 0,
    });

    // Groups: the sheet's own items, then one per view, each split by layer.
    let mut nodes = Vec::new();
    let buckets = std::mem::take(&mut walk.buckets);
    for bucket in buckets {
        let prefix = match bucket.view {
            Some(view) => format!("sxf-view-{}", view + 1),
            None => "sxf-sheet".to_string(),
        };
        let mut children = Vec::new();
        for (layer, group) in bucket.groups {
            match layer {
                Some(layer) => {
                    let name = &index.layers[layer].name;
                    children.push(Node::Group {
                        id: format!("{prefix}-layer-{}", layer + 1),
                        nodes: group,
                        transform: IDENTITY,
                        opacity: 1.0,
                        clip_id: None,
                        meta: SourceMeta {
                            source_id: format!("#{}", index.layers[layer].id),
                            semantic_role: format!("cad:layer:{name}"),
                            ..SourceMeta::default()
                        },
                    });
                }
                None => children.extend(group),
            }
        }
        if children.is_empty() {
            continue;
        }
        let meta = match bucket.view {
            Some(view) => {
                let report = &walk.views[view];
                SourceMeta {
                    source_id: report.mapped_item.clone(),
                    semantic_role: "sxf:view".into(),
                    alt_text: format!(
                        "view {} {}, rotated {} degrees, origin {} {} mm",
                        report.name,
                        report
                            .scale_ratio
                            .clone()
                            .unwrap_or_else(|| format!("scale {}", report.paper_per_model)),
                        number_text(report.rotation_degrees),
                        number_text(report.origin_mm[0]),
                        number_text(report.origin_mm[1]),
                    ),
                    ..SourceMeta::default()
                }
            }
            None => SourceMeta {
                source_id: format!("#{id}"),
                semantic_role: "sxf:sheet".into(),
                ..SourceMeta::default()
            },
        };
        nodes.push(Node::Group {
            id: prefix,
            nodes: children,
            transform: IDENTITY,
            opacity: 1.0,
            clip_id: None,
            meta,
        });
    }
    page.nodes = nodes;

    let sheet_label = format!("#{id}");
    let unsupported: Vec<UnsupportedReport> = walk
        .unsupported
        .iter()
        .map(|(entity, count)| UnsupportedReport {
            entity: entity.clone(),
            count: *count,
            sheet: sheet_label.clone(),
        })
        .collect();
    if partial {
        page.warn(format!(
            "SXF sheet {sheet_label} is a partial preview: {} element(s) drawn; items that are not drawn are listed in this page's source_report",
            walk.drawn.total()
        ));
    }
    if !unsupported.is_empty() {
        let summary: Vec<String> = unsupported
            .iter()
            .map(|item| format!("{} x{}", item.entity, item.count))
            .collect();
        page.warn(format!(
            "SXF sheet {sheet_label}: not drawn (unsupported): {}",
            summary.join(", ")
        ));
    }
    if walk.unresolved_count > 0 {
        page.warn(format!(
            "SXF sheet {sheet_label}: {} reference(s) could not be resolved: {}",
            walk.unresolved_count,
            walk.unresolved.join("; ")
        ));
    }
    for limit in &walk.limits {
        page.warn(format!("SXF sheet {sheet_label}: safety limit: {limit}"));
    }
    for warning in &walk.callout_warnings {
        page.warn(format!("SXF sheet {sheet_label}: {warning}"));
    }
    let mut notes = std::mem::take(&mut walk.notes);
    for (warning, ids) in &walk.encoding {
        let shown: Vec<String> = ids.iter().take(5).map(|id| format!("#{id}")).collect();
        notes.push(format!(
            "{warning} in {} string(s) ({}{})",
            ids.len(),
            shown.join(", "),
            if ids.len() > 5 { ", ..." } else { "" }
        ));
    }
    for note in &notes {
        page.warn(format!("SXF sheet {sheet_label}: {note}"));
    }
    let layers = index
        .layers
        .iter()
        .enumerate()
        .filter(|(layer, l)| walk.layer_counts.contains_key(layer) || !l.visible)
        .map(|(layer, l)| LayerReport {
            id: format!("#{}", l.id),
            name: l.name.clone(),
            visible: l.visible,
            elements: walk.layer_counts.get(&layer).copied().unwrap_or(0),
        })
        .collect();
    let report = SheetReport {
        kind: "sxf-sheet",
        schema: "ASSOCIATIVE_DRAUGHTING",
        verified_scope: VERIFIED_SCOPE,
        partial,
        coordinates: "paper millimetres from the sheet's lower-left corner, x right, y up; rotations counter-clockwise",
        sheet: SheetInfo {
            id: sheet_label,
            entity,
            name: sheet_name,
            revision,
            drawing_number,
            sheet_number,
            paper_unit: units.length_name.clone(),
            paper_unit_mm: units.length_mm,
            width_mm: round(width_mm, 6),
            height_mm: round(height_mm, 6),
        },
        views: walk.views.clone(),
        layers,
        drawn: walk.drawn.clone(),
        hidden_elements: walk.hidden,
        texts: std::mem::take(&mut walk.texts),
        texts_truncated: walk.texts_truncated,
        callout_text_references: walk.callout_text,
        callouts: walk.callouts,
        unsupported,
        subfigure_issues: walk.subfigure_issues,
        unresolved_references: walk.unresolved.clone(),
        unresolved_count: walk.unresolved_count,
        limits_reached: walk.limits.clone(),
        notes,
    };
    page.source_report = serde_json::to_value(&report).ok();
    Ok(Some(page))
}
