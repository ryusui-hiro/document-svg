//! Inspection recipes (RFC #139): a procedure learned from a demonstration
//! (find, extract, compare, annotate, with evidence) kept as typed JSON and
//! run deterministically on other documents of the same family.
//!
//! Three phases, each usable on its own:
//!
//! 1. [`validate`] / [`validate_value`]: the recipe's shape, references,
//!    types, units, limits and step types, and the variables given.
//! 2. [`plan`]: every target found through a [`DocumentAdapter`] by label,
//!    column heading and row key, text, source reference or element id,
//!    never by a coordinate copied from the demonstration, and reported
//!    resolved, missing, ambiguous or unsupported; the steps run; the
//!    result is a [`RecipeRun`] with the revisions read, the evidence and
//!    the annotations proposed (RFC #120), each with an operation id.
//!    [`dry_run`] says what applying would do to a sidecar.
//! 3. [`apply`]: re-checks the revisions, follows the caller's
//!    [`ApplyPolicy`], applies each operation once and records how far it
//!    got. [`replay`] plans a stored run again from what it recorded.
//!
//! Model judgements are `external` steps: the engine asks an
//! [`ExternalExecutor`] or takes the answer the caller passes in, checks
//! its type and records the model, the inputs and whether the answer was
//! observed or inferred. The engine itself holds no model, key or prompt,
//! and runs no shell or script. The JSON Schemas are
//! `schemas/1.0/recipe.schema.json` and `schemas/1.0/recipe-run.schema.json`.

pub mod adapter;
pub mod apply;
pub mod definition;
pub mod execute;
pub mod json;
pub mod locate;
pub mod metrics;
pub mod run;
pub mod units;
pub mod validate;

pub use adapter::{DocumentAdapter, DocumentIdentity, IndexedAdapter, PageInfo, TextItem};
pub use apply::{
    ApplyError, ApplyPolicy, ApplyReport, DryRunReport, ReplayReport, apply, dry_run, replay,
};
pub use definition::{
    Demonstration, DemonstrationSummary, DemonstrationSummaryDocument, RecipeDefinition,
    RecipePackage, Step, TargetSpec,
};
pub use execute::{ExternalExecutor, PlanOptions, RoleDocument, plan};
pub use locate::TargetStatus;
pub use metrics::{RecipeMetrics, TargetExpectation, measure};
pub use run::{
    ExternalOutput, ExternalRequest, OperationStatus, RecipeRun, RunStatus, StepStatus, TypedValue,
};
pub use validate::{RECIPE_SCHEMA_VERSION, RecipeValidation, validate, validate_value};

/// The package to share: with its demonstrations, or without them, keeping
/// only each demonstration's id, operation count and the roles and source
/// hashes of its documents. Without them no document id, name, element
/// id, page coordinate or value from the demonstration leaves.
#[must_use]
pub fn export_package(package: &RecipePackage, include_demonstrations: bool) -> RecipePackage {
    let mut exported = package.clone();
    if !include_demonstrations {
        let mut summaries: Vec<DemonstrationSummary> = package
            .demonstrations
            .iter()
            .map(|demonstration| DemonstrationSummary {
                id: demonstration.id.clone(),
                operation_count: demonstration.operations.len(),
                documents: demonstration
                    .documents
                    .iter()
                    .map(|document| DemonstrationSummaryDocument {
                        role: document.role.clone(),
                        source_sha256: document.source_sha256.clone(),
                    })
                    .collect(),
            })
            .collect();
        summaries.extend(package.demonstration_summaries.iter().cloned());
        exported.demonstrations = Vec::new();
        exported.demonstration_summaries = summaries;
    }
    exported
}
