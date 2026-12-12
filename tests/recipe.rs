//! Inspection recipes (RFC #139) against their compatibility fixtures
//! (tests/fixtures/recipe, written by scripts/generate-recipe-fixtures.py)
//! and their JSON Schemas (schemas/1.0/recipe*.schema.json). No model and
//! no network: external steps take the answers stored in the fixtures.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use document_svg::ConvertOptions;
use document_svg::sdk::recipe::{
    self, ApplyPolicy, DocumentAdapter, DocumentIdentity, ExternalExecutor, ExternalOutput,
    ExternalRequest, IndexedAdapter, PageInfo, PlanOptions, RecipeDefinition, RecipePackage,
    RecipeRun, RoleDocument, RunStatus, StepStatus, TargetExpectation, TargetStatus, TextItem,
};
use document_svg::sdk::{
    self, AnnotationSet, IndexOptions, IndexedDocument, OriginType, ReviewStatus,
};
use serde_json::{Value, json};

#[path = "common/json_schema.rs"]
mod json_schema;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/recipe")
}

fn read_json(name: &str) -> Value {
    serde_json::from_slice(&std::fs::read(fixtures().join(name)).unwrap()).unwrap()
}

fn cases() -> Value {
    read_json("cases.json")
}

fn recipe(name: &str) -> RecipeDefinition {
    serde_json::from_value(read_json(name)).unwrap()
}

fn pump() -> RecipeDefinition {
    recipe("recipes/pump-inspection.recipe.json")
}

fn remarks() -> RecipeDefinition {
    recipe("recipes/remarks-review.recipe.json")
}

fn index_with(file: &str, options: &ConvertOptions) -> IndexedDocument {
    let ids = cases()["documentIds"].clone();
    sdk::index_path(
        &fixtures().join(file),
        options,
        IndexOptions {
            document_id: Some(ids[file].as_str().unwrap().to_string()),
            ..IndexOptions::default()
        },
    )
    .unwrap()
}

fn index(file: &str) -> IndexedDocument {
    index_with(file, &ConvertOptions::default())
}

/// Documents by role, indexed, and adapters over them.
struct Docs {
    documents: Vec<(String, IndexedDocument, Vec<sdk::ElementIndex>)>,
}

impl Docs {
    fn new(roles: &[(&str, &str)]) -> Self {
        Self {
            documents: roles
                .iter()
                .map(|(role, file)| {
                    let document = index(file);
                    let indexes = document.indexes();
                    ((*role).to_string(), document, indexes)
                })
                .collect(),
        }
    }

    fn pump(report: &str) -> Self {
        Self::new(&[("report", report), ("spec", "documents/spec.xlsx")])
    }

    fn adapters(&self) -> Vec<(String, IndexedAdapter<'_>)> {
        self.documents
            .iter()
            .map(|(role, document, indexes)| {
                (
                    role.clone(),
                    IndexedAdapter::new(&document.manifest, indexes),
                )
            })
            .collect()
    }

    fn plan_with(
        &self,
        recipe: &RecipeDefinition,
        annotations: Option<&AnnotationSet>,
        options: &PlanOptions,
        executor: Option<&mut dyn ExternalExecutor>,
    ) -> RecipeRun {
        let adapters = self.adapters();
        let roles: Vec<RoleDocument<'_>> = adapters
            .iter()
            .map(|(role, adapter)| RoleDocument {
                role,
                adapter: adapter as &dyn DocumentAdapter,
            })
            .collect();
        recipe::plan(recipe, &roles, annotations, options, executor)
    }

    fn plan(&self, recipe: &RecipeDefinition) -> RecipeRun {
        self.plan_with(recipe, None, &PlanOptions::default(), None)
    }

    fn identities(&self) -> Vec<(&str, DocumentIdentity)> {
        self.adapters()
            .iter()
            .map(|(role, adapter)| {
                let role: &str = self
                    .documents
                    .iter()
                    .find(|(name, _, _)| name == role)
                    .map(|(name, _, _)| name.as_str())
                    .unwrap();
                (role, adapter.identity())
            })
            .collect()
    }

    fn sidecar(&self) -> AnnotationSet {
        AnnotationSet::new(&self.documents[0].1.manifest)
    }
}

fn external(name: &str) -> Vec<ExternalOutput> {
    serde_json::from_value(read_json(name)).unwrap()
}

fn case_docs(case: &Value) -> Docs {
    let roles: Vec<(String, String)> = case["documents"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(role, file)| (role.clone(), file.as_str().unwrap().to_string()))
        .collect();
    let borrowed: Vec<(&str, &str)> = roles
        .iter()
        .map(|(role, file)| (role.as_str(), file.as_str()))
        .collect();
    Docs::new(&borrowed)
}

fn run_case(case: &Value) -> RecipeRun {
    let docs = case_docs(case);
    let options = PlanOptions {
        external: case["external"].as_str().map(external).unwrap_or_default(),
        ..PlanOptions::default()
    };
    docs.plan_with(
        &recipe(case["recipe"].as_str().unwrap()),
        None,
        &options,
        None,
    )
}

