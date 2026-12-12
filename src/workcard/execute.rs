//! The boundary to a robot: what an adapter says it can do, what it
//! observed, and a run of a card's steps through it.
//!
//! The SDK never moves anything. A [`RobotAdapter`] (a fake one here; a
//! simulator or a machine in an application) is sent one step at a time
//! with an operation id derived from the run and the step, and answers with
//! what it reports and what it observed. A step counts as done only when
//! its expected results hold in an observation: an adapter's or a model's
//! "success" alone completes nothing. Completed steps are never sent again
//! on a resend or a resume, and an adapter must answer an operation id it
//! has already carried out with its earlier report instead of acting twice.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use super::model::{Check, Pose, WorkCard, WorkStep};
use super::validate::{CardStatus, CardValidation, order};
use crate::sdk::manifest::sha256_hex;
use crate::sdk::recipe::definition::CompareOp;
use crate::sdk::recipe::units;

/// `kind` of a run record.
pub const RUN_KIND: &str = "document-svg/work-run";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterKind {
    /// Answers from fixed data; moves nothing.
    Fake,
    Simulation,
    Hardware,
}

impl AdapterKind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            AdapterKind::Fake => "fake",
            AdapterKind::Simulation => "simulation",
            AdapterKind::Hardware => "hardware",
        }
    }
}

/// What an adapter offers: the capabilities a card's steps need
/// (`observe`, `pick`, `place`, ...), the frames it observes in and the
/// calibration it works under. Grasp poses, contact and joint limits are
/// the adapter's own business.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdapterCapabilities {
    pub adapter_id: String,
    pub kind: AdapterKind,
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<String>,
    /// Observations made under another calibration confirm nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// One object seen in an observation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedObject {
    pub object_id: String,
    /// The card location it is at, as the adapter resolved it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose: Option<Pose>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Measurement {
    pub value: f64,
    pub unit: String,
}

/// What an adapter saw at one moment, in one frame, under one calibration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservationSet {
    pub observation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// The camera or sensor frame.
    pub frame_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration_revision: Option<String>,
    #[serde(default)]
    pub objects: Vec<ObservedObject>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub measurements: BTreeMap<String, Measurement>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Satisfied,
    Failed,
    /// Not decidable from what was observed: nothing observed, the object
    /// lost or seen twice, another calibration. Never counted as satisfied.
    Unconfirmed,
}

impl CheckStatus {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            CheckStatus::Satisfied => "satisfied",
            CheckStatus::Failed => "failed",
            CheckStatus::Unconfirmed => "unconfirmed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckOutcome {
    /// The precondition, hold or expected result.
    pub id: String,
    /// `precondition`, `hold` or `expected`.
    pub kind: String,
    pub status: CheckStatus,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_id: Option<String>,
}

/// Every precondition and expected result of a card, decided on one
/// observation. The same card and observation always give the same
/// outcomes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Evaluation {
    pub card_id: String,
    pub card_digest: String,
    pub observation_id: String,
    pub preconditions: Vec<CheckOutcome>,
    pub expected: Vec<CheckOutcome>,
    /// True when every expected result is satisfied.
    pub complete: bool,
}

fn compare(left: f64, op: CompareOp, right: f64) -> bool {
    let equal = (left - right).abs() <= 1e-9 * left.abs().max(right.abs()).max(1.0);
    match op {
        CompareOp::Eq => equal,
        CompareOp::Ne => !equal,
        CompareOp::Lt => left < right && !equal,
        CompareOp::Le => left < right || equal,
        CompareOp::Gt => left > right && !equal,
        CompareOp::Ge => left > right || equal,
    }
}

