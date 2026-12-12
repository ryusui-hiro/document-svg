//! Observation bindings (RFC #318) on a synthetic pump-skid drawing in
//! tests/fixtures/binding, with recorded and fake observations and no
//! robot, camera, network or model: binding round trips, states told apart
//! from values, ordering by observation time, provenance, re-anchoring to a
//! new drawing revision, idempotent re-observation requests and the ledger,
//! the overlay and the JSON schema.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use document_svg::binding::{
    self, BindingDocument, Dispatch, EvaluateOptions, Evaluation, FakeExecutor,
    FakeObservationSource, FakeOutcome, FakeReading, Observation, ObservationSource, PointState,
    Provenance, ReadStatus, RecordedObservations, ReobserveExecutor, RequestReason, RequestStatus,
    ResultStatus, TimeBasis,
};
use document_svg::sdk::{IndexedDocument, ResolutionStatus};
use serde_json::{Value, json};

const NOW: &str = "2026-12-01T10:00:00Z";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/binding")
        .join(name)
}

fn document() -> BindingDocument {
    binding::parse_document(&std::fs::read_to_string(fixture("binding.json")).unwrap()).unwrap()
}

fn observations() -> Vec<Observation> {
    binding::read_records(
        "observations",
        &std::fs::read_to_string(fixture("observations.jsonl")).unwrap(),
    )
    .unwrap()
}

fn drawing(name: &str, document: &BindingDocument) -> IndexedDocument {
    binding::index_drawing(&fixture(name), document).unwrap()
}

fn run(
    document: &BindingDocument,
    drawing: &IndexedDocument,
    observations: &[Observation],
    now: &str,
) -> Evaluation {
    binding::evaluate(
        document,
        &drawing.manifest,
        &drawing.indexes(),
        observations,
        &EvaluateOptions {
            now: Some(now.into()),
            capabilities: None,
        },
    )
    .unwrap()
}

fn state<'a>(evaluation: &'a Evaluation, point: &str) -> &'a binding::BindingState {
    evaluation
        .states
        .iter()
        .find(|state| state.point_id == point)
        .unwrap()
}

fn observation(id: &str, point: &str, value: Value, unit: &str, observed: &str) -> Observation {
    serde_json::from_value(json!({
        "observation_id": id,
        "site": "plant-a",
        "equipment_id": if point == "TI-301" || point == "PG-101" { "P-101" } else if point == "LG-201" { "T-201" } else { "XV-401" },
        "point_id": point,
        "observed_at": observed,
        "received_at": observed,
        "clock": "synced",
        "value": value,
        "unit": unit,
        "provenance": "measured",
    }))
    .unwrap()
}

#[test]
fn bindings_survive_a_save_and_reload_and_find_the_same_elements() {
    let document = document();
    let text = serde_json::to_string_pretty(&document).unwrap();
    let again = binding::parse_document(&text).unwrap();
    assert_eq!(again, document);
    let drawn = drawing("plant-rev-a.svg", &document);
    let first = run(&document, &drawn, &observations(), NOW);
    let second = run(
        &again,
        &drawing("plant-rev-a.svg", &again),
        &observations(),
        NOW,
    );
    assert_eq!(first, second, "the evaluation is deterministic");
    for state in &first.states {
        assert_eq!(
            state.anchor.status,
            ResolutionStatus::Resolved,
            "{}",
            state.point_id
        );
        assert_eq!(state.anchor.element_ids.len(), 1, "{}", state.point_id);
    }
    // Each tag is its own text element, and the gauge's circle is the
    // highlighted symbol.
    let pg = state(&first, "PG-101");
    let tag = &pg.anchor.element_ids[0];
    let index = &drawn.pages[0].elements;
    assert_eq!(index.element(tag).unwrap().text.as_deref(), Some("PG-101"));
    let highlight = pg.anchor.highlight.unwrap();
    assert_eq!((highlight.width, highlight.height), (36.0, 36.0));
    assert_eq!(first.drawing.status, "current");
    assert_eq!(first.drawing.display_revision.as_deref(), Some("Rev A"));
}

#[test]
fn another_drawing_or_another_site_never_binds() {
    let document = document();
    // Rev B has another hash: every binding is unresolved, nothing is placed,
    // and every request is held.
    let other = drawing("plant-rev-b.svg", &document);
    let evaluation = run(&document, &other, &observations(), NOW);
    assert_eq!(evaluation.drawing.status, "changed");
    assert!(
        evaluation
            .states
            .iter()
            .all(|state| state.state == PointState::Unresolved
                && state.anchor.status == ResolutionStatus::Stale
                && state.anchor.bbox.is_none())
    );
    assert!(evaluation.requests.iter().all(|request| {
        request.dispatch == Dispatch::Held
            && request
                .held_because
                .contains(&"drawing_changed".to_string())
    }));
    // A drawing indexed under another document id is another document.
    let mut renamed = document.clone();
    renamed.drawing.document_id = "pump-skid-2".into();
    let indexed = drawing("plant-rev-a.svg", &renamed);
    let evaluation = run(&document, &indexed, &observations(), NOW);
    assert_eq!(evaluation.drawing.status, "other_document");
    assert!(
        evaluation
            .requests
            .iter()
            .all(|r| r.dispatch == Dispatch::Held)
    );

    // The same equipment and point id at another site is set aside, and an
    // equipment id with no binding is not attached to a similar one.
    let evaluation = run(
        &document,
        &drawing("plant-rev-a.svg", &document),
        &observations(),
        NOW,
    );
    let aside: BTreeMap<&str, &str> = evaluation
        .set_aside
        .iter()
        .map(|aside| (aside.observation_id.as_str(), aside.reason.as_str()))
        .collect();
    assert_eq!(aside.get("obs-030"), Some(&"foreign_site"));
    assert_eq!(aside.get("obs-031"), Some(&"unbound"));
    assert_eq!(aside.get("obs-040"), Some(&"future_timestamp"));
    assert_eq!(evaluation.summary.duplicate_observations, 1);
    assert!(!evaluation.states.iter().any(|state| {
        state
            .observation
            .as_ref()
            .is_some_and(|o| o.observation_id == "obs-030")
    }));
}

