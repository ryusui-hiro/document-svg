//! The documents of a kernel evaluation: the plan, the report, the
//! regression comparison and the external measurement trace.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A length or count with its unit, as written in a plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quantity {
    pub value: f64,
    pub unit: String,
}

/// What to evaluate: cases, kernels with their parameter sweeps, the
/// reference and what output quality is acceptable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub format: String,
    pub version: String,
    pub id: String,
    /// The physical unit every length of the plan and the report is in:
    /// `mm`, `cm`, `m` or `in`. Lengths in another unit are refused, never
    /// converted.
    pub unit: String,
    pub reference: ReferenceSpec,
    pub cases: Vec<CaseSpec>,
    pub kernels: Vec<KernelSpec>,
    #[serde(default)]
    pub acceptance: Acceptance,
    /// Objectives of the Pareto front by kernel family (`flatten`,
    /// `simplify`, `compact`, `raster`); a family left out uses its
    /// default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub objectives: BTreeMap<String, Objective>,
    #[serde(default)]
    pub measurement: MeasurementPolicy,
}

/// How the reference every output is compared with is made.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceSpec {
    /// Curves are flattened within this distance for the reference
    /// geometry; deviations smaller than it are not resolved.
    pub flatten_tolerance: Quantity,
    /// The edge of one pixel of the reference raster.
    pub raster_pitch: Quantity,
}

/// One input case: an SVG drawing (a file next to the plan or inline) with
/// its pinned revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseSpec {
    pub id: String,
    /// Why the case is in the set: `small`, `boundary`, `dense`,
    /// `non_finite` or free text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// The SVG file, relative to the plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg: Option<String>,
    /// Or the SVG itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg_inline: Option<String>,
    /// The SHA-256 of the SVG bytes the plan was written for; another
    /// revision is refused as stale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The element ids to evaluate; every path when left out. A path
    /// without an id is named `#N`, its number in document order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elements: Option<Vec<String>>,
    /// Plan units per SVG user unit, when the drawing declares no size in
    /// mm, cm or in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<Quantity>,
}

/// A kernel to run and the parameter values to sweep.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KernelSpec {
    pub id: String,
    pub version: String,
    /// The build the plan was written for; another build is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_build: Option<String>,
    pub sweep: BTreeMap<String, Sweep>,
}

/// The values of one parameter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sweep {
    pub values: Vec<f64>,
    /// The plan's unit for lengths; `count` (or nothing) for counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// The output quality a row must reach to pass. Speed never makes up for
/// a failed limit.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Acceptance {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_hausdorff: Option<Quantity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_area_error_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length_error_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_raster_iou: Option<f64>,
    #[serde(default)]
    pub max_topology_changes: u32,
}

/// What the Pareto front of a family trades: a quality metric (smaller is
/// better) against a cost metric.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Objective {
    pub quality: QualityMetric,
    pub cost: CostMetric,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityMetric {
    /// The Hausdorff distance to the reference, in the plan's unit.
    Hausdorff,
    /// The relative area error of closed subpaths.
    AreaError,
    /// The relative length error.
    LengthError,
    /// 1 − the raster IoU against the reference.
    RasterIouLoss,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostMetric {
    /// Abstract instructions counted by an instrumented twin.
    AbstractOps,
    PointsOut,
    SegmentsOut,
    BytesOut,
    Pixels,
}

/// How external measurements are judged when imported.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasurementPolicy {
    /// Fewer successful samples than this is `insufficient`.
    #[serde(default = "default_min_samples")]
    pub min_samples: u32,
    /// A sample further than this many median absolute deviations from the
    /// median is listed as an outlier (never dropped).
    #[serde(default = "default_outlier_mad")]
    pub outlier_mad: f64,
}

fn default_min_samples() -> u32 {
    5
}

fn default_outlier_mad() -> f64 {
    3.5
}

impl Default for MeasurementPolicy {
    fn default() -> Self {
        Self {
            min_samples: default_min_samples(),
            outlier_mad: default_outlier_mad(),
        }
    }
}