/// Decides one check on an observation. `calibration` is the revision the
/// adapter works under; an observation made under another is unconfirmed.
#[must_use]
pub fn evaluate_check(
    card: &WorkCard,
    check: &Check,
    observation: Option<&ObservationSet>,
    calibration: Option<&str>,
) -> (CheckStatus, String) {
    if let Check::HoldReleased { hold } = check {
        return if card.released_holds().contains(&hold.as_str()) {
            (
                CheckStatus::Satisfied,
                format!("a sign-off of this content released {hold}"),
            )
        } else {
            (
                CheckStatus::Failed,
                format!("no sign-off of this content released {hold}"),
            )
        };
    }
    let Some(observation) = observation else {
        return (CheckStatus::Unconfirmed, "nothing was observed".into());
    };
    if let Some(expected) = calibration
        && observation.calibration_revision.as_deref() != Some(expected)
    {
        return (
            CheckStatus::Unconfirmed,
            format!(
                "observed under calibration {}, the adapter works under {expected}",
                observation
                    .calibration_revision
                    .as_deref()
                    .unwrap_or("(none)")
            ),
        );
    }
    match check {
        Check::ObjectAt { object, location } => {
            let seen: Vec<&ObservedObject> = observation
                .objects
                .iter()
                .filter(|seen| seen.object_id == *object)
                .collect();
            match seen.as_slice() {
                [] => (
                    CheckStatus::Unconfirmed,
                    format!("{object} was not observed"),
                ),
                [one] => match one.location.as_deref() {
                    None => (
                        CheckStatus::Unconfirmed,
                        format!("{object} was observed at no known location"),
                    ),
                    Some(at) if at == location => (
                        CheckStatus::Satisfied,
                        format!("{object} was observed at {location}"),
                    ),
                    Some(at) => (
                        CheckStatus::Failed,
                        format!("{object} was observed at {at}, not {location}"),
                    ),
                },
                many => (
                    CheckStatus::Unconfirmed,
                    format!(
                        "{object} was observed {} times; which one is meant is not guessed",
                        many.len()
                    ),
                ),
            }
        }
        Check::LocationsEmpty { locations } => {
            let occupied: Vec<String> = observation
                .objects
                .iter()
                .filter(|seen| {
                    seen.location
                        .as_ref()
                        .is_some_and(|at| locations.contains(at))
                })
                .map(|seen| {
                    format!(
                        "{} at {}",
                        seen.object_id,
                        seen.location.as_deref().unwrap_or("")
                    )
                })
                .collect();
            if occupied.is_empty() {
                (
                    CheckStatus::Satisfied,
                    format!("nothing was observed at {}", locations.join(", ")),
                )
            } else {
                (
                    CheckStatus::Failed,
                    format!("observed {}", occupied.join(", ")),
                )
            }
        }
        Check::Quantity {
            measurement,
            op,
            value,
            unit,
        } => {
            let Some(measured) = observation.measurements.get(measurement) else {
                return (
                    CheckStatus::Unconfirmed,
                    format!("{measurement} was not measured"),
                );
            };
            match units::convert(measured.value, &measured.unit, unit) {
                Ok(converted) if compare(converted, *op, *value) => (
                    CheckStatus::Satisfied,
                    format!(
                        "{measurement} {} {unit} {} {value} {unit}",
                        units::format_number(converted),
                        op.symbol()
                    ),
                ),
                Ok(converted) => (
                    CheckStatus::Failed,
                    format!(
                        "{measurement} {} {unit} is not {} {value} {unit}",
                        units::format_number(converted),
                        op.symbol()
                    ),
                ),
                Err(problem) => (CheckStatus::Unconfirmed, problem),
            }
        }
        Check::HoldReleased { .. } => unreachable!("decided above"),
    }
}

fn outcome(
    id: &str,
    kind: &str,
    (status, reason): (CheckStatus, String),
    observation: Option<&ObservationSet>,
) -> CheckOutcome {
    CheckOutcome {
        id: id.into(),
        kind: kind.into(),
        status,
        reason,
        observation_id: observation.map(|observation| observation.observation_id.clone()),
    }
}

