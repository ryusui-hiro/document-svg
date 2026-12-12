//! The JSON shapes: the machine profile, the job, the plan (the RFC's
//! MotionRecipe), the run record and the simulation trace. Their schemas
//! are `schemas/1.0/work-recipe.schema.json` and
//! `schemas/1.0/work-run.schema.json`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ir::Matrix;
use crate::sdk::recipe::RunStatus;
use crate::sdk::recipe::definition::Confirmation;
use crate::sdk::recipe::run::{EngineInfo, Issue};

/// `kind` of a machine profile.
pub const PROFILE_KIND: &str = "document-svg/machine-profile";
/// `kind` of a job.
pub const JOB_KIND: &str = "document-svg/work-job";
/// `kind` of a plan.
pub const PLAN_KIND: &str = "document-svg/motion-recipe";
/// `kind` of a run record.
pub const RUN_KIND: &str = "document-svg/work-run";
/// `kind` of a simulation trace.
pub const TRACE_KIND: &str = "document-svg/work-trace";
/// `kind` of a machine journal kept by an adapter.
pub const JOURNAL_KIND: &str = "document-svg/machine-journal";

fn profile_kind() -> String {
    PROFILE_KIND.into()
}
fn job_kind() -> String {
    JOB_KIND.into()
}
fn plan_kind() -> String {
    PLAN_KIND.into()
}
fn run_kind() -> String {
    RUN_KIND.into()
}
fn trace_kind() -> String {
    TRACE_KIND.into()
}
fn journal_kind() -> String {
    JOURNAL_KIND.into()
}

// ---------------------------------------------------------------------------
// Machine profile.

/// One axis of a machine: its travel and how fast it moves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AxisLimits {
    pub min: f64,
    pub max: f64,
    /// Fastest speed, profile units per second.
    pub max_speed: f64,
    /// Largest acceleration, profile units per second squared.
    pub max_acceleration: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Axes {
    pub x: AxisLimits,
    pub y: AxisLimits,
}

/// The lines a G-code adapter writes for a tool. A tool without them is
/// refused by that adapter as unsupported rather than given made-up lines.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolGcode {
    /// Lines that put a pen on the surface.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub down: Vec<String>,
    /// Lines that lift it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub up: Vec<String>,
    /// Lines that take a picture.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capture: Vec<String>,
}

/// One tool on the machine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolProfile {
    pub tool_id: String,
    /// `pen` (traces) or `camera` (captures). Other kinds are refused.
    pub kind: String,
    /// Speed while drawing, profile units per second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draw_speed: Option<f64>,
    /// Speed of moves without drawing, profile units per second.
    pub travel_speed: f64,
    /// Time to put the pen down or lift it, or to take a picture, in
    /// milliseconds.
    #[serde(default)]
    pub settle_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gcode: Option<ToolGcode>,
}

/// A measured point of the work surface and where the machine found it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CalibrationPoint {
    pub surface: [f64; 2],
    pub machine: [f64; 2],
}

/// How the work surface lies in the machine, as measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Calibration {
    /// Changes every time the machine is calibrated again.
    pub revision: String,
    /// The surface it was measured on.
    pub surface_id: String,
    /// The unit of the points; it must be the profile's unit.
    pub unit: String,
    /// Two points fit a similarity (move, turn, uniform scale, mirror);
    /// three or more an affine map, by least squares.
    pub points: Vec<CalibrationPoint>,
    /// Largest residual accepted, in `unit`.
    pub max_residual: f64,
    /// Which way the machine's y axis points on the surface, `up` (as on
    /// most G-code machines; the default) or `down`. Only a two-point fit
    /// needs it: three points or more find it themselves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_y_axis: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured_at: Option<String>,
}

/// What a machine is, where it can reach, its tools and its calibration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineProfile {
    pub schema_version: String,
    #[serde(default = "profile_kind")]
    pub kind: String,
    pub machine_id: String,
    /// Grows with every change to the profile.
    pub revision: u64,
    /// `cartesian-2axis` is the only kinematics planned for.
    pub kinematics: String,
    /// The length unit of every number in the profile: `mm`, `cm`, `m`
    /// or `in`. Document units (`pt`, `px`) are refused.
    pub unit: String,
    pub axes: Axes,
    pub tools: Vec<ToolProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<Calibration>,
    /// Lines a G-code program starts and ends with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gcode: Option<ProgramGcode>,
    /// The application's own data; carried, never read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgramGcode {
    /// Free text: `grbl`, `marlin`, `linuxcnc`, ...
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialect: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub start: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub end: Vec<String>,
}

