//! What a model answers and what a test reports, as written in JSON.

use serde::{Deserialize, Serialize};

use crate::motion::video::FindingsOrigin;
use crate::robotlog::PoseRecord;
use crate::simtest::Verdict;

/// A model's hypotheses about one recording of a failed run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hypotheses {
    /// Always [`super::HYPOTHESES_SCHEMA`].
    pub schema: String,
    pub schema_version: String,
    /// The counterexample specification whose variables are named, and the
    /// SHA-256 of its file.
    pub spec_id: String,
    pub spec_sha256: String,
    /// The recording watched, as its reads name it.
    pub video_id: String,
    pub revision: String,
    #[serde(default)]
    pub origin: FindingsOrigin,
    pub failure: Failure,
    pub hypotheses: Vec<Hypothesis>,
}

/// The failure as seen in the recording.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Failure {
    /// The second of the recording at which it shows.
    pub at_seconds: f64,
    /// The expectations of the simtest contract the run did not meet.
    pub expectations: Vec<String>,
    pub text: String,
}

/// One condition that would explain the failure.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hypothesis {
    pub id: String,
    /// What is thought to have happened, in words.
    pub text: String,
    /// The variable of the specification; `None` when it has none for this.
    pub variable: Option<String>,
    /// The value it would have had, in the variable's unit; `None` tries the
    /// specification's own levels.
    pub value: Option<f64>,
    pub evidence: Vec<Evidence>,
    /// As the model gave it; not a probability.
    #[serde(default)]
    pub confidence: Option<f64>,
}

/// What a hypothesis rests on: a returned frame, or an entry of the
/// firmware trace index.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    /// The `timestamp_seconds` of a returned frame.
    pub frame_seconds: Option<f64>,
    /// An operation or span of the index.
    pub trace_id: Option<String>,
    pub text: String,
}

/// What became of a hypothesis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Reproduced,
    NotReproduced,
    Inexpressible,
    Untested,
}

impl Outcome {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Reproduced => "reproduced",
            Self::NotReproduced => "not_reproduced",
            Self::Inexpressible => "inexpressible",
            Self::Untested => "untested",
        }
    }
}

/// Evidence looked up again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckedEvidence {
    pub frame_seconds: Option<f64>,
    pub trace_id: Option<String>,
    pub text: String,
    /// `found`, `not_shown` (no returned frame has that second),
    /// `not_in_trace`, `no_trace` (no index was given) or `empty`.
    pub status: String,
    /// The frame's copy in the report's folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<String>,
}

/// The variable a hypothesis names, as the specification declares it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VariableInfo {
    pub id: String,
    pub kind: String,
    pub unit: String,
    pub base: f64,
    pub range: [f64; 2],
}

/// Counts over the cases that change the variable.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseCounts {
    pub total: usize,
    /// Fail every expectation the recording fails.
    pub reproducing: usize,
    /// Ran and were judged, and do not.
    pub other: usize,
    /// Did not run, or left one of those expectations unknown.
    pub not_judged: usize,
}

/// Where the failure begins, on the way from the base value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Threshold {
    pub expectation: String,
    /// The value nearest to the base found to fail, and the one nearest to
    /// that found to hold.
    pub fails_at: f64,
    pub holds_at: f64,
    pub unit: String,
}

/// A hypothesis and what trying it gave.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tested {
    pub id: String,
    pub text: String,
    pub outcome: Outcome,
    /// Why, as a code: `failure_reproduced`, `failure_absent`,
    /// `failure_partly`, `no_variable`, `unknown_variable`,
    /// `outside_range`, `not_integer`, `base_value`, `no_case_judged`.
    pub reason: String,
    pub message: String,
    /// The variable as given, whether or not the specification has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variable: Option<VariableInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    pub evidence: Vec<CheckedEvidence>,
    /// Whether any of it was found.
    pub evidence_found: bool,
    pub cases: CaseCounts,
    /// The reproducing case nearest to the value given, and its value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case_value: Option<f64>,
    /// Whether the value given reproduces it, not only one near it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_value: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thresholds: Vec<Threshold>,
    /// Folder of the counterexample dataset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<Comparison>,
    /// Why there is no comparison of a reproduced one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison_missing: Option<String>,
}

/// How seconds of the recording become seconds of the simulation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alignment {
    /// `start`: a person gave the second the run starts. `failure`: the two
    /// failures were laid on each other.
    pub basis: String,
    /// The second of the recording that is second 0 of the simulation.
    pub offset_seconds: f64,
    /// When each fails, in seconds of the simulation.
    pub simulated_failure_seconds: f64,
    /// Recorded less simulated; none when laid on each other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_difference_seconds: Option<f64>,
}

/// The recorded half of a pair.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordedSide {
    pub seconds: f64,
    pub frame: String,
    pub sha256: String,
    /// In the map frame, as the read recorded it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose: Option<PoseRecord>,
    /// On the contract's frame, through the calibrated map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f64; 2]>,
}

/// The simulated half.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimulatedSide {
    pub seconds: f64,
    pub frame: String,
    pub sha256: String,
    /// On the contract's frame.
    pub position: [f64; 2],
    pub state: String,
}

/// A recorded and a simulated frame of the same second.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    pub recorded: RecordedSide,
    pub simulated: SimulatedSide,
    /// Between the two positions, in frame units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance_missing: Option<String>,
}

/// The recording and a reproducing case, side by side.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    pub alignment: Alignment,
    /// The still scene and the motion `docsvg motion read` draws it with.
    pub scene: String,
    pub motion: String,
    /// Identifies that motion as a video.
    pub video_id: String,
    /// Every pair on one sheet.
    pub sheet: String,
    /// The unit of positions and distances.
    pub unit: String,
    pub pairs: Vec<Pair>,
    /// Returned frames before or after the simulated run.
    pub outside_run: usize,
    /// Frames left out over [`super::MAX_PAIRS`], those furthest from the
    /// failure.
    pub left_out: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// The recording a report is about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordingInfo {
    pub video_id: String,
    pub revision: String,
    /// `robotlog` or `frames`.
    pub kind: String,
    pub frames: usize,
    /// Reads of another recording, left out.
    pub reads_ignored: usize,
}

/// An expectation in the base scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaseVerdict {
    pub expectation: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub verdict: Verdict,
    /// Whether the recording fails it.
    pub observed_to_fail: bool,
}

/// A file of the report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportFile {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

/// `report.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    /// Always [`super::REPORT_SCHEMA`].
    pub schema: String,
    pub schema_version: String,
    /// What the outcomes mean and do not.
    pub meaning: String,
    pub spec_id: String,
    pub spec_sha256: String,
    pub drawing_sha256: String,
    pub contract_sha256: String,
    pub adapter: String,
    pub recording: RecordingInfo,
    /// The run of the firmware trace index, when one was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_run_id: Option<String>,
    pub origin: FindingsOrigin,
    pub failure: Failure,
    /// `model`, or `person` when the expectations were given to the test.
    pub expectations_from: String,
    pub base: Vec<BaseVerdict>,
    pub hypotheses: Vec<Tested>,
    /// Every other file of the folder.
    pub files: Vec<ReportFile>,
}

impl Report {
    /// The hypothesis with this id.
    #[must_use]
    pub fn hypothesis(&self, id: &str) -> Option<&Tested> {
        self.hypotheses.iter().find(|tested| tested.id == id)
    }

    #[must_use]
    pub fn count(&self, outcome: Outcome) -> usize {
        self.hypotheses
            .iter()
            .filter(|tested| tested.outcome == outcome)
            .count()
    }
}