fn display(run: &RecipeRun, step: &str) -> Option<String> {
    run.step(step)
        .and_then(|record| record.value.as_ref())
        .map(recipe::TypedValue::display)
}

#[test]
fn every_fixture_run_resolves_extracts_and_proposes_as_expected() {
    for case in cases()["runs"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let run = run_case(case);
        assert_eq!(
            run.status.name(),
            case["status"].as_str().unwrap(),
            "{name}: {:?}",
            run.reasons
        );
        for (step, text) in case["targets"].as_object().unwrap() {
            let target = run
                .target(step)
                .unwrap_or_else(|| panic!("{name}: no target {step}"));
            assert_eq!(
                target.status,
                TargetStatus::Resolved,
                "{name} {step}: {target:?}"
            );
            assert_eq!(target.text.as_deref(), text.as_str(), "{name} {step}");
        }
        for (step, status) in case["targetStatus"].as_object().unwrap() {
            assert_eq!(
                run.target(step).unwrap().status.name(),
                status.as_str().unwrap(),
                "{name} {step}"
            );
        }
        for (step, value) in case["values"].as_object().unwrap() {
            assert_eq!(
                display(&run, step).as_deref(),
                value.as_str(),
                "{name} {step}"
            );
        }
        let proposed: Vec<&str> = run.proposals.iter().map(|p| p.step_id.as_str()).collect();
        let expected: Vec<&str> = case["proposals"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| step.as_str().unwrap())
            .collect();
        assert_eq!(proposed, expected, "{name}");
        assert_eq!(run.operations.len(), run.proposals.len(), "{name}");
        for reason in case["reasons"].as_array().unwrap() {
            let reason = reason.as_str().unwrap();
            assert!(
                run.reasons.iter().any(|said| said.contains(reason)),
                "{name}: {reason} not in {:?}",
                run.reasons
            );
        }
        if !matches!(run.status, RunStatus::Planned | RunStatus::Undecided) {
            assert!(
                run.proposals.is_empty() && run.operations.is_empty(),
                "{name}"
            );
            assert!(!run.reasons.is_empty(), "{name}");
        }
    }
}

#[test]
fn the_fixture_recipes_are_valid_and_the_package_carries_the_same_recipe() {
    for name in [
        "recipes/pump-inspection.recipe.json",
        "recipes/remarks-review.recipe.json",
    ] {
        let (parsed, report) = recipe::validate_value(&read_json(name), None);
        assert!(report.valid, "{name}: {:?}", report.issues);
        assert!(parsed.is_some());
        assert!(report.unsupported_steps.is_empty());
    }
    let package: RecipePackage =
        serde_json::from_value(read_json("pump-inspection.package.json")).unwrap();
    assert_eq!(package.recipe, pump());
    // A recipe file is the definition alone; a package is refused there.
    let (_, report) = recipe::validate_value(&read_json("pump-inspection.package.json"), None);
    assert!(!report.valid);
}

fn codes(value: &Value, variables: Option<&Value>) -> Vec<String> {
    let (_, report) = recipe::validate_value(value, variables);
    report
        .issues
        .iter()
        .map(|issue| issue.code.clone())
        .collect()
}

fn with_step(mut value: Value, step: Value) -> Value {
    value["steps"].as_array_mut().unwrap().push(step);
    value
}

#[test]
fn validation_names_what_is_wrong_before_anything_runs() {
    let base = read_json("recipes/pump-inspection.recipe.json");
    // A step type this engine does not know is reported, not ignored.
    let unknown = with_step(
        base.clone(),
        json!({"id": "shell", "type": "script", "command": "rm"}),
    );
    let (_, report) = recipe::validate_value(&unknown, None);
    assert!(!report.valid);
    assert_eq!(report.unsupported_steps, vec!["script".to_string()]);
    assert!(codes(&unknown, None).contains(&"unsupported_step".into()));
    // Comparing kPa with MPa without converting is refused.
    let mixed = with_step(
        base.clone(),
        json!({"id": "raw", "type": "compare", "left": {"step": "pressure-kpa"}, "op": "le", "right": {"value": 0.5, "unit": "MPa"}}),
    );
    assert!(
        codes(&mixed, None).contains(&"unit_mismatch".into()),
        "{:?}",
        codes(&mixed, None)
    );
    // References must point backwards to steps that exist.
    let forward = with_step(
        base.clone(),
        json!({"id": "early", "type": "convert_unit", "input": {"step": "nowhere"}, "to": "kPa"}),
    );
    assert!(codes(&forward, None).contains(&"unknown_reference".into()));
    let unit = with_step(
        base.clone(),
        json!({"id": "odd", "type": "convert_unit", "input": {"step": "pressure"}, "to": "furlong"}),
    );
    assert!(codes(&unit, None).contains(&"unknown_unit".into()));
    let mut duplicate = base.clone();
    let first = duplicate["steps"][0].clone();
    duplicate["steps"].as_array_mut().unwrap().push(first);
    assert!(codes(&duplicate, None).contains(&"duplicate_id".into()));
    let mut newer = base.clone();
    newer["schemaVersion"] = json!("2.0");
    assert_eq!(
        codes(&newer, None),
        vec!["unsupported_schema_version".to_string()]
    );
    let mut many = base.clone();
    for n in 0..70 {
        many["steps"].as_array_mut().unwrap().push(json!({
            "id": format!("c{n}"), "type": "convert_unit", "input": {"step": "pressure"}, "to": "kPa"
        }));
    }
    assert!(codes(&many, None).contains(&"limit_exceeded".into()));
    // Variables are typed and carry their unit.
    assert!(
        codes(
            &base,
            Some(&json!({"minimumPressure": {"value": 0.1, "unit": "MPa"}}))
        )
        .contains(&"invalid_variable".into())
    );
    assert!(
        codes(&base, Some(&json!({"minimumPressure": "fast"})))
            .contains(&"invalid_variable".into())
    );
    assert!(codes(&base, Some(&json!({"other": 1}))).contains(&"unknown_variable".into()));
    let (_, report) = recipe::validate_value(
        &base,
        Some(&json!({"minimumPressure": {"value": 150, "unit": "kPa"}})),
    );
    assert!(report.valid, "{:?}", report.issues);
}

