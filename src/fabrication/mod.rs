//! Closed outlines from an SVG or DXF drawing, turned into a plate of a given
//! thickness with through holes, through a small set of recorded operations.
//!
//! A fabrication document (`fabrication.json`, schema
//! `schemas/fabrication-1.0.schema.json`) keeps apart what each part of the
//! work is:
//!
//! - `source`: which file the outline came from (its SHA-256), the unit it
//!   declares, if any, and its axes.
//! - `frame`: the real unit of the part, how source units become that unit
//!   (`scale_status` says whether the scale was declared by the source,
//!   specified, fitted to a width, estimated or is still required), the axes,
//!   the origin and the tolerance.
//! - `outline`: the extracted contours in source units, each with a
//!   reference to the element or entity it came from. It is never changed
//!   after extraction.
//! - `parameters`: the values a person specified, by name.
//! - `proposal`: what a model or another tool proposed, kept as proposed,
//!   with whether it was applied or rejected and why.
//! - `operations`: the operations actually performed, from a closed set:
//!   `profile`, `extrude`, `hole` and `placement`. Their numbers can name a
//!   parameter, so changing a parameter regenerates the part from the
//!   operations without reading the source again.
//! - `result`: the checks, the model's measurements, the files written with
//!   what each one is (operation history, mesh, 2D cutting profile or
//!   picture only) and the read-back check of each file.
//!
//! Nothing here runs code from a proposal or from a CAD program. A proposal
//! is data: operations outside the closed set, or code such as a CadQuery
//! script, are rejected with a reason. Running such code belongs in an
//! isolated executor outside this crate.
//!
//! Geometry checks refuse open contours, self-intersections, contours that
//! cross or touch, holes outside the material or too close to an edge, and
//! parts thinner than the minimum feature size, rather than writing a solid
//! that cannot be made.

mod evaluate;
mod export;
mod extract;
pub mod geometry;
mod glb;
pub mod readback;
mod triangulate;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};

pub use evaluate::{Evaluation, HoleFeature, Model, Region, evaluate};
pub use export::Mesh;
pub use readback::{Comparison, Readback};

/// The `schema` value of a fabrication document.
pub const SCHEMA: &str = "document-svg/fabrication";
/// The version of the fabrication document this build writes and reads.
pub const SCHEMA_VERSION: &str = "1.0";
/// Largest source file read, in bytes.
pub const MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
/// Largest proposal or plan file read, in bytes.
pub const MAX_DOCUMENT_BYTES: u64 = 64 * 1024 * 1024;
/// Most outline vertices one profile may have after flattening curves.
pub const MAX_PROFILE_VERTICES: usize = 200_000;

/// A length unit of the part.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    Mm,
    Cm,
    M,
    In,
}

impl Unit {
    pub const NAMES: [&'static str; 4] = ["mm", "cm", "m", "in"];

    /// Millimetres in one of this unit.
    #[must_use]
    pub fn millimetres(self) -> f64 {
        match self {
            Self::Mm => 1.0,
            Self::Cm => 10.0,
            Self::M => 1000.0,
            Self::In => 25.4,
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Mm => "mm",
            Self::Cm => "cm",
            Self::M => "m",
            Self::In => "in",
        }
    }

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "mm" => Some(Self::Mm),
            "cm" => Some(Self::Cm),
            "m" => Some(Self::M),
            "in" | "inch" => Some(Self::In),
            _ => None,
        }
    }

    /// The DXF `$INSUNITS` code.
    #[must_use]
    pub fn dxf_code(self) -> u16 {
        match self {
            Self::In => 1,
            Self::Mm => 4,
            Self::Cm => 5,
            Self::M => 6,
        }
    }
}

/// A number in an operation: a value, or the name of a parameter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Num {
    Value(f64),
    Param(ParamRef),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamRef {
    pub param: String,
}

impl Num {
    #[must_use]
    pub fn param(name: &str) -> Self {
        Self::Param(ParamRef {
            param: name.to_string(),
        })
    }

    /// The value, looking parameters up by name.
    pub fn resolve(&self, parameters: &BTreeMap<String, f64>) -> std::result::Result<f64, String> {
        match self {
            Self::Value(value) => Ok(*value),
            Self::Param(reference) => parameters
                .get(&reference.param)
                .copied()
                .ok_or_else(|| format!("parameter {:?} is not set", reference.param)),
        }
    }
}

impl From<f64> for Num {
    fn from(value: f64) -> Self {
        Self::Value(value)
    }
}

/// The kind of file an outline came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceFormat {
    Svg,
    Dxf,
}

/// Where the outline came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceInfo {
    /// The file name as given.
    pub path: String,
    pub format: SourceFormat,
    pub sha256: String,
    pub bytes: u64,
    /// The unit of the source's coordinates: SVG user units or DXF drawing
    /// units.
    pub coordinate_unit: String,
    /// The physical unit the source itself declares, if it declares one.
    pub declared_unit: Option<String>,
    /// Millimetres per source unit, when declared.
    pub declared_millimetres_per_unit: Option<f64>,
    /// What the declaration (or its absence) was, in words.
    pub unit_evidence: String,
    /// Whether +y points down in the source (SVG) or up (DXF).
    pub y_axis: String,
}

/// How source units become the part's unit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "rule", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScaleRule {
    /// Part units per source unit.
    Factor { factor: Num },
    /// Scale uniformly so that the profile is this wide.
    FitWidth { width: Num },
}

/// Where the scale came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScaleStatus {
    /// The source declares a physical unit.
    Declared,
    /// A person gave the scale.
    Specified,
    /// A person gave the width to fit.
    FitWidth,
    /// Assumed from CSS units at 96 px per inch; not a measurement.
    Estimated,
    /// Unknown: a scale or a width must be given before anything is made.
    Required,
}

/// Which point of the profile becomes the part's origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Origin {
    /// The lower left corner of the profile's bounding box.
    BboxMin,
    /// The centre of the profile's bounding box.
    BboxCenter,
    /// The source's own origin.
    Source,
}

