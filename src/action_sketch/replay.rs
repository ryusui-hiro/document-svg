//! Recordings: sketches, observations, edits, policy requests and their
//! recorded responses, replayed on the recording's own clock with the
//! outcome of each event checked against what it expects.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::frame::{
    PinholeCalibration, PinholeDepthAdapter, PlanarCalibration, PlanarFrameAdapter,
    resolve_physical,
};
use super::model::{RECORDING_FORMAT, RobotSketch, SCHEMA_VERSION, limits};
use super::patch::{SketchPatch, apply_patch};
use super::policy::{
    ActionSketcherLiberoAdapter, DecisionStatus, PolicyAdapter, PolicyProfile, PolicyRequest,
    PolicyResponse,
};
use super::receipt::{
    CommandEnvelope, CommandLedger, LatestObservation, LedgerOutcome, ReceiptContext,
    ReceiptStatus, ValidationReceipt, check_receipt, issue_receipt,
};
use super::render::{DisplayProfile, render};
use super::svg_import::import_svg;
use super::validate::{ValidateOptions, json_error, validate};

/// The `format` of a replay report.
pub const REPLAY_FORMAT: &str = "document-svg/robot-sketch-replay";

/// Calibrations a recording's `resolve` events may use, by a name local
/// to the recording.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecordedCalibrations {
    #[serde(default)]
    pub planar: BTreeMap<String, PlanarCalibration>,
    #[serde(default)]
    pub pinhole: BTreeMap<String, PinholeCalibration>,
}

/// One event of a recording.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingEvent {
    pub seq: u64,
    /// On the recording's clock (`clockDomain`).
    pub at: String,
    #[serde(flatten)]
    pub body: EventBody,
    /// Codes the outcome must include.
    #[serde(default)]
    pub expect: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum EventBody {
    /// A sketch becomes the current revision of its `sketchId`.
    Sketch {
        sketch: Box<RobotSketch>,
    },
    /// Validate the current revision (against the profile when `policy`)
    /// and keep its receipt.
    Validate {
        sketch_id: String,
        #[serde(default)]
        policy: bool,
    },
    /// A newer frame reached the runtime.
    Observation {
        observation: LatestObservation,
    },
    /// The calibration in force changed, as `id@revision`.
    Calibration {
        calibration: String,
    },
    /// A person's or a model's edit.
    Patch {
        patch: Box<SketchPatch>,
    },
    /// Is the kept receipt still in force?
    CheckReceipt {
        sketch_id: String,
    },
    /// A request to the policy, with the command envelope's key.
    PolicyRequest {
        request_id: String,
        sketch_id: String,
        idempotency_key: String,
    },
    Cancel {
        idempotency_key: String,
    },
    /// A recorded response to an earlier request.
    PolicyResponse {
        idempotency_key: String,
        response: Box<PolicyResponse>,
    },
    /// Resolve the current revision with a recorded calibration, by its
    /// name in `calibrations`.
    Resolve {
        sketch_id: String,
        calibration: String,
    },
    /// Draw the overlay, read it back and compare.
    RoundTrip {
        sketch_id: String,
    },
}

impl EventBody {
    fn name(&self) -> &'static str {
        match self {
            EventBody::Sketch { .. } => "sketch",
            EventBody::Validate { .. } => "validate",
            EventBody::Observation { .. } => "observation",
            EventBody::Calibration { .. } => "calibration",
            EventBody::Patch { .. } => "patch",
            EventBody::CheckReceipt { .. } => "check-receipt",
            EventBody::PolicyRequest { .. } => "policy-request",
            EventBody::Cancel { .. } => "cancel",
            EventBody::PolicyResponse { .. } => "policy-response",
            EventBody::Resolve { .. } => "resolve",
            EventBody::RoundTrip { .. } => "round-trip",
        }
    }
}

/// A recording: self-contained, replayed without a model or a robot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Recording {
    pub format: String,
    pub schema_version: String,
    pub recording_id: String,
    pub clock_domain: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The policy profile; the demo profile when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<PolicyProfile>,
    #[serde(default)]
    pub calibrations: RecordedCalibrations,
    pub events: Vec<RecordingEvent>,
}

