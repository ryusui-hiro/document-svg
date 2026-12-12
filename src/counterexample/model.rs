//! The data of a counterexample specification, a generated case, a dataset
//! manifest and a replay report, as they are written in JSON.
//! `schemas/counterexample-1.0.schema.json` describes the same shapes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::simtest::{Calibration, Clock, Point, Pose, Refusal, RunStatus, TraceAdapter, YAxis};

/// What to vary in a scene, how, and what to keep fixed: the generator's
/// configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Always [`super::SPEC_FORMAT`].
    pub format: String,
    /// Always [`super::VERSION`].
    pub version: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub scene: Scene,
    pub generator: Generator,
    pub parameters: Vec<Parameter>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<Constraint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proposals: Vec<Proposal>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub physics: Vec<PhysicsProperty>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<Search>,
}

impl Spec {
    /// The parameter with this id.
    #[must_use]
    pub fn parameter(&self, id: &str) -> Option<&Parameter> {
        self.parameters.iter().find(|parameter| parameter.id == id)
    }
}

/// The base scene: the drawing, the simtest contract made from it, the
/// frame every number of the specification is written in, and any other
/// asset the evaluation depends on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    /// The SVG drawing. With `sha256`, the drawing must be that revision.
    pub drawing: AssetRef,
    /// The base `docsvg simtest` contract, a draft (bound to the drawing on
    /// generation) or already bound (then checked against the drawing).
    pub contract: AssetRef,
    pub frame: SceneFrame,
    /// Frame units per SVG user unit, for a draft whose drawing declares no
    /// physical size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    /// Other files the evaluation depends on, such as a robot profile:
    /// each must be present, and match `sha256` when given.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<Asset>,
}

/// A file of the scene, by path relative to the specification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetRef {
    pub path: String,
    /// SHA-256 of the file's bytes, lower-case hex, when pinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// Another asset, by id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asset {
    pub id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

/// The frame the specification's numbers are in. It must be the base
/// contract's frame; another unit, frame id, direction of +y or
/// calibration is refused, never converted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneFrame {
    pub id: String,
    pub unit: crate::fabrication::Unit,
    pub y_axis: YAxis,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<Calibration>,
}

/// How cases are enumerated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strategy {
    /// The base case, then each parameter through its levels with every
    /// other parameter at its base value.
    OneAtATime,
    /// Every combination of levels, in parameter order.
    Grid,
    /// `count` cases with each parameter drawn from its grid by the seed.
    Random,
}

impl Strategy {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::OneAtATime => "one_at_a_time",
            Self::Grid => "grid",
            Self::Random => "random",
        }
    }
}

/// The generator's settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generator {
    pub strategy: Strategy,
    /// Seeds the `random` strategy; recorded for every strategy.
    pub seed: u64,
    /// For `random`: how many cases to draw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    /// More planned cases than this are refused. Default 1000, at most
    /// 10000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cases: Option<u32>,
}

/// Which way a translation or gap is measured, in the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    X,
    Y,
}

impl Axis {
    #[must_use]
    pub fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
        }
    }
}

/// One declarative parameter of the variation space. `kind` is one of
/// [`super::PARAMETER_KINDS`]; any other is refused as unsupported.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub id: String,
    pub kind: String,
    /// For `translate` and `gap`: the condition moved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    /// For `gap`: the condition the gap is measured from, which stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<Axis>,
    /// For `sensor_*`: the sensor channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// For `sensor_dropout` and `sensor_delay`: when it starts, seconds of
    /// virtual time. Default 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
    /// The smallest and largest value.
    pub range: [f64; 2],
    /// Evenly spaced levels from `range[0]` to `range[1]`. Default 5.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<u32>,
    /// The levels to use instead of `steps`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub levels: Option<Vec<f64>>,
    /// The grid random draws and the search snap to. Default a thousandth
    /// of the range; 1 for integer kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<f64>,
    /// The unit the values are written in, checked against the unit the
    /// kind takes them in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// What a violated constraint makes of a case.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnViolation {
    /// The scene cannot be made as asked: the case is `invalid`.
    #[default]
    Invalid,
    /// The scene could be made but was left out on purpose (too hard, out
    /// of scope): the case is `excluded`. It is still counted.
    Exclude,
}

