//! Applying observations to a bound drawing: which reading is current for
//! each point, what state it is in, and which points need a new
//! observation and why.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::model::{
    BindingDocument, ClockStatus, Dispatch, EquipmentBinding, Evidence, ExpectedRange, FORMAT,
    Needed, Observation, ObservationSource, Provenance, ReadStatus, ReobserveRequest,
    RequestReason, STATE_FORMAT, VERSION, ValueKind,
};
use super::units;
use crate::sdk::geometry::Rect;
use crate::sdk::{
    Annotation, AnnotationResolution, Body, DocumentManifest, ElementIndex, Origin, OriginType,
    ResolutionStatus, Review, ReviewStatus, Target,
};

/// The state of one bound point. Only `ok`, `out_of_range`,
/// `unexpected_state` and `stale` carry a value; the others are told apart
/// from any value, and none of them is ever shown as zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointState {
    Ok,
    OutOfRange,
    UnexpectedState,
    Stale,
    Missing,
    Unreadable,
    UnitMismatch,
    /// The element could not be found on this drawing, or only ambiguously,
    /// or the binding was made on another revision.
    Unresolved,
}

impl PointState {
    pub const NAMES: [&'static str; 8] = [
        "ok",
        "out_of_range",
        "unexpected_state",
        "stale",
        "missing",
        "unreadable",
        "unit_mismatch",
        "unresolved",
    ];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            PointState::Ok => "ok",
            PointState::OutOfRange => "out_of_range",
            PointState::UnexpectedState => "unexpected_state",
            PointState::Stale => "stale",
            PointState::Missing => "missing",
            PointState::Unreadable => "unreadable",
            PointState::UnitMismatch => "unit_mismatch",
            PointState::Unresolved => "unresolved",
        }
    }

    fn reason(self) -> Option<RequestReason> {
        match self {
            PointState::Ok | PointState::Unresolved => None,
            PointState::OutOfRange => Some(RequestReason::OutOfRange),
            PointState::UnexpectedState => Some(RequestReason::UnexpectedState),
            PointState::Stale => Some(RequestReason::Stale),
            PointState::Missing => Some(RequestReason::Missing),
            PointState::Unreadable => Some(RequestReason::Unreadable),
            PointState::UnitMismatch => Some(RequestReason::UnitMismatch),
        }
    }
}

/// Which time put an observation in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeBasis {
    /// Its observation time, from a clock not known to be wrong.
    Observed,
    /// Its arrival: no observation of the point had a usable observation
    /// time.
    Received,
}

/// Where a binding's element is on the drawing being evaluated.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnchorState {
    pub status: ResolutionStatus,
    /// The resolved region in page points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    /// For display only: the smallest drawn symbol that holds the resolved
    /// region (the circle around a gauge tag, say), when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlight: Option<Rect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// The observation a state rests on, with its provenance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ObservationRef {
    pub observation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    pub received_at: String,
    pub time_basis: TimeBasis,
    pub clock: ClockStatus,
    pub provenance: Provenance,
    pub read_status: ReadStatus,
    /// The value and unit as observed, before any conversion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Evidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ObservationSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// The observation's own notes, such as sounds heard in a recording.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// The newest observation that gave a usable value, kept beside a current
/// reading that did not.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LastValid {
    pub observation_id: String,
    pub value: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    pub provenance: Provenance,
}

/// One binding after the observations were applied.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BindingState {
    pub binding_id: String,
    pub equipment_id: String,
    pub point_id: String,
    pub page_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub binding_revision: u64,
    pub anchor: AnchorState,
    /// `unresolved` when the anchor is not resolved, else `reading`.
    pub state: PointState,
    /// The state from the observations alone.
    pub reading: PointState,
    /// Every condition found, such as `stale` and `out_of_range` together.
    pub flags: Vec<PointState>,
    /// The current value in the binding's unit (a number) or a state.
    /// Absent unless `reading` is `ok`, `out_of_range`,
    /// `unexpected_state` or `stale`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// The text the overlay writes.
    pub display: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<ObservationRef>,
    /// Seconds between the observation and the evaluation time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_seconds: Option<f64>,
    pub stale_after_seconds: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<ExpectedRange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expected_states: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_valid: Option<LastValid>,
    /// Observations that arrived after the one used but were made before
    /// it: arrival order did not decide.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arrived_late: Vec<String>,
    /// Observations of this point that were considered.
    pub observation_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// An observation that was not applied, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetAside {
    pub observation_id: String,
    /// `foreign_site`, `unbound`, `invalid_received_at`,
    /// `conflicting_duplicate`, `future_timestamp` or `after_evaluation_time`.
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// The drawing the bindings were checked against.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawingCheck {
    pub document_id: String,
    pub expected_sha256: String,
    pub actual_sha256: String,
    /// `current`, `changed` (another revision or another drawing: re-anchor
    /// the bindings) or `other_document`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_revision: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Generator {
    pub name: String,
    pub version: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub bindings: usize,
    /// Bindings per state.
    pub states: BTreeMap<String, usize>,
    pub observations_applied: usize,
    pub observations_set_aside: usize,
    pub duplicate_observations: usize,
    pub requests_ready: usize,
    pub requests_held: usize,
}