impl MachineProfile {
    #[must_use]
    pub fn tool(&self, id: &str) -> Option<&ToolProfile> {
        self.tools.iter().find(|tool| tool.tool_id == id)
    }
}

// ---------------------------------------------------------------------------
// Job.

/// The work surface the drawing is placed on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Surface {
    pub surface_id: String,
    /// The unit of every surface number in the job.
    pub unit: String,
    pub width: f64,
    pub height: f64,
}

/// A point of the drawing and where it goes on the surface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlacementPoint {
    /// SVG user units, y down.
    pub document: [f64; 2],
    /// Surface units, y up.
    pub surface: [f64; 2],
}

/// How SVG user units become surface units. Never guessed: a drawing in
/// `px`, `pt` or no unit needs `scale` or `points`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "method",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Placement {
    /// The size the SVG root declares in `mm`, `cm` or `in`; the drawing's
    /// top-left corner of the `viewBox` goes to `origin`, y flipped.
    Declared {
        #[serde(default)]
        origin: [f64; 2],
    },
    /// Surface units per user unit, turned `rotation` degrees
    /// counter-clockwise about `origin`, y flipped.
    Scale {
        units_per_user_unit: f64,
        #[serde(default)]
        origin: [f64; 2],
        #[serde(default)]
        rotation: f64,
    },
    /// Measured pairs: two fit a similarity, three or more an affine map.
    Points {
        points: Vec<PlacementPoint>,
        /// Largest residual accepted, in surface units.
        max_residual: f64,
    },
}

/// Which elements are photographed rather than traced.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptureSpec {
    pub tool_id: String,
    /// Element ids of the element index (`svg-circle-2`), or `#` and the
    /// input SVG's own `id` (`#sun`). The centre of each one's box is the
    /// capture point.
    pub elements: Vec<String>,
}

/// How curves become straight segments.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Flattening {
    /// Largest distance between a curve and its segments, in surface
    /// units, measured after placement.
    pub tolerance: f64,
    /// Most points one operation may have; a curve that needs more is
    /// refused, not thinned.
    pub max_points_per_operation: usize,
    /// Most points in the plan.
    pub max_points: usize,
}

impl Default for Flattening {
    fn default() -> Self {
        Self {
            tolerance: 0.05,
            max_points_per_operation: 20_000,
            max_points: 500_000,
        }
    }
}

/// The order work is done in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OrderStrategy {
    /// The SVG's drawing order.
    #[default]
    Document,
    /// From the end of each trace to the nearest start of the rest; open
    /// paths may be traced backwards.
    Nearest,
}

/// What happens to a line drawn twice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DuplicatePolicy {
    /// Trace it once and list the copy as skipped.
    #[default]
    Skip,
    Keep,
}

/// What happens to elements that cannot be traced (text, pictures, `use`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UnsupportedPolicy {
    /// Plan nothing and say which.
    #[default]
    Refuse,
    /// Plan the rest and list them as skipped.
    Skip,
}

/// Revisions the job was written against; a different one is refused.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Expectations {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration_revision: Option<String>,
    /// The display revision the person looked at
    /// (`document_svg::sdk::display_revision`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
}

/// The recipe (RFC #139) a job is the physical-work payload of.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecipeLink {
    pub recipe_id: String,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// The recipe run that produced the drawing, if one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

/// What to do with a drawing: where it goes, with which tool, how finely,
/// in which order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkJob {
    pub schema_version: String,
    #[serde(default = "job_kind")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<RecipeLink>,
    /// As a recipe's: a draft is planned and simulated but not written as
    /// G-code unless the caller allows drafts.
    pub confirmation: Confirmation,
    pub surface: Surface,
    pub placement: Placement,
    /// The tool that traces.
    pub tool_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture: Option<CaptureSpec>,
    #[serde(default)]
    pub flattening: Flattening,
    #[serde(default)]
    pub order: OrderStrategy,
    #[serde(default)]
    pub duplicates: DuplicatePolicy,
    #[serde(default)]
    pub unsupported: UnsupportedPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<Expectations>,
    /// Where the machine goes when done, in machine units. Default: it
    /// stays at the end of the last operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub park: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Value>,
}

// ---------------------------------------------------------------------------
// Plan.