/// Decides every precondition and expected result of `card` on one fixed
/// observation, without any adapter or model.
#[must_use]
pub fn evaluate(
    card: &WorkCard,
    observation: &ObservationSet,
    calibration: Option<&str>,
) -> Evaluation {
    let preconditions: Vec<CheckOutcome> = card
        .preconditions
        .iter()
        .map(|condition| {
            outcome(
                &condition.condition_id,
                "precondition",
                evaluate_check(card, &condition.check, Some(observation), calibration),
                Some(observation),
            )
        })
        .collect();
    let expected: Vec<CheckOutcome> = card
        .steps
        .iter()
        .flat_map(|step| step.expected.iter())
        .map(|result| {
            outcome(
                &result.result_id,
                "expected",
                evaluate_check(card, &result.check, Some(observation), calibration),
                Some(observation),
            )
        })
        .collect();
    let complete = expected
        .iter()
        .all(|outcome| outcome.status == CheckStatus::Satisfied);
    Evaluation {
        card_id: card.card_id.clone(),
        card_digest: card.digest(),
        observation_id: observation.observation_id.clone(),
        preconditions,
        expected,
        complete,
    }
}

/// One step sent to an adapter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepRequest {
    pub run_id: String,
    /// The same for the same run, card content and step, however often it
    /// is sent. An adapter that has carried it out answers with its earlier
    /// report and does nothing again.
    pub operation_id: String,
    pub card_id: String,
    pub card_digest: String,
    pub step: WorkStep,
}

/// What an adapter answered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterReport {
    pub operation_id: String,
    /// The adapter's own words (`success`, `done`). Recorded, never taken as
    /// completion.
    pub reported: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<ObservationSet>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A robot, a simulator or a fake behind one interface.
pub trait RobotAdapter {
    fn capabilities(&self) -> AdapterCapabilities;

    /// What it sees now.
    ///
    /// # Errors
    ///
    /// When it cannot observe; the checks are unconfirmed.
    fn observe(&mut self) -> Result<ObservationSet, String>;

    /// Carries out one step, once per operation id.
    ///
    /// # Errors
    ///
    /// When the step could not be sent or its outcome is unknown; the step
    /// is unconfirmed, and a resend uses the same operation id.
    fn execute(&mut self, request: &StepRequest) -> Result<AdapterReport, String>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepRunStatus {
    /// Sent, and every expected result held in an observation (or the step
    /// expects none and the adapter answered).
    Completed,
    /// Sent, and an expected result was observed not to hold.
    Failed,
    /// Sent, but what happened could not be confirmed.
    Unconfirmed,
    /// Not sent: a safety hold is not released for this content.
    Held,
    /// Not sent: a precondition does not hold.
    Blocked,
    /// Not sent yet: it waits for an earlier step or the next call.
    Pending,
}

impl StepRunStatus {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            StepRunStatus::Completed => "completed",
            StepRunStatus::Failed => "failed",
            StepRunStatus::Unconfirmed => "unconfirmed",
            StepRunStatus::Held => "held",
            StepRunStatus::Blocked => "blocked",
            StepRunStatus::Pending => "pending",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepResult {
    pub step_id: String,
    pub operation_id: String,
    pub status: StepRunStatus,
    /// How often it was sent, over every call of the run.
    pub attempts: u32,
    /// True when at least one expected result was checked and all held.
    pub verified: bool,
    /// Preconditions and holds checked before sending.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<CheckOutcome>,
    /// Expected results checked afterwards.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<CheckOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter_reported: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_id: Option<String>,
    /// The evidence the step rests on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkRunStatus {
    /// Nothing was sent: the card is not current or approved, or the
    /// adapter lacks a capability.
    Refused,
    /// A hold or precondition stopped it.
    Blocked,
    /// Some steps wait.
    Partial,
    /// A step failed or could not be confirmed.
    Failed,
    /// Every step completed.
    Completed,
}

impl WorkRunStatus {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            WorkRunStatus::Refused => "refused",
            WorkRunStatus::Blocked => "blocked",
            WorkRunStatus::Partial => "partial",
            WorkRunStatus::Failed => "failed",
            WorkRunStatus::Completed => "completed",
        }
    }
}

/// One run of a card on one adapter, resumable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkRun {
    pub schema_version: String,
    pub kind: String,
    pub run_id: String,
    pub card_id: String,
    pub card_revision: u64,
    pub card_digest: String,
    pub adapter_id: String,
    pub adapter_kind: AdapterKind,
    pub status: WorkRunStatus,
    pub steps: Vec<StepResult>,
    pub reasons: Vec<String>,
}