/// The result of applying observations to a bound drawing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Evaluation {
    pub format: String,
    pub version: String,
    pub generator: Generator,
    /// The time readings were judged at (RFC 3339).
    pub evaluated_at: String,
    /// `given`, or `latest_received` when no time was given.
    pub evaluated_at_source: String,
    pub site: String,
    pub binding_revision: u64,
    pub view_revision: String,
    pub drawing: DrawingCheck,
    pub summary: Summary,
    pub states: Vec<BindingState>,
    pub requests: Vec<ReobserveRequest>,
    pub set_aside: Vec<SetAside>,
    pub notes: Vec<String>,
}

/// Choices for [`evaluate`].
#[derive(Clone, Debug, Default)]
pub struct EvaluateOptions {
    /// The time readings are judged at (RFC 3339). Default: the latest
    /// `received_at` of the observations. Observations received after it
    /// are left out, so a recorded stream can be replayed to any moment.
    pub now: Option<String>,
    /// What the executor of re-observations can do. When given, a request
    /// needing anything else is held.
    pub capabilities: Option<Vec<String>>,
}

/// A problem with a binding document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// `error` or `warning`.
    pub severity: String,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_id: Option<String>,
    pub message: String,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.binding_id {
            Some(id) => write!(
                formatter,
                "{} {} ({id}): {}",
                self.severity, self.code, self.message
            ),
            None => write!(
                formatter,
                "{} {}: {}",
                self.severity, self.code, self.message
            ),
        }
    }
}

fn finding(severity: &str, code: &str, binding: Option<&str>, message: String) -> Finding {
    Finding {
        severity: severity.into(),
        code: code.into(),
        binding_id: binding.map(str::to_string),
        message,
    }
}

/// Checks a binding document on its own: its format and version, unique
/// ids, one binding per data point, units this crate converts, ranges and
/// states. Errors make [`evaluate`] refuse the document; warnings do not.
#[must_use]
pub fn check_document(document: &BindingDocument) -> Vec<Finding> {
    let mut findings = Vec::new();
    let error = |code: &str, binding: Option<&str>, message: String| {
        finding("error", code, binding, message)
    };
    if document.format != FORMAT {
        findings.push(error(
            "format",
            None,
            format!("format is {:?}, not {FORMAT:?}", document.format),
        ));
    }
    if document.version.split('.').next() != VERSION.split('.').next() {
        findings.push(error(
            "version",
            None,
            format!("version {} is not {VERSION}", document.version),
        ));
    }
    for (name, value) in [
        ("site", &document.site),
        ("drawing.document_id", &document.drawing.document_id),
        ("drawing.source_sha256", &document.drawing.source_sha256),
    ] {
        if value.trim().is_empty() {
            findings.push(error("empty", None, format!("{name} is empty")));
        }
    }
    let mut ids = BTreeSet::new();
    let mut points: HashMap<(&str, &str), &str> = HashMap::new();
    for binding in &document.bindings {
        let id = Some(binding.binding_id.as_str());
        if binding.binding_id.trim().is_empty()
            || binding.equipment_id.trim().is_empty()
            || binding.point_id.trim().is_empty()
        {
            findings.push(error(
                "empty",
                id,
                "binding_id, equipment_id and point_id must not be empty".into(),
            ));
        }
        if !ids.insert(binding.binding_id.as_str()) {
            findings.push(error(
                "duplicate_binding",
                id,
                "another binding has this id".into(),
            ));
        }
        let key = (binding.equipment_id.as_str(), binding.point_id.as_str());
        if let Some(other) = points.insert(key, binding.binding_id.as_str()) {
            findings.push(error(
                "duplicate_point",
                id,
                format!(
                    "{} {} is bound by {other} too; one data point has one element",
                    binding.equipment_id, binding.point_id
                ),
            ));
        }
        if binding.selectors.is_empty() {
            findings.push(error("no_selector", id, "no selector".into()));
        }
        if binding.revision == 0 {
            findings.push(error("revision", id, "revision starts at 1".into()));
        }
        match binding.kind {
            ValueKind::Number => match &binding.unit {
                None => findings.push(error("unit", id, "a number binding needs a unit".into())),
                Some(unit) if units::lookup(unit).is_none() => findings.push(error(
                    "unit",
                    id,
                    format!("the unit {unit:?} is not one this crate converts"),
                )),
                Some(_) => {}
            },
            ValueKind::State => {
                if binding.states.is_empty() {
                    findings.push(error(
                        "states",
                        id,
                        "a state binding lists its states".into(),
                    ));
                }
                for state in &binding.expected_states {
                    if !binding.states.contains(state) {
                        findings.push(error(
                            "states",
                            id,
                            format!("expected state {state:?} is not one of the states"),
                        ));
                    }
                }
            }
        }
        if let Some(ExpectedRange {
            min: Some(min),
            max: Some(max),
        }) = binding.expected
            && min > max
        {
            findings.push(error(
                "range",
                id,
                format!("expected.min {min} is above expected.max {max}"),
            ));
        }
        if !binding.basis.confirmed {
            findings.push(finding(
                "warning",
                "unconfirmed",
                id,
                "the mapping is not confirmed; its re-observation requests are held".into(),
            ));
        }
        if let Some(review) = &binding.anchor_review {
            findings.push(finding(
                "warning",
                "anchor_review",
                id,
                format!(
                    "the element was {} on the new drawing; choose it again and remove anchor_review",
                    review.status
                ),
            ));
        }
    }
    findings
}