/// Reads a recording.
///
/// # Errors
///
/// A message naming what does not read.
pub fn parse_recording(text: &str) -> Result<Recording, String> {
    if text.len() > limits::MAX_DOCUMENT_BYTES {
        return Err(format!(
            "the recording is larger than {} bytes",
            limits::MAX_DOCUMENT_BYTES
        ));
    }
    let value: Value = serde_json::from_str(text).map_err(|e| json_error(text, &e).message)?;
    if value["format"] != RECORDING_FORMAT || value["schemaVersion"] != SCHEMA_VERSION {
        return Err(format!(
            "a recording has format {RECORDING_FORMAT:?} and schemaVersion {SCHEMA_VERSION:?}"
        ));
    }
    let recording: Recording = serde_json::from_value(value).map_err(|e| e.to_string())?;
    if recording.events.len() > limits::MAX_RECORDING_EVENTS {
        return Err(format!("more than {} events", limits::MAX_RECORDING_EVENTS));
    }
    if recording
        .events
        .windows(2)
        .any(|pair| pair[0].seq >= pair[1].seq)
    {
        return Err("events are listed in increasing seq order".into());
    }
    Ok(recording)
}

/// What one event did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayStep {
    pub seq: u64,
    #[serde(rename = "type")]
    pub kind: String,
    pub at: String,
    pub outcome: Vec<String>,
    pub expected: Vec<String>,
    pub matched: bool,
    pub detail: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayReport {
    pub format: String,
    pub recording_id: String,
    pub clock_domain: String,
    pub profile: String,
    pub steps: Vec<ReplayStep>,
    pub mismatches: usize,
    pub passed: bool,
    /// Every sketch revision seen, by `sketchId@planRevision`, with its
    /// content hash.
    pub revisions: BTreeMap<String, String>,
    pub notes: Vec<String>,
}

struct Pending {
    request: PolicyRequest,
    base: RobotSketch,
}

