//! The third phase, and the checks around it: a dry run that changes
//! nothing, applying a plan under the caller's permissions, and replaying
//! a stored run to see that it reproduces.
//!
//! Applying re-checks that every document is still at the revision the
//! plan read and that the sidecar has not been changed by anyone else
//! since. Each operation is applied once: a resend or a resume after a
//! crash finds what is already there (by annotation id and run id) and
//! does not write it again. Proposals never overwrite what a person made
//! or decided; see [`crate::sdk::merge_candidates`].

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::adapter::DocumentIdentity;
use super::definition::{ConfirmationStatus, RecipeDefinition};
use super::execute::{PlanOptions, RoleDocument, conflicts_of, plan, variables_as_json};
use super::run::{ConflictRecord, OperationStatus, Proposal, RecipeRun, RunStatus};
use crate::sdk::annotation::{Annotation, AnnotationSet, ReviewStatus, merge_candidates};

/// What a dry run would do to a sidecar, which it leaves as it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DryRunReport {
    pub run_id: String,
    pub status: RunStatus,
    /// Annotation ids that would be added.
    pub would_add: Vec<String>,
    /// Undecided proposals of earlier runs that would be replaced.
    pub would_update: Vec<String>,
    /// Proposals that would be added beside an annotation a person made or
    /// decided, as conflicting candidates.
    pub would_conflict: Vec<String>,
    /// Proposals the sidecar already holds as they are.
    pub unchanged: Vec<String>,
    pub conflicts: Vec<ConflictRecord>,
    /// The sidecar revision the plan was made against, and the one given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_revision: Option<u64>,
    pub current_revision: u64,
    /// Why applying the plan now would be refused, if it would.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale: Option<String>,
    /// Always false: a dry run writes nothing.
    pub source_changed: bool,
    pub annotations_changed: bool,
}

/// Which changes the caller allows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyPolicy {
    /// `add` (a new proposal), `update` (replace an undecided proposal of
    /// an earlier run) and `conflict` (add a candidate beside an
    /// annotation a person made or decided). Default: all three.
    #[serde(default = "all_changes")]
    pub allow: Vec<String>,
    /// Apply at most this many operations now; the rest stay pending for
    /// a later call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_operations: Option<usize>,
    /// Apply a recipe that is still a draft.
    #[serde(default)]
    pub allow_draft: bool,
}

fn all_changes() -> Vec<String> {
    vec!["add".into(), "update".into(), "conflict".into()]
}

impl Default for ApplyPolicy {
    fn default() -> Self {
        Self {
            allow: all_changes(),
            max_operations: None,
            allow_draft: false,
        }
    }
}

/// Why a plan was not applied. Nothing was changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyError {
    /// `not_planned`, `draft_recipe`, `missing_document`,
    /// `stale_document`, `wrong_sidecar` or `stale_annotations`.
    pub code: String,
    pub message: String,
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ApplyError {}

fn refuse(code: &str, message: impl Into<String>) -> ApplyError {
    ApplyError {
        code: code.into(),
        message: message.into(),
    }
}

/// What applying did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyReport {
    pub run_id: String,
    pub status: RunStatus,
    /// Operations applied by this call.
    pub applied: Vec<String>,
    /// Operations found already applied (a resend or a resume).
    pub already_applied: Vec<String>,
    pub unchanged: Vec<String>,
    pub conflicts: Vec<String>,
    pub refused: Vec<String>,
    /// Operations left for a later call.
    pub pending: Vec<String>,
    pub annotation_revision: u64,
    /// The run with each operation's status and the progress.
    pub run: RecipeRun,
}