// ---------------------------------------------------------------------------
// The report.

/// The result of a plan: every row of kernel × case × parameter point with
/// its quality and cost, the Pareto fronts and what was not verified.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub format: String,
    pub version: String,
    pub plan_id: String,
    /// SHA-256 of the plan as read.
    pub plan_sha256: String,
    pub generator: Generator,
    pub unit: String,
    pub reference: ReferenceSpec,
    pub acceptance: Acceptance,
    pub measurement: MeasurementPolicy,
    pub kernels: Vec<KernelInfo>,
    pub cases: Vec<CaseInfo>,
    pub rows: Vec<Row>,
    pub fronts: Vec<Front>,
    /// External measurements imported later, kept apart by kind.
    #[serde(default)]
    pub measurements: Vec<MeasurementSet>,
    pub not_verified: Vec<String>,
    /// SHA-256 of the report as docsvg writes it (pretty JSON, final
    /// newline) with this field empty.
    pub digest: String,
}

/// What produced the report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generator {
    pub name: String,
    pub version: String,
    /// The abstract instruction model the counters follow.
    pub counter_model: String,
}

/// One kernel as run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KernelInfo {
    pub id: String,
    pub version: String,
    pub family: String,
    pub build_id: String,
    /// Where the code that ran lives.
    pub implementation: String,
    pub parameters: Vec<ParameterInfo>,
    /// `instrumented_twin` (abstract instructions counted by a copy checked
    /// against the kernel's output on every run) or `io_only`.
    pub counters: String,
    pub objective: Objective,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParameterInfo {
    pub name: String,
    /// `length` (in the plan's unit) or `count`.
    pub kind: String,
    pub description: String,
}

/// One case as read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseInfo {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// The SVG file name, or `inline`.
    pub source: String,
    /// The document revision: SHA-256 of the SVG bytes.
    pub sha256: String,
    /// Plan units per SVG user unit.
    pub scale: f64,
    /// `declared` by the drawing or `specified` by the plan.
    pub scale_status: String,
    pub unit_evidence: String,
    pub elements: Vec<ElementInfo>,
    /// Coordinates that are not finite numbers in the input.
    pub non_finite_input: u64,
}

/// One element of a case and its reference geometry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElementInfo {
    /// The element id, or `#N` for a path without one.
    pub element: String,
    pub index: usize,
    pub subpaths: usize,
    pub closed_subpaths: usize,
    pub line_segments: usize,
    pub curve_segments: usize,
    /// SHA-256 of the element's segments in user units: its geometry
    /// revision.
    pub geometry_sha256: String,
    pub reference_points: usize,
    pub reference_length: f64,
    pub reference_area: f64,
    pub reference_self_intersections: bool,
}

/// One kernel at one parameter point on one case.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub id: String,
    pub kernel: String,
    pub kernel_version: String,
    pub family: String,
    pub case: String,
    pub parameters: BTreeMap<String, f64>,
    /// `ok`, `failed` or `not_applicable`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub quality: Quality,
    /// Every element's quality, in document order: the worst ones are not
    /// averaged away.
    pub elements: Vec<ElementQuality>,
    pub acceptance: Verdict,
    pub cost: Cost,
    /// SHA-256 of the output (coordinates as IEEE-754 bits, bytes or the
    /// mask).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_sha256: Option<String>,
}

/// Output quality against the reference. `None` is not measured or not
/// applicable, never zero.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quality {
    /// Largest distance between output and reference in either direction,
    /// in the plan's unit.
    pub hausdorff: Option<f64>,
    /// The element where it occurs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hausdorff_element: Option<String>,
    /// Largest distance from an output vertex to the reference.
    pub max_deviation: Option<f64>,
    pub area_error_ratio: Option<f64>,
    pub length_error_ratio: Option<f64>,
    pub point_count: u64,
    pub segment_count: u64,
    pub topology_changes: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub topology_notes: Vec<String>,
    pub raster_iou: Option<f64>,
    pub non_finite: u64,
    /// Smallest distance the reference resolves, in the plan's unit.
    pub resolution: f64,
}

