//! The binding contract: what a drawing element means in the field, what
//! an observation says, and what a re-observation request and its result
//! carry. `schemas/observation-binding-1.0.schema.json` describes the JSON.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::sdk::Selector;

/// What the binding document's `format` field holds.
pub const FORMAT: &str = "document-svg/observation-binding";
/// What an evaluation's `format` field holds.
pub const STATE_FORMAT: &str = "document-svg/binding-state";
/// What a re-observation ledger's `format` field holds.
pub const LEDGER_FORMAT: &str = "document-svg/reobserve-ledger";
/// The contract version this crate writes; a document with another major
/// version is refused.
pub const VERSION: &str = "1.0";

/// The bindings of one drawing: which element stands for which equipment
/// and data point, how readings are shown and judged, and the revisions of
/// each of those.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindingDocument {
    pub format: String,
    pub version: String,
    /// The revision of this set of bindings; it goes up whenever a binding
    /// changes, including when they are carried to a new drawing.
    pub binding_revision: u64,
    /// The namespace equipment ids belong to, such as a plant or site.
    /// Observations from another site are never bound, even when an
    /// equipment id is the same.
    pub site: String,
    pub drawing: DrawingRef,
    #[serde(default)]
    pub view: ViewSettings,
    pub bindings: Vec<EquipmentBinding>,
}

/// The drawing the bindings were made on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrawingRef {
    /// The SDK document id the drawing is indexed under; the same drawing
    /// keeps it across revisions.
    pub document_id: String,
    /// SHA-256 of the drawing file the selectors were made on. Another hash
    /// means another revision (or another drawing): the bindings are stale
    /// until they are re-anchored.
    pub source_sha256: String,
    /// The SDK rendition (converter version and options), when the
    /// selectors depend on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendition_id: Option<String>,
    /// The revision printed on the drawing, such as `Rev B`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// How readings are chosen, judged and shown. It has its own revision, so a
/// changed threshold is told apart from a new reading.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewSettings {
    pub revision: String,
    /// A reading older than this, in seconds, is stale.
    #[serde(default = "default_stale_after")]
    pub stale_after_seconds: u64,
    /// An observation time this far past the evaluation time is not
    /// trusted: the observation is set aside as `future_timestamp`.
    #[serde(default = "default_clock_skew")]
    pub max_clock_skew_seconds: u64,
    /// BCP 47 locale for numbers on the overlay. Default `en`.
    #[serde(default = "default_locale")]
    pub locale: String,
}

fn default_stale_after() -> u64 {
    3_600
}

fn default_clock_skew() -> u64 {
    300
}

fn default_locale() -> String {
    "en".into()
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self {
            revision: "1".into(),
            stale_after_seconds: default_stale_after(),
            max_clock_skew_seconds: default_clock_skew(),
            locale: default_locale(),
        }
    }
}

/// What a reading is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueKind {
    /// A number in a unit, such as a pressure.
    #[default]
    Number,
    /// One of a list of states, such as `open` or `closed`.
    State,
}

/// The normal range of a number, in the binding's unit. Either end may be
/// left open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedRange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

impl ExpectedRange {
    #[must_use]
    pub fn contains(&self, value: f64) -> bool {
        self.min.is_none_or(|min| value >= min) && self.max.is_none_or(|max| value <= max)
    }
}

/// Why an element is taken to be a piece of equipment, and whether a
/// person has confirmed it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MappingBasis {
    /// `tag-text`, `manual`, `ledger-import`, `reanchored` or a client's own.
    pub method: String,
    /// True when a person has confirmed the mapping. Re-observation
    /// requests for an unconfirmed mapping are held back.
    pub confirmed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Left on a binding that could not be carried to a new drawing revision
/// on its own: a person has to choose the element again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnchorReview {
    /// `orphaned` or `ambiguous`.
    pub status: String,
    /// The drawing hash the binding last resolved on.
    pub from_sha256: String,
    /// For an ambiguous binding: the element ids of each place it could be.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// One drawing element bound to one data point of one piece of equipment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EquipmentBinding {
    pub binding_id: String,
    /// The equipment ledger id, such as `P-101`.
    pub equipment_id: String,
    /// The instrument or data point, such as `PG-101`.
    pub point_id: String,
    #[serde(default = "first_page")]
    pub page_id: String,
    /// Where the element is, as SDK selectors (alternatives in order of
    /// preference). An instrument tag as a `TextQuoteSelector` survives
    /// redrawing best.
    pub selectors: Vec<Selector>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub kind: ValueKind,
    /// The unit readings are shown and judged in. Required for numbers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Decimals shown. Default: as read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<ExpectedRange>,
    /// The states a `state` reading may take.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub states: Vec<String>,
    /// The states that are normal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expected_states: Vec<String>,
    /// Overrides the view's staleness threshold for this point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_after_seconds: Option<u64>,
    /// The capability a re-observation needs from whatever carries it out,
    /// such as `gauge-photo` or `digital-read`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observe_with: Option<String>,
    pub basis: MappingBasis,
    /// Starts at 1 and goes up whenever this mapping changes.
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_review: Option<AnchorReview>,
}

fn first_page() -> String {
    "page-0001".into()
}

