//! Carrying a plan out through an adapter, once: the checks before
//! anything is sent, the run record that a resend or a resume reads, and
//! reconciling operations whose result was lost.
//!
//! Each send is identified by the run id, the operation id and the
//! operation's input digest. An operation already completed in the run is
//! not sent again; the same run and operation with another digest is a
//! conflict and nothing is sent. An operation sent without a result is
//! `uncertain`: it is never sent again and never taken as done until a
//! machine log or an observation says which ([`reconcile`]).

use serde::{Deserialize, Serialize};

use super::model::*;
use super::plan::reach;
use super::{SCHEMA_VERSION, short_id};
use crate::sdk::recipe::definition::ConfirmationStatus;
use crate::sdk::recipe::{ApplyError, RunStatus};

/// Why nothing was sent: the code and what to do. The same shape as a
/// recipe's [`ApplyError`].
pub type Refusal = ApplyError;

fn refuse(code: &str, message: impl Into<String>) -> Refusal {
    ApplyError {
        code: code.into(),
        message: message.into(),
    }
}

/// What an adapter answers for one operation.
#[derive(Clone, Debug, PartialEq)]
pub enum SendOutcome {
    Completed,
    /// The machine's own record already has this run, operation and
    /// digest: done before, not done again.
    AlreadyCompleted,
    /// Sent; whether it ran is not known.
    Uncertain(String),
    /// The adapter says it did not run.
    Failed(String),
    /// The machine's record has this run and operation with another digest.
    Conflict(String),
}

/// An output a plan can be sent to: a machine, a simulation, a program
/// writer.
pub trait WorkAdapter {
    /// `simulation`, `gcode`, ...
    fn name(&self) -> &str;
    /// Whether this adapter can drive `tool`; checked for every tool of the
    /// plan before anything is sent.
    fn supports_tool(&self, tool: &ToolProfile) -> Result<(), String>;
    /// Sends one operation of `run_id`.
    fn send(&mut self, run_id: &str, operation: &Operation) -> SendOutcome;
}

/// What the caller allows and knows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecuteOptions {
    /// Default: derived from the plan and the adapter, so the same request
    /// is the same run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_run_id: Option<String>,
    /// Send at most this many operations now; the rest wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_operations: Option<usize>,
    /// The display revision the application shows now; a plan made on
    /// another is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_revision: Option<String>,
    /// Send a plan whose job is still a draft.
    #[serde(default)]
    pub allow_draft: bool,
}

/// What one call did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecuteReport {
    pub run_id: String,
    /// Operations sent and completed by this call.
    pub sent: Vec<String>,
    /// Operations found completed already and not sent.
    pub already_completed: Vec<String>,
    /// Operations whose result was lost in this call.
    pub uncertain: Vec<String>,
    pub failed: Vec<String>,
    /// Operations left for a later call.
    pub pending: Vec<String>,
    /// Why the call stopped before the end, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
    pub run: WorkRun,
}

/// The run id a plan and adapter derive.
#[must_use]
pub fn derive_run_id(plan: &MotionRecipe, adapter: &str) -> String {
    format!("run-{}", short_id(&[&plan.plan_id, adapter]))
}

/// A run with every operation pending.
#[must_use]
pub fn new_run(plan: &MotionRecipe, adapter: &str, options: &ExecuteOptions) -> WorkRun {
    let mut run = WorkRun {
        schema_version: SCHEMA_VERSION.into(),
        kind: RUN_KIND.into(),
        run_id: options
            .run_id
            .clone()
            .unwrap_or_else(|| derive_run_id(plan, adapter)),
        parent_run_id: options.parent_run_id.clone(),
        plan_id: plan.plan_id.clone(),
        adapter: adapter.into(),
        machine_id: plan.machine.machine_id.clone(),
        calibration_revision: plan.calibration.as_ref().map(|c| c.revision.clone()),
        status: RunStatus::Planned,
        operations: plan
            .operations
            .iter()
            .map(|op| WorkOperationRecord {
                operation_id: op.operation_id.clone(),
                kind: op.kind,
                input_digest: op.input_digest.clone(),
                status: WorkStatus::Pending,
                attempts: 0,
                completed_by: None,
                evidence: None,
                reason: None,
            })
            .collect(),
        progress: WorkProgress::default(),
        reasons: Vec::new(),
    };
    run.recount();
    run
}

