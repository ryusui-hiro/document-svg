//! The run record: everything one run of a recipe read, resolved, decided
//! and proposes, with the ids that keep a resend or a resume from doing
//! anything twice.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::definition::{ConfirmationStatus, Outcome, ValueType};
use super::locate::{Candidate, TargetStatus};
use super::units::{Quantity, format_number};
use crate::sdk::annotation::Annotation;
use crate::sdk::geometry::Rect;
use crate::sdk::locator::SourceLocator;

/// `kind` of a run record.
pub const RUN_KIND: &str = "document-svg/recipe-run";

fn run_kind() -> String {
    RUN_KIND.into()
}

/// A typed value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TypedValue {
    String {
        value: String,
    },
    Number {
        value: f64,
    },
    Quantity {
        value: f64,
        unit: String,
    },
    Boolean {
        value: bool,
    },
    /// The outcome of a comparison.
    Outcome {
        value: Outcome,
    },
}

impl TypedValue {
    /// As a person reads it: `450 kPa`, `PX-200`, `fail`.
    #[must_use]
    pub fn display(&self) -> String {
        match self {
            TypedValue::String { value } => value.clone(),
            TypedValue::Number { value } => format_number(*value),
            TypedValue::Quantity { value, unit } => Quantity {
                value: *value,
                unit: unit.clone(),
            }
            .display(),
            TypedValue::Boolean { value } => value.to_string(),
            TypedValue::Outcome { value } => value.name().into(),
        }
    }

    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            TypedValue::String { .. } => "string",
            TypedValue::Number { .. } => "number",
            TypedValue::Quantity { .. } => "quantity",
            TypedValue::Boolean { .. } => "boolean",
            TypedValue::Outcome { .. } => "outcome",
        }
    }

    #[must_use]
    pub fn is(&self, value_type: ValueType) -> bool {
        self.type_name() == value_type.name()
    }
}

/// Where a run stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// The recipe, the variables or the documents given are not valid.
    Invalid,
    /// The documents are not of the recipe's family, or an exception
    /// says the recipe does not apply. Nothing is proposed.
    NotApplicable,
    /// A required target is missing, ambiguous or unsupported, or an
    /// external step has no output yet. Nothing is proposed.
    Blocked,
    /// Every target resolved and every assertion was decided; the
    /// operations wait to be applied.
    Planned,
    /// Every target resolved, but some assertion could not be decided
    /// (another unit, an unreadable value). Proposals for the decided ones
    /// wait to be applied; the run is not a success.
    Undecided,
    /// Some operations were applied and some wait.
    Partial,
    /// Every operation was applied, or there were none.
    Completed,
}

impl RunStatus {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            RunStatus::Invalid => "invalid",
            RunStatus::NotApplicable => "not_applicable",
            RunStatus::Blocked => "blocked",
            RunStatus::Planned => "planned",
            RunStatus::Undecided => "undecided",
            RunStatus::Partial => "partial",
            RunStatus::Completed => "completed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    pub name: String,
    pub version: String,
}

impl Default for EngineInfo {
    fn default() -> Self {
        Self {
            name: "document-svg".into(),
            version: env!("CARGO_PKG_VERSION").into(),
        }
    }
}

/// Which recipe, which revision, and its digest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeRef {
    pub recipe_id: String,
    pub revision: u64,
    pub digest: String,
    pub confirmation: ConfirmationStatus,
}

/// One document the run read, at the revision it read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunDocument {
    pub role: String,
    pub document_id: String,
    pub source_sha256: String,
    pub rendition_id: String,
    pub source_format: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub annotate: bool,
    pub applicable: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
}

/// Where one step's target was found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetRecord {
    pub step_id: String,
    pub document: String,
    pub status: TargetStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The page-point box of the element, as the document gives it, for
    /// display. A recipe never copies it to another document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<SourceLocator>,
    /// The label, heading or key cell it was found by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_element_id: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub via: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<Candidate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// How a step went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Ok,
    Missing,
    Ambiguous,
    Unsupported,
    /// Ran, but its value could not be decided.
    Unknown,
    /// Not run: an exception skipped it, a step it uses was not available,
    /// or its condition did not hold.
    Skipped,
    /// An external step whose output has not been given.
    PendingExternal,
    /// An external output that does not fit the step.
    Failed,
}

impl StepStatus {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            StepStatus::Ok => "ok",
            StepStatus::Missing => "missing",
            StepStatus::Ambiguous => "ambiguous",
            StepStatus::Unsupported => "unsupported",
            StepStatus::Unknown => "unknown",
            StepStatus::Skipped => "skipped",
            StepStatus::PendingExternal => "pending_external",
            StepStatus::Failed => "failed",
        }
    }
}

/// An element a step's result rests on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    pub document: String,
    pub page_id: String,
    pub element_id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepRecord {
    pub step_id: String,
    #[serde(rename = "type")]
    pub step_type: String,
    pub status: StepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<TypedValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Evidence>,
    /// True when the value rests on an output an external executor
    /// inferred rather than read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inferred: bool,
}

/// Whether an external output was read from the document or guessed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Observation {
    Observed,
    Inferred,
}

/// What an external step is asked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalRequest {
    pub step_id: String,
    pub capability: String,
    pub inputs: BTreeMap<String, TypedValue>,
    /// `sha256:` and the hash of `inputs` as compact JSON with sorted keys;
    /// the output given back must name it.
    pub inputs_digest: String,
    pub output: super::definition::OutputSpec,
}

