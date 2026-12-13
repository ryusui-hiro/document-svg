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

// ---------------------------------------------------------------------------
// Readings from an inspection video (#439): the question, fake model answers
// in tests/fixtures/binding/video-answers.json, and the next round. No model,
// network or video: the recording is named by the hash of a few bytes.

use document_svg::binding::video::{self, DropReason};
use document_svg::binding::{
    ClockStatus, QuestionOptions, Recording, VideoImportOptions, VideoReadings,
};

/// A stand-in for a recording; only its hash is used.
const RECORDING_BYTES: &[u8] = b"synthetic stand-in for an inspection recording, not a video\n";

fn recording_sha256() -> String {
    use sha2::Digest;
    sha2::Sha256::digest(RECORDING_BYTES)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn video_answers() -> VideoReadings {
    binding::parse_readings(&std::fs::read_to_string(fixture("video-answers.json")).unwrap())
        .unwrap()
}

fn video_options() -> VideoImportOptions {
    let mut options = VideoImportOptions {
        recording: Recording {
            sha256: recording_sha256(),
            uri: Some("recordings/round-12.mp4".into()),
            media_type: Some("video/mp4".into()),
            duration_seconds: Some(180.0),
        },
        started_at: Some("2026-12-01T09:55:00Z".into()),
        clock: ClockStatus::Synced,
        received_at: "2026-12-01T09:58:00Z".into(),
        ..VideoImportOptions::default()
    };
    options.source.model = Some("fake-video-reader".into());
    options.source.run_id = Some("run-1".into());
    options
}

#[test]
fn video_readings_become_estimates_with_the_recording_time() {
    let document = document();
    let imported = binding::import_readings(&document, &video_answers(), &video_options()).unwrap();
    // The same answer gives the same observations, byte for byte.
    let again = binding::import_readings(&document, &video_answers(), &video_options()).unwrap();
    assert_eq!(
        binding::write_jsonl(&imported.observations),
        binding::write_jsonl(&again.observations)
    );
    let report = &imported.report;
    assert_eq!(report.summary.readings, 6);
    assert_eq!(report.summary.observations, 4);
    assert_eq!(report.summary.values, 3);
    // The non-existent tag and the value only heard are not observations.
    let dropped: Vec<(&str, DropReason)> = report
        .dropped
        .iter()
        .map(|item| (item.point_id.as_str(), item.reason))
        .collect();
    assert_eq!(
        dropped,
        [
            ("PG-101", DropReason::HeardOnly),
            ("PI-999", DropReason::UnknownPoint)
        ]
    );
    assert!(report.not_answered.is_empty());
    assert_eq!(report.audio_cues.len(), 3);
    for observation in &imported.observations {
        assert_eq!(observation.provenance, Provenance::Inferred);
        assert_eq!(observation.site.as_deref(), Some("plant-a"));
        let evidence = &observation.evidence[0];
        assert_eq!(evidence.kind, "video");
        assert_eq!(evidence.uri, "recordings/round-12.mp4");
        assert_eq!(
            evidence.sha256.as_deref(),
            Some(recording_sha256().as_str())
        );
        assert!(evidence.time_range().is_some());
        let source = observation.source.as_ref().unwrap();
        assert_eq!(source.adapter, "inspection-video");
        assert_eq!(source.model.as_deref(), Some("fake-video-reader"));
        assert_eq!(source.run_id.as_deref(), Some("run-1"));
    }
    let by_point = |point: &str| {
        imported
            .observations
            .iter()
            .find(|observation| observation.point_id == point)
            .unwrap()
    };
    // observed_at is the recording's start plus the seconds read.
    assert_eq!(
        by_point("PG-101").observed_at.as_deref(),
        Some("2026-12-01T09:55:12Z")
    );
    assert_eq!(
        by_point("LG-201").observed_at.as_deref(),
        Some("2026-12-01T09:56:15.500Z")
    );
    // A value given with glare is dropped; the tag found the state point.
    let valve = by_point("XV-401.position");
    assert_eq!(valve.status, ReadStatus::Glare);
    assert_eq!(valve.value, None);
    assert!(valve.notes.iter().any(|note| note.contains("dropped")));
    // Sounds are notes on the point's observation, never values.
    assert_eq!(by_point("PG-101").value, Some(json!(4.1)));
    assert!(
        by_point("PG-101")
            .notes
            .iter()
            .any(|note| note.contains("heard, not seen: 4 bar"))
    );
    assert!(
        by_point("TI-301")
            .notes
            .iter()
            .any(|note| note.contains("high-temperature alarm"))
    );

    // Evaluated as any observations: a value, out of range, wrong unit, glare.
    let drawn = drawing("plant-rev-a.svg", &document);
    let evaluated = binding::evaluate_drawing(
        &document,
        &drawn,
        &imported.observations,
        &EvaluateOptions {
            now: Some(NOW.into()),
            capabilities: None,
        },
    )
    .unwrap();
    let evaluation = &evaluated.evaluation;
    let pg = state(evaluation, "PG-101");
    assert_eq!(pg.state, PointState::Ok);
    assert_eq!(pg.value, Some(json!(410)));
    assert_eq!(state(evaluation, "TI-301").state, PointState::OutOfRange);
    assert_eq!(state(evaluation, "LG-201").state, PointState::UnitMismatch);
    let xv = state(evaluation, "XV-401.position");
    assert_eq!(xv.state, PointState::Unreadable);
    assert_eq!(xv.value, None);
    assert!(xv.display.contains("glare"), "{}", xv.display);
    assert_eq!(
        pg.observation.as_ref().unwrap().time_basis,
        TimeBasis::Observed
    );
    assert!(!pg.observation.as_ref().unwrap().notes.is_empty());
    assert_eq!(evaluation.requests.len(), 3);

    // The overlay says the value is an estimate and when in the video.
    let svg = &evaluated.overlays[0].1;
    assert!(svg.contains("ok · estimated · video 0:12–0:14.5"), "{svg}");
    assert!(svg.contains("out of range · estimated · video 0:41–0:43"));
    assert!(svg.contains("unreadable · inferred · video 1:42–1:44"));
    assert!(svg.contains("data-estimate=\"true\""));
    assert!(svg.contains("data-video-start-seconds=\"12\" data-video-end-seconds=\"14.5\""));
    assert!(svg.contains(&format!("data-video-sha256=\"{}\"", recording_sha256())));
    // The sidecar cites the stretch of the recording as media_time_range.
    let sidecar = serde_json::to_value(&evaluated.annotations).unwrap();
    let pg_annotation = sidecar["annotations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|annotation| annotation["body"]["label"] == "ok")
        .unwrap();
    let evidence = &pg_annotation["origin"]["evidence"][0];
    assert_eq!(evidence["kind"], "media_time_range");
    assert_eq!(evidence["mediaSha256"], json!(recording_sha256()));
    assert_eq!(evidence["startSeconds"], json!(12.0));
    assert_eq!(evidence["endSeconds"], json!(14.5));
    let validation = document_svg::sdk::validate(&sidecar, Some(&drawn.manifest), &drawn.indexes());
    assert!(validation.valid, "{:?}", validation.issues);

    // The next round: the requests as instruments and stretches to film.
    let list = binding::video_requests(&document, evaluation);
    assert_eq!(list.format, video::FILMING_FORMAT);
    assert!(list.meaning.contains("never command equipment"));
    let points: Vec<&str> = list
        .items
        .iter()
        .map(|item| item.point_id.as_str())
        .collect();
    assert_eq!(points, ["LG-201", "TI-301", "XV-401.position"]);
    let valve = &list.items[2];
    assert_eq!(valve.tag.as_deref(), Some("XV-401"));
    assert_eq!(valve.reason, RequestReason::Unreadable);
    let seen = valve.last_seen.as_ref().unwrap();
    assert_eq!((seen.start_seconds, seen.end_seconds), (102.0, 104.0));
    assert_eq!(
        seen.recording_sha256.as_deref(),
        Some(recording_sha256().as_str())
    );
}

/// Every key anywhere in a JSON value.
fn keys(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                out.push(key.clone());
                keys(item, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| keys(item, out)),
        _ => {}
    }
}

#[test]
fn the_question_to_the_model_never_carries_the_normal_range() {
    let mut document = document();
    // Unmistakable bounds, so any trace of them would show.
    document.bindings[0].expected = Some(binding::ExpectedRange {
        min: Some(123_456.25),
        max: Some(654_321.75),
    });
    document.bindings[3].expected_states = vec!["half-open-normal".into()];
    document.bindings[3].states.push("half-open-normal".into());
    let recording = Recording {
        sha256: recording_sha256(),
        duration_seconds: Some(180.0),
        ..Recording::default()
    };
    let question =
        binding::video_question(&document, &recording, &QuestionOptions::default()).unwrap();
    assert_eq!(question.points.len(), 4);
    let mut without_schema = serde_json::to_value(&question).unwrap();
    without_schema
        .as_object_mut()
        .unwrap()
        .remove("answer_schema");
    let text = serde_json::to_string(&without_schema).unwrap();
    assert!(
        !text.contains("123456") && !text.contains("654321"),
        "{text}"
    );
    let mut names = Vec::new();
    keys(&without_schema, &mut names);
    for forbidden in [
        "expected",
        "expected_states",
        "min",
        "max",
        "stale_after_seconds",
    ] {
        assert!(!names.iter().any(|name| name == forbidden), "{forbidden}");
    }
    // The points hold tags, units and possible states only: no number.
    for point in serde_json::to_value(&question.points)
        .unwrap()
        .as_array()
        .unwrap()
    {
        for (key, value) in point.as_object().unwrap() {
            assert!(
                value.is_string()
                    || value
                        .as_array()
                        .is_some_and(|items| items.iter().all(Value::is_string)),
                "{key}: {value}"
            );
        }
    }
    assert!(!question.instructions.chars().any(|c| c.is_ascii_digit()));
    let pg = &question.points[0];
    assert_eq!(
        (pg.tag.as_deref(), pg.unit.as_deref()),
        (Some("PG-101"), Some("kPa"))
    );
    // A state point lists every state it may take, not which are normal.
    let valve = &question.points[3];
    assert_eq!(valve.tag.as_deref(), Some("XV-401"));
    assert_eq!(
        valve.states,
        ["open", "closed", "travel", "half-open-normal"]
    );
    assert_eq!(
        question.answer_schema,
        serde_json::from_str::<Value>(video::READINGS_SCHEMA).unwrap()
    );

    // The next round asks only about the points of ready requests.
    let drawn = drawing("plant-rev-a.svg", &document);
    let evaluation = run(&document, &drawn, &observations(), NOW);
    let ready: BTreeMap<String, ()> = evaluation
        .requests
        .iter()
        .filter(|request| request.dispatch == Dispatch::Ready)
        .map(|request| (request.point_id.clone(), ()))
        .collect();
    let next = binding::video_question(
        &document,
        &recording,
        &QuestionOptions {
            points: Vec::new(),
            requests: Some(evaluation.requests.clone()),
        },
    )
    .unwrap();
    let asked: Vec<String> = next
        .points
        .iter()
        .map(|point| point.point_id.clone())
        .collect();
    let mut expected: Vec<String> = ready.into_keys().collect();
    expected.sort();
    let mut sorted = asked.clone();
    sorted.sort();
    assert_eq!(sorted, expected);
    assert!(
        binding::video_question(
            &document,
            &recording,
            &QuestionOptions {
                points: vec!["PI-999".into()],
                requests: None,
            },
        )
        .is_err()
    );
}

#[test]
fn video_evidence_follows_the_schema_and_old_observations_still_read() {
    let root: Value = serde_json::from_str(binding::SCHEMA).unwrap();
    let document = document();
    let imported = binding::import_readings(&document, &video_answers(), &video_options()).unwrap();
    let jsonl = binding::write_jsonl(&imported.observations);
    for line in jsonl.lines() {
        let value: Value = serde_json::from_str(line).unwrap();
        check(&root, Some("observation"), &value);
        // The recording is named, never embedded.
        assert!(!line.contains("data:"), "{line}");
        assert!(line.len() < 1_000, "{line}");
    }
    assert!(!jsonl.contains(std::str::from_utf8(RECORDING_BYTES).unwrap().trim()));
    let schema_evidence = &root["$defs"]["evidence"]["properties"];
    assert_eq!(schema_evidence["start_seconds"]["minimum"], json!(0));
    assert_eq!(schema_evidence["end_seconds"]["type"], json!("number"));
    let drawn = drawing("plant-rev-a.svg", &document);
    let evaluation = run(&document, &drawn, &imported.observations, NOW);
    check(
        &root,
        Some("evaluation"),
        &serde_json::to_value(&evaluation).unwrap(),
    );
    // The answer fixture follows the readings schema, and the schema is
    // strict-mode shaped: every property required, no extra ones.
    let readings: Value = serde_json::from_str(video::READINGS_SCHEMA).unwrap();
    let answer: Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("video-answers.json")).unwrap())
            .unwrap();
    let mut problems = Vec::new();
    validate(&readings, &readings, &answer, "$", &mut problems);
    assert!(problems.is_empty(), "{problems:#?}");
    fn strict(schema: &Value, at: &str) {
        if let Some(properties) = schema["properties"].as_object() {
            assert_eq!(schema["additionalProperties"], json!(false), "{at}");
            let required: Vec<&str> = schema["required"]
                .as_array()
                .unwrap()
                .iter()
                .map(|key| key.as_str().unwrap())
                .collect();
            for (key, property) in properties {
                assert!(required.contains(&key.as_str()), "{at}.{key}");
                strict(property, &format!("{at}.{key}"));
            }
        }
        if let Some(items) = schema.get("items") {
            strict(items, &format!("{at}[]"));
        }
    }
    strict(&readings, "$");

    // Observation files written before video evidence read unchanged, and
    // write back without the new fields.
    let text = std::fs::read_to_string(fixture("observations.jsonl")).unwrap();
    let old = observations();
    assert_eq!(
        old.len(),
        text.lines().filter(|line| !line.trim().is_empty()).count()
    );
    for observation in &old {
        assert!(observation.notes.is_empty());
        assert!(
            observation
                .evidence
                .iter()
                .all(|evidence| evidence.time_range().is_none())
        );
        let written = serde_json::to_string(observation).unwrap();
        for new_field in ["notes", "start_seconds", "end_seconds"] {
            assert!(!written.contains(new_field), "{written}");
        }
    }
}