/// The checks made before anything is sent, against the machine as it is
/// now: the plan is planned, made for this machine, unit, calibration and
/// profile revision, on the display shown now, with tools the adapter can
/// drive and every target in reach.
///
/// # Errors
///
/// The first check that fails; nothing has been sent.
pub fn preflight(
    plan: &MotionRecipe,
    profile: &MachineProfile,
    adapter: &dyn WorkAdapter,
    options: &ExecuteOptions,
) -> Result<(), Refusal> {
    if plan.status != RunStatus::Planned {
        return Err(refuse(
            "not_planned",
            format!(
                "the plan is {}: {}",
                plan.status.name(),
                plan.reasons.join("; ")
            ),
        ));
    }
    match plan.confirmation.status {
        ConfirmationStatus::Deprecated => {
            return Err(refuse("deprecated_job", "the job is deprecated"));
        }
        ConfirmationStatus::Draft if !options.allow_draft => {
            return Err(refuse(
                "draft_job",
                "the job is a draft: confirm it, or allow drafts for a trial",
            ));
        }
        _ => {}
    }
    if profile.machine_id != plan.machine.machine_id {
        return Err(refuse(
            "machine_mismatch",
            format!(
                "the plan is for {}, the profile is {}",
                plan.machine.machine_id, profile.machine_id
            ),
        ));
    }
    if profile.unit != plan.units.length {
        return Err(refuse(
            "unit_mismatch",
            format!(
                "the plan is in {} and the machine in {}; units are never converted implicitly: plan again",
                plan.units.length, profile.unit
            ),
        ));
    }
    let current = profile.calibration.as_ref();
    let planned = plan.calibration.as_ref();
    match (planned, current) {
        (Some(planned), Some(current)) if planned.surface_id != current.surface_id => {
            return Err(refuse(
                "calibration_mismatch",
                format!(
                    "the plan is placed on surface {}, the machine is calibrated on {}",
                    planned.surface_id, current.surface_id
                ),
            ));
        }
        (Some(planned), Some(current)) if planned.revision != current.revision => {
            return Err(refuse(
                "stale_calibration",
                format!(
                    "the plan used calibration {}; the machine is now at {}: plan again",
                    planned.revision, current.revision
                ),
            ));
        }
        (_, None) => {
            return Err(refuse(
                "calibration_missing",
                "the machine profile has no calibration",
            ));
        }
        _ => {}
    }
    if profile.revision != plan.machine.revision {
        return Err(refuse(
            "stale_profile",
            format!(
                "the plan used profile revision {}; the machine is now at {}: plan again",
                plan.machine.revision, profile.revision
            ),
        ));
    }
    if let Some(shown) = &options.display_revision
        && *shown != plan.source.display_revision
    {
        return Err(refuse(
            "stale_display",
            format!(
                "the plan was made on display {}; the drawing is shown as {}: plan again",
                plan.source.display_revision, shown
            ),
        ));
    }
    for tool in &plan.tools {
        let Some(current) = profile.tool(&tool.tool_id) else {
            return Err(refuse(
                "unsupported_tool",
                format!("the machine no longer has tool {}", tool.tool_id),
            ));
        };
        if current.kind != tool.kind {
            return Err(refuse(
                "unsupported_tool",
                format!(
                    "tool {} is now a {}, the plan used a {}",
                    tool.tool_id, current.kind, tool.kind
                ),
            ));
        }
        adapter.supports_tool(current).map_err(|problem| {
            refuse(
                "unsupported_tool",
                format!(
                    "{} cannot drive {}: {problem}",
                    adapter.name(),
                    tool.tool_id
                ),
            )
        })?;
    }
    for op in &plan.operations {
        for point in &op.path {
            if let Some(problem) = reach(profile, *point) {
                return Err(refuse(
                    "out_of_range",
                    format!("{} {problem}", op.operation_id),
                ));
            }
        }
    }
    Ok(())
}