/// `value` with every number rounded to 1e-6, so that records read back
/// from JSON text compare equal to the ones written: a parser may land one
/// unit in the last place away from the number written.
#[must_use]
pub fn rounded(value: &Value) -> Value {
    match value {
        Value::Number(number) if !number.is_i64() && !number.is_u64() => number
            .as_f64()
            .and_then(|float| serde_json::Number::from_f64((float * 1e6).round() / 1e6))
            .map_or_else(|| value.clone(), Value::Number),
        Value::Array(items) => Value::Array(items.iter().map(rounded).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), rounded(item)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn comparable_json(value: &impl Serialize) -> Value {
    rounded(&serde_json::to_value(value).unwrap_or_default())
}

fn same_content(stored: &Annotation, proposed: &Annotation) -> bool {
    (stored.target.selectors == proposed.target.selectors
        || comparable_json(&stored.target.selectors) == comparable_json(&proposed.target.selectors))
        && (stored.body == proposed.body
            || comparable_json(&stored.body) == comparable_json(&proposed.body))
}

/// Where the proposal of an operation already is in the sidecar, put there
/// by this run.
fn stored<'a>(set: &'a AnnotationSet, run_id: &str, proposal: &Proposal) -> Option<&'a Annotation> {
    let id = &proposal.annotation.id;
    let conflict_id = format!("{id}~{run_id}");
    set.annotations.iter().find(|annotation| {
        (annotation.id == *id || annotation.id == conflict_id)
            && annotation.origin.run_id.as_deref() == Some(run_id)
            && same_content(annotation, &proposal.annotation)
    })
}

fn identity_check(run: &RecipeRun, current: &[(&str, DocumentIdentity)]) -> Result<(), ApplyError> {
    for document in &run.documents {
        let Some((_, identity)) = current.iter().find(|(role, _)| *role == document.role) else {
            return Err(refuse(
                "missing_document",
                format!("give the {} document to check its revision", document.role),
            ));
        };
        if identity.source_sha256 != document.source_sha256 {
            return Err(refuse(
                "stale_document",
                format!(
                    "the {} document changed since the plan (source {} is now {}); plan again",
                    document.role, document.source_sha256, identity.source_sha256
                ),
            ));
        }
        if identity.rendition_id != document.rendition_id {
            return Err(refuse(
                "stale_document",
                format!(
                    "the {} document is displayed differently since the plan (rendition {} is now {}); element ids may differ, plan again",
                    document.role, document.rendition_id, identity.rendition_id
                ),
            ));
        }
    }
    Ok(())
}

/// The sidecar revision a plan expects, counting the operations of this
/// run already in it: each applied one moved the revision by one.
fn expected_revision(run: &RecipeRun, set: &AnnotationSet) -> Option<u64> {
    let present = run
        .proposals
        .iter()
        .zip(&run.operations)
        .filter(|(proposal, operation)| {
            !matches!(
                operation.status,
                OperationStatus::Applied | OperationStatus::Conflict
            ) && stored(set, &run.run_id, proposal).is_some()
        })
        .count() as u64;
    match run.progress.last_applied_revision {
        Some(revision) => Some(revision + present),
        None => run.annotation_revision.map(|revision| revision + present),
    }
}

/// Simulates applying `run` to `set` with every change allowed, and says
/// what would happen. `set` is not changed.
#[must_use]
pub fn dry_run(run: &RecipeRun, set: &AnnotationSet) -> DryRunReport {
    let mut report = DryRunReport {
        run_id: run.run_id.clone(),
        status: run.status,
        would_add: Vec::new(),
        would_update: Vec::new(),
        would_conflict: Vec::new(),
        unchanged: Vec::new(),
        conflicts: Vec::new(),
        planned_revision: run.annotation_revision,
        current_revision: set.revision,
        stale: None,
        source_changed: false,
        annotations_changed: false,
    };
    if let Some(expected) = expected_revision(run, set)
        && expected != set.revision
    {
        report.stale = Some(format!(
            "the sidecar is at revision {}, the plan expects {expected}: someone changed it since; plan again",
            set.revision
        ));
    }
    for proposal in &run.proposals {
        report.conflicts.extend(conflicts_of(proposal, set));
        if stored(set, &run.run_id, proposal).is_some() {
            report.unchanged.push(proposal.annotation.id.clone());
            continue;
        }
        match set.get(&proposal.annotation.id) {
            Some(existing) if existing.is_human_owned() => {
                if same_content(existing, &proposal.annotation) {
                    report.unchanged.push(proposal.annotation.id.clone());
                } else {
                    report.would_conflict.push(proposal.annotation.id.clone());
                }
            }
            Some(_) => report.would_update.push(proposal.annotation.id.clone()),
            None => report.would_add.push(proposal.annotation.id.clone()),
        }
    }
    report
}