#[test]
fn two_bindings_for_one_point_or_an_ambiguous_tag_are_refused() {
    let mut document = document();
    let mut twin = document.bindings[0].clone();
    twin.binding_id = "b-pg-101-twin".into();
    document.bindings.push(twin);
    let findings = binding::check_document(&document);
    assert!(findings.iter().any(|f| f.code == "duplicate_point"));
    let drawn = drawing("plant-rev-a.svg", &document);
    assert!(
        binding::evaluate(
            &document,
            &drawn.manifest,
            &drawn.indexes(),
            &observations(),
            &EvaluateOptions::default()
        )
        .is_err()
    );

    // "-101" is in two tags: the selector is ambiguous, and the reading is
    // kept but not placed.
    let mut document = self::document();
    document.bindings[0].selectors = vec![
        document_svg::sdk::Selector::from_value(
            json!({"type": "TextQuoteSelector", "exact": "-101"}),
        )
        .unwrap(),
    ];
    let drawn = drawing("plant-rev-a.svg", &document);
    let evaluation = run(&document, &drawn, &observations(), NOW);
    let pg = state(&evaluation, "PG-101");
    assert_eq!(pg.anchor.status, ResolutionStatus::Ambiguous);
    assert_eq!(pg.state, PointState::Unresolved);
    assert_eq!(pg.reading, PointState::Unreadable);
    let request = evaluation
        .requests
        .iter()
        .find(|request| request.point_id == "PG-101")
        .unwrap();
    assert_eq!(request.held_because, ["anchor_unresolved"]);
}

#[test]
fn missing_unreadable_stale_unit_mismatch_and_unresolved_are_not_values() {
    let document = document();
    let drawn = drawing("plant-rev-a.svg", &document);
    let evaluation = run(&document, &drawn, &observations(), NOW);

    let pg = state(&evaluation, "PG-101");
    assert_eq!(pg.state, PointState::Unreadable);
    assert_eq!(pg.value, None);
    assert_eq!(pg.display, "unreadable (glare)");
    // The last usable value is kept apart, converted from bar.
    let last = pg.last_valid.as_ref().unwrap();
    assert_eq!(
        (last.observation_id.as_str(), &last.value),
        ("obs-001", &json!(405))
    );

    let lg = state(&evaluation, "LG-201");
    assert_eq!(lg.state, PointState::Stale);
    assert_eq!(
        lg.value,
        Some(json!(55)),
        "a stale reading keeps its value, marked stale"
    );
    assert_eq!(lg.age_seconds, Some(7_200.0));

    let xv = state(&evaluation, "XV-401.position");
    assert_eq!(xv.state, PointState::Missing);
    assert_eq!(xv.value, None);
    assert!(xv.observation.is_none());

    // A level reported in metres cannot be a percentage; a pressure with no
    // unit is not assumed to be kPa; neither becomes a number.
    let extra = vec![
        observation("u-1", "LG-201", json!(1.2), "m", "2026-12-01T09:59:00Z"),
        observation("u-2", "PG-101", json!(410), "", "2026-12-01T09:59:00Z"),
        observation("u-3", "TI-301", json!(95.5), "degC", "2026-12-01T09:59:30Z"),
        observation(
            "u-4",
            "XV-401.position",
            json!("closed"),
            "",
            "2026-12-01T09:59:30Z",
        ),
    ];
    let mut all = observations();
    all.extend(extra);
    let evaluation = run(&document, &drawn, &all, NOW);
    for point in ["LG-201", "PG-101"] {
        let state = state(&evaluation, point);
        assert_eq!(state.state, PointState::UnitMismatch, "{point}");
        assert_eq!(state.value, None, "{point}");
        assert!(
            state.display.starts_with("unit mismatch"),
            "{}",
            state.display
        );
    }
    let ti = state(&evaluation, "TI-301");
    assert_eq!(ti.state, PointState::OutOfRange);
    assert_eq!(ti.value, Some(json!(95.5)));
    assert_eq!(ti.display, "95.5 degC");
    let xv = state(&evaluation, "XV-401.position");
    assert_eq!(xv.state, PointState::UnexpectedState);
    assert_eq!(xv.value, Some(json!("closed")));
    let reasons: BTreeMap<&str, RequestReason> = evaluation
        .requests
        .iter()
        .map(|request| (request.point_id.as_str(), request.reason))
        .collect();
    assert_eq!(reasons["LG-201"], RequestReason::UnitMismatch);
    assert_eq!(reasons["TI-301"], RequestReason::OutOfRange);
    assert_eq!(reasons["XV-401.position"], RequestReason::UnexpectedState);

    // A state outside the vocabulary is unreadable, not a state.
    let odd = vec![observation(
        "u-5",
        "XV-401.position",
        json!("half"),
        "",
        "2026-12-01T09:59:30Z",
    )];
    let evaluation = run(&document, &drawn, &odd, NOW);
    assert_eq!(
        state(&evaluation, "XV-401.position").state,
        PointState::Unreadable
    );
}