/// The run to carry on with: `previous` when given (checked against the
/// plan), else a new one.
///
/// # Errors
///
/// `run_conflict` when the run id is reused for another plan or an
/// operation's digest differs; `uncertain_operations` when an operation's
/// result is still unknown.
pub fn resume_run(
    plan: &MotionRecipe,
    adapter: &str,
    previous: Option<&WorkRun>,
    options: &ExecuteOptions,
) -> Result<WorkRun, Refusal> {
    let Some(previous) = previous else {
        return Ok(new_run(plan, adapter, options));
    };
    if let Some(id) = &options.run_id
        && *id != previous.run_id
    {
        return Ok(new_run(plan, adapter, options));
    }
    if previous.plan_id != plan.plan_id {
        return Err(refuse(
            "run_conflict",
            format!(
                "run {} belongs to plan {}, not {}: the same run id with another input",
                previous.run_id, previous.plan_id, plan.plan_id
            ),
        ));
    }
    let mut run = previous.clone();
    for op in &plan.operations {
        match run.record(&op.operation_id) {
            Some(record) if record.input_digest != op.input_digest => {
                return Err(refuse(
                    "run_conflict",
                    format!(
                        "{} in run {} was {} and is now {}: the same run and operation with another input",
                        op.operation_id, run.run_id, record.input_digest, op.input_digest
                    ),
                ));
            }
            Some(_) => {}
            None => {
                return Err(refuse(
                    "run_conflict",
                    format!("{} is not in run {}", op.operation_id, run.run_id),
                ));
            }
        }
    }
    if run.operations.len() != plan.operations.len() {
        return Err(refuse(
            "run_conflict",
            format!("run {} lists operations the plan does not have", run.run_id),
        ));
    }
    // A run read back with an operation out was interrupted then.
    for record in &mut run.operations {
        if record.status == WorkStatus::Sent {
            record.status = WorkStatus::Uncertain;
            record.reason =
                Some("the run stopped while it was out; whether it ran is unknown".into());
        }
    }
    run.recount();
    let uncertain: Vec<&str> = run
        .operations
        .iter()
        .filter(|op| op.status == WorkStatus::Uncertain)
        .map(|op| op.operation_id.as_str())
        .collect();
    if !uncertain.is_empty() {
        return Err(refuse(
            "uncertain_operations",
            format!(
                "{} may or may not have run; reconcile with the machine's log or an observation before going on",
                uncertain.join(", ")
            ),
        ));
    }
    Ok(run)
}

/// Sends the plan's operations that are not done yet, in work order, after
/// [`preflight`] and the run checks of [`resume_run`].
///
/// # Errors
///
/// A refusal from either; nothing has been sent then.
pub fn execute(
    plan: &MotionRecipe,
    profile: &MachineProfile,
    previous: Option<&WorkRun>,
    adapter: &mut dyn WorkAdapter,
    options: &ExecuteOptions,
) -> Result<ExecuteReport, Refusal> {
    preflight(plan, profile, adapter, options)?;
    let mut run = resume_run(plan, adapter.name(), previous, options)?;
    let mut report = ExecuteReport {
        run_id: run.run_id.clone(),
        sent: Vec::new(),
        already_completed: Vec::new(),
        uncertain: Vec::new(),
        failed: Vec::new(),
        pending: Vec::new(),
        stopped: None,
        run: run.clone(),
    };
    let budget = options.max_operations.unwrap_or(usize::MAX);
    for op in &plan.operations {
        let index = run
            .operations
            .iter()
            .position(|record| record.operation_id == op.operation_id)
            .expect("checked by resume_run");
        if run.operations[index].status == WorkStatus::Completed {
            report.already_completed.push(op.operation_id.clone());
            continue;
        }
        if report.stopped.is_some() {
            continue;
        }
        if report.sent.len() >= budget {
            report.stopped = Some(format!(
                "sent {budget} operation(s), as many as allowed in one call"
            ));
            continue;
        }
        let record = &mut run.operations[index];
        record.status = WorkStatus::Sent;
        record.attempts += 1;
        match adapter.send(&run.run_id, op) {
            SendOutcome::Completed => {
                record.status = WorkStatus::Completed;
                record.completed_by = Some("adapter".into());
                record.reason = None;
                report.sent.push(op.operation_id.clone());
            }
            SendOutcome::AlreadyCompleted => {
                record.status = WorkStatus::Completed;
                record.completed_by = Some("machine_log".into());
                record.evidence =
                    Some("the machine's record already had this run, operation and digest".into());
                report.already_completed.push(op.operation_id.clone());
            }
            SendOutcome::Uncertain(reason) => {
                record.status = WorkStatus::Uncertain;
                record.reason = Some(reason.clone());
                report.uncertain.push(op.operation_id.clone());
                report.stopped = Some(format!(
                    "{} may or may not have run ({reason}); reconcile before going on",
                    op.operation_id
                ));
            }
            SendOutcome::Failed(reason) => {
                record.status = WorkStatus::Failed;
                record.reason = Some(reason.clone());
                report.failed.push(op.operation_id.clone());
                report.stopped = Some(format!("{} failed: {reason}", op.operation_id));
            }
            SendOutcome::Conflict(reason) => {
                record.status = WorkStatus::Pending;
                record.attempts -= 1;
                record.reason = Some(reason.clone());
                report.stopped = Some(format!("run_conflict: {reason}"));
            }
        }
    }
    run.recount();
    run.reasons = report.stopped.iter().cloned().collect();
    report.pending = run
        .operations
        .iter()
        .filter(|op| matches!(op.status, WorkStatus::Pending | WorkStatus::Failed))
        .map(|op| op.operation_id.clone())
        .collect();
    report.run = run;
    Ok(report)
}