/// One element's quality in one row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElementQuality {
    pub element: String,
    pub hausdorff: Option<f64>,
    pub area_error_ratio: Option<f64>,
    pub length_error_ratio: Option<f64>,
    pub raster_iou: Option<f64>,
    pub point_count: u64,
    pub topology_changes: u32,
    pub non_finite: u64,
}

/// Whether a row meets the plan's acceptance limits.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verdict {
    /// `pass`, `fail` or `unknown` (a limit could not be measured).
    pub status: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown: Vec<String>,
}

/// What a row cost, counted by the core: deterministic, independent of the
/// machine.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cost {
    /// `instrumented_twin` or `io_only`.
    pub method: String,
    /// Whether the twin's output equalled the kernel's bit for bit.
    pub twin_verified: Option<bool>,
    pub counters: Counters,
    /// Cost by element. Counted per element, so `attribution` is `exact`;
    /// a kernel that works on the whole drawing says `whole_document`.
    pub per_element: Vec<ElementCost>,
    pub attribution: String,
}

/// Deterministic operation counters.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counters {
    pub points_in: u64,
    pub segments_in: u64,
    pub points_out: u64,
    pub segments_out: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub pixels: u64,
    /// Vec growth events in the instrumented twin, and the bytes they
    /// reserved.
    pub allocations: Option<u64>,
    pub allocated_bytes: Option<u64>,
    /// Abstract instructions by kind; `None` without a verified twin.
    pub ops: Option<Ops>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ops_unavailable: Option<String>,
}

/// Abstract instructions: each floating-point operation, comparison,
/// conversion and point store counts one, whatever the machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ops {
    pub add: u64,
    pub mul: u64,
    pub div: u64,
    pub sqrt: u64,
    pub trig: u64,
    pub cmp: u64,
    pub conv: u64,
    pub store: u64,
    pub total: u64,
}

impl Ops {
    pub(crate) fn finish(mut self) -> Self {
        self.total = self.add
            + self.mul
            + self.div
            + self.sqrt
            + self.trig
            + self.cmp
            + self.conv
            + self.store;
        self
    }

    pub(crate) fn plus(self, other: Ops) -> Ops {
        Ops {
            add: self.add + other.add,
            mul: self.mul + other.mul,
            div: self.div + other.div,
            sqrt: self.sqrt + other.sqrt,
            trig: self.trig + other.trig,
            cmp: self.cmp + other.cmp,
            conv: self.conv + other.conv,
            store: self.store + other.store,
            total: 0,
        }
        .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElementCost {
    pub element: String,
    pub points_in: u64,
    pub points_out: u64,
    pub ops_total: Option<u64>,
    /// This element's part of the row's cost metric, 0 to 1.
    pub share: Option<f64>,
}

/// The Pareto front of one family on one case (or on every case at once,
/// `case` absent: cost summed, quality the worst over the cases).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Front {
    pub family: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case: Option<String>,
    pub quality: QualityMetric,
    pub cost: CostMetric,
    pub points: Vec<FrontPoint>,
    /// Rows with both metrics that the front dominates.
    pub dominated: Vec<String>,
    /// The cheapest row that passes acceptance, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrontPoint {
    /// The rows at this point (one per case on the all-case front).
    pub rows: Vec<String>,
    pub kernel: String,
    pub parameters: BTreeMap<String, f64>,
    pub quality: f64,
    pub cost: f64,
    pub acceptance: String,
}

// ---------------------------------------------------------------------------
// External measurements.

/// Where an external measurement or estimate came from: one trace file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasurementSet {
    /// `measured` (hardware), `virtual` (an emulator or virtual MCU) or
    /// `static_estimate` (a static analyser such as llvm-mca). Never mixed.
    pub kind: String,
    pub trace_sha256: String,
    pub kernel: String,
    pub kernel_version: String,
    pub build_id: String,
    pub target: Target,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<Clock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<Tool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_size_bytes: Option<u64>,
    pub metrics: Vec<MetricDecl>,
    /// `ok`, or `unsupported` with the reason (a CPU model the tool does
    /// not have).
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub rows: Vec<RowMeasurement>,
}

