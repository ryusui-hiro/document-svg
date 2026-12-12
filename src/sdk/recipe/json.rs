//! Recipes with JSON in and JSON out, for the Node.js and WebAssembly
//! bindings and any host that passes values as JSON.
//!
//! *Documents* are either one document as [`crate::sdk::json::document_value`]
//! writes it (`{"manifest", "pages"}`), read as the recipe's annotated
//! role, or an object of role to document. Errors are messages starting
//! with a code (`invalid_recipe: ...`, `stale_document: ...`).

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::adapter::{DocumentIdentity, IndexedAdapter};
use super::apply::ApplyPolicy;
use super::definition::{RecipeDefinition, RecipePackage};
use super::execute::{PlanOptions, RoleDocument};
use super::metrics::TargetExpectation;
use super::run::{ExternalOutput, RecipeRun};
use crate::sdk::annotation::AnnotationSet;
use crate::sdk::json::DocumentValue;
use crate::sdk::manifest::ElementIndex;

fn parse<T: DeserializeOwned>(value: &Value, what: &str) -> Result<T, String> {
    serde_json::from_value(value.clone())
        .map_err(|error| format!("invalid_argument: {what}: {error}"))
}

fn to_value(value: &impl serde::Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| format!("internal: {error}"))
}

/// Documents by role, with their element indexes.
struct Documents {
    entries: Vec<(String, DocumentValue, Vec<ElementIndex>)>,
}

impl Documents {
    fn read(value: &Value, default_role: Option<&str>) -> Result<Self, String> {
        let mut entries = Vec::new();
        let mut add = |role: String, value: &Value| -> Result<(), String> {
            let document: DocumentValue = parse(value, &format!("document {role}"))?;
            let indexes = document
                .pages
                .iter()
                .map(|page| page.elements.clone())
                .collect();
            entries.push((role, document, indexes));
            Ok(())
        };
        match value {
            Value::Object(map) if map.contains_key("manifest") => {
                add(default_role.unwrap_or("document").to_string(), value)?;
            }
            Value::Object(map) => {
                for (role, document) in map {
                    add(role.clone(), document)?;
                }
            }
            _ => {
                return Err(
                    "invalid_argument: documents are a document or an object of role to document"
                        .into(),
                );
            }
        }
        Ok(Self { entries })
    }

    fn adapters(&self) -> Vec<(String, IndexedAdapter<'_>)> {
        self.entries
            .iter()
            .map(|(role, document, indexes)| {
                (
                    role.clone(),
                    IndexedAdapter::new(&document.manifest, indexes),
                )
            })
            .collect()
    }

    fn identities(&self) -> Vec<(String, DocumentIdentity)> {
        self.entries
            .iter()
            .map(|(role, document, _)| {
                (
                    role.clone(),
                    DocumentIdentity {
                        document_id: document.manifest.document_id.clone(),
                        source_sha256: document.manifest.source_sha256.clone(),
                        rendition_id: document.manifest.rendition_id.clone(),
                        source_format: document.manifest.source_format.clone(),
                    },
                )
            })
            .collect()
    }
}

fn recipe_of(value: &Value) -> Result<RecipeDefinition, String> {
    let (recipe, report) = super::validate_value(value, None);
    match recipe {
        Some(recipe) => Ok(recipe),
        None => Err(format!(
            "invalid_recipe: {}",
            report
                .issues
                .iter()
                .filter(|issue| issue.is_error())
                .map(|issue| format!("{} {}", issue.path, issue.message))
                .collect::<Vec<_>>()
                .join("; ")
        )),
    }
}

/// [`super::validate_value`]: the recipe and, with `variables`, the values
/// for it.
#[must_use]
pub fn validate(recipe: &Value, variables: Option<&Value>) -> Value {
    let (_, report) = super::validate_value(recipe, variables);
    serde_json::to_value(report).unwrap_or(Value::Null)
}

fn plan_options(options: Option<&Value>) -> Result<(PlanOptions, Option<AnnotationSet>), String> {
    let mut plan = PlanOptions::default();
    let mut annotations = None;
    let Some(options) = options.filter(|value| !value.is_null()) else {
        return Ok((plan, annotations));
    };
    if let Some(variables) = options.get("variables").filter(|value| !value.is_null()) {
        let map: BTreeMap<String, Value> = parse(variables, "variables")?;
        plan.variables = map;
    }
    if let Some(external) = options.get("external").filter(|value| !value.is_null()) {
        let list: Vec<ExternalOutput> = parse(external, "external")?;
        plan.external = list;
    }
    if let Some(set) = options.get("annotations").filter(|value| !value.is_null()) {
        annotations = Some(parse(set, "annotations")?);
    }
    plan.run_id = options
        .get("runId")
        .and_then(Value::as_str)
        .map(str::to_string);
    plan.parent_run_id = options
        .get("parentRunId")
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok((plan, annotations))
}

fn run_plan(
    recipe: &RecipeDefinition,
    documents: &Documents,
    options: &PlanOptions,
    annotations: Option<&AnnotationSet>,
) -> RecipeRun {
    let adapters = documents.adapters();
    let roles: Vec<RoleDocument<'_>> = adapters
        .iter()
        .map(|(role, adapter)| RoleDocument {
            role,
            adapter: adapter as &dyn super::DocumentAdapter,
        })
        .collect();
    super::plan(recipe, &roles, annotations, options, None)
}