/// Replays a recording. The only clock is the recording's: freshness is
/// judged at each event's `at`, so an old recording replays the same way
/// on any day.
#[must_use]
pub fn replay(recording: &Recording) -> ReplayReport {
    let profile = recording
        .profile
        .clone()
        .unwrap_or_else(ActionSketcherLiberoAdapter::demo_profile);
    let adapter = ActionSketcherLiberoAdapter::new(profile.clone());
    let policy_name = format!("{}@{}", profile.adapter_id, profile.capability_version);
    let mut sketches: BTreeMap<String, RobotSketch> = BTreeMap::new();
    let mut receipts: BTreeMap<String, ValidationReceipt> = BTreeMap::new();
    let mut latest: Option<LatestObservation> = None;
    let mut calibration: Option<String> = None;
    let mut ledger = CommandLedger::default();
    let mut pending: BTreeMap<String, Pending> = BTreeMap::new();
    let mut revisions = BTreeMap::new();
    let mut steps = Vec::new();
    let remember = |sketch: &RobotSketch, revisions: &mut BTreeMap<String, String>| {
        revisions.insert(
            format!("{}@{}", sketch.sketch_id, sketch.plan_revision),
            super::content_hash(sketch),
        );
    };
    for event in &recording.events {
        let mut outcome: Vec<String> = Vec::new();
        let mut detail = Value::Null;
        let missing = |id: &str| {
            vec![
                "unknown_sketch".to_string(),
                format!("no sketch {id:?} yet"),
            ]
        };
        match &event.body {
            EventBody::Sketch { sketch } => {
                let report = validate(sketch, &ValidateOptions::default());
                outcome.push(
                    if report.is_valid() {
                        "valid"
                    } else {
                        "invalid"
                    }
                    .into(),
                );
                outcome.extend(report.codes());
                remember(sketch, &mut revisions);
                sketches.insert(sketch.sketch_id.clone(), (**sketch).clone());
            }
            EventBody::Validate { sketch_id, policy } => match sketches.get(sketch_id) {
                None => outcome = missing(sketch_id),
                Some(sketch) => {
                    let used = policy.then_some(&profile);
                    let report = validate(sketch, &ValidateOptions { profile: used });
                    outcome.push(
                        if report.is_valid() {
                            "valid"
                        } else {
                            "invalid"
                        }
                        .into(),
                    );
                    outcome.extend(report.codes());
                    if let Ok(receipt) = issue_receipt(sketch, &report, used, Some(&event.at)) {
                        detail = json!({"receiptId": receipt.receipt_id});
                        outcome.push("receipt_issued".into());
                        receipts.insert(sketch_id.clone(), receipt);
                    }
                }
            },
            EventBody::Observation { observation } => {
                outcome.push("observed".into());
                latest = Some(observation.clone());
            }
            EventBody::Calibration { calibration: next } => {
                outcome.push("calibration_set".into());
                calibration = Some(next.clone());
            }
            EventBody::Patch { patch } => match sketches.get(&patch.sketch_id) {
                None => outcome = missing(&patch.sketch_id),
                Some(sketch) => match apply_patch(sketch, patch) {
                    Ok(applied) => {
                        outcome.push("applied".into());
                        detail = json!({
                            "planRevision": applied.sketch.plan_revision,
                            "appliedHash": applied.applied_hash,
                            "changed": applied.changed,
                        });
                        remember(&applied.sketch, &mut revisions);
                        sketches.insert(patch.sketch_id.clone(), applied.sketch);
                    }
                    Err(rejection) => {
                        outcome.push("rejected".into());
                        outcome.push(rejection.code.clone());
                        outcome.extend(rejection.issues.iter().map(|i| i.code.clone()));
                        detail = json!({"message": rejection.message});
                    }
                },
            },
            EventBody::CheckReceipt { sketch_id } => match receipts.get(sketch_id) {
                None => outcome = vec!["no_receipt".into()],
                Some(receipt) => {
                    let check = check_receipt(
                        receipt,
                        &ReceiptContext {
                            sketch: sketches.get(sketch_id).cloned(),
                            latest_observation: latest.clone(),
                            calibration: calibration.clone(),
                            policy: receipt.policy.as_ref().map(|_| policy_name.clone()),
                            now: Some(event.at.clone()),
                            now_clock_domain: Some(recording.clock_domain.clone()),
                        },
                    );
                    outcome.push(
                        match check.status {
                            ReceiptStatus::Validated => "validated",
                            ReceiptStatus::Superseded => "superseded",
                            ReceiptStatus::Stale => "stale",
                            ReceiptStatus::Unresolved => "unresolved",
                        }
                        .into(),
                    );
                    outcome.extend(check.codes());
                }
            },
            EventBody::PolicyRequest {
                request_id,
                sketch_id,
                idempotency_key,
            } => match sketches.get(sketch_id) {
                None => outcome = missing(sketch_id),
                Some(sketch) => {
                    let mut request = PolicyRequest::for_sketch(sketch, request_id.clone());
                    request.at = Some(event.at.clone());
                    let envelope = CommandEnvelope {
                        request_id: request_id.clone(),
                        idempotency_key: idempotency_key.clone(),
                        session_id: sketch.session_id.clone(),
                        task_id: sketch.task_id.clone(),
                        sketch_id: sketch.sketch_id.clone(),
                        expected_plan_revision: sketch.plan_revision,
                        kind: "infer".into(),
                        payload_digest: super::content_hash(sketch),
                    };
                    match ledger.submit(&envelope) {
                        LedgerOutcome::Accepted => match adapter.encode(sketch, &request) {
                            Ok(bundle) => {
                                outcome.push("accepted".into());
                                detail = json!({"answer": bundle.answer, "notEncoded": bundle.not_encoded});
                                pending.insert(
                                    idempotency_key.clone(),
                                    Pending {
                                        request,
                                        base: sketch.clone(),
                                    },
                                );
                            }
                            Err(issues) => {
                                outcome.push("refused".into());
                                for issue in issues {
                                    if !outcome.contains(&issue.code) {
                                        outcome.push(issue.code);
                                    }
                                }
                                ledger.cancel(idempotency_key);
                            }
                        },
                        LedgerOutcome::Duplicate { result } => {
                            outcome.push("duplicate".into());
                            detail = json!({"firstResult": result});
                        }
                        LedgerOutcome::Conflict { message } => {
                            outcome.push("conflict".into());
                            detail = json!({"message": message});
                        }
                        other => outcome.push(format!("{other:?}").to_lowercase()),
                    }
                }
            },
            EventBody::Cancel { idempotency_key } => {
                outcome.push(match ledger.cancel(idempotency_key) {
                    LedgerOutcome::Cancelled => "cancelled".into(),
                    LedgerOutcome::Unknown => "unknown_command".into(),
                    _ => "already_completed".into(),
                });
            }
            EventBody::PolicyResponse {
                idempotency_key,
                response,
            } => match pending.get(idempotency_key) {
                None => outcome.push("unknown_command".into()),
                Some(sent) => {
                    let decision = adapter.decode(&sent.base, &sent.request, response);
                    let result = serde_json::to_value(&decision).unwrap_or(Value::Null);
                    match ledger.complete(idempotency_key, result) {
                        LedgerOutcome::LateResultDiscarded => {
                            outcome.push("late_result_discarded".into());
                        }
                        LedgerOutcome::Duplicate { .. } => outcome.push("duplicate".into()),
                        _ => {
                            outcome.push(
                                match decision.status {
                                    DecisionStatus::SketchProposed => "sketch_proposed",
                                    DecisionStatus::ActionCandidate => "action_candidate",
                                    DecisionStatus::NoResult => "no_result",
                                    DecisionStatus::Rejected => "rejected",
                                }
                                .into(),
                            );
                            outcome.extend(decision.codes());
                            // The plan moved on while the policy worked.
                            if let Some(current) = sketches.get(&sent.request.sketch_id)
                                && current.plan_revision != sent.request.plan_revision
                                && !outcome.iter().any(|c| c == "stale_plan")
                            {
                                outcome.push("stale_plan".into());
                                if let Some(first) = outcome.first_mut()
                                    && first != "rejected"
                                {
                                    *first = "rejected".into();
                                }
                            }
                            if let Some(proposed) = &decision.proposed_sketch
                                && outcome.first().map(String::as_str) == Some("sketch_proposed")
                            {
                                remember(proposed, &mut revisions);
                                detail = json!({
                                    "proposedRevision": proposed.plan_revision,
                                    "review": proposed.review.status.name(),
                                });
                            }
                            if decision.action_discarded {
                                detail["actionDiscarded"] = json!(true);
                            }
                        }
                    }
                }
            },
            EventBody::Resolve {
                sketch_id,
                calibration: name,
            } => match sketches.get(sketch_id) {
                None => outcome = missing(sketch_id),
                Some(sketch) => {
                    let planar = recording.calibrations.planar.get(name);
                    let pinhole = recording.calibrations.pinhole.get(name);
                    let resolution = match (planar, pinhole) {
                        (Some(c), _) => Some(resolve_physical(
                            sketch,
                            &PlanarFrameAdapter {
                                calibration: c.clone(),
                            },
                        )),
                        (None, Some(c)) => Some(resolve_physical(
                            sketch,
                            &PinholeDepthAdapter {
                                calibration: c.clone(),
                            },
                        )),
                        _ => None,
                    };
                    match resolution {
                        None => outcome.push("unknown_calibration".into()),
                        Some(resolution) => {
                            outcome.push(resolution.status.name().into());
                            let mut seen: Vec<String> = Vec::new();
                            for point in &resolution.points {
                                let name = point.status.name().to_string();
                                if !seen.contains(&name) {
                                    seen.push(name);
                                }
                            }
                            outcome.extend(seen.into_iter().map(|s| format!("point:{s}")));
                            outcome
                                .push(format!("cartesian:{}", resolution.cartesian_intent.status));
                            detail =
                                serde_json::to_value(&resolution.points).unwrap_or(Value::Null);
                        }
                    }
                }
            },
            EventBody::RoundTrip { sketch_id } => match sketches.get(sketch_id) {
                None => outcome = missing(sketch_id),
                Some(sketch) => match render(sketch, &DisplayProfile::default())
                    .and_then(|bundle| import_svg(bundle.svg.as_bytes(), None, None))
                {
                    Ok(read) if read.patch.is_none() && &read.sketch == sketch => {
                        outcome.push("round_trip_ok".into());
                    }
                    Ok(_) => outcome.push("round_trip_changed".into()),
                    Err(problem) => {
                        outcome.push("round_trip_failed".into());
                        detail = json!({"message": problem});
                    }
                },
            },
        }
        let matched = event.expect.iter().all(|code| outcome.contains(code));
        steps.push(ReplayStep {
            seq: event.seq,
            kind: event.body.name().into(),
            at: event.at.clone(),
            outcome,
            expected: event.expect.clone(),
            matched,
            detail,
        });
    }
    let mismatches = steps.iter().filter(|s| !s.matched).count();
    ReplayReport {
        format: REPLAY_FORMAT.into(),
        recording_id: recording.recording_id.clone(),
        clock_domain: recording.clock_domain.clone(),
        profile: policy_name,
        steps,
        mismatches,
        passed: mismatches == 0,
        revisions,
        notes: vec![
            "responses are recorded; no model was run".into(),
            "freshness is judged on the recording's clock".into(),
            "a proposed sketch waits for a person; replay never confirms it".into(),
        ],
    }
}