#[test]
fn the_recorder_clock_and_the_recording_bound_what_is_imported() {
    let document = document();
    let drawn = drawing("plant-rev-a.svg", &document);
    // An unsynced recorder: observed_at is kept but not used for ordering.
    let mut options = video_options();
    options.clock = ClockStatus::Unsynced;
    let imported = binding::import_readings(&document, &video_answers(), &options).unwrap();
    assert!(
        imported
            .observations
            .iter()
            .all(|observation| observation.clock == ClockStatus::Unsynced
                && observation.observed_at.is_some())
    );
    let evaluation = run(&document, &drawn, &imported.observations, NOW);
    assert_eq!(
        state(&evaluation, "PG-101")
            .observation
            .as_ref()
            .unwrap()
            .time_basis,
        TimeBasis::Received
    );
    // No start time: no observed_at, ordered by arrival.
    let mut options = video_options();
    options.started_at = None;
    let imported = binding::import_readings(&document, &video_answers(), &options).unwrap();
    assert!(
        imported
            .observations
            .iter()
            .all(|observation| observation.observed_at.is_none())
    );
    assert!(
        imported
            .report
            .notes
            .iter()
            .any(|note| note.contains("received_at"))
    );
    // A shorter recording: readings past its end are refused.
    let mut options = video_options();
    options.recording.duration_seconds = Some(60.0);
    let imported = binding::import_readings(&document, &video_answers(), &options).unwrap();
    let outside: Vec<&str> = imported
        .report
        .dropped
        .iter()
        .filter(|item| item.reason == DropReason::OutsideRecording)
        .map(|item| item.point_id.as_str())
        .collect();
    assert_eq!(outside, ["LG-201", "XV-401"]);
    assert_eq!(imported.report.not_answered, ["LG-201", "XV-401.position"]);
    // Another recording, a bad hash or a bad time is refused outright.
    let mut answer = video_answers();
    answer.recording_sha256 = Some("0".repeat(64));
    assert!(binding::import_readings(&document, &answer, &video_options()).is_err());
    let mut options = video_options();
    options.recording.sha256 = "not-a-hash".into();
    assert!(binding::import_readings(&document, &video_answers(), &options).is_err());
    let mut options = video_options();
    options.received_at = "yesterday".into();
    assert!(binding::import_readings(&document, &video_answers(), &options).is_err());
    // No value with ok, an unknown status or a missing time is never a value.
    let answer = binding::parse_readings(concat!(
        "{\"point_id\":\"PG-101\",\"status\":\"ok\",\"evidence\":{\"start_seconds\":1,\"end_seconds\":2}}\n",
        "{\"point_id\":\"LG-201\",\"value\":40,\"unit\":\"%\",\"status\":\"blurry\",\"evidence\":{\"start_seconds\":3,\"end_seconds\":4}}\n",
        "{\"point_id\":\"TI-301\",\"value\":60,\"unit\":\"degC\"}\n",
        "{\"point_id\":\"\",\"value\":1,\"evidence\":{\"start_seconds\":5,\"end_seconds\":6}}\n",
    ))
    .unwrap();
    let mut options = video_options();
    options.asked = Some(vec!["PG-101".into(), "LG-201".into(), "TI-301".into()]);
    let imported = binding::import_readings(&document, &answer, &options).unwrap();
    assert_eq!(imported.observations.len(), 2);
    assert!(
        imported
            .observations
            .iter()
            .all(|observation| observation.status == ReadStatus::Unreadable
                && observation.value.is_none())
    );
    assert!(imported.observations[1].notes[0].contains("\"blurry\""));
    let reasons: Vec<DropReason> = imported
        .report
        .dropped
        .iter()
        .map(|item| item.reason)
        .collect();
    assert_eq!(reasons, [DropReason::InvalidTimeRange, DropReason::NoPoint]);
    assert_eq!(imported.report.not_answered, ["TI-301"]);
    assert!(binding::parse_readings("{\"schema\": \"something-else\"}").is_err());
}