/// Applies the pending operations of `run` to `set`.
///
/// `current` gives each role's document identity now; the plan is refused
/// when any changed, when the sidecar was changed by anyone else since the
/// plan (or the last apply of this run), when the run proposes nothing
/// because it is blocked or not applicable, and when the recipe is a draft
/// and the policy does not allow drafts. Operations the policy does not
/// allow are refused one by one; with `maxOperations` the rest stay
/// pending, and calling again with the returned run carries on.
///
/// # Errors
///
/// When the plan is refused as a whole; `set` is then unchanged.
pub fn apply(
    run: &RecipeRun,
    set: &mut AnnotationSet,
    current: &[(&str, DocumentIdentity)],
    policy: &ApplyPolicy,
) -> Result<ApplyReport, ApplyError> {
    if !matches!(
        run.status,
        RunStatus::Planned | RunStatus::Undecided | RunStatus::Partial | RunStatus::Completed
    ) {
        return Err(refuse(
            "not_planned",
            format!(
                "the run is {} and proposes nothing: {}",
                run.status.name(),
                run.reasons.join("; ")
            ),
        ));
    }
    if run.recipe.confirmation == ConfirmationStatus::Draft && !policy.allow_draft {
        return Err(refuse(
            "draft_recipe",
            "the recipe is a draft; confirm it, or allow drafts to apply",
        ));
    }
    if run.recipe.confirmation == ConfirmationStatus::Deprecated {
        return Err(refuse("draft_recipe", "the recipe is retired"));
    }
    identity_check(run, current)?;
    if let Some(document) = run.annotated()
        && set.document_id != document.document_id
    {
        return Err(refuse(
            "wrong_sidecar",
            format!(
                "the sidecar is for {}, the run annotates {}",
                set.document_id, document.document_id
            ),
        ));
    }
    if let Some(expected) = expected_revision(run, set)
        && expected != set.revision
    {
        return Err(refuse(
            "stale_annotations",
            format!(
                "the sidecar is at revision {}, the plan expects {expected}: someone changed it since; plan again",
                set.revision
            ),
        ));
    }
    let mut run = run.clone();
    let mut report = ApplyReport {
        run_id: run.run_id.clone(),
        status: run.status,
        applied: Vec::new(),
        already_applied: Vec::new(),
        unchanged: Vec::new(),
        conflicts: Vec::new(),
        refused: Vec::new(),
        pending: Vec::new(),
        annotation_revision: set.revision,
        run: run.clone(),
    };
    let mut budget = policy.max_operations.unwrap_or(usize::MAX);
    let run_id = run.run_id.clone();
    for (proposal, operation) in run.proposals.iter().zip(run.operations.iter_mut()) {
        if matches!(
            operation.status,
            OperationStatus::Applied | OperationStatus::Conflict | OperationStatus::Unchanged
        ) {
            continue;
        }
        if let Some(found) = stored(set, &run_id, proposal) {
            operation.status = if found.id == proposal.annotation.id {
                OperationStatus::Applied
            } else {
                OperationStatus::Conflict
            };
            if found.id != proposal.annotation.id {
                operation.stored_as = Some(found.id.clone());
            }
            operation.reason = Some("already in the sidecar".into());
            report.already_applied.push(operation.operation_id.clone());
            continue;
        }
        let existing = set.get(&proposal.annotation.id);
        let change = match existing {
            Some(existing) if existing.is_human_owned() => {
                if same_content(existing, &proposal.annotation) {
                    operation.status = OperationStatus::Unchanged;
                    operation.reason = Some("a person's annotation already says this".into());
                    report.unchanged.push(operation.operation_id.clone());
                    continue;
                }
                "conflict"
            }
            Some(_) => "update",
            None => "add",
        };
        if !policy.allow.iter().any(|allowed| allowed == change) {
            operation.status = OperationStatus::Refused;
            operation.reason = Some(format!("the caller does not allow {change}"));
            report.refused.push(operation.operation_id.clone());
            continue;
        }
        if budget == 0 {
            operation.status = OperationStatus::Pending;
            report.pending.push(operation.operation_id.clone());
            continue;
        }
        let mut annotation = proposal.annotation.clone();
        let clashes = conflicts_of(proposal, set);
        if clashes.iter().any(|clash| clash.kind == "same_target") {
            annotation.conflicts_with = clashes
                .iter()
                .filter(|clash| clash.kind == "same_target")
                .map(|clash| clash.existing_id.clone())
                .collect();
            annotation.review.status = ReviewStatus::NeedsReview;
            annotation.review.requires_review = true;
        }
        let merged = merge_candidates(set, vec![annotation], set.revision)
            .expect("the revision was just read");
        budget -= 1;
        operation.applied_revision = Some(set.revision);
        if let Some(conflict) = merged.conflicts.first() {
            operation.status = OperationStatus::Conflict;
            operation.stored_as = Some(conflict.clone());
            report.conflicts.push(operation.operation_id.clone());
        } else {
            operation.status = OperationStatus::Applied;
            report.applied.push(operation.operation_id.clone());
        }
        run.progress.last_applied_revision = Some(set.revision);
    }
    if !report.already_applied.is_empty()
        || !report.applied.is_empty()
        || !report.conflicts.is_empty()
    {
        run.progress.last_applied_revision = Some(set.revision);
    }
    run.recount();
    let waiting = run.progress.pending > 0;
    let refused = run.progress.refused > 0;
    run.status = if waiting || refused {
        RunStatus::Partial
    } else {
        RunStatus::Completed
    };
    report.status = run.status;
    report.annotation_revision = set.revision;
    report.run = run;
    Ok(report)
}