impl WorkRun {
    #[must_use]
    pub fn step(&self, id: &str) -> Option<&StepResult> {
        self.steps.iter().find(|step| step.step_id == id)
    }
}

/// Choices for [`run`].
#[derive(Clone, Debug, Default)]
pub struct RunOptions {
    /// Default: the previous run's, else derived from the card's content
    /// and the adapter.
    pub run_id: Option<String>,
    /// Send at most this many steps now; call again with the run to resume.
    pub max_steps: Option<usize>,
}

/// The operation id of a step in a run: the same on every resend.
#[must_use]
pub fn operation_id(run_id: &str, card_digest: &str, step_id: &str) -> String {
    let joined = [run_id, card_digest, step_id].join("\u{1f}");
    format!("op-{}", &sha256_hex(joined.as_bytes())[..16])
}

/// Runs `card` on `adapter`, after `previous` when resuming. Refuses unless
/// `validation` is of this content and current, the card is approved for
/// this content, and the adapter offers every capability. Steps run in the
/// order `after` gives; a step is sent only when the steps it waits for
/// completed, its holds are released and its preconditions hold.
#[must_use]
pub fn run(
    card: &WorkCard,
    validation: &CardValidation,
    adapter: &mut dyn RobotAdapter,
    previous: Option<&WorkRun>,
    options: &RunOptions,
) -> WorkRun {
    let digest = card.digest();
    let capabilities = adapter.capabilities();
    let run_id = options
        .run_id
        .clone()
        .or_else(|| previous.map(|run| run.run_id.clone()))
        .unwrap_or_else(|| {
            let joined = [digest.as_str(), capabilities.adapter_id.as_str()].join("\u{1f}");
            format!("wrun-{}", &sha256_hex(joined.as_bytes())[..16])
        });
    let mut record = WorkRun {
        schema_version: crate::sdk::SCHEMA_VERSION.into(),
        kind: RUN_KIND.into(),
        run_id: run_id.clone(),
        card_id: card.card_id.clone(),
        card_revision: card.revision,
        card_digest: digest.clone(),
        adapter_id: capabilities.adapter_id.clone(),
        adapter_kind: capabilities.kind,
        status: WorkRunStatus::Refused,
        steps: Vec::new(),
        reasons: Vec::new(),
    };
    let mut refusals = Vec::new();
    if validation.digest.as_deref() != Some(digest.as_str()) {
        refusals.push("the validation given is of other content than this card".to_string());
    } else if validation.status != CardStatus::Current {
        refusals.push(format!(
            "the card is {}, not current on its documents",
            validation.status.name()
        ));
    }
    if !card.approved() {
        refusals.push("the card is not approved for this content".into());
    }
    let missing: Vec<&String> = card
        .required_capabilities
        .iter()
        .filter(|capability| !capabilities.capabilities.contains(capability))
        .collect();
    if !missing.is_empty() {
        refusals.push(format!(
            "the adapter {} does not offer {}",
            capabilities.adapter_id,
            missing
                .iter()
                .map(|capability| capability.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if let Some(previous) = previous
        && (previous.run_id != run_id || previous.card_digest != digest)
    {
        refusals.push("the previous run is another run or of other card content".into());
    }
    let order = match order(card) {
        Ok(order) => order,
        Err(cycle) => {
            refusals.push(format!(
                "the steps {} wait for each other",
                cycle.join(", ")
            ));
            Vec::new()
        }
    };
    if !refusals.is_empty() {
        record.reasons = refusals;
        return record;
    }

    let calibration = capabilities.calibration_revision.clone();
    let released = card.released_holds();
    let mut sent = 0usize;
    let mut status_of: HashMap<String, StepRunStatus> = HashMap::new();
    for n in order {
        let step = &card.steps[n];
        let operation = operation_id(&run_id, &digest, &step.step_id);
        let earlier = previous.and_then(|run| run.step(&step.step_id));
        let mut result = StepResult {
            step_id: step.step_id.clone(),
            operation_id: operation.clone(),
            status: StepRunStatus::Pending,
            attempts: earlier.map_or(0, |earlier| earlier.attempts),
            verified: false,
            inputs: Vec::new(),
            checks: Vec::new(),
            adapter_reported: None,
            observation_id: None,
            evidence: step.evidence.clone(),
            reason: None,
        };
        if let Some(earlier) = earlier.filter(|earlier| earlier.status == StepRunStatus::Completed)
        {
            status_of.insert(step.step_id.clone(), StepRunStatus::Completed);
            record.steps.push(earlier.clone());
            continue;
        }
        let waiting: Vec<&str> = step
            .after
            .iter()
            .filter(|id| status_of.get(id.as_str()) != Some(&StepRunStatus::Completed))
            .map(String::as_str)
            .collect();
        if !waiting.is_empty() {
            result.reason = Some(format!("waits for {}", waiting.join(", ")));
            status_of.insert(step.step_id.clone(), result.status);
            record.steps.push(result);
            continue;
        }
        let held: Vec<&str> = step
            .holds
            .iter()
            .filter(|hold| !released.contains(&hold.as_str()))
            .map(String::as_str)
            .collect();
        for hold in &step.holds {
            result.inputs.push(outcome(
                hold,
                "hold",
                evaluate_check(
                    card,
                    &Check::HoldReleased { hold: hold.clone() },
                    None,
                    None,
                ),
                None,
            ));
        }
        if !held.is_empty() {
            result.status = StepRunStatus::Held;
            result.reason = Some(format!(
                "the safety hold {} is not released for this content",
                held.join(", ")
            ));
            status_of.insert(step.step_id.clone(), result.status);
            record.steps.push(result);
            continue;
        }
        if !step.preconditions.is_empty() {
            let observation = adapter.observe().ok();
            for id in &step.preconditions {
                if let Some(condition) = card
                    .preconditions
                    .iter()
                    .find(|condition| condition.condition_id == *id)
                {
                    result.inputs.push(outcome(
                        id,
                        "precondition",
                        evaluate_check(
                            card,
                            &condition.check,
                            observation.as_ref(),
                            calibration.as_deref(),
                        ),
                        observation.as_ref(),
                    ));
                }
            }
            let unmet: Vec<String> = result
                .inputs
                .iter()
                .filter(|input| input.status != CheckStatus::Satisfied)
                .map(|input| format!("{} is {}: {}", input.id, input.status.name(), input.reason))
                .collect();
            if !unmet.is_empty() {
                result.status = StepRunStatus::Blocked;
                result.reason = Some(unmet.join("; "));
                status_of.insert(step.step_id.clone(), result.status);
                record.steps.push(result);
                continue;
            }
        }
        if options.max_steps.is_some_and(|max| sent >= max) {
            result.reason = Some("not sent in this call; resume the run".into());
            status_of.insert(step.step_id.clone(), result.status);
            record.steps.push(result);
            continue;
        }
        sent += 1;
        result.attempts += 1;
        let request = StepRequest {
            run_id: run_id.clone(),
            operation_id: operation.clone(),
            card_id: card.card_id.clone(),
            card_digest: digest.clone(),
            step: step.clone(),
        };
        match adapter.execute(&request) {
            Err(problem) => {
                result.status = StepRunStatus::Unconfirmed;
                result.reason = Some(format!(
                    "the adapter could not say what happened: {problem}"
                ));
            }
            Ok(report) => {
                result.adapter_reported = Some(report.reported.clone());
                let observation = match report.observation {
                    Some(observation) => Some(observation),
                    None => adapter.observe().ok(),
                };
                result.observation_id = observation
                    .as_ref()
                    .map(|observation| observation.observation_id.clone());
                result.checks = step
                    .expected
                    .iter()
                    .map(|expected| {
                        outcome(
                            &expected.result_id,
                            "expected",
                            evaluate_check(
                                card,
                                &expected.check,
                                observation.as_ref(),
                                calibration.as_deref(),
                            ),
                            observation.as_ref(),
                        )
                    })
                    .collect();
                let statuses: Vec<CheckStatus> =
                    result.checks.iter().map(|check| check.status).collect();
                result.status = if statuses.contains(&CheckStatus::Failed) {
                    StepRunStatus::Failed
                } else if statuses.contains(&CheckStatus::Unconfirmed) {
                    StepRunStatus::Unconfirmed
                } else {
                    StepRunStatus::Completed
                };
                result.verified = !statuses.is_empty() && result.status == StepRunStatus::Completed;
                if result.status != StepRunStatus::Completed {
                    result.reason = Some(format!(
                        "the adapter reported {:?}, but the observation does not confirm it",
                        report.reported
                    ));
                } else if statuses.is_empty() {
                    result.reason =
                        Some("the step expects no observed result; the adapter answered".into());
                }
            }
        }
        status_of.insert(step.step_id.clone(), result.status);
        record.steps.push(result);
    }
    let statuses: Vec<StepRunStatus> = record.steps.iter().map(|step| step.status).collect();
    record.status = if statuses
        .iter()
        .all(|status| *status == StepRunStatus::Completed)
    {
        WorkRunStatus::Completed
    } else if statuses
        .iter()
        .any(|status| matches!(status, StepRunStatus::Failed | StepRunStatus::Unconfirmed))
    {
        WorkRunStatus::Failed
    } else if statuses
        .iter()
        .any(|status| matches!(status, StepRunStatus::Held | StepRunStatus::Blocked))
    {
        WorkRunStatus::Blocked
    } else {
        WorkRunStatus::Partial
    };
    for step in &record.steps {
        if step.status != StepRunStatus::Completed
            && let Some(reason) = &step.reason
        {
            record
                .reasons
                .push(format!("{} {}: {reason}", step.step_id, step.status.name()));
        }
    }
    record
}

// ---------------------------------------------------------------------------
// The fake adapter.

/// What a fake adapter answers for one step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FakeStep {
    #[serde(default = "success")]
    pub reported: String,
    /// The world after the step; unchanged when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<ObservationSet>,
    /// Fail to answer, as an adapter whose outcome is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn success() -> String {
    "success".into()
}

/// A fake adapter's script: its capabilities, the world before the first
/// step, and per step id what it answers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FakeScript {
    pub capabilities: AdapterCapabilities,
    pub initial: ObservationSet,
    #[serde(default)]
    pub steps: BTreeMap<String, FakeStep>,
}

/// Answers from a [`FakeScript`]; moves nothing. It keeps the operation ids
/// it carried out and answers a repeated one with its first report, as
/// every adapter must.
#[derive(Clone, Debug)]
pub struct FakeAdapter {
    pub script: FakeScript,
    pub world: ObservationSet,
    /// Operation ids carried out, in order; each at most once.
    pub executed: Vec<String>,
    /// Requests received, repeats included.
    pub received: Vec<String>,
    reports: HashMap<String, AdapterReport>,
}

impl FakeAdapter {
    #[must_use]
    pub fn new(script: FakeScript) -> Self {
        Self {
            world: script.initial.clone(),
            script,
            executed: Vec::new(),
            received: Vec::new(),
            reports: HashMap::new(),
        }
    }
}

impl RobotAdapter for FakeAdapter {
    fn capabilities(&self) -> AdapterCapabilities {
        self.script.capabilities.clone()
    }

    fn observe(&mut self) -> Result<ObservationSet, String> {
        Ok(self.world.clone())
    }

    fn execute(&mut self, request: &StepRequest) -> Result<AdapterReport, String> {
        self.received.push(request.operation_id.clone());
        if let Some(report) = self.reports.get(&request.operation_id) {
            return Ok(report.clone());
        }
        let scripted = self.script.steps.get(&request.step.step_id).cloned();
        if let Some(error) = scripted.as_ref().and_then(|step| step.error.clone()) {
            return Err(error);
        }
        self.executed.push(request.operation_id.clone());
        if let Some(observation) = scripted.as_ref().and_then(|step| step.observation.clone()) {
            self.world = observation;
        }
        let report = AdapterReport {
            operation_id: request.operation_id.clone(),
            reported: scripted.map_or_else(success, |step| step.reported),
            observation: Some(self.world.clone()),
            note: Some("fake adapter: fixed observations, nothing moved".into()),
        };
        self.reports
            .insert(request.operation_id.clone(), report.clone());
        Ok(report)
    }
}
