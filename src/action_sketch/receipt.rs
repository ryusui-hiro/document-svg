//! Validation receipts bound to what a validation rested on, and the
//! command ledger that makes retries idempotent.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::model::RobotSketch;
use super::policy::PolicyProfile;
use super::validate::{Issue, Severity, SketchValidation};
use crate::sdk::manifest::sha256_hex;

/// The `format` of a receipt.
pub const RECEIPT_FORMAT: &str = "document-svg/robot-sketch-receipt";

/// What a validation rested on. Any of it changing makes the receipt stale
/// or superseded, except the viewport.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ValidationReceipt {
    pub format: String,
    /// Derived from everything below, so the same validation has the same
    /// id.
    pub receipt_id: String,
    pub session_id: String,
    pub sketch_id: String,
    pub plan_revision: u64,
    pub content_hash: String,
    pub reference_observation_id: String,
    pub observation_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_id: Option<String>,
    pub captured_at: String,
    pub clock_domain: String,
    pub display_asset_revision: u64,
    /// Recorded for the history; a new viewport does not change the
    /// receipt.
    pub viewport_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration_revision: Option<String>,
    /// `adapterId@capabilityVersion` of the policy profile checked against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freshness_budget_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validated_at: Option<String>,
}

/// A receipt for a valid sketch.
///
/// # Errors
///
/// When the validation is not of this sketch or is not valid.
pub fn issue_receipt(
    sketch: &RobotSketch,
    validation: &SketchValidation,
    profile: Option<&PolicyProfile>,
    at: Option<&str>,
) -> Result<ValidationReceipt, String> {
    let content = super::content_hash(sketch);
    if !validation.is_valid() {
        return Err("the sketch is invalid; no receipt is issued".into());
    }
    if validation.content_hash.as_deref() != Some(content.as_str())
        || validation.plan_revision != Some(sketch.plan_revision)
    {
        return Err("the validation is of another revision or content".into());
    }
    let policy = profile.map(|p| format!("{}@{}", p.adapter_id, p.capability_version));
    if validation.profile != policy {
        return Err(format!(
            "the validation was made against {:?}, the receipt would name {policy:?}",
            validation.profile
        ));
    }
    let mut receipt = ValidationReceipt {
        format: RECEIPT_FORMAT.into(),
        receipt_id: String::new(),
        session_id: sketch.session_id.clone(),
        sketch_id: sketch.sketch_id.clone(),
        plan_revision: sketch.plan_revision,
        content_hash: content,
        reference_observation_id: sketch.reference_observation_id.clone(),
        observation_hash: sketch.source.content_hash.clone(),
        camera_id: sketch.observation.camera_id.clone(),
        captured_at: sketch.observation.captured_at.clone(),
        clock_domain: sketch.observation.clock_domain.clone(),
        display_asset_revision: sketch.display.display_asset_revision,
        viewport_revision: sketch.display.viewport_revision,
        calibration_id: sketch.observation.calibration_id.clone(),
        calibration_revision: sketch
            .observation
            .calibration_revision
            .as_ref()
            .map(|r| r.text()),
        policy,
        freshness_budget_ms: profile.and_then(|p| p.freshness_budget_ms),
        validated_at: None,
    };
    let value = serde_json::to_value(&receipt).unwrap_or(Value::Null);
    receipt.receipt_id = format!(
        "receipt-{}",
        &sha256_hex(super::canonical_json(&value).as_bytes())[..16]
    );
    receipt.validated_at = at.map(str::to_string);
    Ok(receipt)
}

/// The newest observation a runtime has received. Its arrival alone does
/// not make a plan stale.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LatestObservation {
    pub id: String,
    pub content_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_id: Option<String>,
    pub captured_at: String,
    pub clock_domain: String,
}

/// What a receipt is checked against now.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReceiptContext {
    /// The sketch as it is now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sketch: Option<RobotSketch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_observation: Option<LatestObservation>,
    /// The camera calibration in force now, as `id@revision`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<String>,
    /// `adapterId@capabilityVersion` of the policy in use now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    /// The time now, in `nowClockDomain`: the replay clock for a
    /// recording, never the host clock unless the caller passes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now_clock_domain: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReceiptStatus {
    /// Still in force.
    Validated,
    /// A newer revision of the plan exists; kept in the history, not used.
    Superseded,
    /// Something the validation rested on changed, or it is too old.
    Stale,
    /// It cannot be told (clocks of different domains).
    Unresolved,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptCheck {
    pub receipt_id: String,
    pub status: ReceiptStatus,
    pub issues: Vec<Issue>,
}

impl ReceiptCheck {
    #[must_use]
    pub fn codes(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for issue in &self.issues {
            if !out.contains(&issue.code) {
                out.push(issue.code.clone());
            }
        }
        out
    }
}

fn millis(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.timestamp_millis())
}