impl Origin {
    pub const NAMES: [&'static str; 3] = ["bbox-min", "bbox-center", "source"];

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "bbox-min" => Some(Self::BboxMin),
            "bbox-center" => Some(Self::BboxCenter),
            "source" => Some(Self::Source),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Axes {
    pub x: String,
    pub y: String,
    pub z: String,
}

/// The part's coordinate frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub unit: Unit,
    pub scale: ScaleRule,
    pub scale_status: ScaleStatus,
    /// Why the scale is what it is, in words.
    pub scale_basis: String,
    /// Whether source y is negated (SVG, whose y points down).
    pub flip_y: bool,
    pub axes: Axes,
    pub origin: Origin,
    /// Largest deviation accepted, in `unit`: curve flattening, gap
    /// closing and read-back comparisons.
    pub tolerance: f64,
    /// Thinnest wall, narrowest gap and smallest hole accepted, in `unit`.
    pub min_feature: f64,
}

/// What a contour refers back to in the source.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceRef {
    /// `svg-path`, `svg-element`, `dxf-entity` or `dxf-chain`.
    pub kind: String,
    /// The SVG path or DXF entity number, from 0 in document order.
    pub index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    /// Ids of the SVG groups around it, outermost first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    /// The subpath within an SVG path, from 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subpath: Option<usize>,
    /// The DXF entity type or SVG element name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    /// The DXF entities joined into one contour, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entities: Vec<usize>,
}

/// A circle a contour was drawn as or matches, in source units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CircleFit {
    pub center: [f64; 2],
    pub radius: f64,
}

/// One extracted contour, in source units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contour {
    pub id: String,
    pub source: SourceRef,
    pub closed: bool,
    /// A gap between the last and first point that was closed because it
    /// was within the tolerance, in source units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap_closed: Option<f64>,
    /// Vertices, without repeating the first at the end.
    pub points: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub circle: Option<CircleFit>,
}

/// Something in the source that is not part of the outline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ignored {
    pub source: SourceRef,
    pub reason: String,
    /// True for annotations (DXF text, dimensions) and for geometry the
    /// person chose to leave out; false for drawn geometry docsvg cannot
    /// use, which stops the part from being made.
    pub accepted: bool,
}

/// The outline as extracted. Never changed afterwards.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outline {
    /// Curves were flattened to chords within this distance, in source
    /// units.
    pub flatten_tolerance: f64,
    pub contours: Vec<Contour>,
    #[serde(default)]
    pub ignored: Vec<Ignored>,
}

/// One operation of the closed set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Operation {
    Profile(ProfileOp),
    Extrude(ExtrudeOp),
    Hole(HoleOp),
    Placement(PlacementOp),
}

impl Operation {
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Profile(op) => &op.id,
            Self::Extrude(op) => &op.id,
            Self::Hole(op) => &op.id,
            Self::Placement(op) => &op.id,
        }
    }
}

/// Take contours of the outline as a profile: those nested at even depth
/// are material, those at odd depth are holes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileOp {
    pub id: String,
    pub contours: Vec<String>,
}

/// Extrude a profile along +z.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtrudeOp {
    pub id: String,
    pub profile: String,
    pub distance: Num,
}

/// Cut a round hole through an extrusion, at a point in the part frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoleOp {
    pub id: String,
    pub target: String,
    pub center: [Num; 2],
    pub diameter: Num,
}

/// Turn the finished part about +z through the origin, then move it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementOp {
    pub id: String,
    pub target: String,
    #[serde(default = "zero")]
    pub rotate_deg: Num,
    #[serde(default = "zero3")]
    pub translate: [Num; 3],
}

fn zero() -> Num {
    Num::Value(0.0)
}

fn zero3() -> [Num; 3] {
    [zero(), zero(), zero()]
}

/// What happened to a proposal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProposalStatus {
    /// Kept for comparison; the plan's own operations were used.
    Recorded,
    /// Its parameters and operations replaced the plan's.
    Applied,
    /// Not usable: the reasons say why.
    Rejected,
}

/// What a model or another tool proposed, kept as it was proposed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    /// Who or what proposed it, such as a model name. Free text.
    pub origin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub parameters: BTreeMap<String, f64>,
    /// The operations as proposed, unparsed.
    #[serde(default)]
    pub operations: Vec<Value>,
    pub status: ProposalStatus,
    #[serde(default)]
    pub reasons: Vec<String>,
}

/// A file format the part can be written as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExportFormat {
    /// Binary STL mesh.
    Stl,
    /// ASCII STL mesh.
    StlAscii,
    /// Wavefront OBJ mesh.
    Obj,
    /// The 2D profile as DXF (R12) for laser cutting or CNC routing.
    Dxf,
    /// A top view as SVG, to look at only.
    Svg,
    /// Binary glTF in metres, Y up.
    Glb,
    /// 3MF package in the frame's unit, as slicers for 3D printers read it.
    #[serde(rename = "3mf")]
    ThreeMf,
}

impl ExportFormat {
    pub const NAMES: [&'static str; 7] = ["stl", "stl-ascii", "obj", "dxf", "svg", "glb", "3mf"];

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "stl" => Some(Self::Stl),
            "stl-ascii" => Some(Self::StlAscii),
            "obj" => Some(Self::Obj),
            "dxf" => Some(Self::Dxf),
            "svg" => Some(Self::Svg),
            "glb" => Some(Self::Glb),
            "3mf" => Some(Self::ThreeMf),
            _ => None,
        }
    }

    fn file_name(self) -> &'static str {
        match self {
            Self::Stl => "part.stl",
            Self::StlAscii => "part.ascii.stl",
            Self::Obj => "part.obj",
            Self::Dxf => "profile.dxf",
            Self::Svg => "preview.svg",
            Self::Glb => "part.glb",
            Self::ThreeMf => "part.3mf",
        }
    }

    fn capability(self) -> Capability {
        match self {
            Self::Stl | Self::StlAscii | Self::Obj | Self::Glb | Self::ThreeMf => Capability::Mesh,
            Self::Dxf => Capability::Profile2d,
            Self::Svg => Capability::VisualPreview,
        }
    }
}