/// A rule every generated scene must meet before it is run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Constraint {
    /// The condition lies wholly inside the region (its edge counts as
    /// inside).
    Inside {
        condition: String,
        region: String,
        #[serde(default)]
        on_violation: OnViolation,
    },
    /// The condition keeps at least `min` frame units from another.
    Clear {
        condition: String,
        of: String,
        min: f64,
        #[serde(default)]
        on_violation: OnViolation,
    },
}

impl Constraint {
    #[must_use]
    pub fn on_violation(&self) -> OnViolation {
        match self {
            Self::Inside { on_violation, .. } | Self::Clear { on_violation, .. } => *on_violation,
        }
    }
}

/// Who proposed a case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalOrigin {
    /// A model suggested it; its values are adopted only if they pass the
    /// same checks as generated ones.
    Ai,
    Person,
}

/// A case proposed outside the generator, kept apart from the values
/// actually adopted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub id: String,
    pub origin: ProposalOrigin,
    /// The model or person that proposed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Parameter id to proposed value; the rest stay at their base value.
    pub values: BTreeMap<String, f64>,
}

/// A physical property the evaluation asks for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhysicsProperty {
    /// Such as `friction` or `mass`.
    pub name: String,
    pub value: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// A required property the adapter cannot model refuses the
    /// specification; an optional one is listed as omitted. Default true.
    #[serde(default = "yes")]
    pub required: bool,
}

fn yes() -> bool {
    true
}

/// The falsification search after the sweep.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    /// Shrink the first failing case of each falsified expectation towards
    /// the base scene. Default true.
    #[serde(default = "yes")]
    pub shrink: bool,
    /// Most runs the shrinking may make in all. Default 200.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_trials: Option<u32>,
    /// Most bisection steps per parameter. Default 16.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_steps: Option<u32>,
    /// Only shrink failures of these expectations; all when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expectations: Vec<String>,
}

impl Default for Search {
    fn default() -> Self {
        Self {
            shrink: true,
            max_trials: None,
            max_steps: None,
            expectations: Vec::new(),
        }
    }
}

/// How a case came about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseOrigin {
    Generator,
    Proposal,
    /// Shrunk from a failing case by the search.
    Shrink,
}

/// What happened to a case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseStatus {
    /// It ran to the end and every expectation passed.
    Pass,
    /// It ran to the end and at least one expectation failed.
    Fail,
    /// The scene could not be made as asked: a value outside its range,
    /// a violated constraint, a placement that makes the task impossible,
    /// or a contract the adapter refused. Nothing ran.
    Invalid,
    /// The scene was left out on purpose by an `exclude` constraint.
    /// Nothing ran.
    Excluded,
    /// It ran, but stopped early or left an expectation unknown.
    Incomplete,
}

impl CaseStatus {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Invalid => "invalid",
            Self::Excluded => "excluded",
            Self::Incomplete => "incomplete",
        }
    }
}

/// One parameter's value in a case.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseValue {
    pub parameter: String,
    pub kind: String,
    /// `geometry`, `sensing`, `timing` or `seed`. No kind changes only how
    /// the scene looks.
    pub effect: String,
    pub unit: String,
    /// The value in the base scene.
    pub base: f64,
    /// The value the case was made with; none when it was not adopted.
    pub adopted: Option<f64>,
    /// The value a proposal asked for, kept apart from the adopted one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed: Option<f64>,
    /// Whether the adopted value differs from the base value.
    pub varied: bool,
}

/// One difference between the base contract and a case's contract, at a
/// JSON Pointer. A missing `from` is an addition, a missing `to` a removal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<serde_json::Value>,
}

/// What a parameter acts on, back to the drawing where it can be.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub parameter: String,
    /// `condition`, `channel`, `initial`, `controller` or `run`.
    pub target: String,
    /// The condition, channel or field.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<serde_json::Value>,
}

/// The proposal a case came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalInfo {
    pub id: String,
    pub origin: ProposalOrigin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Where the search found an expectation to change from pass to fail.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Boundary {
    pub parameter: String,
    /// The nearest value to the base found to still pass, or none when the
    /// parameter could not be moved back at all.
    pub passing: Option<f64>,
    /// The value the shrunk case keeps, which fails.
    pub failing: f64,
    pub unit: String,
}