/// What an external executor answered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalOutput {
    pub step_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability: Option<String>,
    /// The model, person or service that answered.
    pub model_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The digest of the inputs it answered for.
    pub inputs_digest: String,
    pub observation: Observation,
    /// The answer, in the step's output type (a quantity as
    /// `{"value", "unit"}`).
    pub output: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// An external output as a run used it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalRecord {
    #[serde(flatten)]
    pub output: ExternalOutput,
    pub inputs: BTreeMap<String, TypedValue>,
    /// `given` when the caller passed it in, `executor` when the engine's
    /// executor produced it during this run.
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExceptionRecord {
    pub id: String,
    pub kind: super::definition::ExceptionKind,
    pub effect: super::definition::Effect,
    /// False for a retired condition or one from a later revision.
    pub evaluated: bool,
    pub matched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub step_id: String,
    pub outcome: Outcome,
    pub message: String,
}

/// Why a proposal may clash with what is already there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictRecord {
    pub operation_id: String,
    pub annotation_id: String,
    /// The annotation a person made or decided on.
    pub existing_id: String,
    /// `same_id` or `same_target`.
    pub kind: String,
}

/// One annotation the run proposes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    pub operation_id: String,
    /// The propose_annotation step.
    pub step_id: String,
    /// The query or extract step whose element it is on.
    pub target_step_id: String,
    pub annotation: Annotation,
}

/// What happened to one operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationStatus {
    /// Not applied yet.
    Pending,
    /// Applied: the proposal is in the sidecar.
    Applied,
    /// The sidecar already held exactly this; nothing was written.
    Unchanged,
    /// Added beside an annotation a person made or decided, as a
    /// conflicting candidate.
    Conflict,
    /// The caller's permissions do not allow it.
    Refused,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationRecord {
    pub operation_id: String,
    /// `propose_annotation`.
    pub kind: String,
    /// `add` or `update`, as planned against the sidecar the plan saw.
    pub change: String,
    pub annotation_id: String,
    pub status: OperationStatus,
    /// The sidecar revision right after it was applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_revision: Option<u64>,
    /// The id it was stored under, when not `annotationId` (a conflicting
    /// candidate is stored as `<id>~<runId>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored_as: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// How far applying has got.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub applied: usize,
    pub unchanged: usize,
    pub conflicts: usize,
    pub refused: usize,
    pub pending: usize,
    /// The sidecar revision after the last operation applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_applied_revision: Option<u64>,
}

/// Counts for measuring a run.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    pub targets: usize,
    pub resolved: usize,
    pub missing: usize,
    pub ambiguous: usize,
    pub unsupported: usize,
    pub assertions: usize,
    pub undecided: usize,
    pub findings: usize,
    pub proposals: usize,
}

/// An issue with the recipe, the variables or the documents.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    /// `error` or `warning`.
    pub severity: String,
    pub code: String,
    pub path: String,
    pub message: String,
}

impl Issue {
    #[must_use]
    pub fn error(code: &str, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: "error".into(),
            code: code.into(),
            path: path.into(),
            message: message.into(),
        }
    }

    #[must_use]
    pub fn warning(code: &str, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: "warning".into(),
            code: code.into(),
            path: path.into(),
            message: message.into(),
        }
    }

    #[must_use]
    pub fn is_error(&self) -> bool {
        self.severity == "error"
    }
}

/// One run of a recipe on documents. Its serialized form is described by
/// `schemas/1.0/recipe-run.schema.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeRun {
    pub schema_version: String,
    #[serde(default = "run_kind")]
    pub kind: String,
    /// The same for the same recipe, documents, variables and external
    /// outputs, so a resent request is the same run.
    pub run_id: String,
    /// The run this one was started after, when the caller said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_run_id: Option<String>,
    pub status: RunStatus,
    pub engine: EngineInfo,
    pub recipe: RecipeRef,
    pub documents: Vec<RunDocument>,
    /// The revision of the annotated document's sidecar the plan was made
    /// against, when one was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation_revision: Option<u64>,
    pub variables: BTreeMap<String, TypedValue>,
    pub targets: Vec<TargetRecord>,
    pub steps: Vec<StepRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external: Vec<ExternalRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_external: Vec<ExternalRequest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exceptions: Vec<ExceptionRecord>,
    pub outputs: BTreeMap<String, Option<TypedValue>>,
    pub findings: Vec<Finding>,
    pub proposals: Vec<Proposal>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<ConflictRecord>,
    pub operations: Vec<OperationRecord>,
    pub progress: Progress,
    /// Why the run is invalid, not applicable, blocked or undecided.
    pub reasons: Vec<String>,
    pub issues: Vec<Issue>,
    pub summary: RunSummary,
}

impl RecipeRun {
    /// The record of the step with this id.
    #[must_use]
    pub fn step(&self, id: &str) -> Option<&StepRecord> {
        self.steps.iter().find(|step| step.step_id == id)
    }

    /// Where the step with this id found its target.
    #[must_use]
    pub fn target(&self, id: &str) -> Option<&TargetRecord> {
        self.targets.iter().find(|target| target.step_id == id)
    }

    /// The document the run annotates.
    #[must_use]
    pub fn annotated(&self) -> Option<&RunDocument> {
        self.documents
            .iter()
            .find(|document| document.annotate)
            .or_else(|| self.documents.first())
    }

    pub(crate) fn recount(&mut self) {
        let mut progress = Progress {
            last_applied_revision: self.progress.last_applied_revision,
            ..Progress::default()
        };
        for operation in &self.operations {
            match operation.status {
                OperationStatus::Pending => progress.pending += 1,
                OperationStatus::Applied => progress.applied += 1,
                OperationStatus::Unchanged => progress.unchanged += 1,
                OperationStatus::Conflict => progress.conflicts += 1,
                OperationStatus::Refused => progress.refused += 1,
            }
        }
        self.progress = progress;
    }
}