/// Checks whether a receipt still holds.
#[must_use]
pub fn check_receipt(receipt: &ValidationReceipt, context: &ReceiptContext) -> ReceiptCheck {
    let mut issues = Vec::new();
    let mut status = ReceiptStatus::Validated;
    let push = |code: &str, severity: Severity, message: String, issues: &mut Vec<Issue>| {
        issues.push(Issue {
            code: code.into(),
            severity,
            path: "$".into(),
            primitive_id: None,
            message,
        });
    };
    let worse = |next: ReceiptStatus, status: &mut ReceiptStatus| {
        let rank = |s: ReceiptStatus| match s {
            ReceiptStatus::Validated => 0,
            ReceiptStatus::Unresolved => 1,
            ReceiptStatus::Superseded => 2,
            ReceiptStatus::Stale => 3,
        };
        if rank(next) > rank(*status) {
            *status = next;
        }
    };
    if let Some(sketch) = &context.sketch {
        if sketch.session_id != receipt.session_id || sketch.sketch_id != receipt.sketch_id {
            push(
                "session_mismatch",
                Severity::Error,
                format!(
                    "the receipt is for {}/{}, the sketch is {}/{}",
                    receipt.session_id, receipt.sketch_id, sketch.session_id, sketch.sketch_id
                ),
                &mut issues,
            );
            worse(ReceiptStatus::Stale, &mut status);
        } else if sketch.plan_revision != receipt.plan_revision {
            push(
                "plan_revised",
                Severity::Error,
                format!(
                    "the plan is at revision {}, the receipt is for {}",
                    sketch.plan_revision, receipt.plan_revision
                ),
                &mut issues,
            );
            worse(ReceiptStatus::Superseded, &mut status);
        } else if super::content_hash(sketch) != receipt.content_hash {
            push(
                "content_changed",
                Severity::Error,
                "the sketch's content changed without a new revision".into(),
                &mut issues,
            );
            worse(ReceiptStatus::Stale, &mut status);
        }
        if sketch.reference_observation_id != receipt.reference_observation_id
            || sketch.source.content_hash != receipt.observation_hash
        {
            push(
                "observation_changed",
                Severity::Error,
                format!(
                    "the plan now rests on {} ({}), the receipt on {} ({})",
                    sketch.reference_observation_id,
                    sketch.source.content_hash,
                    receipt.reference_observation_id,
                    receipt.observation_hash
                ),
                &mut issues,
            );
            worse(ReceiptStatus::Stale, &mut status);
        }
        if sketch.observation.camera_id != receipt.camera_id {
            push(
                "camera_changed",
                Severity::Error,
                "the camera differs".into(),
                &mut issues,
            );
            worse(ReceiptStatus::Stale, &mut status);
        }
        if sketch.display.display_asset_revision != receipt.display_asset_revision {
            push(
                "display_asset_changed",
                Severity::Error,
                format!(
                    "display asset revision {} differs from {}: the background or its placement changed",
                    sketch.display.display_asset_revision, receipt.display_asset_revision
                ),
                &mut issues,
            );
            worse(ReceiptStatus::Stale, &mut status);
        } else if sketch.display.viewport_revision != receipt.viewport_revision {
            push(
                "viewport_only",
                Severity::Warning,
                "only the viewport changed (zoom, pan, device pixel ratio); the receipt holds"
                    .into(),
                &mut issues,
            );
        }
    }
    if let Some(calibration) = &context.calibration {
        let ours = match (&receipt.calibration_id, &receipt.calibration_revision) {
            (Some(id), Some(revision)) => Some(format!("{id}@{revision}")),
            _ => None,
        };
        if ours.as_deref() != Some(calibration.as_str()) {
            push(
                "calibration_changed",
                Severity::Error,
                format!("the calibration in force is {calibration}, the receipt names {ours:?}"),
                &mut issues,
            );
            worse(ReceiptStatus::Stale, &mut status);
        }
    }
    if let Some(policy) = &context.policy
        && receipt.policy.as_deref() != Some(policy.as_str())
    {
        push(
            "policy_changed",
            Severity::Error,
            format!(
                "the policy in use is {policy}, the receipt names {:?}",
                receipt.policy
            ),
            &mut issues,
        );
        worse(ReceiptStatus::Stale, &mut status);
    }
    if let Some(latest) = &context.latest_observation
        && latest.id != receipt.reference_observation_id
    {
        push(
            "newer_observation",
            Severity::Warning,
            format!(
                "observation {} arrived after {}; the plan is checked again on relevant events, not on every frame",
                latest.id, receipt.reference_observation_id
            ),
            &mut issues,
        );
    }
    if let (Some(now), Some(budget)) = (&context.now, receipt.freshness_budget_ms) {
        let domain = context.now_clock_domain.as_deref().unwrap_or_default();
        if domain != receipt.clock_domain {
            push(
                "clock_domain_mismatch",
                Severity::Error,
                format!(
                    "now is in clock domain {domain:?}, the observation in {:?}; their times are not compared",
                    receipt.clock_domain
                ),
                &mut issues,
            );
            worse(ReceiptStatus::Unresolved, &mut status);
        } else if let (Some(now), Some(captured)) = (millis(now), millis(&receipt.captured_at)) {
            let age = now - captured;
            if age > i64::try_from(budget).unwrap_or(i64::MAX) {
                push(
                    "freshness_expired",
                    Severity::Error,
                    format!(
                        "the reference observation is {age} ms old, more than the adapter's {budget} ms"
                    ),
                    &mut issues,
                );
                worse(ReceiptStatus::Stale, &mut status);
            } else if age < 0 {
                push(
                    "observation_from_future",
                    Severity::Error,
                    format!("the observation is {} ms after now", -age),
                    &mut issues,
                );
                worse(ReceiptStatus::Unresolved, &mut status);
            }
        } else {
            push(
                "invalid_time",
                Severity::Error,
                "now or capturedAt is not RFC 3339".into(),
                &mut issues,
            );
            worse(ReceiptStatus::Unresolved, &mut status);
        }
    }
    ReceiptCheck {
        receipt_id: receipt.receipt_id.clone(),
        status,
        issues,
    }
}