/// What a written file is good for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Capability {
    /// The fabrication document: the operations and parameters that make
    /// the part, editable and replayable.
    OperationHistory,
    /// Triangles of the finished solid, in real units: printable, but
    /// without the operations or parameters.
    Mesh,
    /// The 2D cutting profile in real units, for laser cutting or CNC.
    Profile2d,
    /// A picture to look at; not a manufacturing file.
    VisualPreview,
}

/// How bad a finding is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    /// Changed within the tolerance, and said so.
    Repaired,
    Warning,
    /// Stops the part from being made.
    Error,
}

/// One finding of the checks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub code: String,
    pub severity: Severity,
    pub message: String,
    /// The contour or operation it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Where, in the part frame (before placement).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<[f64; 2]>,
}

impl Check {
    pub(crate) fn new(code: &str, severity: Severity, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            severity,
            message: message.into(),
            subject: None,
            at: None,
        }
    }

    pub(crate) fn error(code: &str, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Error, message)
    }

    pub(crate) fn about(mut self, subject: &str) -> Self {
        self.subject = Some(subject.to_string());
        self
    }

    pub(crate) fn at(mut self, point: [f64; 2]) -> Self {
        self.at = Some(point);
        self
    }
}

/// The outcome of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    /// Every file was written and read back within the tolerance.
    Ok,
    /// A check failed: no part was written.
    Refused,
    /// A file was written but did not read back as specified.
    ReadbackFailed,
}

/// A hole of the finished part, as measured on the model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoleSummary {
    /// The contour or hole operation it comes from.
    pub from: String,
    pub center: [f64; 2],
    /// Set when the hole is round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diameter: Option<f64>,
}

/// The finished part, in the part frame before placement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSummary {
    pub unit: Unit,
    /// Part units per source unit.
    pub scale: f64,
    pub min: [f64; 2],
    pub max: [f64; 2],
    pub width: f64,
    pub depth: f64,
    pub thickness: f64,
    /// Area of the profile, holes taken out.
    pub area: f64,
    pub volume: f64,
    /// Separate pieces of material.
    pub bodies: usize,
    pub holes: Vec<HoleSummary>,
    pub rotate_deg: f64,
    pub translate: [f64; 3],
}

/// One file written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputFile {
    /// File name inside the output folder.
    pub path: String,
    /// `fabrication-json`, or an export format.
    pub format: String,
    pub capability: Capability,
    /// Whether changing it changes the part: only the operation history is.
    pub editable: bool,
    /// Whether its coordinates are real lengths (metres in GLB, the frame’s unit otherwise).
    pub dimensional: bool,
    /// The independent read-back check; absent for files not checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readback: Option<Readback>,
}

/// What the written files can and cannot do, at a glance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputCapabilities {
    pub operation_history: bool,
    pub mesh: bool,
    pub profile_2d: bool,
    pub visual_preview: bool,
    /// Always false: no STEP or other boundary-representation solid is
    /// written.
    pub brep: bool,
    pub notes: Vec<String>,
}

/// What the run did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FabricationResult {
    pub status: Status,
    /// The errors that stopped the run, or a failed read-back, in words.
    pub reasons: Vec<String>,
    pub checks: Vec<Check>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelSummary>,
    pub outputs: Vec<OutputFile>,
    pub capabilities: OutputCapabilities,
}

/// A fabrication document: see the module documentation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FabricationDocument {
    pub schema: String,
    pub schema_version: String,
    pub source: SourceInfo,
    pub frame: Frame,
    pub outline: Outline,
    pub parameters: BTreeMap<String, f64>,
    #[serde(default)]
    pub proposal: Option<Proposal>,
    pub operations: Vec<Operation>,
    /// The files to write.
    pub exports: Vec<ExportFormat>,
    #[serde(default)]
    pub result: Option<FabricationResult>,
}

/// A round through hole asked for when a plan is made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoleSpec {
    pub x: f64,
    pub y: f64,
    pub diameter: f64,
}

impl std::str::FromStr for HoleSpec {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Self, Self::Err> {
        let values: Vec<f64> = text
            .split(',')
            .map(|part| part.trim().parse::<f64>())
            .collect::<std::result::Result<_, _>>()
            .map_err(|_| format!("{text:?} is not X,Y,DIAMETER"))?;
        match values[..] {
            [x, y, diameter] if values.iter().all(|v| v.is_finite()) => Ok(Self { x, y, diameter }),
            _ => Err(format!("{text:?} is not X,Y,DIAMETER")),
        }
    }
}

/// How to make a plan from a drawing.
#[derive(Clone, Debug)]
pub struct PlanOptions {
    pub unit: Unit,
    /// Part units per source unit.
    pub scale: Option<f64>,
    /// Width to fit the profile to, in part units.
    pub width: Option<f64>,
    /// Accept an SVG drawn in px, pt or unitless coordinates as CSS
    /// lengths (96 px per inch). The scale is marked estimated.
    pub assume_css_units: bool,
    pub thickness: f64,
    pub holes: Vec<HoleSpec>,
    pub origin: Origin,
    /// In part units; defaults to 0.01 mm.
    pub tolerance: Option<f64>,
    /// In part units; defaults to 0.5 mm.
    pub min_feature: Option<f64>,
    pub rotate_deg: Option<f64>,
    /// Leave out open contours and geometry docsvg cannot use (SVG text and
    /// images, DXF splines and blocks), listing them, instead of refusing.
    pub skip_unusable: bool,
    pub exports: Vec<ExportFormat>,
}

impl Default for PlanOptions {
    fn default() -> Self {
        Self {
            unit: Unit::Mm,
            scale: None,
            width: None,
            assume_css_units: false,
            thickness: 3.0,
            holes: Vec::new(),
            origin: Origin::BboxMin,
            tolerance: None,
            min_feature: None,
            rotate_deg: None,
            skip_unusable: false,
            exports: vec![ExportFormat::Stl, ExportFormat::Dxf, ExportFormat::Svg],
        }
    }
}