#[test]
fn readings_follow_observation_time_not_arrival() {
    let document = document();
    let drawn = drawing("plant-rev-a.svg", &document);
    let evaluation = run(&document, &drawn, &observations(), NOW);
    // obs-011 (75.0 °C, made at 09:45) arrived after obs-010 (61.24 °C, made
    // at 09:58): obs-010 stays current.
    let ti = state(&evaluation, "TI-301");
    assert_eq!(ti.observation.as_ref().unwrap().observation_id, "obs-010");
    assert_eq!(
        ti.observation.as_ref().unwrap().time_basis,
        TimeBasis::Observed
    );
    assert_eq!(ti.value, Some(json!(61.24)));
    assert_eq!(ti.display, "61.2 degC");
    assert_eq!(ti.arrived_late, ["obs-011"]);
    assert_eq!(ti.state, PointState::Ok);
    // obs-003 arrived last for PG-101 but was made first.
    assert_eq!(state(&evaluation, "PG-101").arrived_late, ["obs-003"]);

    // Replaying to 09:58:30 leaves out what arrived later.
    let earlier = run(&document, &drawn, &observations(), "2026-12-01T09:58:30Z");
    assert!(
        earlier
            .set_aside
            .iter()
            .any(|aside| aside.observation_id == "obs-011"
                && aside.reason == "after_evaluation_time")
    );
    assert!(state(&earlier, "TI-301").arrived_late.is_empty());

    // Without a usable observation time, arrival decides, and says so.
    let mut unsynced = observations();
    for observation in &mut unsynced {
        if observation.point_id == "TI-301" {
            observation.clock = binding::ClockStatus::Unsynced;
        }
    }
    let evaluation = run(&document, &drawn, &unsynced, NOW);
    let ti = state(&evaluation, "TI-301");
    assert_eq!(ti.observation.as_ref().unwrap().observation_id, "obs-011");
    assert_eq!(
        ti.observation.as_ref().unwrap().time_basis,
        TimeBasis::Received
    );
    assert!(ti.notes.iter().any(|note| note.contains("no observation of this point has a usable observation time")));

    // Without --now the latest arrival is the evaluation time.
    let evaluation = binding::evaluate(
        &document,
        &drawn.manifest,
        &drawn.indexes(),
        &observations(),
        &EvaluateOptions::default(),
    )
    .unwrap();
    assert_eq!(evaluation.evaluated_at_source, "latest_received");
    assert_eq!(evaluation.evaluated_at, "2026-12-01T09:59:40Z");
}

#[test]
fn inferred_and_measured_values_keep_their_provenance_through_jsonl() {
    let document = document();
    let drawn = drawing("plant-rev-a.svg", &document);
    let recorded = observations();
    let text = binding::write_jsonl(&recorded);
    let mut source = RecordedObservations::from_jsonl(&text).unwrap();
    let replayed = source.poll().unwrap();
    assert_eq!(replayed, recorded);
    assert!(source.poll().unwrap().is_empty());
    let evaluation = run(&document, &drawn, &replayed, NOW);
    let lg = state(&evaluation, "LG-201");
    let used = lg.observation.as_ref().unwrap();
    assert_eq!(used.provenance, Provenance::Inferred);
    assert_eq!(used.confidence, Some(0.7));
    assert_eq!(used.evidence[0].uri, "images/obs-020.jpg");
    assert_eq!(
        used.source.as_ref().unwrap().model.as_deref(),
        Some("fake-gauge-reader")
    );
    let ti = state(&evaluation, "TI-301");
    let used = ti.observation.as_ref().unwrap();
    assert_eq!(used.provenance, Provenance::DeviceReported);
    assert_eq!(used.calibration_revision.as_deref(), Some("cal-2026-10"));
    assert_eq!(used.raw_unit.as_deref(), Some("°C"));
    // The sidecar annotations carry the state and the evidence pictures.
    let annotations = binding::to_annotations(&document, &drawn.manifest, &evaluation);
    let pg = annotations
        .annotations
        .iter()
        .find(|annotation| annotation.id == "b-pg-101")
        .unwrap();
    assert_eq!(pg.body.label.as_deref(), Some("unreadable"));
    assert_eq!(
        pg.origin.evidence[0].text.as_deref(),
        Some("images/obs-002.jpg")
    );
    let resolved = document_svg::sdk::resolve_all(&annotations, &drawn.manifest, &drawn.indexes());
    assert!(
        resolved
            .iter()
            .all(|r| r.status == ResolutionStatus::Resolved)
    );
    // A state round-trips through its JSON with its provenance.
    let json = serde_json::to_string(&evaluation).unwrap();
    let back: Evaluation = serde_json::from_str(&json).unwrap();
    assert_eq!(back.requests, evaluation.requests);
    for (a, b) in back.states.iter().zip(&evaluation.states) {
        assert_eq!(a.observation, b.observation);
        assert_eq!(
            (a.state, &a.value, &a.last_valid),
            (b.state, &b.value, &b.last_valid)
        );
    }
}