/// Where an observation's value comes from. Kept with the value all the
/// way to the overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    /// A calibrated sensor or instrument measured it.
    Measured,
    /// A digital device reported it (a display or controller read out).
    DeviceReported,
    /// Estimated from an image, for example by a model reading a dial.
    Inferred,
    /// A person entered it.
    Manual,
}

impl Provenance {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Provenance::Measured => "measured",
            Provenance::DeviceReported => "device_reported",
            Provenance::Inferred => "inferred",
            Provenance::Manual => "manual",
        }
    }
}

/// Whether the reading could be taken. Anything but `ok` carries no value,
/// and is never shown as zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadStatus {
    #[default]
    Ok,
    /// Read, but the reading could not be made out.
    Unreadable,
    /// No picture was taken or it was lost.
    NoImage,
    /// Reflection or glare hid the reading.
    Glare,
    /// Something was in the way.
    Occluded,
    /// The instrument was not found where it was expected.
    TargetNotFound,
    /// A value was read but its unit could not be told.
    UnitUnknown,
}

/// How far the observation time can be trusted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockStatus {
    /// The observer's clock was synchronised.
    Synced,
    /// It was known not to be: `observed_at` is not used for ordering.
    Unsynced,
    /// Not said.
    #[default]
    Unknown,
}

/// A picture or file an observation rests on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    /// `image`, `video`, `raw` or a client's own.
    pub kind: String,
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// For a recording (`sha256` is the recording's): where the stretch the
    /// observation rests on starts, in seconds from the recording's start.
    /// The recording itself is never embedded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_seconds: Option<f64>,
    /// For a recording: where the stretch ends, not before `start_seconds`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_seconds: Option<f64>,
}

impl Evidence {
    /// The stretch of a recording this evidence names, when it names one
    /// with `0 <= start <= end`.
    #[must_use]
    pub fn time_range(&self) -> Option<(f64, f64)> {
        match (self.start_seconds, self.end_seconds) {
            (Some(start), Some(end))
                if start.is_finite() && end.is_finite() && 0.0 <= start && start <= end =>
            {
                Some((start, end))
            }
            _ => None,
        }
    }
}

/// What produced an observation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationSource {
    /// The adapter, such as `fake` or `recorded`.
    pub adapter: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// The reading model, for inferred values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

/// One observation of one data point: one line of an observation JSONL
/// stream.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub observation_id: String,
    /// The equipment namespace. When given it must be the binding's site.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    pub equipment_id: String,
    pub point_id: String,
    /// When the picture was taken or the value measured (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    /// When it reached the system that recorded it (RFC 3339).
    pub received_at: String,
    #[serde(default)]
    pub clock: ClockStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Evidence>,
    /// A number, or a state as text. Absent or null when nothing was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default)]
    pub status: ReadStatus,
    pub provenance: Provenance,
    /// As the producer gave it. Reading confidence, reported apart from the
    /// threshold evaluation; not a probability unless the producer says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ObservationSource>,
    /// The re-observation request this answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// Remarks kept with the observation, such as a sound heard in the
    /// recording or why a reading was not taken. Never a value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// Why an element needs a new observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestReason {
    Missing,
    Unreadable,
    UnitMismatch,
    Stale,
    OutOfRange,
    UnexpectedState,
}

impl RequestReason {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            RequestReason::Missing => "missing",
            RequestReason::Unreadable => "unreadable",
            RequestReason::UnitMismatch => "unit_mismatch",
            RequestReason::Stale => "stale",
            RequestReason::OutOfRange => "out_of_range",
            RequestReason::UnexpectedState => "unexpected_state",
        }
    }
}

/// Whether a request may be handed to an executor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dispatch {
    Ready,
    /// Held back: see `held_because`.
    Held,
}

/// What a re-observation should bring back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Needed {
    pub kind: ValueKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability: Option<String>,
}

/// A request for a new observation of one bound point. It asks for an
/// observation only: it never commands equipment, and moving a robot to
/// take it is the executor's business.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReobserveRequest {
    /// The same binding, revision, reason and latest observation always
    /// give the same id, so a repeated evaluation repeats the request
    /// instead of adding one.
    pub request_id: String,
    pub site: String,
    pub binding_id: String,
    pub equipment_id: String,
    pub point_id: String,
    pub reason: RequestReason,
    pub needed: Needed,
    /// The binding revision the request was made for: a result for another
    /// revision does not answer it.
    pub expected_binding_revision: u64,
    pub drawing_sha256: String,
    /// The observation that prompted it, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basis_observation_id: Option<String>,
    /// The latest observations of the point, newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_observation_ids: Vec<String>,
    pub dispatch: Dispatch,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_because: Vec<String>,
}

/// How a re-observation ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultStatus {
    /// Observed; see `observation_ids`.
    Completed,
    /// Not carried out (cancelled, out of time, not allowed).
    NotPerformed,
    TargetNotFound,
    Unreadable,
    /// The executor cannot make that kind of observation.
    CapabilityUnavailable,
    Failed,
}

/// What an executor reports for a request. A result sent twice is one
/// result; the ledger keeps every distinct one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReobserveResult {
    pub request_id: String,
    /// The executor's own id for this report, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_id: Option<String>,
    pub status: ResultStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub observation_ids: Vec<String>,
    pub reported_at: String,
    /// The binding revision the executor worked from, if it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor: Option<String>,
}