/// How a shrunk case was found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShrinkInfo {
    /// The failing case it was shrunk from.
    pub from: String,
    /// The expectation that still fails.
    pub expectation: String,
    /// Runs made while shrinking.
    pub trials: u32,
    /// Parameters moved back to their base value.
    pub reset: Vec<String>,
    pub boundaries: Vec<Boundary>,
    /// Whether the trial budget ran out first.
    pub exhausted: bool,
}

/// A case's run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseRun {
    /// `run`: made now on the adapter. `replay` and `external` are written
    /// only in a replay report.
    pub origin: String,
    pub run_id: String,
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub steps: u64,
    pub end_time: f64,
    /// Where the model was at the last sample, in frame units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<Point>,
    /// The controller's state at the last sample.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_state: Option<String>,
    pub trace_sha256: String,
    pub result_sha256: String,
}

/// One expectation judged in a case.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseAssertion {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub verdict: crate::simtest::Verdict,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Point>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elements: Vec<String>,
}

/// The files of a case, relative to the dataset folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseFiles {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay: Option<String>,
}

/// One generated case: its parameters, how it differs from the base scene,
/// what it was expected to do and what it did. A line of `cases.jsonl`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub id: String,
    pub index: usize,
    pub origin: CaseOrigin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<ProposalInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shrink: Option<ShrinkInfo>,
    pub values: Vec<CaseValue>,
    /// The parameters held at their base value.
    pub fixed: Vec<String>,
    pub changes: Vec<Change>,
    pub provenance: Vec<Provenance>,
    /// Always `pass`: every expectation of the base contract is expected to
    /// hold in every case.
    pub expected: String,
    /// SHA-256 of the case's contract JSON, when one could be made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_sha256: Option<String>,
    pub status: CaseStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<Refusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<CaseRun>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assertions: Vec<CaseAssertion>,
    /// The expectations this case shows can fail.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub falsified: Vec<String>,
    pub files: CaseFiles,
}

/// A file of the scene as it was read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetInfo {
    pub id: String,
    pub path: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

/// The base scene as generated from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneInfo {
    /// The drawing's document revision (SHA-256 of its bytes).
    pub drawing_sha256: String,
    /// The drawing's display revision (SDK rendition id).
    pub rendition: String,
    /// SHA-256 of the base contract file's bytes.
    pub contract_file_sha256: String,
    /// SHA-256 of the bound base contract (`base.contract.json`).
    pub contract_sha256: String,
    pub frame_id: String,
    pub unit: String,
    pub y_axis: String,
    pub scale: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<Calibration>,
}

/// A property that is not modelled, said so instead of dropped.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Omitted {
    pub name: String,
    pub reason: String,
}

/// The physical model as the adapter runs it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhysicsInfo {
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_version: Option<String>,
    /// Properties the adapter models from the contract.
    pub modelled: Vec<String>,
    /// Properties asked for or present in the world that it does not.
    pub omitted: Vec<Omitted>,
}

/// The controller (the policy under test).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyInfo {
    pub kind: String,
    pub firmware: String,
    pub build: String,
}

/// An expectation and its kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectationInfo {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
}

/// How cases are judged.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvaluationInfo {
    pub expectations: Vec<ExpectationInfo>,
    pub judged_by: String,
    /// Always false: no picture or visual similarity decides an outcome.
    pub visual_similarity: bool,
}

/// What the runs were made on and how.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    pub adapter: TraceAdapter,
    pub policy: PolicyInfo,
    pub physics: PhysicsInfo,
    pub initial: Pose,
    pub clock: Clock,
    pub output_formats: Vec<String>,
    pub assets: Vec<AssetInfo>,
    pub evaluation: EvaluationInfo,
}

/// A parameter as resolved against the base scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParameterInfo {
    pub id: String,
    pub kind: String,
    pub effect: String,
    pub unit: String,
    pub base: f64,
    pub range: [f64; 2],
    pub levels: Vec<f64>,
    pub resolution: f64,
    pub integer: bool,
}

/// Counts of one expectation's verdicts over the counted cases.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectationCount {
    pub pass: usize,
    pub fail: usize,
    pub unknown: usize,
    /// Cases that did not run (invalid or excluded): still in the total.
    pub not_run: usize,
}