/// The machine a measurement ran on or a model estimated.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub cpu: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isa: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compiler: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threads: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clock {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hz: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub name: String,
    pub version: String,
    /// The CPU model the tool used, such as an llvm-mca `-mcpu`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_supported: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricDecl {
    pub name: String,
    /// `cycles`, `instructions`, `ns`, `us`, `ms` or `bytes`.
    pub unit: String,
}

/// The samples of one report row from one trace.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RowMeasurement {
    pub row: String,
    /// `ok`, `insufficient` (fewer successful samples than the plan asks
    /// for) or `failed` (no successful sample).
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub warmup: u64,
    pub failed: u64,
    pub timeouts: u64,
    pub metrics: BTreeMap<String, MetricSummary>,
    /// Estimated cost per element, from the row's own counters.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub per_element: Vec<ElementEstimate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<Attribution>,
}

/// Every raw sample of a metric and what they spread over.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricSummary {
    pub unit: String,
    pub samples: Vec<f64>,
    pub count: u64,
    pub min: Option<f64>,
    pub median: Option<f64>,
    pub p90: Option<f64>,
    pub max: Option<f64>,
    pub mad: Option<f64>,
    /// Sample positions further than the plan's limit from the median.
    pub outliers: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attribution {
    /// `abstract_ops_share`: a whole-call measurement split by each
    /// element's share of the counted abstract instructions.
    pub method: String,
    pub metric: String,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElementEstimate {
    pub element: String,
    pub share: f64,
    pub median: f64,
    /// The estimate at the measured minimum and maximum.
    pub low: f64,
    pub high: f64,
}

// ---------------------------------------------------------------------------
// The comparison.

/// A candidate kernel compared with a baseline on the same cases.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    pub format: String,
    pub version: String,
    pub base: ComparedSide,
    pub candidate: ComparedSide,
    /// `paired` (same parameters on both sides) or `at_equal_quality`
    /// (different kernels: the cheapest candidate row at least as good).
    pub mode: String,
    /// `accepted`, `rejected` (the candidate loses quality somewhere, or
    /// cannot reach the baseline's) or `no_change`.
    pub status: String,
    pub reasons: Vec<String>,
    pub pairs: Vec<Pair>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComparedSide {
    pub report_digest: String,
    pub kernel: String,
    pub kernel_version: String,
    pub build_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    pub case: String,
    pub base_row: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_row: Option<String>,
    /// `improved`, `unchanged`, `costlier`, `lower_quality`,
    /// `faster_but_lower_quality`, `fails_acceptance` or
    /// `no_candidate_at_this_quality`.
    pub verdict: String,
    pub quality: BTreeMap<String, Delta>,
    pub cost: BTreeMap<String, Delta>,
    /// External measurements of both rows, when they can be ranked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measured: Vec<MeasuredDelta>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delta {
    pub base: Option<f64>,
    pub candidate: Option<f64>,
    pub ratio: Option<f64>,
}

/// One external metric of a pair: compared only when both sides ran on the
/// same target, clock, tool and kind; otherwise `comparable` is false with
/// the reason.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasuredDelta {
    pub kind: String,
    pub metric: String,
    pub comparable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_median: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_median: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_code_size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_code_size_bytes: Option<u64>,
}

/// Why a plan, a trace or a comparison was refused. Nothing is run or
/// imported when there is one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refusal {
    pub code: String,
    /// Where in the document, as a dotted path.
    pub at: String,
    pub message: String,
}

impl Refusal {
    pub(crate) fn new(code: &str, at: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            at: at.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at {}: {}", self.code, self.at, self.message)
    }
}