/// The outlines of an SVG drawing in its own user units (y down, every
/// transform applied), read the same way [`plan`] reads them, for other
/// modules that need element geometry with a reference back to the element.
#[derive(Clone, Debug)]
pub struct SvgOutline {
    /// The physical unit the root `width`/`height` declare, if any.
    pub declared_unit: Option<String>,
    /// Millimetres per user unit, when the root declares a physical size.
    pub declared_millimetres_per_unit: Option<f64>,
    /// What the declaration (or its absence) was, in words.
    pub unit_evidence: String,
    /// Every path and shape as contours, open ones included, with the id of
    /// the element and the groups around it.
    pub outline: Outline,
}

/// Reads `bytes` as SVG and flattens its paths and shapes to contours
/// within `flatten_tolerance` user units (default: a ten-thousandth of the
/// drawing's extent).
///
/// # Errors
///
/// When the SVG is malformed, has active content or cannot be parsed.
pub fn svg_outline(bytes: &[u8], flatten_tolerance: Option<f64>) -> Result<SvgOutline> {
    let raw = extract::read_svg(bytes)?;
    let extent = raw.extent().max(f64::MIN_POSITIVE);
    let tolerance = flatten_tolerance
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(extent * 1e-4)
        .max(extent * 1e-9);
    let outline = extract::flatten(&raw, tolerance, false);
    Ok(SvgOutline {
        declared_unit: raw.declared_unit,
        declared_millimetres_per_unit: raw.declared_millimetres_per_unit,
        unit_evidence: raw.unit_evidence,
        outline,
    })
}

/// One segment of an SVG path as the fabrication reader sees it, after every
/// transform, in the drawing's user units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CurveSegment {
    Line(geometry::Point),
    Quad(geometry::Point, geometry::Point),
    Cubic(geometry::Point, geometry::Point, geometry::Point),
}

/// One subpath of an SVG path before flattening.
#[derive(Clone, Debug, PartialEq)]
pub struct CurveSubpath {
    pub start: geometry::Point,
    pub segments: Vec<CurveSegment>,
    pub closed: bool,
}

/// One SVG path element (or shape) with its subpaths before flattening.
#[derive(Clone, Debug, PartialEq)]
pub struct CurvePath {
    /// The path's number in document order, from 0.
    pub index: usize,
    pub element_id: Option<String>,
    pub subpaths: Vec<CurveSubpath>,
}

/// The curves of an SVG drawing before flattening, read the same way
/// [`svg_outline`] reads them, with the unit the root declares.
#[derive(Clone, Debug)]
pub struct SvgCurves {
    pub declared_unit: Option<String>,
    pub declared_millimetres_per_unit: Option<f64>,
    pub unit_evidence: String,
    /// The root's map from user units to the canvas in CSS px,
    /// `px = user * scale + offset`: `(sx, sy, tx, ty)`.
    pub root_map: (f64, f64, f64, f64),
    /// The canvas size in CSS px.
    pub canvas: (f64, f64),
    pub paths: Vec<CurvePath>,
}