/// Which SVG element, and which part of it, an operation comes from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceRef {
    pub page_id: String,
    /// The element id in the element index (`docsvg manifest`): what
    /// selectors, overlays and sessions name. Absent when the element
    /// index does not list the element (an `<ellipse>`, for one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    /// The input SVG's own `id`, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg_id: Option<String>,
    /// The element name: `line`, `circle`, `path`, ...
    pub tag: String,
    /// The element's place among the input's elements, from 0.
    pub ordinal: usize,
    /// The subpath of the element, from 0.
    pub segment: usize,
}

impl SourceRef {
    /// `svg-line-1#0`, `#sun#0` or `circle[3]#0`.
    #[must_use]
    pub fn label(&self) -> String {
        let element = match (&self.element_id, &self.svg_id) {
            (Some(id), _) => id.clone(),
            (None, Some(id)) => format!("#{id}"),
            (None, None) => format!("{}[{}]", self.tag, self.ordinal),
        };
        format!("{element}#{}", self.segment)
    }
}

/// The three operations of this version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OperationKind {
    TracePath,
    MoveWithoutDrawing,
    CaptureAtPoint,
}

impl OperationKind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            OperationKind::TracePath => "tracePath",
            OperationKind::MoveWithoutDrawing => "moveWithoutDrawing",
            OperationKind::CaptureAtPoint => "captureAtPoint",
        }
    }
}

/// What a tool is doing during an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolPosition {
    Up,
    Down,
    Capture,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolState {
    pub tool_id: String,
    pub state: ToolPosition,
}

/// How fast an operation may go.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedCondition {
    /// Units per second.
    pub max_speed: f64,
    /// Units per second squared.
    pub max_acceleration: f64,
    /// Milliseconds to wait for the tool before and after.
    #[serde(default)]
    pub settle_ms: f64,
}

/// A condition before or after an operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Condition {
    /// The tool is up, down or has taken its picture.
    ToolState {
        tool_id: String,
        state: ToolPosition,
    },
    /// The machine is at `point` within `tolerance`.
    At { point: [f64; 2], tolerance: f64 },
    /// This other operation has completed.
    Completed { operation_id: String },
}

/// How a curve was flattened.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlatteningRecord {
    /// True when the source has curves (not only straight segments).
    pub curved: bool,
    pub points: usize,
    /// The largest distance measured between the curve and its segments,
    /// in machine units.
    pub max_deviation: f64,
}

/// One operation, in machine units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Operation {
    /// The same from plan to result, and across replans of the same input.
    pub operation_id: String,
    pub kind: OperationKind,
    /// Position in the work order, from 0.
    pub work_order: usize,
    /// The source element's position in the SVG's drawing order; absent
    /// for moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draw_order: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceRef>,
    pub surface_id: String,
    pub tool: ToolState,
    pub speed: SpeedCondition,
    /// Machine coordinates: the path traced or moved along, or the one
    /// point captured.
    pub path: Vec<[f64; 2]>,
    /// The path ends where it starts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
    /// `explicit` (the SVG closes it) or `coincident` (its ends meet
    /// within the tolerance).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closure: Option<String>,
    /// Traced from the source's end to its start.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reversed: bool,
    /// Length in machine units.
    pub length: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flattening: Option<FlatteningRecord>,
    pub pre: Vec<Condition>,
    pub post: Vec<Condition>,
    /// `sha256:` over what the operation does (kind, path, tool, speed,
    /// conditions): with the run id and the operation id it identifies a
    /// send.
    pub input_digest: String,
}

/// Something in the SVG that is not worked, and why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedItem {
    pub source: SourceRef,
    /// `duplicate`, `unsupported_element`, `not_rendered`, `hidden`,
    /// `degenerate` or `capture_marker`.
    pub reason: String,
    pub message: String,
    /// For a duplicate: the operation that traces the same line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_of: Option<String>,
}

/// The document the plan was made from, at the revisions it read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkSource {
    pub document_id: String,
    /// The source revision.
    pub source_sha256: String,
    /// The rendition (converter version and options) the element ids
    /// come from.
    pub rendition_id: String,
    /// The display revision (`document_svg::sdk::display_revision`).
    pub display_revision: String,
    pub source_format: String,
    pub page_id: String,
    /// What the SVG root declares about its size.
    pub unit_evidence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_unit: Option<String>,
}