/// Settles operations whose result was lost (`uncertain`, or `sent` in a
/// run that stopped) with what the machine's log or an observation says:
/// `completed`, or `not_executed`, which makes the operation pending again.
/// Evidence about another digest is refused; operations without evidence
/// stay uncertain.
///
/// # Errors
///
/// `unknown_operation`, `run_conflict` or `invalid_evidence`; the run is
/// unchanged then.
pub fn reconcile(
    plan: &MotionRecipe,
    run: &WorkRun,
    evidence: &[Reconciliation],
) -> Result<WorkRun, Refusal> {
    if run.plan_id != plan.plan_id {
        return Err(refuse(
            "run_conflict",
            format!("run {} belongs to plan {}", run.run_id, run.plan_id),
        ));
    }
    let mut run = run.clone();
    for item in evidence {
        let Some(record) = run
            .operations
            .iter_mut()
            .find(|op| op.operation_id == item.operation_id)
        else {
            return Err(refuse(
                "unknown_operation",
                format!("{} is not in run {}", item.operation_id, run.run_id),
            ));
        };
        if record.input_digest != item.input_digest {
            return Err(refuse(
                "run_conflict",
                format!(
                    "the evidence on {} is about {}, the run sent {}",
                    item.operation_id, item.input_digest, record.input_digest
                ),
            ));
        }
        if !matches!(item.evidence.as_str(), "machine_log" | "observation") {
            return Err(refuse(
                "invalid_evidence",
                format!(
                    "evidence is machine_log or observation, not {:?}",
                    item.evidence
                ),
            ));
        }
        if !matches!(record.status, WorkStatus::Uncertain | WorkStatus::Sent) {
            continue;
        }
        match item.outcome.as_str() {
            "completed" => {
                record.status = WorkStatus::Completed;
                record.completed_by = Some(item.evidence.clone());
            }
            "not_executed" => {
                record.status = WorkStatus::Pending;
                record.completed_by = None;
            }
            other => {
                return Err(refuse(
                    "invalid_evidence",
                    format!("outcome is completed or not_executed, not {other:?}"),
                ));
            }
        }
        record.evidence = item.note.clone().or_else(|| Some(item.evidence.clone()));
        record.reason = None;
    }
    run.recount();
    run.reasons = run
        .operations
        .iter()
        .filter(|op| matches!(op.status, WorkStatus::Uncertain | WorkStatus::Sent))
        .map(|op| format!("{} is still uncertain", op.operation_id))
        .collect();
    Ok(run)
}

/// What a machine's journal says about the uncertain operations of `run`:
/// completed where it has an entry with the same digest, not executed
/// where it has none.
#[must_use]
pub fn evidence_from_journal(run: &WorkRun, journal: &MachineJournal) -> Vec<Reconciliation> {
    run.operations
        .iter()
        .filter(|op| matches!(op.status, WorkStatus::Uncertain | WorkStatus::Sent))
        .filter_map(|op| match journal.entry(&run.run_id, &op.operation_id) {
            Some(entry) if entry.input_digest == op.input_digest => Some(Reconciliation {
                operation_id: op.operation_id.clone(),
                input_digest: op.input_digest.clone(),
                outcome: "completed".into(),
                evidence: "machine_log".into(),
                note: Some(format!("machine journal: completed at {} s", entry.time)),
            }),
            Some(_) => None,
            None => Some(Reconciliation {
                operation_id: op.operation_id.clone(),
                input_digest: op.input_digest.clone(),
                outcome: "not_executed".into(),
                evidence: "machine_log".into(),
                note: Some("machine journal: no entry".into()),
            }),
        })
        .collect()
}
