//! Robot work cards (RFC #315): generation from an as-built drawing and a
//! procedure, evidence checked on the current revision, review bound to the
//! content, deterministic evaluation, resumable runs on a fake adapter, and
//! the printable card. Every fixture is written by
//! scripts/generate-workcard-fixtures.py; no robot, simulator or model.

use std::path::{Path, PathBuf};
use std::process::Command;

use document_svg::ConvertOptions;
use document_svg::sdk::recipe::{RecipeDefinition, TypedValue};
use document_svg::sdk::{self, AnnotationSet, IndexOptions, IndexedDocument};
use document_svg::workcard::{
    self, CardSpec, CardStatus, CurrentDocument, Decision, EvidenceStatus, FakeAdapter, FakeScript,
    GenerationStatus, ObservationSet, RenderDocument, ReviewAction, ReviewState, RunOptions,
    SourceDocument, StepRunStatus, ValidateOptions, WorkCard, WorkRunStatus,
};
use serde_json::{Value, json};

#[path = "common/json_schema.rs"]
mod json_schema;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workcard")
}

fn read_json(name: &str) -> Value {
    serde_json::from_slice(&std::fs::read(fixtures().join(name)).unwrap()).unwrap()
}

fn spec() -> CardSpec {
    serde_json::from_value(read_json("tray-kitting.spec.json")).unwrap()
}

fn recipe() -> RecipeDefinition {
    let (recipe, report) =
        sdk::recipe::validate_value(&read_json("tray-kitting.recipe.json"), None);
    assert!(report.valid, "{report:?}");
    recipe.unwrap()
}

fn sidecar() -> AnnotationSet {
    serde_json::from_value(read_json("procedure.annotations.json")).unwrap()
}

fn script() -> FakeScript {
    serde_json::from_value(read_json("fake-adapter.json")).unwrap()
}

fn index(file: &str, id: &str) -> IndexedDocument {
    sdk::index_path(
        &fixtures().join("documents").join(file),
        &ConvertOptions::default(),
        IndexOptions {
            document_id: Some(id.into()),
            include_svg: true,
            ..IndexOptions::default()
        },
    )
    .unwrap()
}

struct Docs {
    drawing: IndexedDocument,
    drawing_indexes: Vec<sdk::ElementIndex>,
    procedure: IndexedDocument,
    procedure_indexes: Vec<sdk::ElementIndex>,
}

impl Docs {
    fn new(drawing: &str) -> Self {
        let drawing = index(drawing, "DWG-T1");
        let procedure = index("procedure.pdf", "WS-12");
        Self {
            drawing_indexes: drawing.indexes(),
            procedure_indexes: procedure.indexes(),
            drawing,
            procedure,
        }
    }

    fn current(&self) -> Vec<CurrentDocument<'_>> {
        vec![
            CurrentDocument {
                role: "drawing",
                manifest: &self.drawing.manifest,
                indexes: &self.drawing_indexes,
            },
            CurrentDocument {
                role: "procedure",
                manifest: &self.procedure.manifest,
                indexes: &self.procedure_indexes,
            },
        ]
    }

    fn generate(&self, set: &AnnotationSet) -> workcard::GenerationReport {
        let sources = [
            SourceDocument {
                role: "drawing",
                manifest: &self.drawing.manifest,
                indexes: &self.drawing_indexes,
                annotations: None,
            },
            SourceDocument {
                role: "procedure",
                manifest: &self.procedure.manifest,
                indexes: &self.procedure_indexes,
                annotations: Some(set),
            },
        ];
        workcard::generate(&spec(), Some(&recipe()), &sources)
    }

    fn validate(&self, card: &WorkCard) -> workcard::CardValidation {
        let current = self.current();
        let capabilities = script().capabilities;
        workcard::validate(
            card,
            &ValidateOptions {
                documents: &current,
                recipe: None,
                adapter: Some(&capabilities),
            },
        )
    }
}