/// [`super::plan`]. `options`: `variables`, `external` (answers of
/// external steps), `annotations` (the annotated document's sidecar),
/// `runId`, `parentRunId`.
///
/// # Errors
///
/// When the recipe does not parse or the documents are not documents.
pub fn plan(recipe: &Value, documents: &Value, options: Option<&Value>) -> Result<Value, String> {
    let recipe = recipe_of(recipe)?;
    let documents = Documents::read(documents, recipe.annotated_role())?;
    let (options, annotations) = plan_options(options)?;
    to_value(&run_plan(
        &recipe,
        &documents,
        &options,
        annotations.as_ref(),
    ))
}

/// [`super::plan`] and [`super::dry_run`] against `options.annotations`
/// (an empty sidecar when none is given): `{run, dryRun}`.
///
/// # Errors
///
/// As [`plan`].
pub fn dry_run(
    recipe: &Value,
    documents: &Value,
    options: Option<&Value>,
) -> Result<Value, String> {
    let recipe = recipe_of(recipe)?;
    let documents = Documents::read(documents, recipe.annotated_role())?;
    let (options, annotations) = plan_options(options)?;
    let set = match annotations {
        Some(set) => set,
        None => {
            let annotated = recipe.annotated_role().unwrap_or_default();
            match documents
                .entries
                .iter()
                .find(|(role, _, _)| role == annotated)
            {
                Some((_, document, _)) => AnnotationSet::new(&document.manifest),
                None => {
                    let run = run_plan(&recipe, &documents, &options, None);
                    return Ok(json!({"run": run, "dryRun": Value::Null}));
                }
            }
        }
    };
    let run = run_plan(&recipe, &documents, &options, Some(&set));
    let report = super::dry_run(&run, &set);
    Ok(json!({"run": run, "dryRun": report}))
}

/// [`super::apply`]: `{annotations, report}`. `policy`: `allow`
/// (`add`, `update`, `conflict`), `maxOperations`, `allowDraft`.
///
/// # Errors
///
/// When the plan is refused (`not_planned: ...`, `stale_document: ...`,
/// `stale_annotations: ...`, ...); nothing is changed then.
pub fn apply(
    run: &Value,
    annotations: &Value,
    documents: &Value,
    policy: Option<&Value>,
) -> Result<Value, String> {
    let run: RecipeRun = parse(run, "run")?;
    let mut set: AnnotationSet = parse(annotations, "annotations")?;
    let annotated = run.annotated().map(|document| document.role.clone());
    let documents = Documents::read(documents, annotated.as_deref())?;
    let policy: ApplyPolicy = match policy.filter(|value| !value.is_null()) {
        Some(value) => parse(value, "policy")?,
        None => ApplyPolicy::default(),
    };
    let identities = documents.identities();
    let current: Vec<(&str, DocumentIdentity)> = identities
        .iter()
        .map(|(role, identity)| (role.as_str(), identity.clone()))
        .collect();
    let report =
        super::apply(&run, &mut set, &current, &policy).map_err(|error| error.to_string())?;
    Ok(json!({"annotations": set, "report": report}))
}

/// [`super::replay`].
///
/// # Errors
///
/// When the run, the recipe or the documents do not parse.
pub fn replay(run: &Value, recipe: &Value, documents: &Value) -> Result<Value, String> {
    let stored: RecipeRun = parse(run, "run")?;
    let recipe = recipe_of(recipe)?;
    let documents = Documents::read(documents, recipe.annotated_role())?;
    let adapters = documents.adapters();
    let roles: Vec<RoleDocument<'_>> = adapters
        .iter()
        .map(|(role, adapter)| RoleDocument {
            role,
            adapter: adapter as &dyn super::DocumentAdapter,
        })
        .collect();
    to_value(&super::replay(&stored, &recipe, &roles))
}

/// [`super::export_package`].
///
/// # Errors
///
/// When the package does not parse.
pub fn export(package: &Value, include_demonstrations: bool) -> Result<Value, String> {
    let package: RecipePackage = parse(package, "package")?;
    to_value(&super::export_package(&package, include_demonstrations))
}

/// [`super::measure`]. `options`: `expectations` (a list of
/// `{documentId, stepId, text?, elementId?}`) and `annotations` (a list of
/// sidecars).
///
/// # Errors
///
/// When the runs or options do not parse.
pub fn metrics(runs: &Value, options: Option<&Value>) -> Result<Value, String> {
    let runs: Vec<RecipeRun> = parse(runs, "runs")?;
    let mut expectations: Vec<TargetExpectation> = Vec::new();
    let mut sidecars: Vec<AnnotationSet> = Vec::new();
    if let Some(options) = options.filter(|value| !value.is_null()) {
        if let Some(value) = options.get("expectations").filter(|value| !value.is_null()) {
            expectations = parse(value, "expectations")?;
        }
        if let Some(value) = options.get("annotations").filter(|value| !value.is_null()) {
            sidecars = parse(value, "annotations")?;
        }
    }
    to_value(&super::measure(&runs, &expectations, &sidecars))
}