#[test]
fn request_ids_are_idempotent_and_requests_ask_only_for_observations() {
    let document = document();
    let drawn = drawing("plant-rev-a.svg", &document);
    let first = run(&document, &drawn, &observations(), NOW);
    let later = run(&document, &drawn, &observations(), "2026-12-01T10:20:00Z");
    let ids = |evaluation: &Evaluation| -> Vec<String> {
        evaluation
            .requests
            .iter()
            .map(|r| r.request_id.clone())
            .collect()
    };
    // Twenty minutes later TI-301 is stale too; the other requests keep their ids.
    assert_eq!(ids(&first).len(), 3);
    for id in ids(&first) {
        assert!(ids(&later).contains(&id));
    }
    assert!(
        first
            .requests
            .iter()
            .all(|r| r.request_id.len() == 19 && r.request_id.starts_with("rq-"))
    );
    // Nothing in a request is a command: it names a point and an observation.
    let keys: std::collections::BTreeSet<String> = first
        .requests
        .iter()
        .flat_map(|request| {
            serde_json::to_value(request)
                .unwrap()
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        })
        .collect();
    for key in &keys {
        assert!(
            [
                "request_id",
                "site",
                "binding_id",
                "equipment_id",
                "point_id",
                "reason",
                "needed",
                "expected_binding_revision",
                "drawing_sha256",
                "basis_observation_id",
                "previous_observation_ids",
                "dispatch",
                "held_because"
            ]
            .contains(&key.as_str()),
            "{key}"
        );
    }
    assert!(
        first
            .notes
            .iter()
            .any(|note| note.contains("nothing here commands equipment"))
    );

    // An unconfirmed mapping or a missing capability holds the request.
    let mut unconfirmed = document.clone();
    unconfirmed.bindings[1].basis.confirmed = false;
    let evaluation = binding::evaluate(
        &unconfirmed,
        &drawn.manifest,
        &drawn.indexes(),
        &observations(),
        &EvaluateOptions {
            now: Some(NOW.into()),
            capabilities: Some(vec!["digital-read".into()]),
        },
    )
    .unwrap();
    let lg = evaluation
        .requests
        .iter()
        .find(|r| r.point_id == "LG-201")
        .unwrap();
    assert_eq!(
        lg.held_because,
        ["mapping_unconfirmed", "capability_unavailable"]
    );
    assert_eq!(evaluation.summary.requests_ready, 0);

    // Held for a missing capability, then the same request (same id) once
    // the executor has it: the ledger lets it go.
    let held = binding::reconcile(None, &evaluation.requests, &[], &unconfirmed).unwrap();
    let pg = &evaluation.requests[0];
    assert_eq!(
        held.entry(&pg.request_id).unwrap().status,
        RequestStatus::Held
    );
    let ready = binding::evaluate(
        &unconfirmed,
        &drawn.manifest,
        &drawn.indexes(),
        &observations(),
        &EvaluateOptions {
            now: Some(NOW.into()),
            capabilities: Some(vec!["gauge-photo".into()]),
        },
    )
    .unwrap();
    assert_eq!(ready.requests[0].request_id, pg.request_id);
    let ledger = binding::reconcile(Some(held), &ready.requests, &[], &unconfirmed).unwrap();
    assert_eq!(
        ledger.entry(&pg.request_id).unwrap().status,
        RequestStatus::Open
    );
    let lg = ledger
        .entries
        .iter()
        .find(|entry| entry.request.point_id == "LG-201")
        .unwrap();
    assert_eq!(lg.status, RequestStatus::Held, "still unconfirmed");
}