/// True when a finding list holds an error.
#[must_use]
pub fn has_errors(findings: &[Finding]) -> bool {
    findings.iter().any(|finding| finding.severity == "error")
}

/// Milliseconds since the epoch of an RFC 3339 time.
pub(crate) fn parse_time(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text.trim())
        .ok()
        .map(|time| time.timestamp_millis())
}

/// The SDK annotation a binding's selectors make: what is resolved and
/// re-anchored, and what [`to_annotations`] writes.
#[must_use]
pub fn binding_annotation(document: &BindingDocument, binding: &EquipmentBinding) -> Annotation {
    Annotation {
        schema_version: crate::sdk::SCHEMA_VERSION.into(),
        id: binding.binding_id.clone(),
        target: Target {
            document_id: document.drawing.document_id.clone(),
            source_sha256: Some(document.drawing.source_sha256.clone()),
            rendition_id: document.drawing.rendition_id.clone(),
            page_id: binding.page_id.clone(),
            selectors: binding.selectors.clone(),
        },
        body: Body {
            kind: "equipment-binding".into(),
            label: Some(binding.point_id.clone()),
            comment: binding.label.clone(),
            value: Some(serde_json::json!({
                "equipment_id": binding.equipment_id,
                "point_id": binding.point_id,
                "binding_revision": binding.revision,
            })),
            taxonomy: None,
        },
        origin: Origin {
            origin_type: OriginType::Rule,
            author: binding.basis.by.clone(),
            provider: Some("document-svg/binding".into()),
            model: None,
            run_id: None,
            rerun_of: None,
            prompt_version: None,
            confidence: None,
            evidence: Vec::new(),
        },
        review: Review {
            status: if binding.basis.confirmed {
                ReviewStatus::Accepted
            } else {
                ReviewStatus::Proposed
            },
            requires_review: !binding.basis.confirmed,
            history: Vec::new(),
        },
        revision: binding.revision,
        created: None,
        modified: binding.basis.at.clone(),
        conflicts_with: Vec::new(),
        reanchored: None,
    }
}

/// Where each binding is on the drawing `manifest` describes.
fn anchor_of(
    document: &BindingDocument,
    binding: &EquipmentBinding,
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
) -> AnchorState {
    if let Some(review) = &binding.anchor_review {
        let status = if review.status == "ambiguous" {
            ResolutionStatus::Ambiguous
        } else {
            ResolutionStatus::Orphaned
        };
        let mut notes = vec![format!(
            "left {} when re-anchored; a person has to choose the element again",
            review.status
        )];
        notes.extend(review.notes.iter().cloned());
        return AnchorState {
            status,
            bbox: None,
            highlight: None,
            element_ids: Vec::new(),
            notes,
        };
    }
    let annotation = binding_annotation(document, binding);
    let resolution: AnnotationResolution = crate::sdk::resolve(&annotation, manifest, indexes);
    let mut notes = resolution.notes.clone();
    for selector in &resolution.selectors {
        if let Some(message) = &selector.message {
            notes.push(format!("{}: {message}", selector.selector_type));
        }
        if selector.status == ResolutionStatus::Ambiguous && !selector.candidates.is_empty() {
            notes.push(format!(
                "{} matches {} places",
                selector.selector_type,
                selector.candidates.len()
            ));
        }
    }
    let highlight = if resolution.status == ResolutionStatus::Resolved {
        resolution.bbox.and_then(|bbox| {
            indexes
                .iter()
                .find(|index| index.page_id == binding.page_id)
                .and_then(|index| symbol_around(index, &bbox, &resolution.element_ids))
        })
    } else {
        None
    };
    AnchorState {
        status: resolution.status,
        bbox: resolution.bbox,
        highlight,
        element_ids: resolution.element_ids,
        notes,
    }
}