#[test]
fn values_read_in_different_units_are_never_compared_implicitly() {
    let mixed: RecipeDefinition = serde_json::from_value(with_step(
        read_json("recipes/pump-inspection.recipe.json"),
        json!({"id": "raw", "type": "compare", "left": {"step": "pressure"}, "op": "le", "right": {"step": "spec-pressure"}}),
    ))
    .unwrap();
    let run = Docs::pump("documents/report-a.pdf").plan(&mixed);
    let raw = run.step("raw").unwrap();
    assert_eq!(raw.status, StepStatus::Unknown);
    assert!(
        raw.reason.as_deref().unwrap().contains("convert"),
        "{raw:?}"
    );
}

#[test]
fn a_recipe_holds_no_demonstration_coordinate_or_element_id() {
    let text =
        std::fs::read_to_string(fixtures().join("recipes/pump-inspection.recipe.json")).unwrap();
    for word in ["\"x\"", "\"y\"", "bbox", "elementId", "pdf-text", "pointer"] {
        assert!(!text.contains(word), "the recipe contains {word}");
    }
    // The demonstration picked the pressure value as pdf-text-1-11 on
    // report A. On report B that id is the label, and the value is
    // elsewhere: replaying the click would hit the wrong target.
    let package = read_json("pump-inspection.package.json");
    let clicked = package["demonstrations"][0]["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|operation| operation["stepId"] == "pressure")
        .unwrap()["elementId"]
        .as_str()
        .unwrap()
        .to_string();
    let b = index("documents/report-b.pdf");
    let same_id = b
        .indexes()
        .iter()
        .flat_map(|index| index.elements.clone())
        .find(|element| element.element_id == clicked)
        .unwrap();
    assert_eq!(same_id.text.as_deref(), Some("Discharge pressure"));
    let run = Docs::pump("documents/report-b.pdf").plan(&pump());
    let target = run.target("pressure").unwrap();
    assert_eq!(target.text.as_deref(), Some("0.38 MPa"));
    assert_ne!(target.element_id.as_deref(), Some(clicked.as_str()));
}

#[test]
fn exporting_without_demonstrations_leaves_no_log() {
    let package: RecipePackage =
        serde_json::from_value(read_json("pump-inspection.package.json")).unwrap();
    let with = recipe::export_package(&package, true);
    assert_eq!(with, package);
    let without = recipe::export_package(&package, false);
    assert!(without.demonstrations.is_empty());
    assert_eq!(without.demonstration_summaries.len(), 1);
    assert_eq!(
        without.demonstration_summaries[0].operation_count,
        package.demonstrations[0].operations.len()
    );
    let text = serde_json::to_string(&without).unwrap();
    for word in [
        "pointer",
        "pdf-text",
        "fixture-report-a",
        "report-a.pdf",
        "fixture-inspector",
    ] {
        assert!(!text.contains(word), "{word} left in the export");
    }
    assert_eq!(without.recipe, package.recipe);
}

#[test]
fn the_same_request_is_the_same_run_and_new_inputs_make_a_new_one() {
    let docs = Docs::pump("documents/report-a.pdf");
    let first = docs.plan(&pump());
    let again = docs.plan(&pump());
    assert_eq!(first, again);
    assert_eq!(
        first
            .proposals
            .iter()
            .map(|p| &p.operation_id)
            .collect::<Vec<_>>(),
        again
            .proposals
            .iter()
            .map(|p| &p.operation_id)
            .collect::<Vec<_>>()
    );
    let other = docs.plan_with(
        &pump(),
        None,
        &PlanOptions {
            variables: BTreeMap::from([(
                "minimumPressure".to_string(),
                json!({"value": 500, "unit": "kPa"}),
            )]),
            ..PlanOptions::default()
        },
        None,
    );
    assert_ne!(other.run_id, first.run_id);
    // The annotation id names the recipe revision, document, step and
    // element; the operation id also names the run.
    let a = &first.proposals[0];
    let b = other
        .proposals
        .iter()
        .find(|proposal| proposal.step_id == a.step_id)
        .unwrap();
    assert_eq!(a.annotation.id, b.annotation.id);
    assert_ne!(a.operation_id, b.operation_id);
    assert!(
        other
            .proposals
            .iter()
            .any(|p| p.step_id == "flag-low-pressure")
    );
}

#[test]
fn proposals_are_reviewable_annotations_with_evidence() {
    let run = Docs::pump("documents/report-a.pdf").plan(&pump());
    let proposal = &run.proposals[0];
    let annotation = &proposal.annotation;
    assert_eq!(annotation.target.document_id, "fixture-report-a");
    assert_eq!(annotation.origin.origin_type, OriginType::Rule);
    assert_eq!(
        annotation.origin.run_id.as_deref(),
        Some(run.run_id.as_str())
    );
    assert_eq!(annotation.review.status, ReviewStatus::Proposed);
    assert!(annotation.review.requires_review);
    let evidence: Vec<&str> = annotation
        .origin
        .evidence
        .iter()
        .filter_map(|piece| piece.text.as_deref())
        .collect();
    assert!(evidence.contains(&"450 kPa"), "{evidence:?}");
    assert!(evidence.contains(&"0.42"), "{evidence:?}");
    assert!(evidence.contains(&"PX-200"), "{evidence:?}");
    let comment = annotation.body.comment.as_deref().unwrap();
    assert!(
        comment.contains("450 kPa") && comment.contains("420 kPa"),
        "{comment}"
    );
    // The annotation is valid for the annotation SDK as it is.
    let mut set = AnnotationSet::new(&index("documents/report-a.pdf").manifest);
    set.upsert(annotation.clone(), set.revision).unwrap();
}

fn hash_file(file: &str) -> String {
    sdk::manifest::sha256_hex(&std::fs::read(fixtures().join(file)).unwrap())
}

#[test]
fn a_dry_run_changes_neither_the_source_nor_the_annotations() {
    let before = hash_file("documents/report-a.pdf");
    let docs = Docs::pump("documents/report-a.pdf");
    let set = docs.sidecar();
    let stored = serde_json::to_string(&set).unwrap();
    let run = docs.plan_with(&pump(), Some(&set), &PlanOptions::default(), None);
    let report = recipe::dry_run(&run, &set);
    assert_eq!(serde_json::to_string(&set).unwrap(), stored);
    assert_eq!(hash_file("documents/report-a.pdf"), before);
    assert_eq!(report.would_add.len(), 1);
    assert!(report.stale.is_none());
    assert!(!report.source_changed && !report.annotations_changed);
}

#[test]
fn applying_twice_resending_or_resuming_writes_each_operation_once() {
    let docs = Docs::pump("documents/report-b.pdf");
    let mut set = docs.sidecar();
    let run = docs.plan_with(&pump(), Some(&set), &PlanOptions::default(), None);
    let identities = docs.identities();
    let report = recipe::apply(&run, &mut set, &identities, &ApplyPolicy::default()).unwrap();
    assert_eq!(report.applied.len(), 1);
    assert_eq!(report.status, RunStatus::Completed);
    let once = set.clone();
    // The same request again: found already applied, nothing written.
    let resent = recipe::apply(&run, &mut set, &identities, &ApplyPolicy::default()).unwrap();
    assert!(resent.applied.is_empty());
    assert_eq!(resent.already_applied.len(), 1);
    assert_eq!(set, once);
    let completed =
        recipe::apply(&report.run, &mut set, &identities, &ApplyPolicy::default()).unwrap();
    assert!(completed.applied.is_empty());
    assert_eq!(set, once);
}

#[test]
fn an_interrupted_apply_resumes_where_it_stopped() {
    let docs = Docs::pump("documents/report-a.pdf");
    let mut set = docs.sidecar();
    let options = PlanOptions {
        variables: BTreeMap::from([(
            "minimumPressure".to_string(),
            json!({"value": 500, "unit": "kPa"}),
        )]),
        ..PlanOptions::default()
    };
    let run = docs.plan_with(&pump(), Some(&set), &options, None);
    assert_eq!(run.proposals.len(), 2);
    let identities = docs.identities();
    let mut all_at_once = set.clone();
    recipe::apply(&run, &mut all_at_once, &identities, &ApplyPolicy::default()).unwrap();
    let step = ApplyPolicy {
        max_operations: Some(1),
        ..ApplyPolicy::default()
    };
    let first = recipe::apply(&run, &mut set, &identities, &step).unwrap();
    assert_eq!(first.status, RunStatus::Partial);
    assert_eq!(first.run.progress.applied, 1);
    assert_eq!(first.run.progress.pending, 1);
    // Resumed from the recorded progress ...
    let second = recipe::apply(&first.run, &mut set, &identities, &step).unwrap();
    assert_eq!(second.status, RunStatus::Completed);
    assert_eq!(set.annotations, all_at_once.annotations);
    // ... or, after a crash that lost the progress, from the original plan.
    let mut crashed = docs.sidecar();
    recipe::apply(&run, &mut crashed, &identities, &step).unwrap();
    let resumed = recipe::apply(&run, &mut crashed, &identities, &ApplyPolicy::default()).unwrap();
    assert_eq!(resumed.already_applied.len(), 1);
    assert_eq!(resumed.applied.len(), 1);
    assert_eq!(crashed.annotations, all_at_once.annotations);
    assert_eq!(crashed.revision, all_at_once.revision);
}

#[test]
fn a_change_after_the_plan_invalidates_it() {
    let docs = Docs::pump("documents/report-a.pdf");
    let mut set = docs.sidecar();
    let run = docs.plan_with(&pump(), Some(&set), &PlanOptions::default(), None);
    // Someone annotates in between.
    let mut manual = run.proposals[0].annotation.clone();
    manual.id = "manual-1".into();
    manual.origin = sdk::Origin {
        origin_type: OriginType::Manual,
        author: Some("fixture-inspector".into()),
        provider: None,
        model: None,
        run_id: None,
        rerun_of: None,
        prompt_version: None,
        confidence: None,
        evidence: Vec::new(),
    };
    set.upsert(manual, set.revision).unwrap();
    let before = set.clone();
    let error =
        recipe::apply(&run, &mut set, &docs.identities(), &ApplyPolicy::default()).unwrap_err();
    assert_eq!(error.code, "stale_annotations");
    assert_eq!(set, before);
    assert!(recipe::dry_run(&run, &set).stale.is_some());
    // The document is displayed differently: element ids may differ.
    let fresh = docs.sidecar();
    let mut identities = docs.identities();
    identities[0].1.rendition_id = "changed".into();
    let mut untouched = fresh.clone();
    let error =
        recipe::apply(&run, &mut untouched, &identities, &ApplyPolicy::default()).unwrap_err();
    assert_eq!(error.code, "stale_document");
    assert_eq!(untouched, fresh);
    // Another file under the same role.
    let other = Docs::pump("documents/report-b.pdf");
    let error = recipe::apply(
        &run,
        &mut untouched,
        &other.identities(),
        &ApplyPolicy::default(),
    )
    .unwrap_err();
    assert_eq!(error.code, "stale_document");
}

#[test]
fn what_a_person_made_or_decided_is_kept_and_a_new_run_stays_apart() {
    let docs = Docs::pump("documents/report-a.pdf");
    let identities = docs.identities();
    let mut set = docs.sidecar();
    let run = docs.plan_with(&pump(), Some(&set), &PlanOptions::default(), None);
    recipe::apply(&run, &mut set, &identities, &ApplyPolicy::default()).unwrap();
    // A reviewer accepts the proposal with a correction.
    let id = run.proposals[0].annotation.id.clone();
    let mut decided = set.get(&id).unwrap().clone();
    decided.body.comment = Some("Confirmed on site: 450 kPa, over the limit.".into());
    decided.review.status = ReviewStatus::Corrected;
    decided.review.requires_review = false;
    decided.review.history.push(sdk::annotation::ReviewEvent {
        status: ReviewStatus::Corrected,
        by: Some("fixture-reviewer".into()),
        at: None,
        note: None,
    });
    set.upsert(decided, set.revision).unwrap();
    let decided = set.get(&id).unwrap().clone();
    // A new run (a new limit) proposes again on the same element.
    let options = PlanOptions {
        variables: BTreeMap::from([(
            "minimumPressure".to_string(),
            json!({"value": 120, "unit": "kPa"}),
        )]),
        parent_run_id: Some(run.run_id.clone()),
        ..PlanOptions::default()
    };
    let second = docs.plan_with(&pump(), Some(&set), &options, None);
    assert_ne!(second.run_id, run.run_id);
    assert_eq!(second.parent_run_id.as_deref(), Some(run.run_id.as_str()));
    assert!(
        second
            .conflicts
            .iter()
            .any(|conflict| conflict.existing_id == id)
    );
    let dry = recipe::dry_run(&second, &set);
    assert_eq!(dry.would_conflict, vec![id.clone()]);
    let report = recipe::apply(&second, &mut set, &identities, &ApplyPolicy::default()).unwrap();
    assert_eq!(report.conflicts.len(), 1);
    assert_eq!(set.get(&id).unwrap(), &decided);
    let candidate = set.get(&format!("{id}~{}", second.run_id)).unwrap();
    assert_eq!(candidate.review.status, ReviewStatus::NeedsReview);
    assert!(candidate.conflicts_with.contains(&id));
    // A caller that does not allow conflicts gets them refused.
    let mut strict = docs.sidecar();
    strict.annotations.push(decided.clone());
    strict.revision += 1;
    let third = docs.plan_with(&pump(), Some(&strict), &options, None);
    let policy = ApplyPolicy {
        allow: vec!["add".into()],
        ..ApplyPolicy::default()
    };
    let before = strict.clone();
    let report = recipe::apply(&third, &mut strict, &identities, &policy).unwrap();
    assert_eq!(report.refused.len(), 1);
    assert_eq!(report.status, RunStatus::Partial);
    assert_eq!(strict, before);
    // Metrics count the reviewer's correction against the first run.
    let metrics = recipe::measure(&[report.run.clone(), run.clone()], &[], &[set.clone()]);
    assert_eq!(metrics.correction_steps, Some(1));
}

#[test]
fn a_blocked_or_not_applicable_run_cannot_be_applied() {
    for report in ["documents/report-missing.pdf", "documents/calibration.pdf"] {
        let docs = Docs::pump(report);
        let mut set = docs.sidecar();
        let run = docs.plan(&pump());
        let error =
            recipe::apply(&run, &mut set, &docs.identities(), &ApplyPolicy::default()).unwrap_err();
        assert_eq!(error.code, "not_planned", "{report}");
    }
    let mut draft = pump();
    draft.confirmation.status = recipe::definition::ConfirmationStatus::Draft;
    let docs = Docs::pump("documents/report-a.pdf");
    let run = docs.plan(&draft);
    let mut set = docs.sidecar();
    let error =
        recipe::apply(&run, &mut set, &docs.identities(), &ApplyPolicy::default()).unwrap_err();
    assert_eq!(error.code, "draft_recipe");
    let allowed = ApplyPolicy {
        allow_draft: true,
        ..ApplyPolicy::default()
    };
    recipe::apply(&run, &mut set, &docs.identities(), &allowed).unwrap();
}

/// Answers from a table, as a model would, and counts the questions.
struct Fixed {
    answer: &'static str,
    asked: usize,
}

impl ExternalExecutor for Fixed {
    fn execute(&mut self, request: &ExternalRequest) -> Result<ExternalOutput, String> {
        self.asked += 1;
        Ok(ExternalOutput {
            step_id: request.step_id.clone(),
            capability: Some(request.capability.clone()),
            model_id: "test-model-2".into(),
            provider: Some("test".into()),
            inputs_digest: request.inputs_digest.clone(),
            observation: recipe::run::Observation::Inferred,
            output: json!(self.answer),
            note: None,
        })
    }
}

#[test]
fn external_steps_wait_for_an_answer_and_replay_from_the_stored_one() {
    let docs = Docs::new(&[("report", "documents/report-b.pdf")]);
    let waiting = docs.plan(&remarks());
    assert_eq!(waiting.status, RunStatus::Blocked);
    assert_eq!(
        waiting.step("severity").unwrap().status,
        StepStatus::PendingExternal
    );
    let request = &waiting.pending_external[0];
    let stored = external("external/remarks-report-b.json");
    assert_eq!(request.inputs_digest, stored[0].inputs_digest);
    assert_eq!(
        request.inputs["remark"].display(),
        "Bearing noise, replace within a month"
    );
    // With the stored answer.
    let options = PlanOptions {
        external: stored.clone(),
        ..PlanOptions::default()
    };
    let answered = docs.plan_with(&remarks(), None, &options, None);
    assert_eq!(answered.status, RunStatus::Planned);
    let record = &answered.external[0];
    assert_eq!(record.output.model_id, "fixture-classifier-1");
    assert_eq!(record.source, "given");
    let proposal = &answered.proposals[0].annotation;
    assert_eq!(proposal.origin.origin_type, OriginType::Ai);
    assert_eq!(
        proposal.origin.model.as_deref(),
        Some("fixture-classifier-1")
    );
    assert!(answered.step("routine").unwrap().inferred);
    // Replaying reproduces it without asking anyone.
    let replay = recipe::replay(
        &answered,
        &remarks(),
        &[RoleDocument {
            role: "report",
            adapter: &docs.adapters()[0].1,
        }],
    );
    assert!(replay.reproduced, "{:?}", replay.differences);
    assert_eq!(replay.run.run_id, answered.run_id);
    // A fresh question to a model is a new run with its own history.
    let mut model = Fixed {
        answer: "routine",
        asked: 0,
    };
    let fresh = docs.plan_with(&remarks(), None, &PlanOptions::default(), Some(&mut model));
    assert_eq!(model.asked, 1);
    assert_eq!(fresh.status, RunStatus::Planned);
    assert_ne!(fresh.run_id, answered.run_id);
    assert_ne!(fresh.run_id, waiting.run_id);
    assert_eq!(fresh.external[0].source, "executor");
    assert!(fresh.proposals.is_empty());
    let replay = recipe::replay(
        &fresh,
        &remarks(),
        &[RoleDocument {
            role: "report",
            adapter: &docs.adapters()[0].1,
        }],
    );
    assert!(replay.reproduced, "{:?}", replay.differences);
    // An answer to other inputs is refused, not used.
    let other = Docs::new(&[("report", "documents/report-a.pdf")]);
    let mismatched = other.plan_with(&remarks(), None, &options, None);
    assert_eq!(mismatched.status, RunStatus::Blocked);
    assert_eq!(
        mismatched.step("severity").unwrap().status,
        StepStatus::Failed
    );
}

#[test]
fn a_replay_on_another_document_says_what_differs() {
    let a = Docs::pump("documents/report-a.pdf");
    let run = a.plan(&pump());
    let b = Docs::pump("documents/report-b.pdf");
    let adapters = b.adapters();
    let roles: Vec<RoleDocument<'_>> = adapters
        .iter()
        .map(|(role, adapter)| RoleDocument {
            role,
            adapter: adapter as &dyn DocumentAdapter,
        })
        .collect();
    let replay = recipe::replay(&run, &pump(), &roles);
    assert!(!replay.reproduced);
    assert!(
        replay.differences.iter().any(|d| d.contains("document")),
        "{:?}",
        replay.differences
    );
    let mut revised = pump();
    revised.revision = 3;
    let adapters = a.adapters();
    let roles: Vec<RoleDocument<'_>> = adapters
        .iter()
        .map(|(role, adapter)| RoleDocument {
            role,
            adapter: adapter as &dyn DocumentAdapter,
        })
        .collect();
    let replay = recipe::replay(&run, &revised, &roles);
    assert!(replay.differences.iter().any(|d| d.contains("recipe")));
}

/// An adapter over plain text items, as a host with its own document model
/// would write one.
struct Plain {
    items: Vec<TextItem>,
}

impl DocumentAdapter for Plain {
    fn identity(&self) -> DocumentIdentity {
        DocumentIdentity {
            document_id: "plain".into(),
            source_sha256: "0".repeat(64),
            rendition_id: "plain-1".into(),
            source_format: "pdf".into(),
        }
    }
    fn pages(&self) -> Vec<PageInfo> {
        vec![PageInfo {
            page_id: "page-0001".into(),
            number: 1,
            width: 600.0,
            height: 800.0,
        }]
    }
    fn text_items(&self) -> Vec<TextItem> {
        self.items.clone()
    }
}

fn item(id: &str, text: &str, x: f64, y: f64, size: f64) -> TextItem {
    TextItem {
        page_id: "page-0001".into(),
        page_number: 1,
        element_id: id.into(),
        text: text.into(),
        bbox: Some(sdk::Rect {
            x,
            y,
            width: text.chars().count() as f64 * size * 0.5,
            height: size * 1.35,
        }),
        font_size: Some(size),
        source_id: None,
        locator: None,
        text_range: None,
    }
}

#[test]
fn the_adapter_trait_lets_another_document_model_run_a_recipe() {
    let plain = Plain {
        items: vec![
            item("t1", "ACME Pump Inspection Report", 72.0, 60.0, 18.0),
            item("t2", "Form IR-7", 72.0, 90.0, 10.0),
            item("t3", "Inspector remark", 72.0, 200.0, 12.0),
            item("t4", "All good", 220.0, 200.0, 12.0),
        ],
    };
    let roles = [RoleDocument {
        role: "report",
        adapter: &plain,
    }];
    let run = recipe::plan(&remarks(), &roles, None, &PlanOptions::default(), None);
    assert_eq!(run.status, RunStatus::Blocked);
    assert_eq!(
        run.pending_external[0].inputs["remark"].display(),
        "All good"
    );
    assert_eq!(
        run.target("remark-cell").unwrap().element_id.as_deref(),
        Some("t4")
    );
}

#[test]
fn metrics_count_completion_unresolved_targets_and_wrong_targets() {
    let runs: Vec<RecipeRun> = cases()["runs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|case| case["recipe"] == "recipes/pump-inspection.recipe.json")
        .map(run_case)
        .collect();
    let mut expectations = Vec::new();
    for case in cases()["runs"].as_array().unwrap() {
        let report = case["documents"]["report"].as_str().unwrap();
        let document_id = cases()["documentIds"][report].as_str().unwrap().to_string();
        for (step, text) in case["targets"].as_object().unwrap() {
            if ["pressure", "temperature", "model"].contains(&step.as_str()) {
                expectations.push(TargetExpectation {
                    document_id: document_id.clone(),
                    step_id: step.clone(),
                    text: text.as_str().map(str::to_string),
                    element_id: None,
                });
            }
        }
    }
    let metrics = recipe::measure(&runs, &expectations, &[]);
    assert_eq!(metrics.runs, 8);
    assert_eq!(metrics.not_applicable, 2);
    assert_eq!(metrics.applicable_runs, 6);
    assert_eq!(metrics.blocked, 2);
    assert_eq!(metrics.completed, 4);
    assert_eq!(metrics.completion_rate, Some(0.666667));
    assert!(metrics.unresolved_targets >= 2);
    assert_eq!(metrics.wrong_targets, Some(0));
    assert_eq!(metrics.wrong_target_applications, Some(0));
    assert_eq!(metrics.correction_steps, None);
    // A wrong expectation is counted as a wrong target.
    let wrong = vec![TargetExpectation {
        document_id: "fixture-report-b".into(),
        step_id: "pressure".into(),
        text: Some("Discharge pressure".into()),
        element_id: None,
    }];
    assert_eq!(recipe::measure(&runs, &wrong, &[]).wrong_targets, Some(1));
}

#[test]
fn what_the_engine_writes_matches_its_json_schemas() {
    let schemas = json_schema::Schemas {
        root: Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/1.0"),
    };
    for name in [
        "recipes/pump-inspection.recipe.json",
        "recipes/remarks-review.recipe.json",
        "pump-inspection.package.json",
    ] {
        let part = if name.contains("package") {
            "package"
        } else {
            "recipe"
        };
        assert_eq!(
            schemas.check(
                &format!("recipe.schema.json#/$defs/{part}"),
                &read_json(name)
            ),
            Vec::<String>::new(),
            "{name}"
        );
        assert_eq!(
            schemas.check("recipe.schema.json", &read_json(name)),
            Vec::<String>::new(),
            "{name}"
        );
    }
    let package: RecipePackage =
        serde_json::from_value(read_json("pump-inspection.package.json")).unwrap();
    let exported = serde_json::to_value(recipe::export_package(&package, false)).unwrap();
    assert_eq!(
        schemas.check("recipe.schema.json", &exported),
        Vec::<String>::new()
    );
    let bad = json!({"schemaVersion": "1.0", "kind": "document-svg/recipe", "recipeId": "x"});
    assert!(!schemas.check("recipe.schema.json", &bad).is_empty());
    let mut runs: Vec<RecipeRun> = cases()["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(run_case)
        .collect();
    let docs = Docs::pump("documents/report-a.pdf");
    let mut set = docs.sidecar();
    let applied = recipe::apply(
        &runs[0],
        &mut set,
        &docs.identities(),
        &ApplyPolicy::default(),
    )
    .unwrap()
    .run;
    runs.push(applied);
    runs.push(Docs::new(&[("report", "documents/report-b.pdf")]).plan(&remarks()));
    for run in &runs {
        let value = serde_json::to_value(run).unwrap();
        assert_eq!(
            schemas.check("recipe-run.schema.json", &value),
            Vec::<String>::new(),
            "{}",
            run.run_id
        );
        let back: RecipeRun = serde_json::from_value(value).unwrap();
        assert_eq!(&back, run);
    }
    for external in [
        "external/remarks-report-a.json",
        "external/remarks-report-b.json",
    ] {
        for answer in read_json(external).as_array().unwrap() {
            assert_eq!(
                schemas.check("recipe-run.schema.json#/$defs/externalOutput", answer),
                Vec::<String>::new()
            );
        }
    }
}

#[test]
fn the_json_api_is_the_contract_the_bindings_share() {
    let documents = |report: &str| {
        let report = index(report);
        let spec = index("documents/spec.xlsx");
        json!({
            "report": sdk::json::document_value(&report),
            "spec": sdk::json::document_value(&spec),
        })
    };
    let recipe_value = read_json("recipes/pump-inspection.recipe.json");
    let report = recipe::json::validate(&recipe_value, None);
    assert_eq!(report["valid"], true);
    let run =
        recipe::json::plan(&recipe_value, &documents("documents/report-a.pdf"), None).unwrap();
    assert_eq!(run["status"], "planned");
    let rust = Docs::pump("documents/report-a.pdf").plan(&pump());
    assert_eq!(run, serde_json::to_value(&rust).unwrap());
    let sidecar = serde_json::to_value(Docs::pump("documents/report-a.pdf").sidecar()).unwrap();
    let dry = recipe::json::dry_run(
        &recipe_value,
        &documents("documents/report-a.pdf"),
        Some(&json!({"annotations": sidecar})),
    )
    .unwrap();
    assert_eq!(dry["dryRun"]["wouldAdd"].as_array().unwrap().len(), 1);
    let applied = recipe::json::apply(
        &dry["run"],
        &sidecar,
        &documents("documents/report-a.pdf"),
        None,
    )
    .unwrap();
    assert_eq!(applied["report"]["applied"].as_array().unwrap().len(), 1);
    let error = recipe::json::apply(
        &dry["run"],
        &applied["annotations"],
        &documents("documents/report-b.pdf"),
        None,
    )
    .unwrap_err();
    assert!(error.starts_with("stale_document"), "{error}");
    let replay =
        recipe::json::replay(&run, &recipe_value, &documents("documents/report-a.pdf")).unwrap();
    assert_eq!(replay["reproduced"], true);
    let exported = recipe::json::export(&read_json("pump-inspection.package.json"), false).unwrap();
    assert!(exported.get("demonstrations").is_none());
    assert_eq!(exported["demonstrationSummaries"][0]["id"], "demo-1");
    let metrics = recipe::json::metrics(&json!([run]), None).unwrap();
    assert_eq!(metrics["completed"], 1);
    assert!(
        recipe::json::plan(&json!({"recipeId": 1}), &json!({}), None)
            .unwrap_err()
            .starts_with("invalid_recipe")
    );
}

#[test]
fn the_fixtures_are_what_the_generator_writes() {
    let status = Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/generate-recipe-fixtures.py"))
        .arg("--check")
        .status();
    match status {
        Ok(status) => assert!(status.success(), "run scripts/generate-recipe-fixtures.py"),
        Err(error) => eprintln!("python3 is not available ({error}); skipped"),
    }
}