#[test]
fn reanchoring_moves_found_bindings_and_supersedes_old_requests() {
    let document = document();
    let old = drawing("plant-rev-a.svg", &document);
    let new = drawing("plant-rev-b.svg", &document);
    let before = run(&document, &old, &observations(), NOW);
    let report = binding::reanchor_bindings(
        &document,
        (&old.manifest, &old.indexes()),
        (&new.manifest, &new.indexes()),
    )
    .unwrap();
    let status: BTreeMap<&str, ResolutionStatus> = report
        .bindings
        .iter()
        .map(|result| (result.point_id.as_str(), result.status))
        .collect();
    assert_eq!(status["PG-101"], ResolutionStatus::Resolved);
    assert_eq!(status["TI-301"], ResolutionStatus::Resolved);
    assert_eq!(status["LG-201"], ResolutionStatus::Orphaned);
    assert_eq!(status["XV-401.position"], ResolutionStatus::Ambiguous);
    let moved = &report.document;
    assert_eq!(moved.binding_revision, document.binding_revision + 1);
    assert_eq!(moved.drawing.source_sha256, new.manifest.source_sha256);
    assert!(
        moved
            .bindings
            .iter()
            .zip(&document.bindings)
            .all(|(a, b)| a.revision == b.revision + 1)
    );
    let xv = moved
        .bindings
        .iter()
        .find(|b| b.binding_id == "b-xv-401")
        .unwrap();
    assert!(!xv.basis.confirmed);
    assert_eq!(xv.anchor_review.as_ref().unwrap().status, "ambiguous");
    assert_eq!(xv.anchor_review.as_ref().unwrap().candidates.len(), 2);

    // On rev B the moved gauge is found at its new place; the others wait
    // for a person and their requests are held.
    let after = run(moved, &new, &observations(), NOW);
    let pg = state(&after, "PG-101");
    assert_eq!(pg.anchor.status, ResolutionStatus::Resolved);
    assert_ne!(pg.anchor.bbox, state(&before, "PG-101").anchor.bbox);
    for point in ["LG-201", "XV-401.position"] {
        assert_eq!(state(&after, point).state, PointState::Unresolved);
        let request = after.requests.iter().find(|r| r.point_id == point).unwrap();
        assert!(
            request
                .held_because
                .contains(&"anchor_unresolved".to_string())
        );
        assert!(
            request
                .held_because
                .contains(&"mapping_unconfirmed".to_string())
        );
    }
    // The re-anchored document passes its own check (warnings only) and
    // survives a save and reload.
    assert!(!binding::has_errors(&binding::check_document(moved)));
    let reloaded = binding::parse_document(&serde_json::to_string(moved).unwrap()).unwrap();
    assert_eq!(&reloaded, moved);

    // Requests made for the old mapping are superseded, never dispatched;
    // the new ones for the moved gauge are open.
    let ledger = binding::reconcile(None, &before.requests, &[], &document).unwrap();
    assert_eq!(ledger.dispatchable().len(), 3);
    let ledger = binding::reconcile(Some(ledger), &after.requests, &[], moved).unwrap();
    for request in &before.requests {
        assert_eq!(
            ledger.entry(&request.request_id).unwrap().status,
            RequestStatus::Superseded
        );
    }
    let dispatchable: Vec<&str> = ledger
        .dispatchable()
        .iter()
        .map(|r| r.point_id.as_str())
        .collect();
    assert_eq!(dispatchable, ["PG-101"]);

    // Bindings made on rev A cannot be re-anchored from rev B.
    assert!(
        binding::reanchor_bindings(
            &document,
            (&new.manifest, &new.indexes()),
            (&old.manifest, &old.indexes()),
        )
        .is_err()
    );
}

#[test]
fn repeated_requests_and_duplicate_results_are_one_request_and_keep_their_evidence() {
    let document = document();
    let drawn = drawing("plant-rev-a.svg", &document);
    let evaluation = run(&document, &drawn, &observations(), NOW);
    let reading = |point: &str, value: Value, unit: Option<&str>, provenance| FakeReading {
        equipment_id: if point == "LG-201" { "T-201" } else { "P-101" }.into(),
        point_id: point.into(),
        value: Some(value),
        unit: unit.map(str::to_string),
        status: ReadStatus::Ok,
        provenance,
        observed_after: 60,
        delay: 5,
    };
    let mut outcomes = BTreeMap::new();
    outcomes.insert(
        "PG-101".to_string(),
        FakeOutcome::Observe(reading(
            "PG-101",
            json!(410),
            Some("kPa"),
            Provenance::Inferred,
        )),
    );
    outcomes.insert(
        "LG-201".to_string(),
        FakeOutcome::Observe(reading(
            "LG-201",
            json!(48),
            Some("%"),
            Provenance::Inferred,
        )),
    );
    outcomes.insert(
        "XV-401.position".to_string(),
        FakeOutcome::Fail(
            ResultStatus::TargetNotFound,
            "valve hidden behind scaffolding".into(),
        ),
    );
    let mut executor =
        FakeExecutor::new("plant-a", NOW, vec!["gauge-photo".into()], outcomes).unwrap();
    executor.duplicate_results = true;
    assert_eq!(executor.capabilities(), ["gauge-photo"]);

    // The same requests submitted twice are one set of requests.
    let ledger = binding::reconcile(None, &evaluation.requests, &[], &document).unwrap();
    let ledger = binding::reconcile(Some(ledger), &evaluation.requests, &[], &document).unwrap();
    assert_eq!(ledger.entries.len(), 3);
    assert!(ledger.entries.iter().all(|entry| entry.resubmitted == 1));

    let dispatch: Vec<_> = ledger.dispatchable().into_iter().cloned().collect();
    let (results, new_observations) = executor.run(&dispatch.iter().collect::<Vec<_>>());
    assert_eq!(results.len(), 6, "every result was reported twice");
    let ledger = binding::reconcile(Some(ledger), &[], &results, &document).unwrap();
    // Sent again later: still duplicates, nothing lost.
    let ledger = binding::reconcile(Some(ledger), &[], &results, &document).unwrap();
    let by_point = |point: &str| {
        ledger
            .entries
            .iter()
            .find(|entry| entry.request.point_id == point)
            .unwrap()
    };
    assert_eq!(by_point("PG-101").status, RequestStatus::Fulfilled);
    assert_eq!(by_point("PG-101").results.len(), 1);
    assert_eq!(by_point("PG-101").duplicate_results, 3);
    assert_eq!(by_point("XV-401.position").status, RequestStatus::Failed);
    assert_eq!(
        by_point("XV-401.position").results[0].reason.as_deref(),
        Some("valve hidden behind scaffolding")
    );

    // A second, different result for the same request is kept beside the
    // first, with the earlier evidence.
    let mut retry = by_point("PG-101").results[0].clone();
    retry.result_id = Some("fake-result-retry".into());
    retry.observation_ids = vec!["obs-later".into()];
    let ledger = binding::reconcile(Some(ledger), &[], &[retry], &document).unwrap();
    let entry = ledger
        .entries
        .iter()
        .find(|entry| entry.request.point_id == "PG-101")
        .unwrap();
    assert_eq!(entry.results.len(), 2);
    assert_eq!(entry.observation_ids.len(), 2);
    assert!(entry.notes.iter().any(|note| note.contains("disagree")));

    // A result for an unknown request is kept apart.
    let mut stray = entry.results[0].clone();
    stray.request_id = "rq-0000000000000000".into();
    let ledger = binding::reconcile(Some(ledger), &[], &[stray], &document).unwrap();
    assert_eq!(ledger.unmatched_results.len(), 1);

    // The new observations answer the requests: with them the gauge and the
    // level are ok, and they name the request they answer.
    let mut all = observations();
    all.extend(new_observations.iter().cloned());
    let evaluation = run(&document, &drawn, &all, "2026-12-01T10:02:00Z");
    for point in ["PG-101", "LG-201"] {
        let state = state(&evaluation, point);
        assert_eq!(state.state, PointState::Ok, "{point}");
        assert!(state.observation.as_ref().unwrap().request_id.is_some());
    }
    assert_eq!(state(&evaluation, "PG-101").display, "410 kPa");
}