/// The smallest drawn element, not text, whose box holds the centre of
/// `bbox` and is at most a quarter of the page: the symbol a tag sits in.
fn symbol_around(index: &ElementIndex, bbox: &Rect, own: &[String]) -> Option<Rect> {
    let centre = (bbox.x + bbox.width / 2.0, bbox.y + bbox.height / 2.0);
    let page_area = index.width * index.height;
    index
        .elements
        .iter()
        .filter(|element| element.visible && element.text.is_none())
        .filter(|element| !own.contains(&element.element_id))
        .filter_map(|element| element.bbox)
        .filter(|candidate| {
            candidate.width > 0.0
                && candidate.height > 0.0
                && candidate.area() <= page_area / 4.0
                && candidate.area() >= bbox.area()
                && centre.0 >= candidate.x
                && centre.0 <= candidate.x + candidate.width
                && centre.1 >= candidate.y
                && centre.1 <= candidate.y + candidate.height
        })
        .min_by(|a, b| a.area().total_cmp(&b.area()))
}

/// An observation accepted for evaluation, with its times read.
struct Accepted<'a> {
    observation: &'a Observation,
    observed: Option<i64>,
    received: i64,
}

impl Accepted<'_> {
    /// Ordered by a trusted observation time.
    fn timed(&self) -> Option<i64> {
        if self.observation.clock == ClockStatus::Unsynced {
            None
        } else {
            self.observed
        }
    }
}

/// What reading one observation gives for a binding.
enum Reading {
    Value { value: Value, raw: Option<f64> },
    Problem { state: PointState, detail: String },
}

fn read(binding: &EquipmentBinding, observation: &Observation) -> Reading {
    if observation.status != ReadStatus::Ok {
        let name = serde_json::to_value(observation.status)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_default();
        let state = if observation.status == ReadStatus::UnitUnknown {
            PointState::UnitMismatch
        } else {
            PointState::Unreadable
        };
        return Reading::Problem {
            state,
            detail: name,
        };
    }
    let Some(value) = observation.value.as_ref().filter(|value| !value.is_null()) else {
        return Reading::Problem {
            state: PointState::Unreadable,
            detail: "no value".into(),
        };
    };
    match binding.kind {
        ValueKind::Number => {
            let Some(number) = value.as_f64().filter(|number| number.is_finite()) else {
                return Reading::Problem {
                    state: PointState::Unreadable,
                    detail: format!("{value} is not a number"),
                };
            };
            let target = binding.unit.as_deref().unwrap_or("");
            let Some(unit) = observation
                .unit
                .as_deref()
                .filter(|unit| !unit.trim().is_empty())
            else {
                return Reading::Problem {
                    state: PointState::UnitMismatch,
                    detail: "the observation gives no unit".into(),
                };
            };
            match units::convert(number, unit, target) {
                Ok(converted) => Reading::Value {
                    value: number_value(converted),
                    raw: Some(number),
                },
                Err(mismatch) => Reading::Problem {
                    state: PointState::UnitMismatch,
                    detail: mismatch.to_string(),
                },
            }
        }
        ValueKind::State => {
            let Some(text) = value.as_str() else {
                return Reading::Problem {
                    state: PointState::Unreadable,
                    detail: format!("{value} is not a state"),
                };
            };
            if binding.states.iter().any(|state| state == text) {
                Reading::Value {
                    value: Value::String(text.to_string()),
                    raw: None,
                }
            } else {
                Reading::Problem {
                    state: PointState::Unreadable,
                    detail: format!("{text:?} is not one of {}", binding.states.join(", ")),
                }
            }
        }
    }
}

fn number_value(number: f64) -> Value {
    if number.fract() == 0.0 && number.abs() < 9.0e15 {
        Value::from(number as i64)
    } else {
        serde_json::Number::from_f64(number).map_or(Value::Null, Value::Number)
    }
}