/// Reads `bytes` as SVG into curves in user units without flattening them.
///
/// # Errors
///
/// When the SVG is malformed, has active content or cannot be parsed.
pub fn svg_curves(bytes: &[u8]) -> Result<SvgCurves> {
    let raw = extract::read_svg(bytes)?;
    let paths = raw
        .paths
        .iter()
        .map(|path| CurvePath {
            index: path.source.index,
            element_id: path.source.element_id.clone(),
            subpaths: path
                .subpaths
                .iter()
                .map(|subpath| CurveSubpath {
                    start: subpath.start,
                    closed: subpath.closed,
                    segments: subpath
                        .segs
                        .iter()
                        .filter_map(|seg| match seg {
                            extract::Seg::Line(p) => Some(CurveSegment::Line(*p)),
                            extract::Seg::Quad(c, p) => Some(CurveSegment::Quad(*c, *p)),
                            extract::Seg::Cubic(a, b, p) => Some(CurveSegment::Cubic(*a, *b, *p)),
                            // SVG paths reach here as lines and Béziers only.
                            extract::Seg::Arc { .. } | extract::Seg::Ellipse { .. } => None,
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect();
    Ok(SvgCurves {
        declared_unit: raw.declared_unit,
        declared_millimetres_per_unit: raw.declared_millimetres_per_unit,
        unit_evidence: raw.unit_evidence,
        root_map: raw.root_map,
        canvas: raw.canvas,
        paths,
    })
}

/// Flattens one subpath to chords within `tolerance` with the same code
/// [`plan`] and [`svg_outline`] use, before any rounding or de-duplication:
/// the start point, then every chord end.
#[must_use]
pub fn flatten_curve(subpath: &CurveSubpath, tolerance: f64) -> Vec<geometry::Point> {
    let raw = extract::RawSubpath {
        start: subpath.start,
        segs: subpath
            .segments
            .iter()
            .map(|segment| match *segment {
                CurveSegment::Line(p) => extract::Seg::Line(p),
                CurveSegment::Quad(c, p) => extract::Seg::Quad(c, p),
                CurveSegment::Cubic(a, b, p) => extract::Seg::Cubic(a, b, p),
            })
            .collect(),
        closed: subpath.closed,
        circle: None,
    };
    let mut points = Vec::new();
    extract::flatten_subpath(&raw, tolerance, &mut points);
    points
}

/// Read the outline of `input` (SVG or DXF) and record the operations that
/// make a plate of it. Geometry problems are not errors here: they are
/// reported by [`evaluate`] and [`execute`], with the source reference.
pub fn plan(input: &Path, options: &PlanOptions) -> Result<FabricationDocument> {
    let unit = options.unit;
    let tolerance = options.tolerance.unwrap_or(0.01 / unit.millimetres());
    let min_feature = options.min_feature.unwrap_or(0.5 / unit.millimetres());
    for (name, value) in [("tolerance", tolerance), ("min_feature", min_feature)] {
        if !value.is_finite() || value < 0.0 || (name == "tolerance" && value == 0.0) {
            return Err(Error::InvalidInput(format!(
                "{name} must be a positive number"
            )));
        }
    }
    if options.scale.is_some() && options.width.is_some() {
        return Err(Error::InvalidInput(
            "give a scale or a width, not both".into(),
        ));
    }
    let metadata = std::fs::metadata(input)?;
    if metadata.len() > MAX_SOURCE_BYTES {
        return Err(Error::LimitExceeded(format!(
            "{} is {} bytes; the most read is {MAX_SOURCE_BYTES}",
            input.display(),
            metadata.len()
        )));
    }
    let bytes = std::fs::read(input)?;
    let format = extract::detect(input, &bytes)?;
    let raw = match format {
        SourceFormat::Svg => extract::read_svg(&bytes)?,
        SourceFormat::Dxf => extract::read_dxf(&bytes)?,
    };

    let mut parameters = BTreeMap::new();
    parameters.insert("thickness".to_string(), options.thickness);
    let declared = raw.declared_millimetres_per_unit;
    let (scale, scale_status, scale_basis) = if let Some(scale) = options.scale {
        parameters.insert("scale".to_string(), scale);
        (
            ScaleRule::Factor {
                factor: Num::param("scale"),
            },
            ScaleStatus::Specified,
            format!(
                "specified: {scale} {} per source unit{}",
                unit.name(),
                declared
                    .map(|mm| format!(
                        " (the source declares {} {} per unit, not used)",
                        mm / unit.millimetres(),
                        unit.name()
                    ))
                    .unwrap_or_default()
            ),
        )
    } else if let Some(width) = options.width {
        parameters.insert("width".to_string(), width);
        (
            ScaleRule::FitWidth {
                width: Num::param("width"),
            },
            ScaleStatus::FitWidth,
            format!(
                "fitted: the profile is scaled uniformly to {width} {} wide",
                unit.name()
            ),
        )
    } else if let Some(mm) = declared {
        (
            ScaleRule::Factor {
                factor: Num::Value(mm / unit.millimetres()),
            },
            ScaleStatus::Declared,
            format!("declared by the source: {}", raw.unit_evidence),
        )
    } else if let (true, Some(mm)) = (options.assume_css_units, raw.css_millimetres_per_unit) {
        (
            ScaleRule::Factor {
                factor: Num::Value(mm / unit.millimetres()),
            },
            ScaleStatus::Estimated,
            format!(
                "estimated: CSS lengths taken at 96 px per inch ({}); the source does not declare a physical size",
                raw.unit_evidence
            ),
        )
    } else {
        (
            ScaleRule::Factor {
                factor: Num::param("scale"),
            },
            ScaleStatus::Required,
            format!("required: {}; give a scale or a width", raw.unit_evidence),
        )
    };

    // Flatten curves finely enough for the tolerance in part units; with
    // no scale yet, to a ten-thousandth of the drawing.
    let extent = raw.extent().max(f64::MIN_POSITIVE);
    let part_per_source = match &scale {
        ScaleRule::FitWidth { .. } => options
            .width
            .map(|width| width / raw.width().max(f64::MIN_POSITIVE)),
        ScaleRule::Factor { factor } => factor.resolve(&parameters).ok(),
    }
    .filter(|s| s.is_finite() && *s > 0.0);
    let flatten_tolerance = match part_per_source {
        Some(s) => (tolerance / s).min(extent / 1000.0),
        None => extent * 1e-4,
    }
    .max(extent * 1e-9);
    let outline = extract::flatten(&raw, flatten_tolerance, options.skip_unusable);

    let flip_y = format == SourceFormat::Svg;
    let mut operations = vec![Operation::Profile(ProfileOp {
        id: "profile".to_string(),
        contours: outline
            .contours
            .iter()
            .filter(|contour| contour.closed || !options.skip_unusable)
            .map(|contour| contour.id.clone())
            .collect(),
    })];
    operations.push(Operation::Extrude(ExtrudeOp {
        id: "extrude".to_string(),
        profile: "profile".to_string(),
        distance: Num::param("thickness"),
    }));
    for (index, hole) in options.holes.iter().enumerate() {
        let name = format!("hole{}", index + 1);
        parameters.insert(format!("{name}.x"), hole.x);
        parameters.insert(format!("{name}.y"), hole.y);
        parameters.insert(format!("{name}.diameter"), hole.diameter);
        operations.push(Operation::Hole(HoleOp {
            id: name.clone(),
            target: "extrude".to_string(),
            center: [
                Num::param(&format!("{name}.x")),
                Num::param(&format!("{name}.y")),
            ],
            diameter: Num::param(&format!("{name}.diameter")),
        }));
    }
    if let Some(rotate) = options.rotate_deg {
        parameters.insert("rotate_deg".to_string(), rotate);
        operations.push(Operation::Placement(PlacementOp {
            id: "placement".to_string(),
            target: "extrude".to_string(),
            rotate_deg: Num::param("rotate_deg"),
            translate: zero3(),
        }));
    }

    use sha2::{Digest, Sha256};
    let sha256 = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(FabricationDocument {
        schema: SCHEMA.to_string(),
        schema_version: SCHEMA_VERSION.to_string(),
        source: SourceInfo {
            path: input
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            format,
            sha256,
            bytes: bytes.len() as u64,
            coordinate_unit: match format {
                SourceFormat::Svg => "svg user unit".to_string(),
                SourceFormat::Dxf => "dxf drawing unit".to_string(),
            },
            declared_unit: raw.declared_unit.clone(),
            declared_millimetres_per_unit: declared,
            unit_evidence: raw.unit_evidence.clone(),
            y_axis: if flip_y { "down" } else { "up" }.to_string(),
        },
        frame: Frame {
            unit,
            scale,
            scale_status,
            scale_basis,
            flip_y,
            axes: Axes {
                x: "+x of the source".to_string(),
                y: if flip_y {
                    "-y of the source: SVG y points down, the part's +y points up".to_string()
                } else {
                    "+y of the source".to_string()
                },
                z: "+z: extrusion, from the profile plane z = 0 up to the thickness".to_string(),
            },
            origin: options.origin,
            tolerance,
            min_feature,
        },
        outline,
        parameters,
        proposal: None,
        operations,
        exports: options.exports.clone(),
        result: None,
    })
}

/// Keys a proposal may have; anything else, such as code, rejects it.
const PROPOSAL_KEYS: [&str; 5] = ["origin", "prompt", "summary", "parameters", "operations"];

/// Record a proposal in the document, and with `apply` use its parameters
/// and operations. A proposal that carries code, or operations outside the
/// closed set, is recorded as rejected; applying it is then an error.
pub fn attach_proposal(
    document: &mut FabricationDocument,
    proposal: &Value,
    apply: bool,
) -> Result<()> {
    let object = proposal
        .as_object()
        .ok_or_else(|| Error::InvalidInput("a proposal is a JSON object".into()))?;
    let mut reasons = Vec::new();
    for key in object.keys() {
        if !PROPOSAL_KEYS.contains(&key.as_str()) {
            reasons.push(format!(
                "key {key:?} is not part of a proposal; docsvg never runs CAD code or scripts: map it to profile, extrude, hole and placement operations, or run it in an isolated executor outside docsvg"
            ));
        }
    }
    let mut parameters = BTreeMap::new();
    if let Some(given) = object.get("parameters") {
        match given.as_object() {
            Some(map) => {
                for (name, value) in map {
                    match value.as_f64().filter(|v| v.is_finite()) {
                        Some(number) => {
                            parameters.insert(name.clone(), number);
                        }
                        None => reasons.push(format!("parameter {name:?} is not a number")),
                    }
                }
            }
            None => reasons.push("parameters is not an object of numbers".to_string()),
        }
    }
    let raw_operations: Vec<Value> = match object.get("operations") {
        None => Vec::new(),
        Some(Value::Array(list)) => list.clone(),
        Some(_) => {
            reasons.push("operations is not a list".to_string());
            Vec::new()
        }
    };
    let mut operations = Vec::new();
    for (index, raw) in raw_operations.iter().enumerate() {
        match serde_json::from_value::<Operation>(raw.clone()) {
            Ok(operation) => operations.push(operation),
            Err(problem) => reasons.push(format!(
                "operation {index} is not one of profile, extrude, hole or placement as specified: {problem}"
            )),
        }
    }
    let text = |key: &str| object.get(key).and_then(Value::as_str).map(str::to_string);
    let status = if !reasons.is_empty() {
        ProposalStatus::Rejected
    } else if apply {
        ProposalStatus::Applied
    } else {
        ProposalStatus::Recorded
    };
    document.proposal = Some(Proposal {
        origin: text("origin").unwrap_or_else(|| "unknown".to_string()),
        prompt: text("prompt"),
        summary: text("summary"),
        parameters: parameters.clone(),
        operations: raw_operations,
        status,
        reasons: reasons.clone(),
    });
    if apply {
        if !reasons.is_empty() {
            return Err(Error::InvalidInput(format!(
                "the proposal cannot be applied: {}",
                reasons.join("; ")
            )));
        }
        document.parameters.extend(parameters);
        if !operations.is_empty() {
            document.operations = operations;
        }
    }
    Ok(())
}

/// Change a parameter. The part is made again from the operations by the
/// next [`execute`]; the source is not read.
pub fn set_parameter(document: &mut FabricationDocument, name: &str, value: f64) -> Result<()> {
    if !value.is_finite() {
        return Err(Error::InvalidInput(format!(
            "{name} must be a finite number"
        )));
    }
    document.parameters.insert(name.to_string(), value);
    if name == "scale" && document.frame.scale_status == ScaleStatus::Required {
        document.frame.scale_status = ScaleStatus::Specified;
        document.frame.scale_basis = format!(
            "specified: {value} {} per source unit",
            document.frame.unit.name()
        );
    }
    document.result = None;
    Ok(())
}

/// Read a fabrication document written by [`execute`].
pub fn load(path: &Path) -> Result<FabricationDocument> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() > MAX_DOCUMENT_BYTES {
        return Err(Error::LimitExceeded(format!(
            "{} is larger than {MAX_DOCUMENT_BYTES} bytes",
            path.display()
        )));
    }
    let text = std::fs::read_to_string(path)?;
    let value: Value = serde_json::from_str(&text)?;
    if value["schema"] != SCHEMA {
        return Err(Error::InvalidInput(format!(
            "{} is not a fabrication document (schema {SCHEMA})",
            path.display()
        )));
    }
    let version = value["schema_version"].as_str().unwrap_or("");
    if version.split('.').next() != SCHEMA_VERSION.split('.').next() {
        return Err(Error::Unsupported(format!(
            "fabrication document version {version:?}; this build reads {SCHEMA_VERSION}"
        )));
    }
    let mut document: FabricationDocument = serde_json::from_value(value)?;
    document.result = None;
    Ok(document)
}

/// Make the part: evaluate the operations, run the checks, and if nothing
/// stops it write the requested files, read each one back on its own and
/// compare it with the specified dimensions. `fabrication.json` is always
/// written, with the result, so a refusal is on record with its reasons.
pub fn execute(document: &FabricationDocument, output: &Path) -> Result<FabricationDocument> {
    std::fs::create_dir_all(output)?;
    let mut document = document.clone();
    let evaluation = evaluate(&document);
    let mut checks = evaluation.checks;
    let mut outputs = vec![OutputFile {
        path: "fabrication.json".to_string(),
        format: "fabrication-json".to_string(),
        capability: Capability::OperationHistory,
        editable: true,
        dimensional: true,
        readback: None,
    }];
    let refused = checks.iter().any(|check| check.severity == Severity::Error);
    let mut reasons: Vec<String> = checks
        .iter()
        .filter(|check| check.severity == Severity::Error)
        .map(|check| match &check.subject {
            Some(subject) => format!("{} ({subject}): {}", check.code, check.message),
            None => format!("{}: {}", check.code, check.message),
        })
        .collect();
    let mut status = if refused { Status::Refused } else { Status::Ok };
    let mut summary = None;
    if let (false, Some(model)) = (refused, evaluation.model.as_ref()) {
        summary = Some(model.summary());
        let mesh = Mesh::build(model);
        let expected = readback::Expected::from_document(&document, model);
        for format in unique(&document.exports) {
            let name = format.file_name();
            let path = output.join(name);
            match format {
                ExportFormat::Stl => std::fs::write(&path, mesh.to_binary_stl())?,
                ExportFormat::StlAscii => std::fs::write(&path, mesh.to_ascii_stl())?,
                ExportFormat::Glb => std::fs::write(&path, glb::encode(&mesh, &document)?)?,
                ExportFormat::Obj => std::fs::write(&path, mesh.to_obj())?,
                ExportFormat::ThreeMf => {
                    std::fs::write(&path, mesh.to_3mf(document.frame.unit)?)?;
                }
                ExportFormat::Dxf => {
                    std::fs::write(&path, export::profile_dxf(model))?;
                    checks.push(
                        Check::new(
                            "dxf-r12-units",
                            Severity::Warning,
                            format!(
                                "DXF R12 tools may ignore or drop unit headers. Import as {} (fabrication.json frame.unit) and verify dimensions.",
                                document.frame.unit.name()
                            ),
                        )
                        .about(name),
                    );
                }
                ExportFormat::Svg => std::fs::write(&path, export::preview_svg(model))?,
            }
            let readback = match format {
                ExportFormat::Stl
                | ExportFormat::StlAscii
                | ExportFormat::Obj
                | ExportFormat::Glb
                | ExportFormat::ThreeMf => Some(readback::check_mesh_file(&path, &expected)),
                ExportFormat::Dxf => Some(readback::check_dxf_file(&path, &expected)),
                ExportFormat::Svg => None,
            };
            if let Some(readback) = &readback
                && !readback.passed
            {
                status = Status::ReadbackFailed;
                for problem in &readback.problems {
                    reasons.push(format!("readback of {name}: {problem}"));
                }
                checks.push(
                    Check::error(
                        "readback-mismatch",
                        format!("{name} does not read back as specified"),
                    )
                    .about(name),
                );
            }
            outputs.push(OutputFile {
                path: name.to_string(),
                format: ExportFormat::NAMES[format as usize].to_string(),
                capability: format.capability(),
                editable: false,
                dimensional: format != ExportFormat::Svg,
                readback,
            });
        }
    }
    let has = |capability: Capability| outputs.iter().any(|out| out.capability == capability);
    let mut capabilities = OutputCapabilities {
        operation_history: true,
        mesh: has(Capability::Mesh),
        profile_2d: has(Capability::Profile2d),
        visual_preview: has(Capability::VisualPreview),
        brep: false,
        notes: vec![
            "fabrication.json is the operation history: edit its parameters or operations and run it again to regenerate the part.".to_string(),
            "Meshes (STL, OBJ) are triangles in real units without the operations; they are not parametric.".to_string(),
            "profile.dxf is the 2D cutting outline in real units, before placement.".to_string(),
            "preview.svg is a picture to look at only; do not cut or print from it.".to_string(),
            "No STEP or other B-rep solid is written.".to_string(),
        ],
    };
    if document.exports.contains(&ExportFormat::Glb) {
        capabilities.notes.push(glb::GltfFrame::NOTE.into());
    }
    if document.exports.contains(&ExportFormat::ThreeMf) {
        capabilities.notes.push(
            "part.3mf is the same mesh as a 3MF package that declares frame.unit on its model, so 3D printer slicers scale it without guessing.".into(),
        );
    }
    document.result = Some(FabricationResult {
        status,
        reasons,
        checks,
        model: summary,
        outputs,
        capabilities,
    });
    let text = serde_json::to_string_pretty(&document)?;
    std::fs::write(output.join("fabrication.json"), text + "\n")?;
    Ok(document)
}

fn unique(formats: &[ExportFormat]) -> Vec<ExportFormat> {
    let mut out = Vec::new();
    for format in formats {
        if !out.contains(format) {
            out.push(*format);
        }
    }
    out
}

/// A drawing read the way fabrication reads it, for other parts of the
/// crate that need its outlines with their source references and its
/// declared unit (`docsvg spatial`). The curves are flattened later, at a
/// tolerance the caller picks once it knows the scale.
pub(crate) struct Drawing {
    pub format: SourceFormat,
    pub sha256: String,
    pub bytes: u64,
    /// The physical unit the source declares, if any.
    pub declared_unit: Option<String>,
    /// Millimetres per source unit, when declared. SVG px, pt and unitless
    /// lengths never declare one.
    pub declared_millimetres_per_unit: Option<f64>,
    pub unit_evidence: String,
    /// `[min_x, min_y, max_x, max_y]` of the drawn geometry, in source
    /// units, when there is any.
    pub bounds: Option<[f64; 4]>,
    raw: extract::RawOutline,
}

impl Drawing {
    /// Read an SVG or DXF drawing of at most [`MAX_SOURCE_BYTES`].
    pub(crate) fn read(input: &Path) -> Result<Self> {
        let metadata = std::fs::metadata(input)?;
        if metadata.len() > MAX_SOURCE_BYTES {
            return Err(Error::LimitExceeded(format!(
                "{} is {} bytes; the most read is {MAX_SOURCE_BYTES}",
                input.display(),
                metadata.len()
            )));
        }
        let bytes = std::fs::read(input)?;
        let format = extract::detect(input, &bytes)?;
        let raw = match format {
            SourceFormat::Svg => extract::read_svg(&bytes)?,
            SourceFormat::Dxf => extract::read_dxf(&bytes)?,
        };
        use sha2::{Digest, Sha256};
        let sha256 = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok(Self {
            format,
            sha256,
            bytes: bytes.len() as u64,
            declared_unit: raw.declared_unit.clone(),
            declared_millimetres_per_unit: raw.declared_millimetres_per_unit,
            unit_evidence: raw.unit_evidence.clone(),
            bounds: raw.bounds.is_valid().then(|| {
                [
                    raw.bounds.min[0],
                    raw.bounds.min[1],
                    raw.bounds.max[0],
                    raw.bounds.max[1],
                ]
            }),
            raw,
        })
    }

    /// The largest side of the drawing's bounds, in source units.
    pub(crate) fn extent(&self) -> f64 {
        self.raw.extent()
    }

    /// The outline with curves flattened to `tolerance` source units. Gaps
    /// up to the tolerance are closed and DXF pieces are joined end to end,
    /// but only within one layer.
    pub(crate) fn outline(&self, tolerance: f64) -> Outline {
        extract::flatten_with(&self.raw, tolerance, false, true)
    }
}

/// One SVG page as a solid plate for `docsvg reverse`, made the way
/// `docsvg fabricate` makes its mesh: y turned up, holes kept open, each
/// region triangulated with its holes, closed and wound outward.
///
/// The page is measured in millimetres: by the size its root declares, or
/// else with CSS lengths at 96 px per inch. Text, images and open lines
/// are left out and counted in the warnings.
///
/// # Errors
///
/// When the SVG cannot be read, has no closed outline, or its outlines
/// cannot make a part (they cross, or a feature is thinner than 0.5 mm).
pub fn svg_extrusion(bytes: &[u8], thickness_mm: f64) -> Result<(Mesh, Vec<String>)> {
    if !thickness_mm.is_finite() || thickness_mm <= 0.0 {
        return Err(Error::InvalidInput(
            "the thickness must be a positive number of millimetres".into(),
        ));
    }
    let mut source = tempfile::Builder::new().suffix(".svg").tempfile()?;
    std::io::Write::write_all(source.as_file_mut(), bytes)?;
    let options = PlanOptions {
        assume_css_units: true,
        thickness: thickness_mm,
        skip_unusable: true,
        exports: Vec::new(),
        ..PlanOptions::default()
    };
    let document = plan(source.path(), &options)?;
    let evaluation = evaluate(&document);
    let mut warnings = Vec::new();
    if document.frame.scale_status == ScaleStatus::Estimated {
        warnings.push(
            "the SVG does not declare a physical size, so its lengths were taken as CSS px (96 per inch) in millimetres"
                .to_string(),
        );
    }
    let skipped = document.outline.ignored.len()
        + document
            .outline
            .contours
            .iter()
            .filter(|contour| !contour.closed)
            .count();
    if skipped > 0 {
        warnings.push(format!(
            "{skipped} item(s) were left out of the solid because they are not closed outlines (text, images or open lines)"
        ));
    }
    let Some(model) = evaluation.model else {
        let problems: Vec<String> = evaluation
            .checks
            .iter()
            .filter(|check| check.severity == Severity::Error)
            .map(|check| check.message.clone())
            .collect();
        return Err(Error::InvalidInput(format!(
            "the SVG outlines cannot be made into a solid: {}",
            if problems.is_empty() {
                "no closed outline".to_string()
            } else {
                problems.join("; ")
            }
        )));
    };
    Ok((Mesh::build(&model), warnings))
}

/// Plan, optionally attach a proposal, and execute: one call for the
/// command line and the MCP tool.
pub fn fabricate(
    input: &Path,
    output: &Path,
    options: &PlanOptions,
    proposal: Option<(&Value, bool)>,
) -> Result<FabricationDocument> {
    let mut document = plan(input, options)?;
    if let Some((proposal, apply)) = proposal {
        attach_proposal(&mut document, proposal, apply)?;
    }
    execute(&document, output)
}

/// The path of `fabrication.json` in an output folder, or the path itself
/// when it names a file.
#[must_use]
pub fn document_path(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.join("fabrication.json")
    } else {
        path.to_path_buf()
    }
}

/// A short account of a result, one line per point.
#[must_use]
pub fn describe(document: &FabricationDocument) -> String {
    let mut lines = Vec::new();
    let frame = &document.frame;
    lines.push(format!(
        "Source: {} ({}), scale {}: {}",
        document.source.path,
        match document.source.format {
            SourceFormat::Svg => "SVG",
            SourceFormat::Dxf => "DXF",
        },
        serde_json::to_value(frame.scale_status)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
        frame.scale_basis
    ));
    let Some(result) = &document.result else {
        lines.push("Not run.".to_string());
        return lines.join("\n");
    };
    if let Some(model) = &result.model {
        lines.push(format!(
            "Part: {:.4} x {:.4} x {:.4} {unit}, {} bod{}, {} hole(s), volume {:.4} {unit}^3",
            model.width,
            model.depth,
            model.thickness,
            model.bodies,
            if model.bodies == 1 { "y" } else { "ies" },
            model.holes.len(),
            model.volume,
            unit = model.unit.name()
        ));
    }
    for check in &result.checks {
        if check.severity >= Severity::Repaired {
            lines.push(format!(
                "- {:?} {}{}: {}",
                check.severity,
                check.code,
                check
                    .subject
                    .as_deref()
                    .map(|s| format!(" [{s}]"))
                    .unwrap_or_default(),
                check.message
            ));
        }
    }
    for output in &result.outputs {
        let readback = match &output.readback {
            Some(readback) if readback.passed => "read back within tolerance".to_string(),
            Some(readback) => format!("READ BACK FAILED: {}", readback.problems.join("; ")),
            None => "not read back".to_string(),
        };
        lines.push(format!(
            "Wrote {} ({}, {}): {readback}",
            output.path,
            serde_json::to_value(output.capability)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default(),
            output.format
        ));
    }
    lines.push(match result.status {
        Status::Ok => "Status: ok".to_string(),
        Status::Refused => format!("Status: refused: {}", result.reasons.join("; ")),
        Status::ReadbackFailed => format!("Status: readback failed: {}", result.reasons.join("; ")),
    });
    lines.join("\n")
}
