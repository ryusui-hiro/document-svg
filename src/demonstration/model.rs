//! What a person sets up, what a model answers and what is reported, as
//! written in JSON.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::motion::video::FindingsOrigin;
use crate::sdk::recipe::units::Quantity;
use crate::workcard::Action;

/// What a demonstration is about, written by a person before a model looks
/// at it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    /// Always [`super::SETUP_SCHEMA`].
    pub schema: String,
    pub schema_version: String,
    pub card_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The camera the demonstration was recorded with, as its calibration
    /// names it.
    #[serde(default = "camera")]
    pub camera_id: String,
    /// Who may release the holds the draft puts on steps.
    #[serde(default = "operator")]
    pub release_role: String,
    pub documents: Vec<SetupDocument>,
    pub objects: Vec<SetupObject>,
    #[serde(default)]
    pub locations: Vec<SetupLocation>,
    #[serde(default)]
    pub limits: Vec<Limit>,
}

fn camera() -> String {
    "camera".into()
}

fn operator() -> String {
    "operator".into()
}

/// A document steps can quote, by role.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupDocument {
    pub role: String,
    pub document_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Where a document says something.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// The role of the document.
    pub document: String,
    /// Its words there.
    pub quote: String,
    /// The page, from 1. Needed when the document has several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<usize>,
}

/// Something the task handles.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupObject {
    pub id: String,
    pub label: String,
    /// `part`, `fixture`, `tool` or another word.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    /// What limits are compared with, such as its mass.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, Property>,
}

/// A property of an object. With a source the number has to be in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Property {
    pub value: f64,
    pub unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
}

/// A place objects go to, such as a slot of a tray.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupLocation {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitOp {
    AtMost,
    AtLeast,
}

/// A limit of the work standard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    pub id: String,
    /// A property of the object, a parameter of the step, or `duration`:
    /// how long the step takes in the recording, in seconds.
    pub parameter: String,
    pub op: LimitOp,
    pub value: f64,
    pub unit: String,
    /// The actions it holds for. Empty: all of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<Action>,
    pub source: Source,
}

/// The steps a model saw in one recording of a demonstration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Steps {
    /// Always [`super::STEPS_SCHEMA`].
    pub schema: String,
    pub schema_version: String,
    /// SHA-256 of the setup's file.
    pub setup_sha256: String,
    /// The recording watched, as its frames' folder names it.
    pub video_id: String,
    pub revision: String,
    #[serde(default)]
    pub origin: FindingsOrigin,
    pub steps: Vec<Step>,
}

/// One step as a model describes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub id: String,
    pub text: String,
    pub start_seconds: f64,
    pub end_seconds: f64,
    /// `None` when no action of a work card is what the person did.
    pub action: Option<Action>,
    /// An object id of the setup.
    pub object: Option<String>,
    /// A location id of the setup.
    pub destination: Option<String>,
    #[serde(default)]
    pub parameters: Vec<StepParameter>,
    #[serde(default)]
    pub grounds: Vec<StepGround>,
    pub sketch: Option<StepSketch>,
    /// As the model gave it; not a probability.
    #[serde(default)]
    pub confidence: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepParameter {
    pub name: String,
    pub value: f64,
    pub unit: String,
}

/// Words of a document a step rests on, and the numbers it takes from them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepGround {
    /// What it says for the step.
    pub text: String,
    /// The role of the document.
    pub document: String,
    pub quote: String,
    pub page: Option<usize>,
    #[serde(default)]
    pub values: Vec<GroundValue>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroundValue {
    pub value: f64,
    pub unit: Option<String>,
}

/// Where in a frame the step happens. Every coordinate is a fraction of the
/// frame's width and height from its top left corner.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepSketch {
    /// The `timestamp_seconds` of a frame that was shown.
    pub frame_seconds: f64,
    /// `[left, top, right, bottom]`.
    pub object_box: Option<[f64; 4]>,
    pub destination_box: Option<[f64; 4]>,
    pub arrow: Option<StepArrow>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepArrow {
    pub from: [f64; 2],
    pub to: [f64; 2],
}

/// What became of a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Drafted,
    Unconfirmed,
    Unmapped,
    Rejected,
}

impl StepStatus {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Drafted => "drafted",
            Self::Unconfirmed => "unconfirmed",
            Self::Unmapped => "unmapped",
            Self::Rejected => "rejected",
        }
    }

    /// Whether the step is on the card.
    #[must_use]
    pub fn on_card(self) -> bool {
        matches!(self, Self::Drafted | Self::Unconfirmed)
    }
}

/// Why a step is not simply drafted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reason {
    pub code: String,
    pub message: String,
    /// The status this reason alone gives the step.
    pub status: StepStatus,
}

/// A quote of a step, looked up in its document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckedGround {
    pub document: String,
    pub quote: String,
    /// As `docsvg annotate verify-answer` names it: `supported`,
    /// `quote_not_found`, `number_mismatch` and so on.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The annotation of it in the document's sidecar, when it was found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation: Option<String>,
}

/// A limit laid against a step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckedLimit {
    pub limit: String,
    /// `property`, `parameter` or `recording`: where the value is from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Quantity>,
    /// `within`, `broken` or `not_checked`.
    pub status: String,
}

/// How a step's sketch lies to the keepout areas.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceStatus {
    /// Every sampled point of the sketch is outside every keepout area.
    Clear,
    Keepout,
    NotChecked,
}

/// The sketch made for a step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftedSketch {
    pub file: String,
    pub overlay: String,
    pub frame_seconds: f64,
    pub frame_sha256: String,
    pub content_hash: String,
    /// `proposed`, or `rejected` with the step.
    pub review: String,
    pub place: PlaceStatus,
    /// The keepout areas it reaches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keepouts: Vec<String>,
}

/// One step of the answer and what became of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckedStep {
    pub id: String,
    pub text: String,
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub action: Option<Action>,
    pub object: Option<String>,
    pub destination: Option<String>,
    pub confidence: Option<f64>,
    pub status: StepStatus,
    pub reasons: Vec<Reason>,
    pub grounds: Vec<CheckedGround>,
    pub limits: Vec<CheckedLimit>,
    pub sketch: Option<DraftedSketch>,
    /// The holds it waits behind on the card.
    pub holds: Vec<String>,
}

/// The keepout areas sketches were compared with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeepoutCheck {
    pub calibration_id: String,
    pub calibration_revision: String,
    pub frame_id: String,
    pub map_geometry_revision: String,
    /// Metres kept from every area.
    pub clearance: f64,
    pub areas: Vec<String>,
}

/// The draft card, or why there is none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardOutcome {
    /// `draft`, `no_step` (none is left) or `inconsistent`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
}

/// A document the quotes were looked up in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckedDocument {
    pub role: String,
    pub document_id: String,
    pub source_sha256: String,
    pub annotations: String,
}

/// `report.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    /// Always [`super::REPORT_SCHEMA`].
    pub schema: String,
    pub schema_version: String,
    pub setup_sha256: String,
    pub video_id: String,
    pub revision: String,
    pub origin: FindingsOrigin,
    pub documents: Vec<CheckedDocument>,
    /// `None`: no calibration and map were given, so no place was checked.
    pub keepout: Option<KeepoutCheck>,
    pub card: CardOutcome,
    pub steps: Vec<CheckedStep>,
    pub notes: Vec<String>,
}

impl Report {
    #[must_use]
    pub fn count(&self, status: StepStatus) -> usize {
        self.steps.iter().filter(|s| s.status == status).count()
    }
}