#[test]
fn a_fake_patrol_is_deterministic_and_needs_no_model() {
    let batches = vec![
        vec![
            FakeReading {
                equipment_id: "P-101".into(),
                point_id: "PG-101".into(),
                value: Some(json!(3.9)),
                unit: Some("bar".into()),
                status: ReadStatus::Ok,
                provenance: Provenance::Inferred,
                observed_after: 0,
                delay: 600,
            },
            FakeReading {
                equipment_id: "P-101".into(),
                point_id: "PG-101".into(),
                value: None,
                unit: None,
                status: ReadStatus::Glare,
                provenance: Provenance::Inferred,
                observed_after: 120,
                delay: 1,
            },
        ],
        vec![FakeReading {
            equipment_id: "P-101".into(),
            point_id: "TI-301".into(),
            value: Some(json!(140.0)),
            unit: Some("degF".into()),
            status: ReadStatus::Ok,
            provenance: Provenance::Measured,
            observed_after: 300,
            delay: 0,
        }],
    ];
    let make =
        || FakeObservationSource::new("plant-a", "2026-12-01T09:50:00Z", batches.clone()).unwrap();
    let mut source = make();
    let first = source.poll().unwrap();
    let second = source.poll().unwrap();
    assert!(source.poll().unwrap().is_empty());
    let mut again = make();
    assert_eq!(again.poll().unwrap(), first);
    // Handed over in arrival order: the glare report arrived first.
    assert_eq!(first[0].status, ReadStatus::Glare);
    assert_eq!(first[1].observation_id, "fake-0001");
    let document = document();
    let drawn = drawing("plant-rev-a.svg", &document);
    let mut all = first.clone();
    all.extend(second);
    let evaluation = run(&document, &drawn, &all, NOW);
    // The later observation is the glare one, whatever the arrival order.
    assert_eq!(state(&evaluation, "PG-101").state, PointState::Unreadable);
    assert_eq!(
        state(&evaluation, "PG-101")
            .last_valid
            .as_ref()
            .unwrap()
            .value,
        json!(390)
    );
    let ti = state(&evaluation, "TI-301");
    assert_eq!(ti.value, Some(json!(60)));
    assert_eq!(
        ti.observation.as_ref().unwrap().provenance,
        Provenance::Measured
    );
}