/// What replaying a stored run gave.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayReport {
    pub run_id: String,
    /// True when the targets, values, findings, outputs and proposals are
    /// the same as stored.
    pub reproduced: bool,
    /// What differs, by part.
    pub differences: Vec<String>,
    pub run: RecipeRun,
}

fn comparable(run: &RecipeRun) -> Vec<(&'static str, Value)> {
    let plan_status = match run.status {
        RunStatus::Partial | RunStatus::Completed => {
            if run.summary.undecided > 0 {
                RunStatus::Undecided
            } else {
                RunStatus::Planned
            }
        }
        status => status,
    };
    let external: Vec<Value> = run
        .external
        .iter()
        .map(|record| serde_json::to_value(&record.output).unwrap_or_default())
        .collect();
    let parts = vec![
        (
            "recipe",
            serde_json::to_value(&run.recipe).unwrap_or_default(),
        ),
        (
            "documents",
            serde_json::to_value(&run.documents).unwrap_or_default(),
        ),
        (
            "status",
            serde_json::to_value(plan_status).unwrap_or_default(),
        ),
        (
            "variables",
            serde_json::to_value(&run.variables).unwrap_or_default(),
        ),
        (
            "targets",
            serde_json::to_value(&run.targets).unwrap_or_default(),
        ),
        (
            "steps",
            serde_json::to_value(&run.steps).unwrap_or_default(),
        ),
        ("external", Value::Array(external)),
        (
            "outputs",
            serde_json::to_value(&run.outputs).unwrap_or_default(),
        ),
        (
            "findings",
            serde_json::to_value(&run.findings).unwrap_or_default(),
        ),
        (
            "proposals",
            serde_json::to_value(&run.proposals).unwrap_or_default(),
        ),
    ];
    parts
        .into_iter()
        .map(|(part, value)| (part, rounded(&value)))
        .collect()
}

/// Plans `stored` again from what it recorded (its variables and the
/// external answers it used, never asking an executor again) and compares.
/// The same recipe on the same documents reproduces the same comparisons
/// and proposals; a run that asks a model again is a new run, planned with
/// [`plan`], and kept apart from this one.
#[must_use]
pub fn replay(
    stored: &RecipeRun,
    recipe: &RecipeDefinition,
    documents: &[RoleDocument<'_>],
) -> ReplayReport {
    let options = PlanOptions {
        variables: variables_as_json(stored).into_iter().collect(),
        external: stored
            .external
            .iter()
            .map(|record| record.output.clone())
            .collect(),
        run_id: Some(stored.run_id.clone()),
        parent_run_id: stored.parent_run_id.clone(),
    };
    let run = plan(recipe, documents, None, &options, None);
    let mut differences = Vec::new();
    for ((part, before), (_, after)) in comparable(stored).into_iter().zip(comparable(&run)) {
        if before != after {
            differences.push(match part {
                "recipe" => "the recipe is not the one the run used".to_string(),
                "documents" => "a document is not at the revision the run read".to_string(),
                part => format!("{part} differ"),
            });
        }
    }
    ReplayReport {
        run_id: stored.run_id.clone(),
        reproduced: differences.is_empty(),
        differences,
        run,
    }
}