/// The machine profile the plan was made for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineRef {
    pub machine_id: String,
    pub revision: u64,
    pub kinematics: String,
    /// `sha256:` of the profile.
    pub profile_digest: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolRef {
    pub tool_id: String,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalibrationRef {
    pub revision: String,
    pub surface_id: String,
    /// `similarity` or `affine`.
    pub fit: String,
    pub points: usize,
    /// Largest residual of the fit, in machine units.
    pub residual: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Units {
    /// Every length of the plan's operations.
    pub length: String,
    pub speed: String,
    pub acceleration: String,
    pub time: String,
}

/// One coordinate frame and the matrix into it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameInfo {
    pub name: String,
    pub unit: String,
    pub y_axis: String,
    /// The frame this one is reached from, and the matrix
    /// `[a, b, c, d, e, f]` from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matrix: Option<Matrix>,
    /// How the matrix was found: `declared`, `scale`, `points`,
    /// `calibration` or `reader`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub residual: Option<f64>,
}

/// SVG user space, the page, the work surface and the machine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frames {
    pub document: FrameInfo,
    pub page: FrameInfo,
    pub surface: FrameInfo,
    pub machine: FrameInfo,
    /// SVG user units straight to machine units.
    pub document_to_machine: Matrix,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderingRecord {
    pub strategy: OrderStrategy,
    /// Operation ids of traces and captures in the SVG's drawing order.
    pub draw_order: Vec<String>,
    /// Travel in machine units in the order chosen, and in drawing order.
    pub travel_length: f64,
    pub travel_length_in_draw_order: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSummary {
    pub operations: usize,
    pub traces: usize,
    pub moves: usize,
    pub captures: usize,
    pub closed_contours: usize,
    pub duplicates: usize,
    pub skipped: usize,
    pub points: usize,
    pub draw_length: f64,
    pub travel_length: f64,
    pub max_deviation: f64,
}

/// The plan: the RFC's MotionRecipe, the physical-work payload of a
/// recipe. Operations are in work order, in machine units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MotionRecipe {
    pub schema_version: String,
    #[serde(default = "plan_kind")]
    pub kind: String,
    /// Derived from the job, the profile and the document's revisions:
    /// the same request is the same plan.
    pub plan_id: String,
    /// `planned`, `blocked` (refused: see `reasons`) or `invalid`.
    pub status: RunStatus,
    pub engine: EngineInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    pub job_digest: String,
    pub confirmation: Confirmation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<RecipeLink>,
    pub source: WorkSource,
    pub machine: MachineRef,
    pub tools: Vec<ToolRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<CalibrationRef>,
    pub units: Units,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames: Option<Frames>,
    pub flattening: Flattening,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ordering: Option<OrderingRecord>,
    pub operations: Vec<Operation>,
    pub skipped: Vec<SkippedItem>,
    pub summary: PlanSummary,
    /// Why the plan is blocked or invalid; each starts with its code.
    pub reasons: Vec<String>,
    pub issues: Vec<Issue>,
}

impl MotionRecipe {
    #[must_use]
    pub fn operation(&self, id: &str) -> Option<&Operation> {
        self.operations.iter().find(|op| op.operation_id == id)
    }

    /// `sha256:` of the plan as compact JSON with sorted keys.
    #[must_use]
    pub fn digest(&self) -> String {
        super::digest_of(&serde_json::to_value(self).unwrap_or(Value::Null))
    }
}

// ---------------------------------------------------------------------------
// Runs.

/// What happened to one operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkStatus {
    /// Not sent yet.
    Pending,
    /// Sent, and no result came back yet. A run read back with an
    /// operation in this state was interrupted while it was out: it is
    /// treated as uncertain.
    Sent,
    /// Done, by the adapter's word, the machine's log or an observation.
    Completed,
    /// Sent, but whether it ran is unknown. Never resent and never taken
    /// as done until a machine log or an observation says which.
    Uncertain,
    /// The adapter says it did not run.
    Failed,
}

/// One operation of a run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkOperationRecord {
    pub operation_id: String,
    pub kind: OperationKind,
    pub input_digest: String,
    pub status: WorkStatus,
    /// How many times it was sent.
    #[serde(default)]
    pub attempts: u32,
    /// `adapter`, `machine_log` or `observation`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkProgress {
    pub completed: usize,
    pub pending: usize,
    pub uncertain: usize,
    pub failed: usize,
}

/// The record of carrying out a plan through one adapter, kept between
/// calls so a resend or a resume does nothing twice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkRun {
    pub schema_version: String,
    #[serde(default = "run_kind")]
    pub kind: String,
    /// Derived from the plan id and the adapter unless given: the same
    /// request is the same run.
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_run_id: Option<String>,
    pub plan_id: String,
    pub adapter: String,
    pub machine_id: String,
    pub calibration_revision: Option<String>,
    /// `planned` (nothing done), `partial`, `completed` or `blocked` (an
    /// operation is uncertain or failed).
    pub status: RunStatus,
    pub operations: Vec<WorkOperationRecord>,
    pub progress: WorkProgress,
    pub reasons: Vec<String>,
}