#[test]
fn the_overlay_draws_states_over_the_unchanged_page() {
    let document = document();
    let drawn = drawing("plant-rev-a.svg", &document);
    let mut hostile = observations();
    hostile.push(observation(
        "<script>",
        "XV-401.position",
        json!("open"),
        "",
        "2026-12-01T09:59:00Z",
    ));
    let evaluated = binding::evaluate_drawing(
        &document,
        &drawn,
        &hostile,
        &EvaluateOptions {
            now: Some(NOW.into()),
            capabilities: None,
        },
    )
    .unwrap();
    assert_eq!(evaluated.overlays.len(), 1);
    let (page, svg) = &evaluated.overlays[0];
    assert_eq!(page, "page-0001");
    assert!(svg.contains("id=\"docsvg-page\""));
    assert!(svg.contains("id=\"docsvg-binding-state\""));
    assert!(svg.contains("data-state=\"unreadable\""));
    assert!(svg.contains("data-state=\"stale\""));
    assert!(svg.contains("data-provenance=\"inferred\""));
    assert!(svg.contains("TI-301 61.2 degC"));
    assert!(svg.contains("&lt;script&gt;"));
    assert!(!svg.contains("<script>"));
    // The embedded page is the page SVG, byte for byte.
    use base64::Engine;
    let start = svg.find("base64,").unwrap() + 7;
    let end = start + svg[start..].find('"').unwrap();
    let page_svg = base64::engine::general_purpose::STANDARD
        .decode(&svg[start..end])
        .unwrap();
    assert_eq!(page_svg, drawn.pages[0].svg.as_ref().unwrap().as_bytes());
    // Unresolved bindings are listed, not drawn.
    let mut moved = document.clone();
    moved.bindings[1].selectors = vec![
        document_svg::sdk::Selector::from_value(
            json!({"type": "TextQuoteSelector", "exact": "LG-999"}),
        )
        .unwrap(),
    ];
    let evaluated = binding::evaluate_drawing(
        &moved,
        &drawn,
        &observations(),
        &EvaluateOptions {
            now: Some(NOW.into()),
            capabilities: None,
        },
    )
    .unwrap();
    let svg = &evaluated.overlays[0].1;
    assert!(svg.contains("not placed: T-201 LG-201 (orphaned)"), "{svg}");
}

#[test]
fn the_command_line_writes_state_requests_and_a_ledger() {
    let folder = tempfile::tempdir().unwrap();
    let docsvg = env!("CARGO_BIN_EXE_docsvg");
    let state = folder.path().join("state");
    let output = Command::new(docsvg)
        .args(["binding", "evaluate"])
        .arg(fixture("binding.json"))
        .arg("--drawing")
        .arg(fixture("plant-rev-a.svg"))
        .arg("--observations")
        .arg(fixture("observations.jsonl"))
        .args([
            "--now",
            NOW,
            "--capability",
            "gauge-photo",
            "--capability",
            "digital-read",
        ])
        .arg("--output")
        .arg(&state)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("1 missing, 1 ok, 1 stale, 1 unreadable"),
        "{stdout}"
    );
    for name in [
        "state.json",
        "requests.json",
        "annotations.json",
        "overlay-page-0001.svg",
    ] {
        assert!(state.join(name).is_file(), "{name}");
    }
    // The sidecar resolves with the SDK's own command.
    let manifest = folder.path().join("manifest");
    assert!(
        Command::new(docsvg)
            .args(["manifest"])
            .arg(fixture("plant-rev-a.svg"))
            .args(["--document-id", "pump-skid-1", "--output"])
            .arg(&manifest)
            .output()
            .unwrap()
            .status
            .success()
    );
    let resolved = Command::new(docsvg)
        .args(["annotate", "resolve"])
        .arg(state.join("annotations.json"))
        .arg("--manifest")
        .arg(manifest.join("manifest.json"))
        .output()
        .unwrap();
    assert!(
        resolved.status.success(),
        "{}",
        String::from_utf8_lossy(&resolved.stdout)
    );

    let moved = folder.path().join("binding-rev-b.json");
    let reanchor = Command::new(docsvg)
        .args(["binding", "reanchor"])
        .arg(fixture("binding.json"))
        .arg("--from")
        .arg(fixture("plant-rev-a.svg"))
        .arg("--to")
        .arg(fixture("plant-rev-b.svg"))
        .args(["--display-revision", "Rev B", "--output"])
        .arg(&moved)
        .output()
        .unwrap();
    assert_eq!(
        reanchor.status.code(),
        Some(1),
        "orphaned and ambiguous bindings fail"
    );
    let moved_document =
        binding::parse_document(&std::fs::read_to_string(&moved).unwrap()).unwrap();
    assert_eq!(
        moved_document.drawing.display_revision.as_deref(),
        Some("Rev B")
    );

    let ledger = folder.path().join("ledger.json");
    for binding_file in [fixture("binding.json"), moved.clone()] {
        let reconcile = Command::new(docsvg)
            .args(["binding", "reconcile", "--binding"])
            .arg(&binding_file)
            .arg("--ledger")
            .arg(&ledger)
            .arg("--requests")
            .arg(state.join("requests.json"))
            .arg("--output")
            .arg(&ledger)
            .output()
            .unwrap();
        assert!(
            reconcile.status.success(),
            "{}",
            String::from_utf8_lossy(&reconcile.stderr)
        );
    }
    let ledger: binding::Ledger =
        serde_json::from_str(&std::fs::read_to_string(&ledger).unwrap()).unwrap();
    assert_eq!(ledger.entries.len(), 3);
    assert!(
        ledger
            .entries
            .iter()
            .all(|entry| entry.status == RequestStatus::Superseded && entry.resubmitted == 1)
    );

    let check = Command::new(docsvg)
        .args(["binding", "check"])
        .arg(&moved)
        .arg("--drawing")
        .arg(fixture("plant-rev-b.svg"))
        .output()
        .unwrap();
    assert_eq!(check.status.code(), Some(1));
    let schema = Command::new(docsvg)
        .args(["binding", "schema"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(schema.stdout).unwrap(), binding::SCHEMA);
}