/// The value as the overlay writes it: decimals and locale for numbers.
fn display_value(binding: &EquipmentBinding, value: &Value, locale: &str) -> String {
    match value {
        Value::Number(number) => {
            let text = number.to_string();
            let written = crate::templates::Decimal::parse(&text).map_or(text, |decimal| {
                let decimal = match binding.decimals {
                    Some(decimals) => decimal.round(decimals),
                    None => decimal,
                };
                let (style, _) = crate::templates::number_style(locale);
                crate::templates::write_number(&decimal, style, true)
            });
            match &binding.unit {
                Some(unit) => format!("{written} {unit}"),
                None => written,
            }
        }
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn observation_ref(accepted: &Accepted<'_>, basis: TimeBasis) -> ObservationRef {
    let observation = accepted.observation;
    ObservationRef {
        observation_id: observation.observation_id.clone(),
        observed_at: observation.observed_at.clone(),
        received_at: observation.received_at.clone(),
        time_basis: basis,
        clock: observation.clock,
        provenance: observation.provenance,
        read_status: observation.status,
        raw_value: observation.value.clone(),
        raw_unit: observation.unit.clone(),
        confidence: observation.confidence,
        calibration_revision: observation.calibration_revision.clone(),
        frame_id: observation.frame_id.clone(),
        camera_id: observation.camera_id.clone(),
        evidence: observation.evidence.clone(),
        source: observation.source.clone(),
        request_id: observation.request_id.clone(),
        notes: observation.notes.clone(),
    }
}

/// The idempotent id of a request: the same binding revision, reason,
/// latest observation and drawing always give the same id.
#[must_use]
pub fn request_id(
    site: &str,
    binding: &EquipmentBinding,
    reason: RequestReason,
    basis_observation: Option<&str>,
    drawing_sha256: &str,
) -> String {
    let mut hash = Sha256::new();
    for part in [
        "document-svg/reobserve/1",
        site,
        &binding.binding_id,
        &binding.equipment_id,
        &binding.point_id,
        &binding.revision.to_string(),
        reason.name(),
        basis_observation.unwrap_or(""),
        drawing_sha256,
    ] {
        hash.update(part.as_bytes());
        hash.update([0x1f]);
    }
    let digest = hash.finalize();
    let mut id = String::from("rq-");
    for byte in &digest[..8] {
        id.push_str(&format!("{byte:02x}"));
    }
    id
}

fn format_time(millis: i64) -> String {
    chrono::DateTime::from_timestamp_millis(millis)
        .map(|time| time.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true))
        .unwrap_or_default()
}

/// Applies `observations` to the bindings of `document` on the drawing
/// `manifest` and `indexes` describe.
///
/// For each binding the current reading is the observation with the latest
/// observation time from a clock not known to be wrong, ties broken by
/// arrival and then id; arrival order alone never decides, unless no
/// observation of the point has a usable observation time. Its state is
/// worked out in this order: not readable, unit not convertible, older than
/// the staleness threshold, outside the expected range or states. A binding
/// whose element cannot be found, or is found more than once, is
/// `unresolved` whatever its reading. Every state except `ok` asks for a
/// new observation; requests for an unresolved or unconfirmed binding, a
/// changed drawing or a capability the executor lacks are held.
///
/// Nothing here commands equipment or moves a robot.
///
/// # Errors
///
/// When the document has errors ([`check_document`]), the evaluation time
/// does not parse, or there are no observations and no time was given.
pub fn evaluate(
    document: &BindingDocument,
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
    observations: &[Observation],
    options: &EvaluateOptions,
) -> crate::Result<Evaluation> {
    let findings = check_document(document);
    if has_errors(&findings) {
        return Err(crate::Error::InvalidInput(format!(
            "the binding document has errors: {}",
            findings
                .iter()
                .filter(|finding| finding.severity == "error")
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        )));
    }
    let (now, now_source) = match &options.now {
        Some(text) => (
            parse_time(text).ok_or_else(|| {
                crate::Error::InvalidInput(format!("now {text:?} is not an RFC 3339 time"))
            })?,
            "given",
        ),
        None => (
            observations
                .iter()
                .filter_map(|observation| parse_time(&observation.received_at))
                .max()
                .ok_or_else(|| {
                    crate::Error::InvalidInput(
                        "there are no observations to take the time from; give now".into(),
                    )
                })?,
            "latest_received",
        ),
    };
    let skew = i64::try_from(document.view.max_clock_skew_seconds)
        .unwrap_or(i64::MAX / 2_000)
        .saturating_mul(1_000);

    let drawing_status = if manifest.document_id != document.drawing.document_id {
        "other_document"
    } else if manifest.source_sha256 != document.drawing.source_sha256 {
        "changed"
    } else {
        "current"
    };
    let drawing = DrawingCheck {
        document_id: manifest.document_id.clone(),
        expected_sha256: document.drawing.source_sha256.clone(),
        actual_sha256: manifest.source_sha256.clone(),
        status: drawing_status.into(),
        display_revision: document.drawing.display_revision.clone(),
    };

    // Accept or set aside each observation.
    let bound: BTreeSet<(&str, &str)> = document
        .bindings
        .iter()
        .map(|binding| (binding.equipment_id.as_str(), binding.point_id.as_str()))
        .collect();
    let mut set_aside = Vec::new();
    let mut seen: HashMap<&str, &Observation> = HashMap::new();
    let mut duplicates = 0;
    let mut accepted: Vec<Accepted<'_>> = Vec::new();
    let mut aside = |observation: &Observation, reason: &str, detail: Option<String>| {
        set_aside.push(SetAside {
            observation_id: observation.observation_id.clone(),
            reason: reason.into(),
            detail,
        });
    };
    for observation in observations {
        if let Some(first) = seen.get(observation.observation_id.as_str()) {
            if *first == observation {
                duplicates += 1;
            } else {
                aside(
                    observation,
                    "conflicting_duplicate",
                    Some("an earlier observation has this id with other content".into()),
                );
            }
            continue;
        }
        seen.insert(observation.observation_id.as_str(), observation);
        if let Some(site) = &observation.site
            && *site != document.site
        {
            aside(
                observation,
                "foreign_site",
                Some(format!(
                    "observed at site {site}, the bindings are for {}",
                    document.site
                )),
            );
            continue;
        }
        if !bound.contains(&(
            observation.equipment_id.as_str(),
            observation.point_id.as_str(),
        )) {
            aside(
                observation,
                "unbound",
                Some(format!(
                    "no binding for {} {}",
                    observation.equipment_id, observation.point_id
                )),
            );
            continue;
        }
        let Some(received) = parse_time(&observation.received_at) else {
            aside(
                observation,
                "invalid_received_at",
                Some(format!(
                    "{:?} is not an RFC 3339 time",
                    observation.received_at
                )),
            );
            continue;
        };
        if received > now {
            aside(observation, "after_evaluation_time", None);
            continue;
        }
        let observed = observation.observed_at.as_deref().and_then(parse_time);
        if let Some(observed) = observed
            && observation.clock != ClockStatus::Unsynced
            && observed > now.saturating_add(skew)
        {
            aside(
                observation,
                "future_timestamp",
                Some(format!(
                    "observed_at {} is past the evaluation time by more than the allowed clock skew",
                    observation.observed_at.as_deref().unwrap_or("")
                )),
            );
            continue;
        }
        accepted.push(Accepted {
            observation,
            observed,
            received,
        });
    }

    let mut states = Vec::new();
    let mut requests = Vec::new();
    for binding in &document.bindings {
        let anchor = if drawing_status == "current" {
            anchor_of(document, binding, manifest, indexes)
        } else {
            AnchorState {
                status: ResolutionStatus::Stale,
                bbox: None,
                highlight: None,
                element_ids: Vec::new(),
                notes: vec![if drawing_status == "changed" {
                    "the drawing is not the revision the binding was made on; re-anchor it (docsvg binding reanchor)".into()
                } else {
                    "the drawing is another document".into()
                }],
            }
        };
        let state = evaluate_binding(document, binding, anchor, &accepted, now);
        if let Some(reason) = state.reading.reason() {
            let mut held = Vec::new();
            if drawing_status != "current" {
                held.push("drawing_changed".to_string());
            } else if state.anchor.status != ResolutionStatus::Resolved {
                held.push("anchor_unresolved".to_string());
            }
            if !binding.basis.confirmed {
                held.push("mapping_unconfirmed".into());
            }
            if let (Some(available), Some(needed)) = (&options.capabilities, &binding.observe_with)
                && !available.contains(needed)
            {
                held.push("capability_unavailable".into());
            }
            let mut ordered = points_in_order(&accepted, binding);
            ordered.truncate(5);
            let basis = state
                .observation
                .as_ref()
                .map(|observation| observation.observation_id.clone());
            requests.push(ReobserveRequest {
                request_id: request_id(
                    &document.site,
                    binding,
                    reason,
                    basis.as_deref(),
                    &manifest.source_sha256,
                ),
                site: document.site.clone(),
                binding_id: binding.binding_id.clone(),
                equipment_id: binding.equipment_id.clone(),
                point_id: binding.point_id.clone(),
                reason,
                needed: Needed {
                    kind: binding.kind,
                    unit: binding.unit.clone(),
                    capability: binding.observe_with.clone(),
                },
                expected_binding_revision: binding.revision,
                drawing_sha256: manifest.source_sha256.clone(),
                basis_observation_id: basis,
                previous_observation_ids: ordered
                    .iter()
                    .map(|accepted| accepted.observation.observation_id.clone())
                    .collect(),
                dispatch: if held.is_empty() {
                    Dispatch::Ready
                } else {
                    Dispatch::Held
                },
                held_because: held,
            });
        }
        states.push(state);
    }

    let mut by_state = BTreeMap::new();
    for state in &states {
        *by_state.entry(state.state.name().to_string()).or_insert(0) += 1;
    }
    let summary = Summary {
        bindings: states.len(),
        states: by_state,
        observations_applied: accepted.len(),
        observations_set_aside: set_aside.len(),
        duplicate_observations: duplicates,
        requests_ready: requests
            .iter()
            .filter(|request| request.dispatch == Dispatch::Ready)
            .count(),
        requests_held: requests
            .iter()
            .filter(|request| request.dispatch == Dispatch::Held)
            .count(),
    };
    let mut notes = vec![
        "display and re-observation requests only: nothing here commands equipment or moves a robot".to_string(),
        "inferred values were estimated from images; reading confidence is reported apart from the threshold evaluation".to_string(),
    ];
    if drawing_status != "current" {
        notes.push(format!(
            "the drawing hash {} is not the {} the bindings were made on; every binding is unresolved until re-anchored",
            manifest.source_sha256, document.drawing.source_sha256
        ));
    }
    Ok(Evaluation {
        format: STATE_FORMAT.into(),
        version: VERSION.into(),
        generator: Generator {
            name: "document-svg".into(),
            version: env!("CARGO_PKG_VERSION").into(),
        },
        evaluated_at: format_time(now),
        evaluated_at_source: now_source.into(),
        site: document.site.clone(),
        binding_revision: document.binding_revision,
        view_revision: document.view.revision.clone(),
        drawing,
        summary,
        states,
        requests,
        set_aside,
        notes,
    })
}

/// The accepted observations of a binding's point, newest first: by
/// trusted observation time, then those without one by arrival.
fn points_in_order<'a, 'b>(
    accepted: &'b [Accepted<'a>],
    binding: &EquipmentBinding,
) -> Vec<&'b Accepted<'a>> {
    let mut mine: Vec<&Accepted<'_>> = accepted
        .iter()
        .filter(|accepted| {
            accepted.observation.equipment_id == binding.equipment_id
                && accepted.observation.point_id == binding.point_id
        })
        .collect();
    mine.sort_by(|a, b| {
        let key = |item: &Accepted<'_>| {
            (
                item.timed().is_some(),
                item.timed().unwrap_or(item.received),
                item.received,
            )
        };
        key(b).cmp(&key(a)).then_with(|| {
            b.observation
                .observation_id
                .cmp(&a.observation.observation_id)
        })
    });
    mine
}