/// Counts over the generated and proposed cases. Every case is counted
/// once, so `pass + fail + invalid + excluded + incomplete == total`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetSummary {
    pub total: usize,
    pub generated: usize,
    pub proposed: usize,
    pub pass: usize,
    pub fail: usize,
    pub invalid: usize,
    pub excluded: usize,
    pub incomplete: usize,
    /// Cases that ran on the adapter.
    pub runs: usize,
    pub expectations: BTreeMap<String, ExpectationCount>,
    /// Shrunk cases, listed in `cases.jsonl` but not counted above.
    pub shrunk: usize,
}

/// Which cases falsify an expectation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Falsification {
    pub expectation: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub cases: Vec<String>,
    /// The parameters varied in those cases.
    pub parameters: Vec<String>,
    /// The shrunk case, when the search made one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimal: Option<String>,
}

/// What the search did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchInfo {
    pub shrink: bool,
    pub max_trials: u32,
    pub max_steps: u32,
    pub trials: u32,
    pub note: String,
}

/// The generator that made the dataset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeneratorInfo {
    pub name: String,
    pub version: String,
    /// The docsvg build that ran it.
    pub build: String,
    pub strategy: Strategy,
    pub seed: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

/// A file of the dataset and its hash.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEntry {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

/// What a regeneration or a replay promises.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetReproducibility {
    pub requires: Vec<String>,
    pub limits: Vec<String>,
}

/// `manifest.json`: everything needed to say what the dataset is, how it
/// was made and whether its files are the ones written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Always [`super::DATASET_FORMAT`].
    pub format: String,
    pub version: String,
    pub spec_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// SHA-256 of `spec.json`.
    pub spec_sha256: String,
    pub generator: GeneratorInfo,
    pub scene: SceneInfo,
    pub environment: Environment,
    pub parameters: Vec<ParameterInfo>,
    pub summary: DatasetSummary,
    pub falsifications: Vec<Falsification>,
    pub search: SearchInfo,
    pub files: Vec<FileEntry>,
    pub reproducibility: DatasetReproducibility,
}

impl Manifest {
    /// The manifest as pretty JSON with a final newline.
    ///
    /// # Errors
    ///
    /// Never in practice.
    pub fn to_json(&self) -> serde_json::Result<String> {
        pretty(self)
    }
}

pub(crate) fn pretty(value: &impl Serialize) -> serde_json::Result<String> {
    serde_json::to_string_pretty(value).map(|mut text| {
        text.push('\n');
        text
    })
}

/// A case as replayed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayCase {
    pub id: String,
    pub recorded_status: CaseStatus,
    /// `replay` (the dataset's own trace judged again), `external` (a trace
    /// from another runner) or `not_run`.
    pub origin: String,
    /// Whether the case's contract made again from `base.contract.json`
    /// and its adopted values is the one recorded: `same`, `different` or
    /// `not_made`.
    pub contract: String,
    /// Whether the changes made again are the ones recorded.
    pub changes_match: bool,
    /// The status judged now, when a trace was judged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<CaseStatus>,
    /// For a replay, whether the result bytes are the recorded ones:
    /// `same`, `different`; `compared_verdicts` for an external trace.
    pub result: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_sha256: Option<String>,
    /// Expectations whose verdict differs from the recorded one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verdicts_changed: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refusals: Vec<Refusal>,
}

/// Counts of a replay.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplaySummary {
    pub cases: usize,
    pub judged: usize,
    pub same: usize,
    pub different: usize,
    pub not_run: usize,
    pub missing_trace: usize,
}

/// The result of reading a dataset back and judging its traces again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayReport {
    /// Always [`super::REPLAY_FORMAT`].
    pub format: String,
    pub version: String,
    pub spec_id: String,
    pub manifest_sha256: String,
    /// `replay` or `external`.
    pub origin: String,
    /// `checked` when the drawing was compared with the recorded revision.
    pub scene_check: String,
    pub files_checked: usize,
    pub refusals: Vec<Refusal>,
    pub cases: Vec<ReplayCase>,
    pub summary: ReplaySummary,
    pub note: String,
}

impl ReplayReport {
    /// True when nothing was refused and every judged case matched.
    #[must_use]
    pub fn consistent(&self) -> bool {
        self.refusals.is_empty()
            && self.summary.different == 0
            && self
                .cases
                .iter()
                .all(|case| case.contract != "different" && case.changes_match)
    }
}