fn card() -> (Docs, WorkCard) {
    let docs = Docs::new("tray-asbuilt.svg");
    let report = docs.generate(&sidecar());
    assert_eq!(report.status, GenerationStatus::Generated, "{report:#?}");
    let card = report.card.unwrap();
    (docs, card)
}

fn decision(by: &str) -> Decision {
    Decision {
        by: by.into(),
        at: Some("2026-12-13T09:00:00Z".into()),
        note: None,
    }
}

/// The card submitted, approved on a current validation and signed off.
fn approved() -> (Docs, WorkCard) {
    let (docs, mut card) = card();
    workcard::review(&mut card, ReviewAction::Submit, &decision("alice"), None).unwrap();
    let validation = docs.validate(&card);
    workcard::review(
        &mut card,
        ReviewAction::Approve,
        &decision("bob"),
        Some(&validation),
    )
    .unwrap();
    workcard::sign_off(&mut card, "operator", &decision("carol"), &[]).unwrap();
    (docs, card)
}

fn schemas() -> json_schema::Schemas {
    json_schema::Schemas {
        root: Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/1.0"),
    }
}

#[test]
fn a_card_keeps_the_evidence_each_step_rests_on() {
    let (docs, card) = card();
    assert_eq!(card.card_id, "tray-kitting-t1");
    assert_eq!(card.evidence.len(), 10);
    assert_eq!(card.review.status, ReviewState::Draft);
    assert_eq!(
        card.required_capabilities,
        ["inspect", "observe", "pick", "place"]
    );
    let drawing_sha = sdk::manifest::sha256_hex(
        &std::fs::read(fixtures().join("documents/tray-asbuilt.svg")).unwrap(),
    );
    let slot = card.evidence("p101-slot").unwrap();
    assert_eq!(slot.document_id, "DWG-T1");
    assert_eq!(slot.source_sha256, drawing_sha);
    assert_eq!(slot.rendition_id, docs.drawing.manifest.rendition_id);
    assert!(
        slot.display_revision
            .as_deref()
            .unwrap()
            .starts_with("sha256:")
    );
    assert_eq!(slot.page_number, 1);
    assert_eq!(slot.quote, "A");
    assert_eq!(slot.value, Some(TypedValue::String { value: "A".into() }));
    let selectors = serde_json::to_value(&slot.selectors).unwrap();
    assert_eq!(selectors[0]["type"], "ElementSelector");
    assert_eq!(selectors[1]["type"], "TextQuoteSelector");
    assert!(
        selectors[1]["prefix"]
            .as_str()
            .unwrap()
            .ends_with("P-101 slot\n")
    );
    let mass = card.evidence("p103-mass").unwrap();
    assert_eq!(
        mass.value,
        Some(TypedValue::Quantity {
            value: 240.0,
            unit: "g".into()
        })
    );
    let payload = card.evidence("max-payload").unwrap();
    assert_eq!(payload.document_id, "WS-12");
    assert_eq!(payload.display(), "0.5 kg");
    let lock = card.evidence("tray-lock").unwrap();
    assert_eq!(lock.annotation_ids, ["ann-tray-lock"]);
    assert_eq!(lock.quote, "Tray lock must be engaged before placement.");

    // Values from the documents went where the spec had placeholders.
    let place = card.step("s5").unwrap();
    assert_eq!(place.destination.as_deref(), Some("T-1/B"));
    assert_eq!(place.description, "Place P-102 in slot B of tray T-1");
    let pick = card.step("s2").unwrap();
    assert_eq!(
        pick.parameters["maxPayload"].value,
        Some(TypedValue::Quantity {
            value: 0.5,
            unit: "kg".into()
        })
    );
    assert_eq!(
        pick.parameters["maxPayload"].evidence.as_deref(),
        Some("max-payload")
    );

    // The same spec, recipe and documents give the same card.
    let again = docs.generate(&sidecar()).card.unwrap();
    assert_eq!(
        serde_json::to_string(&again).unwrap(),
        serde_json::to_string(&card).unwrap()
    );

    // And it is what the schema describes, as are the fixtures.
    let schemas = schemas();
    let value = serde_json::to_value(&card).unwrap();
    assert_eq!(
        schemas.check("work-card.schema.json", &value),
        Vec::<String>::new()
    );
    assert_eq!(
        schemas.check(
            "work-card.schema.json#/$defs/spec",
            &read_json("tray-kitting.spec.json")
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        schemas.check(
            "work-card.schema.json#/$defs/fakeScript",
            &read_json("fake-adapter.json")
        ),
        Vec::<String>::new()
    );
    let validation = serde_json::to_value(docs.validate(&card)).unwrap();
    assert_eq!(
        schemas.check("work-card.schema.json#/$defs/validation", &validation),
        Vec::<String>::new()
    );
    let mut broken = value.clone();
    broken["steps"][0]["unknownKey"] = json!(1);
    assert!(!schemas.check("work-card.schema.json", &broken).is_empty());
    // A reader refuses keys it does not know rather than dropping them.
    assert!(serde_json::from_value::<WorkCard>(broken).is_err());
}

#[test]
fn a_missing_or_doubled_part_generates_nothing() {
    let missing = Docs::new("tray-asbuilt-missing.svg").generate(&sidecar());
    assert_eq!(missing.status, GenerationStatus::Blocked);
    assert!(missing.card.is_none());
    let p103 = missing
        .evidence
        .iter()
        .find(|outcome| outcome.evidence_id == "p103-slot")
        .unwrap();
    assert_eq!(p103.status, "missing");

    let doubled = Docs::new("tray-asbuilt-duplicate.svg").generate(&sidecar());
    assert_eq!(doubled.status, GenerationStatus::Blocked);
    let p102 = doubled
        .evidence
        .iter()
        .find(|outcome| outcome.evidence_id == "p102-slot")
        .unwrap();
    assert_eq!(p102.status, "ambiguous");

    // Without the sidecar the annotation evidence is not guessed either.
    let docs = Docs::new("tray-asbuilt.svg");
    let mut empty = sidecar();
    empty.annotations.clear();
    let report = docs.generate(&empty);
    assert_eq!(report.status, GenerationStatus::Blocked);
}

fn edited(card: &WorkCard, edit: impl FnOnce(&mut Value)) -> Vec<String> {
    let mut value = serde_json::to_value(card).unwrap();
    edit(&mut value);
    let (_, report) = workcard::validate_value(&value, &ValidateOptions::default());
    report.error_codes()
}

#[test]
fn the_card_on_its_own_finds_missing_parts_same_names_conflicting_goals_and_cycles() {
    let (_, card) = card();
    let report = workcard::validate(&card, &ValidateOptions::default());
    assert_eq!(report.error_codes(), Vec::<String>::new());
    assert_eq!(report.status, CardStatus::Unchecked);
    assert!(!report.executable);

    // A step about a part the card does not have.
    assert_eq!(
        edited(&card, |value| value["steps"][1]["object"] = json!("P-104")),
        ["undefined_object"]
    );
    // Two objects of the same name.
    assert_eq!(
        edited(&card, |value| value["objects"][1]["label"] =
            json!("Bracket")),
        ["duplicate_object"]
    );
    // Two parts sent to one slot, and a result that says otherwise.
    assert_eq!(
        edited(&card, |value| value["steps"][4]["destination"] =
            json!("T-1/A")),
        ["conflicting_goal"]
    );
    // Steps that wait for each other.
    assert_eq!(
        edited(&card, |value| value["steps"][0]["after"] = json!(["s8"])),
        ["dependency_cycle"]
    );
    // A parameter that no longer says what its evidence reads.
    assert_eq!(
        edited(
            &card,
            |value| value["steps"][1]["parameters"]["mass"]["value"] =
                json!({"type": "quantity", "value": 12, "unit": "g"})
        ),
        ["parameter_mismatch"]
    );
    // A hold, an evidence id or a capability that is not there.
    assert_eq!(
        edited(&card, |value| value["steps"][2]["holds"] =
            json!(["no-such-hold"])),
        ["undefined_hold"]
    );
    assert_eq!(
        edited(&card, |value| value["requiredCapabilities"] =
            json!(["observe"])),
        ["capability_not_declared"]
    );
}

#[test]
fn a_revised_drawing_makes_the_card_stale_and_it_is_never_re_pointed() {
    let (_, card) = approved();
    let before = serde_json::to_string(&card).unwrap();
    let revised = Docs::new("tray-asbuilt-rev-c.svg");
    let current = revised.current();
    let recipe = recipe();
    let capabilities = script().capabilities;
    let report = workcard::validate(
        &card,
        &ValidateOptions {
            documents: &current,
            recipe: Some(&recipe),
            adapter: Some(&capabilities),
        },
    );
    assert_eq!(report.status, CardStatus::Stale);
    assert!(!report.executable);
    let slot = report.evidence("p102-slot").unwrap();
    assert_eq!(slot.status, EvidenceStatus::Stale);
    let relocation = slot.relocation.as_ref().unwrap();
    assert_eq!(relocation.status, EvidenceStatus::Resolved);
    assert_eq!(relocation.via, "recipe");
    assert!(relocation.value_changed);
    assert_eq!(
        relocation.value,
        Some(TypedValue::String { value: "C".into() })
    );
    let unchanged = report.evidence("p101-slot").unwrap();
    assert!(!unchanged.relocation.as_ref().unwrap().value_changed);
    // The procedure did not change: its evidence still resolves.
    assert_eq!(
        report.evidence("tray-lock").unwrap().status,
        EvidenceStatus::Resolved
    );
    // The card itself is what it was.
    assert_eq!(serde_json::to_string(&card).unwrap(), before);
    assert_eq!(
        card.step("s5").unwrap().destination.as_deref(),
        Some("T-1/B")
    );

    // Without the recipe, the quote is looked for instead.
    let by_quote = workcard::validate(
        &card,
        &ValidateOptions {
            documents: &current,
            recipe: None,
            adapter: None,
        },
    );
    assert_eq!(by_quote.status, CardStatus::Stale);
    assert_eq!(
        by_quote
            .evidence("p102-slot")
            .unwrap()
            .relocation
            .as_ref()
            .unwrap()
            .via,
        "text-quote"
    );

    // A stale card is not approved again, and a run refuses it.
    let mut again = card.clone();
    again.title.push_str(" (edited)");
    workcard::review(&mut again, ReviewAction::Submit, &decision("alice"), None).unwrap_err();
    workcard::review(&mut again, ReviewAction::Reject, &decision("bob"), None).unwrap();
    workcard::review(&mut again, ReviewAction::Submit, &decision("alice"), None).unwrap();
    let stale = workcard::validate(
        &again,
        &ValidateOptions {
            documents: &current,
            recipe: None,
            adapter: None,
        },
    );
    let refused = workcard::review(
        &mut again,
        ReviewAction::Approve,
        &decision("bob"),
        Some(&stale),
    )
    .unwrap_err();
    assert!(refused.starts_with("not_current"), "{refused}");
    let mut fake = FakeAdapter::new(script());
    let run = workcard::run(&card, &report, &mut fake, None, &RunOptions::default());
    assert_eq!(run.status, WorkRunStatus::Refused);
    assert!(fake.received.is_empty());

    // Generated again on revision C, the card carries the new slots.
    let regenerated = revised.generate(&sidecar()).card.unwrap();
    assert_eq!(
        regenerated.step("s5").unwrap().destination.as_deref(),
        Some("T-1/C")
    );
    assert_ne!(regenerated.digest(), card.digest());
}

#[test]
fn approval_is_bound_to_the_content_and_a_current_validation() {
    let (docs, mut card) = card();
    let validation = docs.validate(&card);
    assert_eq!(validation.status, CardStatus::Current);
    assert!(!validation.executable);
    // Only a card in review is approved, and only with a validation.
    workcard::review(
        &mut card,
        ReviewAction::Approve,
        &decision("bob"),
        Some(&validation),
    )
    .unwrap_err();
    workcard::review(&mut card, ReviewAction::Submit, &decision("alice"), None).unwrap();
    let missing =
        workcard::review(&mut card, ReviewAction::Approve, &decision("bob"), None).unwrap_err();
    assert!(missing.starts_with("not_validated"));
    workcard::review(
        &mut card,
        ReviewAction::Approve,
        &decision("bob"),
        Some(&validation),
    )
    .unwrap();
    assert!(card.approved());
    // Holds are released by their role only, on approved content.
    let wrong = workcard::sign_off(&mut card, "planner", &decision("dave"), &[]).unwrap_err();
    assert!(wrong.starts_with("invalid_argument"), "{wrong}");
    let released = workcard::sign_off(&mut card, "operator", &decision("carol"), &[]).unwrap();
    assert_eq!(released, ["tray-lock"]);
    assert!(docs.validate(&card).executable);
    // Any change to the content undoes the approval and the release.
    let mut changed = card.clone();
    changed.steps[0].description.push('!');
    assert!(!changed.approved());
    assert!(changed.released_holds().is_empty());
    let report = docs.validate(&changed);
    assert!(!report.executable);
    assert!(
        report
            .issues
            .iter()
            .any(|issue| issue.code == "approval_outdated")
    );
}

fn observation(objects: &[(&str, &str)], calibration: &str) -> ObservationSet {
    serde_json::from_value(json!({
        "observationId": "obs-fixed",
        "frameId": "cell-1/top-camera",
        "calibrationRevision": calibration,
        "objects": objects.iter().map(|(id, at)| json!({"objectId": id, "location": at})).collect::<Vec<_>>(),
    }))
    .unwrap()
}

#[test]
fn completion_is_decided_on_a_fixed_observation_the_same_way_every_time() {
    let (_, card) = approved();
    let done = observation(
        &[("P-101", "T-1/A"), ("P-102", "T-1/B"), ("P-103", "T-1/C")],
        "cal-2026-12-01",
    );
    let first = workcard::evaluate(&card, &done, Some("cal-2026-12-01"));
    assert!(first.complete);
    assert_eq!(
        first,
        workcard::evaluate(&card, &done, Some("cal-2026-12-01"))
    );
    assert_eq!(
        serde_json::to_value(&first).unwrap()["expected"][0]["status"],
        "satisfied"
    );
    // The tray is not empty, so the precondition fails.
    assert_eq!(first.preconditions[0].status.name(), "failed");

    let status = |observation: &ObservationSet, calibration: &str, id: &str| {
        workcard::evaluate(&card, observation, Some(calibration))
            .expected
            .into_iter()
            .find(|outcome| outcome.id == id)
            .unwrap()
            .status
            .name()
    };
    // Another calibration confirms nothing.
    assert_eq!(status(&done, "cal-2027-01-01", "p101-final"), "unconfirmed");
    // A part out of view, seen twice, or in another slot.
    let lost = observation(&[("P-102", "T-1/B"), ("P-103", "T-1/C")], "cal-2026-12-01");
    assert_eq!(status(&lost, "cal-2026-12-01", "p101-final"), "unconfirmed");
    let twice = observation(
        &[("P-101", "T-1/A"), ("P-101", "T-1/B"), ("P-103", "T-1/C")],
        "cal-2026-12-01",
    );
    assert_eq!(
        status(&twice, "cal-2026-12-01", "p101-final"),
        "unconfirmed"
    );
    let swapped = observation(
        &[("P-101", "T-1/A"), ("P-102", "T-1/C"), ("P-103", "T-1/B")],
        "cal-2026-12-01",
    );
    assert_eq!(status(&swapped, "cal-2026-12-01", "p102-final"), "failed");
    assert!(!workcard::evaluate(&card, &swapped, Some("cal-2026-12-01")).complete);
}

#[test]
fn a_run_resumes_with_the_same_operation_ids_and_never_repeats_a_step() {
    let (docs, card) = approved();
    let validation = docs.validate(&card);
    assert!(validation.executable, "{:?}", validation.reasons);

    let mut fake = FakeAdapter::new(script());
    let options = RunOptions {
        run_id: None,
        max_steps: Some(3),
    };
    let first = workcard::run(&card, &validation, &mut fake, None, &options);
    assert_eq!(first.status, WorkRunStatus::Partial);
    assert_eq!(fake.executed.len(), 3);
    let completed: Vec<&str> = first
        .steps
        .iter()
        .filter(|step| step.status == StepRunStatus::Completed)
        .map(|step| step.step_id.as_str())
        .collect();
    assert_eq!(completed, ["s1", "s2", "s3"]);
    assert!(first.step("s3").unwrap().verified);
    assert!(!first.step("s2").unwrap().verified);

    // Resumed: the rest is sent, nothing sent before is sent again.
    let second = workcard::run(
        &card,
        &validation,
        &mut fake,
        Some(&first),
        &RunOptions::default(),
    );
    assert_eq!(
        second.status,
        WorkRunStatus::Completed,
        "{:?}",
        second.reasons
    );
    assert_eq!(second.run_id, first.run_id);
    for step in &first.steps {
        assert_eq!(
            second.step(&step.step_id).unwrap().operation_id,
            step.operation_id
        );
    }
    let mut executed = fake.executed.clone();
    executed.sort();
    executed.dedup();
    assert_eq!(executed.len(), 8);
    assert_eq!(fake.executed.len(), 8);
    assert!(second.steps.iter().all(|step| step.attempts == 1));

    // Resent once more: nothing to do.
    let third = workcard::run(
        &card,
        &validation,
        &mut fake,
        Some(&second),
        &RunOptions::default(),
    );
    assert_eq!(third, second);
    assert_eq!(fake.executed.len(), 8);

    // A lost answer is resent with the same id, and the adapter answers
    // from what it did.
    let mut flaky = FakeAdapter::new(script());
    let first_try = workcard::run(&card, &validation, &mut flaky, None, &options);
    let mut lost = first_try.clone();
    let s3 = lost
        .steps
        .iter_mut()
        .find(|step| step.step_id == "s3")
        .unwrap();
    s3.status = StepRunStatus::Unconfirmed;
    let resent = workcard::run(
        &card,
        &validation,
        &mut flaky,
        Some(&lost),
        &RunOptions::default(),
    );
    assert_eq!(resent.step("s3").unwrap().attempts, 2);
    assert_eq!(resent.status, WorkRunStatus::Completed);
    assert_eq!(flaky.executed.len(), 8);
    assert_eq!(flaky.received.len(), 9);

    // The schema describes the run record.
    assert_eq!(
        schemas().check(
            "work-card.schema.json#/$defs/workRun",
            &serde_json::to_value(&second).unwrap()
        ),
        Vec::<String>::new()
    );
}

#[test]
fn an_adapter_saying_success_does_not_complete_a_step() {
    let (docs, card) = approved();
    let validation = docs.validate(&card);
    let mut wrong = script();
    // The adapter reports success but the part is seen in the wrong slot.
    let step = wrong.steps.get_mut("s5").unwrap();
    let observation = step.observation.as_mut().unwrap();
    for seen in &mut observation.objects {
        if seen.object_id == "P-102" {
            seen.location = Some("T-1/C".into());
        }
    }
    let mut fake = FakeAdapter::new(wrong);
    let run = workcard::run(&card, &validation, &mut fake, None, &RunOptions::default());
    assert_eq!(run.status, WorkRunStatus::Failed);
    let s5 = run.step("s5").unwrap();
    assert_eq!(s5.status, StepRunStatus::Failed);
    assert_eq!(s5.adapter_reported.as_deref(), Some("success"));
    assert_eq!(run.step("s8").unwrap().status, StepRunStatus::Pending);

    // Without a sign-off the placing steps are held and never sent.
    let (docs, mut unsigned) = card_approved_unsigned();
    let validation = docs.validate(&unsigned);
    let mut fake = FakeAdapter::new(script());
    let run = workcard::run(
        &unsigned,
        &validation,
        &mut fake,
        None,
        &RunOptions::default(),
    );
    assert_eq!(run.status, WorkRunStatus::Blocked);
    assert_eq!(run.step("s3").unwrap().status, StepRunStatus::Held);
    assert_eq!(fake.executed.len(), 2);

    // An adapter without a placing capability is refused outright.
    let mut limited = script();
    limited
        .capabilities
        .capabilities
        .retain(|name| name != "place");
    let report = workcard::validate(
        &unsigned,
        &ValidateOptions {
            documents: &docs.current(),
            recipe: None,
            adapter: Some(&limited.capabilities),
        },
    );
    assert!(!report.executable);
    assert_eq!(
        report.capabilities.as_ref().unwrap().missing,
        ["place".to_string()]
    );
    workcard::sign_off(&mut unsigned, "operator", &decision("carol"), &[]).unwrap();
    let validation = docs.validate(&unsigned);
    let mut fake = FakeAdapter::new(limited);
    let run = workcard::run(
        &unsigned,
        &validation,
        &mut fake,
        None,
        &RunOptions::default(),
    );
    assert_eq!(run.status, WorkRunStatus::Refused);
    assert!(fake.received.is_empty());
}

fn card_approved_unsigned() -> (Docs, WorkCard) {
    let (docs, mut card) = card();
    workcard::review(&mut card, ReviewAction::Submit, &decision("alice"), None).unwrap();
    let validation = docs.validate(&card);
    workcard::review(
        &mut card,
        ReviewAction::Approve,
        &decision("bob"),
        Some(&validation),
    )
    .unwrap();
    (docs, card)
}

#[test]
fn the_printable_card_is_drawn_from_the_json_and_read_back_from_its_bundle() {
    let (docs, card) = approved();
    let validation = docs.validate(&card);
    let documents = [
        RenderDocument {
            role: "drawing",
            document: &docs.drawing,
        },
        RenderDocument {
            role: "procedure",
            document: &docs.procedure,
        },
    ];
    let folder = tempfile::tempdir().unwrap();
    let bundle =
        workcard::export_bundle(&card, Some(&validation), &documents, folder.path()).unwrap();
    assert_eq!(bundle.crops.len(), 10);
    assert!(bundle.not_drawn.is_empty());
    let svg = std::fs::read_to_string(folder.path().join("card.svg")).unwrap();
    for step in &card.steps {
        assert!(svg.contains(&step.description), "{}", step.description);
    }
    assert!(svg.contains("Current on its documents, approved"));
    let pdf = std::fs::read(folder.path().join("card.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
    let crop = std::fs::read_to_string(folder.path().join("evidence/p101-slot.svg")).unwrap();
    assert!(crop.contains("clip-path"));

    // The bundle reads back as the same card, digest included.
    let text = serde_json::to_string(&card).unwrap();
    let reread: WorkCard = serde_json::from_str(&text).unwrap();
    assert_eq!(reread.digest(), card.digest());
    let (loaded, _) = workcard::load_bundle(folder.path()).unwrap();
    assert_eq!(loaded, card);
    assert_eq!(workcard::card_from_svg(&svg).unwrap(), card);

    // Without its metadata, a drawing gives back no task.
    let start = svg.find("<metadata id=\"docsvg-work-card\"").unwrap();
    let end = svg[start..].find("</metadata>").unwrap() + start + "</metadata>".len();
    let stripped = format!("{}{}", &svg[..start], &svg[end..]);
    assert!(
        workcard::card_from_svg(&stripped)
            .unwrap_err()
            .starts_with("no_card")
    );

    // A changed file is found.
    let mut tampered: Value =
        serde_json::from_slice(&std::fs::read(folder.path().join("card.json")).unwrap()).unwrap();
    tampered["title"] = json!("Something else");
    std::fs::write(
        folder.path().join("card.json"),
        serde_json::to_vec_pretty(&tampered).unwrap(),
    )
    .unwrap();
    assert!(
        workcard::load_bundle(folder.path())
            .unwrap_err()
            .starts_with("changed")
    );

    // Drawn against another revision, the crops are not drawn and say so.
    let revised = Docs::new("tray-asbuilt-rev-c.svg");
    let stale_documents = [
        RenderDocument {
            role: "drawing",
            document: &revised.drawing,
        },
        RenderDocument {
            role: "procedure",
            document: &revised.procedure,
        },
    ];
    let rendered = workcard::render_card(&card, None, &stale_documents).unwrap();
    assert!(rendered.not_drawn.contains_key("p101-slot"));
    assert!(rendered.crops.contains_key("tray-lock"));
}

#[test]
fn the_command_line_generates_validates_and_refuses_a_stale_card() {
    let folder = tempfile::tempdir().unwrap();
    let card = folder.path().join("card.json");
    let fixtures = fixtures();
    let docsvg = env!("CARGO_BIN_EXE_docsvg");
    let doc = |role: &str, file: &str| {
        format!("{role}={}", fixtures.join("documents").join(file).display())
    };
    let output = Command::new(docsvg)
        .args(["workcard", "generate"])
        .arg(fixtures.join("tray-kitting.spec.json"))
        .arg("--recipe")
        .arg(fixtures.join("tray-kitting.recipe.json"))
        .args(["--doc", &doc("drawing", "tray-asbuilt.svg")])
        .args(["--doc", &doc("procedure", "procedure.pdf")])
        .arg("--annotations")
        .arg(format!(
            "procedure={}",
            fixtures.join("procedure.annotations.json").display()
        ))
        .arg("--output")
        .arg(&card)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], "generated");

    let validate = |drawing: &str| {
        Command::new(docsvg)
            .args(["workcard", "validate"])
            .arg(&card)
            .args(["--doc", &doc("drawing", drawing)])
            .args(["--doc", &doc("procedure", "procedure.pdf")])
            .arg("--json")
            .output()
            .unwrap()
    };
    let current = validate("tray-asbuilt.svg");
    assert!(current.status.success());
    let current: Value = serde_json::from_slice(&current.stdout).unwrap();
    assert_eq!(current["status"], "current");
    assert_eq!(current["executable"], false);
    let stale = validate("tray-asbuilt-rev-c.svg");
    assert_eq!(stale.status.code(), Some(1));
    let stale: Value = serde_json::from_slice(&stale.stdout).unwrap();
    assert_eq!(stale["status"], "stale");

    let missing = Command::new(docsvg)
        .args(["workcard", "generate"])
        .arg(fixtures.join("tray-kitting.spec.json"))
        .arg("--recipe")
        .arg(fixtures.join("tray-kitting.recipe.json"))
        .args(["--doc", &doc("drawing", "tray-asbuilt-missing.svg")])
        .args(["--doc", &doc("procedure", "procedure.pdf")])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(report["status"], "blocked");
}