#[test]
fn the_command_line_asks_imports_and_lists_the_next_round() {
    let folder = tempfile::tempdir().unwrap();
    let docsvg = env!("CARGO_BIN_EXE_docsvg");
    let recording = folder.path().join("round-12.mp4");
    std::fs::write(&recording, RECORDING_BYTES).unwrap();
    let question = folder.path().join("question.json");
    let asked = Command::new(docsvg)
        .args(["binding", "video-question"])
        .arg(fixture("binding.json"))
        .arg("--recording")
        .arg(&recording)
        .args(["--duration-seconds", "180", "--output"])
        .arg(&question)
        .output()
        .unwrap();
    assert!(
        asked.status.success(),
        "{}",
        String::from_utf8_lossy(&asked.stderr)
    );
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(&question).unwrap()).unwrap();
    assert_eq!(written["format"], video::QUESTION_FORMAT);
    assert_eq!(written["recording"]["sha256"], json!(recording_sha256()));
    assert!(!written.to_string().contains("\"expected\""));

    let observations = folder.path().join("obs.jsonl");
    let report = folder.path().join("import.json");
    let imported = Command::new(docsvg)
        .args(["binding", "import-video"])
        .arg(fixture("binding.json"))
        .arg("--answers")
        .arg(fixture("video-answers.json"))
        .arg("--recording")
        .arg(&recording)
        .arg("--question")
        .arg(&question)
        .args([
            "--started-at",
            "2026-12-01T09:55:00Z",
            "--clock",
            "synced",
            "--received-at",
            "2026-12-01T09:58:00Z",
            "--model",
            "fake-video-reader",
            "--run-id",
            "run-1",
            "--output",
        ])
        .arg(&observations)
        .arg("--report")
        .arg(&report)
        .output()
        .unwrap();
    assert!(
        imported.status.success(),
        "{}",
        String::from_utf8_lossy(&imported.stderr)
    );
    let stdout = String::from_utf8_lossy(&imported.stdout);
    assert!(
        stdout.contains("4 observation(s) (3 value(s), all inferred"),
        "{stdout}"
    );
    let written: Vec<Observation> = binding::read_records(
        "observations",
        &std::fs::read_to_string(&observations).unwrap(),
    )
    .unwrap();
    assert_eq!(written.len(), 4);
    assert_eq!(written[0].evidence[0].uri, "round-12.mp4");
    let report: Value = serde_json::from_str(&std::fs::read_to_string(&report).unwrap()).unwrap();
    assert_eq!(report["format"], video::REPORT_FORMAT);
    assert_eq!(report["summary"]["dropped"], 2);

    let state = folder.path().join("state");
    let evaluated = Command::new(docsvg)
        .args(["binding", "evaluate"])
        .arg(fixture("binding.json"))
        .arg("--drawing")
        .arg(fixture("plant-rev-a.svg"))
        .arg("--observations")
        .arg(&observations)
        .args([
            "--now",
            NOW,
            "--capability",
            "gauge-photo",
            "--capability",
            "digital-read",
            "--output",
        ])
        .arg(&state)
        .output()
        .unwrap();
    assert!(evaluated.status.success());
    let stdout = String::from_utf8_lossy(&evaluated.stdout);
    assert!(
        stdout.contains("1 ok, 1 out_of_range, 1 unit_mismatch, 1 unreadable"),
        "{stdout}"
    );
    let overlay = std::fs::read_to_string(state.join("overlay-page-0001.svg")).unwrap();
    assert!(overlay.contains("estimated · video 0:12–0:14.5"));

    let listed = Command::new(docsvg)
        .args(["binding", "video-requests"])
        .arg(fixture("binding.json"))
        .arg("--state")
        .arg(state.join("state.json"))
        .output()
        .unwrap();
    assert!(listed.status.success());
    let list: Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(list["items"].as_array().unwrap().len(), 3);
    assert_eq!(list["items"][0]["last_seen"]["start_seconds"], json!(75.5));

    // The next round's question asks only about the requested points.
    let next = Command::new(docsvg)
        .args(["binding", "video-question"])
        .arg(fixture("binding.json"))
        .args(["--recording-sha256", &recording_sha256(), "--requests"])
        .arg(state.join("requests.json"))
        .output()
        .unwrap();
    assert!(
        next.status.success(),
        "{}",
        String::from_utf8_lossy(&next.stderr)
    );
    let next: Value = serde_json::from_slice(&next.stdout).unwrap();
    let points: Vec<&str> = next["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|point| point["point_id"].as_str().unwrap())
        .collect();
    assert_eq!(points, ["LG-201", "TI-301", "XV-401.position"]);

    let schema = Command::new(docsvg)
        .args(["binding", "schema", "--readings"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(schema.stdout).unwrap(),
        video::READINGS_SCHEMA
    );
}