// ---------------------------------------------------------------------------
// The JSON schema, with a small validator for the keywords it uses.

fn validate(schema: &Value, root: &Value, value: &Value, at: &str, problems: &mut Vec<String>) {
    if let Some(reference) = schema["$ref"].as_str() {
        // Selectors are the SDK's own schema, checked by its tests.
        if let Some(name) = reference.strip_prefix("#/$defs/") {
            validate(&root["$defs"][name], root, value, at, problems);
        }
        return;
    }
    if let Some(constant) = schema.get("const")
        && constant != value
    {
        problems.push(format!("{at}: is not {constant}"));
    }
    if let Some(options) = schema["enum"].as_array()
        && !options.contains(value)
    {
        problems.push(format!("{at}: {value} is not one of {options:?}"));
    }
    if let Some(kind) = schema.get("type") {
        let kinds: Vec<&str> = match kind {
            Value::String(k) => vec![k.as_str()],
            Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
            _ => vec![],
        };
        let fits = kinds.iter().any(|k| match *k {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            "number" => value.is_number(),
            "integer" => value.is_u64() || value.is_i64(),
            _ => false,
        });
        if !fits {
            problems.push(format!("{at}: {value} is not {kinds:?}"));
            return;
        }
    }
    if let (Some(minimum), Some(number)) = (schema["minimum"].as_f64(), value.as_f64())
        && number < minimum
    {
        problems.push(format!("{at}: {number} < {minimum}"));
    }
    if let (Some(pattern), Some(text)) = (schema["pattern"].as_str(), value.as_str()) {
        // The patterns used are anchored hex and version checks.
        let ok = match pattern {
            "^[0-9a-f]{64}$" => text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()),
            "^rq-[0-9a-f]{16}$" => {
                text.len() == 19
                    && text.starts_with("rq-")
                    && text[3..].bytes().all(|b| b.is_ascii_hexdigit())
            }
            "^1\\.[0-9]+$" => {
                text.starts_with("1.") && text[2..].bytes().all(|b| b.is_ascii_digit())
            }
            _ => true,
        };
        if !ok {
            problems.push(format!("{at}: {text:?} does not match {pattern}"));
        }
    }
    if let Some(object) = value.as_object() {
        for key in schema["required"].as_array().into_iter().flatten() {
            if !object.contains_key(key.as_str().unwrap()) {
                problems.push(format!("{at}: {key} is required"));
            }
        }
        for (key, item) in object {
            let path = format!("{at}.{key}");
            if let Some(property) = schema["properties"].get(key) {
                validate(property, root, item, &path, problems);
            } else if let Some(Value::Bool(false)) = schema.get("additionalProperties")
                && schema.get("properties").is_some()
            {
                problems.push(format!("{path}: not allowed"));
            }
        }
    }
    if let Some(items) = value.as_array() {
        if let Some(minimum) = schema["minItems"].as_u64()
            && (items.len() as u64) < minimum
        {
            problems.push(format!("{at}: fewer than {minimum} items"));
        }
        if let Some(item_schema) = schema.get("items") {
            for (index, item) in items.iter().enumerate() {
                validate(item_schema, root, item, &format!("{at}[{index}]"), problems);
            }
        }
    }
}

fn check(root: &Value, definition: Option<&str>, value: &Value) {
    let schema = match definition {
        Some(name) => &root["$defs"][name],
        None => root,
    };
    let mut problems = Vec::new();
    validate(schema, root, value, "$", &mut problems);
    assert!(problems.is_empty(), "{definition:?}: {problems:#?}");
}

#[test]
fn documents_follow_the_schema() {
    let root: Value = serde_json::from_str(binding::SCHEMA).unwrap();
    let document = document();
    check(&root, None, &serde_json::to_value(&document).unwrap());
    for observation in observations() {
        check(
            &root,
            Some("observation"),
            &serde_json::to_value(&observation).unwrap(),
        );
    }
    let drawn = drawing("plant-rev-a.svg", &document);
    let evaluation = run(&document, &drawn, &observations(), NOW);
    check(
        &root,
        Some("evaluation"),
        &serde_json::to_value(&evaluation).unwrap(),
    );
    let new = drawing("plant-rev-b.svg", &document);
    let report = binding::reanchor_bindings(
        &document,
        (&drawn.manifest, &drawn.indexes()),
        (&new.manifest, &new.indexes()),
    )
    .unwrap();
    check(
        &root,
        None,
        &serde_json::to_value(&report.document).unwrap(),
    );
    let mut executor =
        FakeExecutor::new("plant-a", NOW, vec!["gauge-photo".into()], BTreeMap::new()).unwrap();
    let (result, _) = executor.execute(&evaluation.requests[0]);
    check(
        &root,
        Some("result"),
        &serde_json::to_value(&result).unwrap(),
    );
    let ledger = binding::reconcile(None, &evaluation.requests, &[result], &document).unwrap();
    check(
        &root,
        Some("ledger"),
        &serde_json::to_value(&ledger).unwrap(),
    );
    // Every state name the schema lists is one the evaluator writes.
    let names: Vec<&str> = root["$defs"]["point_state"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();
    assert_eq!(names, PointState::NAMES);
}