/// The envelope every command carries, shared with apps and adapters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommandEnvelope {
    pub request_id: String,
    pub idempotency_key: String,
    pub session_id: String,
    pub task_id: String,
    pub sketch_id: String,
    pub expected_plan_revision: u64,
    /// `validate`, `encode`, `infer`, `resolve` or a host's own.
    pub kind: String,
    /// `sha256:` of the command's payload.
    pub payload_digest: String,
}

impl CommandEnvelope {
    /// What two sends of the same command share: everything but the
    /// request id.
    #[must_use]
    pub fn content_digest(&self) -> String {
        let mut value = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Some(map) = value.as_object_mut() {
            map.remove("requestId");
        }
        format!(
            "sha256:{}",
            sha256_hex(super::canonical_json(&value).as_bytes())
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "outcome")]
pub enum LedgerOutcome {
    /// New: run it.
    Accepted,
    /// The same command again: the first result, if there is one yet.
    Duplicate { result: Option<Value> },
    /// The same key with other content.
    Conflict { message: String },
    /// A cancelled command's result arrived; it is dropped. Cancelling
    /// stops processing here and says nothing about a robot having stopped.
    LateResultDiscarded,
    /// The command was cancelled before its result.
    Cancelled,
    /// No command has this key.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum EntryState {
    Pending,
    Done(Value),
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    digest: String,
    state: EntryState,
}

/// Commands by idempotency key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CommandLedger {
    entries: BTreeMap<String, Entry>,
}

impl CommandLedger {
    /// Registers a command, or answers a resend.
    pub fn submit(&mut self, envelope: &CommandEnvelope) -> LedgerOutcome {
        let digest = envelope.content_digest();
        match self.entries.get(&envelope.idempotency_key) {
            Some(entry) if entry.digest != digest => LedgerOutcome::Conflict {
                message: format!(
                    "idempotency key {:?} was used for another command",
                    envelope.idempotency_key
                ),
            },
            Some(entry) => match &entry.state {
                EntryState::Done(result) => LedgerOutcome::Duplicate {
                    result: Some(result.clone()),
                },
                EntryState::Pending => LedgerOutcome::Duplicate { result: None },
                EntryState::Cancelled => LedgerOutcome::Cancelled,
            },
            None => {
                self.entries.insert(
                    envelope.idempotency_key.clone(),
                    Entry {
                        digest,
                        state: EntryState::Pending,
                    },
                );
                LedgerOutcome::Accepted
            }
        }
    }

    /// Cancels a pending command.
    pub fn cancel(&mut self, key: &str) -> LedgerOutcome {
        match self.entries.get_mut(key) {
            Some(entry) if entry.state == EntryState::Pending => {
                entry.state = EntryState::Cancelled;
                LedgerOutcome::Cancelled
            }
            Some(entry) => match &entry.state {
                EntryState::Done(result) => LedgerOutcome::Duplicate {
                    result: Some(result.clone()),
                },
                _ => LedgerOutcome::Cancelled,
            },
            None => LedgerOutcome::Unknown,
        }
    }

    /// Records a command's result.
    pub fn complete(&mut self, key: &str, result: Value) -> LedgerOutcome {
        match self.entries.get_mut(key) {
            None => LedgerOutcome::Unknown,
            Some(entry) => match &entry.state {
                EntryState::Cancelled => LedgerOutcome::LateResultDiscarded,
                EntryState::Done(first) => LedgerOutcome::Duplicate {
                    result: Some(first.clone()),
                },
                EntryState::Pending => {
                    entry.state = EntryState::Done(result);
                    LedgerOutcome::Accepted
                }
            },
        }
    }
}