impl WorkRun {
    #[must_use]
    pub fn record(&self, id: &str) -> Option<&WorkOperationRecord> {
        self.operations.iter().find(|op| op.operation_id == id)
    }

    pub(crate) fn recount(&mut self) {
        let mut progress = WorkProgress::default();
        for op in &self.operations {
            match op.status {
                WorkStatus::Pending => progress.pending += 1,
                WorkStatus::Completed => progress.completed += 1,
                WorkStatus::Sent | WorkStatus::Uncertain => progress.uncertain += 1,
                WorkStatus::Failed => progress.failed += 1,
            }
        }
        self.status = if progress.uncertain > 0 || progress.failed > 0 {
            RunStatus::Blocked
        } else if progress.pending == 0 {
            RunStatus::Completed
        } else if progress.completed == 0 {
            RunStatus::Planned
        } else {
            RunStatus::Partial
        };
        self.progress = progress;
    }
}

/// What a machine log or an observation says about an uncertain operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reconciliation {
    pub operation_id: String,
    /// The digest of the operation the evidence is about.
    pub input_digest: String,
    /// `completed` or `not_executed`.
    pub outcome: String,
    /// `machine_log` or `observation`.
    pub evidence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One entry of the machine side's own record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalEntry {
    pub run_id: String,
    pub operation_id: String,
    pub input_digest: String,
    /// `completed`.
    pub outcome: String,
    /// Simulated seconds at the end.
    pub time: f64,
}

/// What the machine side recorded, kept by the adapter: the same run,
/// operation and digest arriving again is not executed again, and the
/// same run and operation with another digest is refused as a conflict.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineJournal {
    #[serde(default = "journal_kind")]
    pub kind: String,
    #[serde(default)]
    pub machine_id: String,
    pub entries: Vec<JournalEntry>,
    /// Machine position at the end, machine units.
    #[serde(default)]
    pub position: [f64; 2],
    #[serde(default)]
    pub time: f64,
}

impl MachineJournal {
    #[must_use]
    pub fn entry(&self, run_id: &str, operation_id: &str) -> Option<&JournalEntry> {
        self.entries
            .iter()
            .find(|entry| entry.run_id == run_id && entry.operation_id == operation_id)
    }
}

// ---------------------------------------------------------------------------
// Simulation trace.

/// One operation as the simulated machine moved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceEntry {
    pub operation_id: String,
    pub kind: OperationKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceRef>,
    pub tool: ToolState,
    pub start_time: f64,
    pub end_time: f64,
    /// `[x, y, t]` in machine units and seconds.
    pub machine: Vec<[f64; 3]>,
    /// The same points on the page, in page points: what an overlay draws.
    pub page: Vec<[f64; 2]>,
}

/// How a traced operation compares with the SVG it came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceComparison {
    pub operation_id: String,
    pub source: SourceRef,
    /// The largest distance, in machine units, from the source curve to
    /// the traced path.
    pub max_deviation: f64,
    pub within_tolerance: bool,
}

/// What a simulation run did, mapped back to the page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkTrace {
    pub schema_version: String,
    #[serde(default = "trace_kind")]
    pub kind: String,
    pub run_id: String,
    pub plan_id: String,
    pub kinematics: String,
    /// The page the `page` points are on.
    pub page_id: String,
    pub entries: Vec<TraceEntry>,
    /// Simulated seconds from the first operation of this call to the last.
    pub duration: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comparisons: Vec<TraceComparison>,
}

impl WorkTrace {
    /// Puts the entries of an earlier part of the same run and plan before
    /// these, so a resumed run has one trace (the times are the machine
    /// clock, which goes on across parts); any other trace is left out.
    pub fn continue_from(&mut self, earlier: &WorkTrace) {
        if earlier.run_id != self.run_id || earlier.plan_id != self.plan_id {
            return;
        }
        let offset = earlier.duration;
        let mut entries: Vec<TraceEntry> = earlier
            .entries
            .iter()
            .filter(|entry| {
                self.entries
                    .iter()
                    .all(|e| e.operation_id != entry.operation_id)
            })
            .cloned()
            .collect();
        entries.append(&mut self.entries);
        self.entries = entries;
        self.duration = crate::work_ir::round6(offset + self.duration);
    }
}