fn evaluate_binding(
    document: &BindingDocument,
    binding: &EquipmentBinding,
    anchor: AnchorState,
    accepted: &[Accepted<'_>],
    now: i64,
) -> BindingState {
    let stale_after = binding
        .stale_after_seconds
        .unwrap_or(document.view.stale_after_seconds);
    let mut state = BindingState {
        binding_id: binding.binding_id.clone(),
        equipment_id: binding.equipment_id.clone(),
        point_id: binding.point_id.clone(),
        page_id: binding.page_id.clone(),
        label: binding.label.clone(),
        binding_revision: binding.revision,
        anchor,
        state: PointState::Missing,
        reading: PointState::Missing,
        flags: Vec::new(),
        value: None,
        unit: None,
        display: "no observation".into(),
        observation: None,
        age_seconds: None,
        stale_after_seconds: stale_after,
        expected: binding.expected,
        expected_states: binding.expected_states.clone(),
        last_valid: None,
        arrived_late: Vec::new(),
        observation_count: 0,
        notes: Vec::new(),
    };
    let ordered = points_in_order(accepted, binding);
    state.observation_count = ordered.len();
    if let Some(latest) = ordered.first() {
        let basis = if latest.timed().is_some() {
            TimeBasis::Observed
        } else {
            TimeBasis::Received
        };
        if basis == TimeBasis::Received {
            state.notes.push(
                "no observation of this point has a usable observation time; the latest to arrive is used".into(),
            );
        } else if latest.observation.clock == ClockStatus::Unknown {
            state
                .notes
                .push("the observer did not say whether its clock was synchronised".into());
        }
        let untimed = ordered.iter().filter(|item| item.timed().is_none()).count();
        if basis == TimeBasis::Observed && untimed > 0 {
            state.notes.push(format!(
                "{untimed} observation(s) without a usable observation time were not taken as current"
            ));
        }
        state.arrived_late = ordered
            .iter()
            .skip(1)
            .filter(|item| item.timed().is_some() == latest.timed().is_some())
            .filter(|item| item.received > latest.received)
            .map(|item| item.observation.observation_id.clone())
            .collect();
        state.observation = Some(observation_ref(latest, basis));
        let at = match basis {
            TimeBasis::Observed => latest.timed().unwrap_or(latest.received),
            TimeBasis::Received => latest.received,
        };
        let age = ((now - at).max(0) as f64) / 1000.0;
        state.age_seconds = Some(age);
        let locale = document.view.locale.as_str();
        match read(binding, latest.observation) {
            Reading::Problem {
                state: problem,
                detail,
            } => {
                state.reading = problem;
                state.flags.push(problem);
                state.display = match problem {
                    PointState::UnitMismatch => format!("unit mismatch ({detail})"),
                    _ => format!("unreadable ({detail})"),
                };
                state.notes.push(detail);
                // The last usable value, kept apart from the current state.
                state.last_valid =
                    ordered
                        .iter()
                        .skip(1)
                        .find_map(|item| match read(binding, item.observation) {
                            Reading::Value { value, .. } => Some(LastValid {
                                observation_id: item.observation.observation_id.clone(),
                                value,
                                unit: binding.unit.clone(),
                                observed_at: item.observation.observed_at.clone(),
                                provenance: item.observation.provenance,
                            }),
                            Reading::Problem { .. } => None,
                        });
            }
            Reading::Value { value, raw } => {
                let mut flags = Vec::new();
                if age > stale_after as f64 {
                    flags.push(PointState::Stale);
                }
                match binding.kind {
                    ValueKind::Number => {
                        if let (Some(range), Some(number)) = (&binding.expected, value.as_f64())
                            && !range.contains(number)
                        {
                            flags.push(PointState::OutOfRange);
                        }
                        if let (Some(raw), Some(unit)) = (raw, &latest.observation.unit)
                            && binding.unit.as_deref() != Some(unit.as_str())
                        {
                            state.notes.push(format!(
                                "converted from {raw} {unit} to {}",
                                binding.unit.as_deref().unwrap_or("")
                            ));
                        }
                    }
                    ValueKind::State => {
                        if let Some(text) = value.as_str()
                            && !binding.expected_states.is_empty()
                            && !binding.expected_states.iter().any(|state| state == text)
                        {
                            flags.push(PointState::UnexpectedState);
                        }
                    }
                }
                state.reading = flags.first().copied().unwrap_or(PointState::Ok);
                state.flags = flags;
                state.display = display_value(binding, &value, locale);
                state.unit = match binding.kind {
                    ValueKind::Number => binding.unit.clone(),
                    ValueKind::State => None,
                };
                state.value = Some(value);
            }
        }
    } else {
        state.flags.push(PointState::Missing);
    }
    state.state = if state.anchor.status == ResolutionStatus::Resolved {
        state.reading
    } else {
        state.flags.insert(0, PointState::Unresolved);
        PointState::Unresolved
    };
    state
}

/// The bindings as an SDK annotation sidecar for the drawing, each body
/// holding its evaluated state, for `docsvg annotate` and other SDK
/// clients. Bindings that did not resolve are included with their state.
#[must_use]
pub fn to_annotations(
    document: &BindingDocument,
    manifest: &DocumentManifest,
    evaluation: &Evaluation,
) -> crate::sdk::AnnotationSet {
    let mut set = crate::sdk::AnnotationSet::new(manifest);
    set.revision = document.binding_revision;
    for binding in &document.bindings {
        let mut annotation = binding_annotation(document, binding);
        if let Some(state) = evaluation
            .states
            .iter()
            .find(|state| state.binding_id == binding.binding_id)
        {
            annotation.body.kind = "observation-state".into();
            annotation.body.label = Some(state.state.name().into());
            annotation.body.comment = Some(format!("{} {}", binding.point_id, state.display));
            annotation.body.value = serde_json::to_value(state).ok();
            if let Some(observation) = &state.observation {
                annotation.origin.evidence = observation
                    .evidence
                    .iter()
                    .map(|evidence| {
                        let mut reference = crate::sdk::annotation::EvidenceRef {
                            kind: evidence.kind.clone(),
                            page_id: None,
                            element_id: None,
                            text: Some(evidence.uri.clone()),
                            note: Some(format!("observation {}", observation.observation_id)),
                            ..Default::default()
                        };
                        // A stretch of a recording named by its hash is the
                        // SDK's media_time_range; the recording stays out.
                        if let (Some((start, end)), Some(sha256)) = (
                            evidence.time_range(),
                            evidence.sha256.as_deref().filter(|sha256| {
                                sha256.len() == 64
                                    && sha256
                                        .bytes()
                                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                            }),
                        ) {
                            reference.kind = crate::sdk::annotation::MEDIA_TIME_RANGE.into();
                            reference.media_sha256 = Some(sha256.to_string());
                            reference.start_seconds = Some(start);
                            reference.end_seconds = Some(end);
                            reference.note = Some(format!(
                                "observation {} ({})",
                                observation.observation_id, evidence.kind
                            ));
                        }
                        reference
                    })
                    .collect();
            }
        }
        set.annotations.push(annotation);
    }
    set
}
