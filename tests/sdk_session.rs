//! Annotation sessions against their conformance fixtures
//! (tests/fixtures/sdk-session, written by
//! scripts/generate-session-fixtures.py) and JSON Schemas
//! (schemas/1.0/session, command and event).
//!
//! The example sessions in tests/fixtures/sdk-session/sessions and the
//! re-created sessions in expected/ are rewritten with
//! `DOCSVG_UPDATE_SESSION_FIXTURES=1 cargo test --test sdk_session`. The Node.js
//! and WebAssembly tests read the same files.

use std::path::{Path, PathBuf};
use std::process::Command;

use document_svg::ConvertOptions;
use document_svg::capabilities::Runtime;
use document_svg::sdk::session::{
    self, DocumentSession, OpenOptions, OutcomeStatus, Permissions, SessionDocument,
};
use document_svg::sdk::{self, AccessLevel, IndexOptions, ResolutionStatus};
use serde_json::{Value, json};

#[path = "support/json_schema.rs"]
mod json_schema;
use json_schema::Schemas;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sdk-session")
}

fn read(name: &str) -> Value {
    let path = fixtures().join(name);
    serde_json::from_slice(&std::fs::read(&path).unwrap_or_else(|_| {
        panic!(
            "{} is missing; set DOCSVG_UPDATE_SESSION_FIXTURES=1",
            path.display()
        )
    }))
    .unwrap()
}

fn cases() -> Value {
    read("cases.json")
}

fn document(name: &str) -> SessionDocument {
    sdk::json::session_document(&read(name)).unwrap()
}

fn schemas() -> Schemas {
    Schemas {
        root: Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/1.0"),
    }
}

/// The open options of a case, with the sidecar file read in.
fn open_options(case: &Value) -> Value {
    let mut options = case.clone();
    if let Some(file) = options["annotations"].as_str() {
        options["annotations"] = read(file);
    }
    options
}

fn open(case: &Value, document_file: &str) -> Value {
    sdk::json::open_session(
        &read(document_file),
        &open_options(&case["open"]),
        Runtime::Native,
    )
    .unwrap()
}

/// `applied`, `duplicate` or the rejection code.
fn code(outcome: &Value) -> String {
    match outcome["status"].as_str().unwrap() {
        "rejected" => outcome["rejection"]["code"].as_str().unwrap().to_string(),
        other => other.to_string(),
    }
}

/// Checks the outcome of every request against `expected`, where a request
/// sent several times lists one outcome per send.
fn check_outcomes(name: &str, outcomes: &[Value], expected: &Value) {
    let mut seen: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for outcome in outcomes {
        seen.entry(outcome["requestId"].as_str().unwrap().to_string())
            .or_default()
            .push(code(outcome));
    }
    for (request, want) in expected.as_object().unwrap() {
        let want: Vec<String> = match want {
            Value::Array(list) => list
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect(),
            other => vec![other.as_str().unwrap().to_string()],
        };
        assert_eq!(
            seen.get(request),
            Some(&want),
            "{name} {request}: {:?}",
            outcomes
                .iter()
                .filter(|outcome| outcome["requestId"] == request.as_str())
                .collect::<Vec<_>>()
        );
    }
    assert_eq!(seen.len(), expected.as_object().unwrap().len(), "{name}");
}

fn golden(name: &str, actual: &Value) {
    let path = fixtures().join(name);
    if std::env::var_os("DOCSVG_UPDATE_SESSION_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_string_pretty(actual).unwrap() + "\n").unwrap();
        return;
    }
    assert_eq!(
        &read(name),
        actual,
        "{name} changed; if that is intended, run DOCSVG_UPDATE_SESSION_FIXTURES=1 cargo test --test sdk_session and review the diff"
    );
}

fn schema_errors(file: &str, value: &Value) -> Vec<String> {
    schemas().check(file, value)
}

fn assert_schema(file: &str, value: &Value, what: &str) {
    assert_eq!(schema_errors(file, value), Vec::<String>::new(), "{what}");
}

fn replay(session: &Value, commands: &Value, document_file: &str) -> (Value, Vec<Value>) {
    let result = sdk::json::replay_session(session, commands, Some(&read(document_file))).unwrap();
    (
        result["session"].clone(),
        result["outcomes"].as_array().unwrap().clone(),
    )
}

fn outcome<'a>(outcomes: &'a [Value], request: &str) -> &'a Value {
    outcomes
        .iter()
        .find(|outcome| outcome["requestId"] == request)
        .unwrap_or_else(|| panic!("no outcome for {request}"))
}

fn event<'a>(outcome: &'a Value, kind: &str) -> &'a Value {
    outcome["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["type"] == kind)
        .unwrap_or_else(|| panic!("no {kind} event in {outcome}"))
}

#[test]
fn display_revisions_tell_layouts_apart_where_versions_do_not() {
    let cases = cases();
    let (a, b) = (
        document("documents/layout-a.json"),
        document("documents/layout-b.json"),
    );
    // The fixture generator computes the same revisions independently.
    assert_eq!(cases["displayRevisions"]["layout-a"], a.display_revision);
    assert_eq!(cases["displayRevisions"]["layout-b"], b.display_revision);
    // Same source, page size, converter, options and rendition id ...
    assert_eq!(a.manifest.source_sha256, b.manifest.source_sha256);
    assert_eq!(a.manifest.rendition_id, b.manifest.rendition_id);
    assert_eq!(a.manifest.converter, b.manifest.converter);
    assert_eq!(a.manifest.pages[0].width, b.manifest.pages[0].width);
    // ... one table row moved: another display.
    assert_ne!(a.display_revision, b.display_revision);
    // The converter version is traced but is not part of the layout.
    let mut relabelled = read("documents/layout-a.json");
    relabelled["manifest"]["converter"]["version"] = json!("9.9.9");
    relabelled["manifest"]["renditionId"] = json!("another-rendition");
    assert_eq!(
        sdk::json::session_document(&relabelled)
            .unwrap()
            .display_revision,
        a.display_revision
    );
}

#[test]
fn every_scenario_reports_the_expected_outcomes() {
    let cases = cases();
    for (name, case) in cases["scenarios"].as_object().unwrap() {
        let document_file = case["document"].as_str().unwrap();
        let opened = open(case, document_file);
        assert_schema("session.schema.json", &opened, name);
        let commands = read(case["commands"].as_str().unwrap());
        for command in commands.as_array().unwrap() {
            assert_schema("command.schema.json", command, &format!("{name} {command}"));
        }
        let (session, outcomes) = replay(&opened, &commands, document_file);
        check_outcomes(name, &outcomes, &case["expected"]);
        for outcome in &outcomes {
            for event in outcome["events"].as_array().unwrap() {
                assert_schema("event.schema.json", event, &format!("{name} {event}"));
            }
        }
        assert_schema("session.schema.json", &session, name);
        let report =
            sdk::json::validate_session(&session, None, Some(&read(document_file))).unwrap();
        assert_eq!(report["valid"], true, "{name}: {report}");
        golden(case["session"].as_str().unwrap(), &session);
    }
}

#[test]
fn the_reducer_is_deterministic_and_leaves_its_input_alone() {
    let cases = cases();
    let case = &cases["scenarios"]["review"];
    let opened = open(case, "documents/layout-a.json");
    let commands = read("commands/review.json");
    let first = replay(&opened, &commands, "documents/layout-a.json");
    let second = replay(&opened, &commands, "documents/layout-a.json");
    assert_eq!(first, second);
    let typed: DocumentSession = serde_json::from_value(opened.clone()).unwrap();
    let command: session::Command =
        serde_json::from_value(commands.as_array().unwrap()[0].clone()).unwrap();
    let (next, outcome) = session::reduce(&typed, &command, None);
    assert_eq!(serde_json::to_value(&typed).unwrap(), opened);
    assert_eq!(outcome.status, OutcomeStatus::Applied);
    assert_ne!(next, typed);
    // A command written with its keys in another order is the same request.
    let mut reordered = serde_json::Map::new();
    let original = commands.as_array().unwrap()[5].as_object().unwrap();
    for key in original.keys().rev() {
        reordered.insert(key.clone(), original[key].clone());
    }
    let parsed: session::Command = serde_json::from_value(Value::Object(reordered)).unwrap();
    let again: session::Command = serde_json::from_value(Value::Object(original.clone())).unwrap();
    assert_eq!(
        session::command_digest(&parsed),
        session::command_digest(&again)
    );
}

#[test]
fn zoom_device_pixel_ratio_and_turn_select_the_same_target() {
    let cases = cases();
    let case = &cases["scenarios"]["review"];
    let (_, outcomes) = replay(
        &open(case, "documents/layout-a.json"),
        &read("commands/review.json"),
        "documents/layout-a.json",
    );
    let invariant = &cases["zoomInvariant"];
    for request in invariant["requests"].as_array().unwrap() {
        let changed = event(
            outcome(&outcomes, request.as_str().unwrap()),
            "selectionChanged",
        );
        let selection = &changed["selection"];
        assert_eq!(
            selection["selectors"],
            json!([invariant["selector"]]),
            "{request}"
        );
        assert_eq!(selection["check"]["status"], "resolved");
        assert_eq!(
            selection["check"]["elementIds"], invariant["elementIds"],
            "{request}"
        );
    }
}

#[test]
fn a_new_layout_does_not_inherit_decisions_and_the_old_one_keeps_them() {
    let cases = cases();
    let change = &cases["layoutChange"];
    let reviewed = read("sessions/review.json");
    // The review session finished on A with its three decisions stored.
    let typed: DocumentSession = serde_json::from_value(reviewed.clone()).unwrap();
    assert_eq!(typed.decisions.len(), 3);
    assert!(typed.decisions.iter().all(|decision| decision.persisted));
    assert_eq!(typed.current_decisions().len(), 3);

    // Re-created on B.
    let step = &change["reopenOnB"];
    let result = sdk::json::reopen_session(
        &reviewed,
        &read(step["document"].as_str().unwrap()),
        &step["options"],
        Runtime::Native,
    )
    .unwrap();
    let on_b = &result["session"];
    for (key, value) in step["report"].as_object().unwrap() {
        assert_eq!(&result["report"][key], value, "{key}: {}", result["report"]);
    }
    assert_schema("session.schema.json", on_b, "on B");
    golden(step["expected"].as_str().unwrap(), on_b);
    let typed_b: DocumentSession = serde_json::from_value(on_b.clone()).unwrap();
    // Every decision made on A is kept, none is in force on B.
    assert_eq!(typed_b.decisions, typed.decisions);
    assert!(typed_b.current_decisions().is_empty());
    let rect = typed_b.annotations.get("p-110-rect").unwrap();
    assert_eq!(
        rect.review.status,
        sdk::annotation::ReviewStatus::NeedsReview
    );
    let entry = typed_b
        .respecify
        .iter()
        .find(|entry| entry.annotation_id == "p-110-rect")
        .unwrap();
    assert_eq!(
        entry.evidence_text.as_deref(),
        Some("Inlet pressure 110 kPa")
    );
    // The rectangle still lies on the page, so it "resolves" on B, but over
    // nothing: the evidence is gone, which is why nothing is carried over.
    let check = entry.check.as_ref().unwrap();
    assert_eq!(check.status, ResolutionStatus::Resolved);
    assert!(check.element_ids.is_empty() && check.text.is_none());
    let cell = typed_b
        .respecify
        .iter()
        .find(|entry| entry.annotation_id == "p-110-cell")
        .unwrap();
    assert_eq!(
        cell.check.as_ref().unwrap().text.as_deref(),
        Some("110 kPa")
    );
    assert_ne!(
        cell.check.as_ref().unwrap().bbox,
        typed
            .decisions
            .iter()
            .find(|decision| decision.annotation_id == "p-110-cell")
            .unwrap()
            .evidence
            .as_ref()
            .unwrap()
            .bbox
    );

    // Requests made on A are refused on B; a person specifies again on B.
    let step = &change["commandsOnB"];
    let commands = json!(step["commands"]);
    for command in commands.as_array().unwrap() {
        assert_schema("command.schema.json", command, "on B");
    }
    let (after, outcomes) = replay(on_b, &commands, step["document"].as_str().unwrap());
    check_outcomes("on B", &outcomes, &step["expected"]);
    assert!(
        outcome(&outcomes, "rv-6")["rejection"]["message"]
            .as_str()
            .unwrap()
            .contains("replaced")
    );
    golden(step["final"].as_str().unwrap(), &after);
    let typed_after: DocumentSession = serde_json::from_value(after.clone()).unwrap();
    assert_eq!(typed_after.decisions.len(), 4);
    assert_eq!(
        typed_after
            .decisions
            .iter()
            .filter(|decision| decision.annotation_id == "p-110-rect")
            .count(),
        2,
        "the approval on A is kept beside the one on B"
    );
    assert!(
        typed_after
            .respecify
            .iter()
            .all(|entry| entry.annotation_id != "p-110-rect")
    );

    // Re-created on A again: exactly the annotations and decisions of A.
    let step = &change["reopenOnA"];
    let result = sdk::json::reopen_session(
        &read(step["from"].as_str().unwrap()),
        &read(step["document"].as_str().unwrap()),
        &step["options"],
        Runtime::Native,
    )
    .unwrap();
    for (key, value) in step["report"].as_object().unwrap() {
        assert_eq!(&result["report"][key], value, "{key}: {}", result["report"]);
    }
    golden(step["expected"].as_str().unwrap(), &result["session"]);
    let same = read(step["sameAnnotationsAs"].as_str().unwrap());
    assert_eq!(result["session"]["annotations"], same["annotations"]);
    assert_eq!(result["session"]["decisions"], same["decisions"]);
    assert_eq!(result["session"]["respecify"], json!([]));

    // A stored A session restored as it is keeps its decisions; with B's
    // document it is refused, and validation says why.
    let restored = sdk::json::validate_session(
        &reviewed,
        Some("session"),
        Some(&read("documents/layout-a.json")),
    )
    .unwrap();
    assert_eq!(restored["valid"], true, "{restored}");
    let wrong = sdk::json::validate_session(
        &reviewed,
        Some("session"),
        Some(&read("documents/layout-b.json")),
    )
    .unwrap();
    assert_eq!(wrong["valid"], false);
    let read_on_b = sdk::json::apply_session(
        &reviewed,
        &json!({"schemaVersion": "1.0", "requestId": "x-1", "sessionId": "session-a",
                "documentId": "pump-record", "type": "read"}),
        Some(&read("documents/layout-b.json")),
    )
    .unwrap();
    assert_eq!(code(&read_on_b["outcome"]), "display_mismatch");
    assert_eq!(read_on_b["session"], reviewed);
}

#[test]
fn unsaved_work_comes_back_when_a_session_ends_expires_or_its_source_changes() {
    let cases = cases();
    // Ended with two changes not stored.
    let case = &cases["scenarios"]["edit"];
    let (_, outcomes) = replay(
        &open(case, "documents/layout-a.json"),
        &read("commands/edit.json"),
        "documents/layout-a.json",
    );
    let ended = event(outcome(&outcomes, "ed-10"), "sessionEnded");
    let requests: Vec<&str> = ended["unsaved"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| change["requestId"].as_str().unwrap())
        .collect();
    assert_eq!(requests, ["ed-7", "ed-8"]);
    assert_eq!(ended["unsaved"]["baseRevision"], 2);
    // Changing what was approved asks for a new decision.
    let edited = outcome(&outcomes, "ed-7");
    assert_eq!(code(edited), "applied");

    // Expired by the time a command arrived, with the approval not stored.
    let case = &cases["scenarios"]["lifecycle"];
    let (expired_session, outcomes) = replay(
        &open(case, "documents/layout-a.json"),
        &read("commands/lifecycle.json"),
        "documents/layout-a.json",
    );
    let expired = event(outcome(&outcomes, "lc-6"), "sessionExpired");
    assert_eq!(expired["unsaved"]["decisions"][0]["requestId"], "lc-1");
    assert_eq!(expired_session["status"], "expired");

    // A new source revision: the session stops, and a session re-created on
    // the new revision does not apply the unsaved approval to it.
    let document_a = document("documents/layout-a.json");
    let mut session = DocumentSession::open(
        &document_a,
        OpenOptions {
            session_id: "s-1".into(),
            permissions: Permissions {
                level: AccessLevel::Review,
                pages: Vec::new(),
                outputs: Vec::new(),
            },
            created_at: None,
            expires_at: None,
            runtime: Runtime::Native,
            annotations: Some(serde_json::from_value(read("annotations/proposals.json")).unwrap()),
        },
    )
    .unwrap();
    let base = json!({"schemaVersion": "1.0", "sessionId": "s-1", "documentId": "pump-record"});
    let command = |extra: Value| {
        let mut value = base.clone();
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        value
    };
    let approved = session.apply_value(
        &command(
            json!({"requestId": "a-1", "type": "approve", "annotationId": "p-85",
            "expectedRevision": 1, "expectedDisplayRevision": document_a.display_revision}),
        ),
        Some(&document_a),
    );
    assert_eq!(approved.status, OutcomeStatus::Applied);
    let new_source = "f".repeat(64);
    let revised = session.apply_value(
        &command(json!({"requestId": "a-2", "type": "sourceRevised", "sourceSha256": new_source})),
        None,
    );
    assert_eq!(revised.status, OutcomeStatus::Applied);
    let stopped = session.apply_value(
        &command(
            json!({"requestId": "a-3", "type": "approve", "annotationId": "p-110-cell",
            "expectedRevision": 2, "expectedDisplayRevision": document_a.display_revision}),
        ),
        Some(&document_a),
    );
    assert_eq!(
        stopped.rejection.unwrap().code,
        session::RejectCode::SessionClosed
    );
    let mut revision = read("documents/layout-a.json");
    revision["manifest"]["sourceSha256"] = json!(new_source);
    let document_new = sdk::json::session_document(&revision).unwrap();
    let (next, report) = session
        .reopen(
            &document_new,
            OpenOptions {
                session_id: "s-2".into(),
                permissions: Permissions {
                    level: AccessLevel::Review,
                    pages: Vec::new(),
                    outputs: Vec::new(),
                },
                created_at: None,
                expires_at: None,
                runtime: Runtime::Native,
                annotations: None,
            },
        )
        .unwrap();
    assert!(!report.same_source && !report.same_display);
    assert_eq!(report.recovered, 1);
    assert_eq!(next.recovered[0].request_id, "a-1");
    // The working set is what was stored, the approval is kept as a record
    // made on the old revision and nothing is decided on the new one.
    assert_eq!(next.annotations.revision, 1);
    assert_eq!(
        next.annotations.get("p-85").unwrap().review.status,
        sdk::annotation::ReviewStatus::NeedsReview
    );
    assert_eq!(next.decisions.len(), 1);
    assert!(next.current_decisions().is_empty());
    assert_eq!(next.respecify.len(), 1);
    assert!(next.respecify[0].reason.contains("revision of the source"));
    assert_eq!(next.history[0].session_id, "s-1");
}

#[test]
fn a_turned_and_zoomed_pdf_page_goes_from_selection_to_saved_and_reloaded() {
    // The rotated, cropped PDF of the anchor fixtures, shown turned by 90
    // degrees at 150 % on a 2x screen.
    let indexed = sdk::index_path(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/sdk/documents/rotated-cropped.pdf"),
        &ConvertOptions::default(),
        IndexOptions {
            document_id: Some("fixture-rotated".into()),
            ..IndexOptions::default()
        },
    )
    .unwrap();
    let document = SessionDocument::new(indexed.manifest.clone(), indexed.indexes()).unwrap();
    let page = indexed.manifest.pages[0].clone();
    let drawn = indexed.pages[0]
        .elements
        .element("pdf-path-1-1")
        .unwrap()
        .bbox
        .unwrap();
    let options = |id: &str| OpenOptions {
        session_id: id.into(),
        permissions: Permissions {
            level: AccessLevel::Review,
            pages: Vec::new(),
            outputs: vec!["annotations".into()],
        },
        created_at: None,
        expires_at: None,
        runtime: Runtime::Native,
        annotations: None,
    };
    let mut opened = DocumentSession::open(&document, options("pdf-1")).unwrap();
    let viewport = sdk::Viewport {
        width: page.height * 1.5,
        height: page.width * 1.5,
        device_pixel_ratio: 2.0,
    };
    let to_display = sdk::geometry::invert(
        sdk::geometry::view_to_page(page.width, page.height, &viewport, 90).unwrap(),
    )
    .unwrap();
    let corner = |point: [f64; 2]| sdk::geometry::apply(to_display, point);
    let (a, b) = (
        corner([drawn.x - 2.0, drawn.y - 2.0]),
        corner([drawn.right() + 2.0, drawn.bottom() + 2.0]),
    );
    let display = document.display_revision.clone();
    let send = |session: &mut DocumentSession, value: Value| {
        let mut command = json!({"schemaVersion": "1.0", "sessionId": session.session_id,
                                 "documentId": "fixture-rotated"});
        command
            .as_object_mut()
            .unwrap()
            .extend(value.as_object().unwrap().clone());
        session.apply_value(&command, Some(&document))
    };
    let view = json!({"pageId": page.page_id, "viewport": viewport, "rotation": 90});
    assert_eq!(
        send(
            &mut opened,
            json!({"requestId": "1", "type": "view", "view": view})
        )
        .status,
        OutcomeStatus::Applied
    );
    let selected = send(
        &mut opened,
        json!({"requestId": "2", "type": "select", "pageId": page.page_id,
               "region": {"points": [a, b]}}),
    );
    let selection = opened.selection.clone().unwrap();
    assert_eq!(selected.status, OutcomeStatus::Applied);
    let check = selection.check.unwrap();
    assert_eq!(check.element_ids, ["pdf-path-1-1"]);
    assert!(check.bbox.unwrap().max_edge_distance(&drawn) <= 2.0 + 1e-6);
    // The selection becomes an annotation, is approved, stored and reloaded.
    let annotation = json!({
        "schemaVersion": "1.0", "id": "valve-box",
        "target": {"documentId": "fixture-rotated", "pageId": page.page_id,
                   "selectors": selection.selectors},
        "body": {"kind": "label", "label": "valve"},
        "origin": {"type": "manual", "author": "k.sato"},
        "review": {"status": "proposed"}, "revision": 1
    });
    for (request, value) in [
        (
            "3",
            json!({"type": "propose", "annotation": annotation, "expectedRevision": 0}),
        ),
        (
            "4",
            json!({"type": "approve", "annotationId": "valve-box", "expectedRevision": 1}),
        ),
        ("5", json!({"type": "save", "expectedRevision": 2})),
        ("6", json!({"type": "confirmSave", "revision": 2})),
        ("7", json!({"type": "end"})),
    ] {
        let mut value = value;
        value["requestId"] = json!(request);
        value["expectedDisplayRevision"] = json!(display);
        let outcome = send(&mut opened, value);
        assert_eq!(
            outcome.status,
            OutcomeStatus::Applied,
            "{request}: {outcome:?}"
        );
    }
    assert!(opened.unsaved().changes.is_empty() && opened.unsaved().decisions.is_empty());
    // Reloaded from JSON on the same document: in force, nothing to redo.
    let stored = serde_json::to_string(&opened).unwrap();
    let restored: DocumentSession = serde_json::from_str(&stored).unwrap();
    let again = sdk::index_path(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/sdk/documents/rotated-cropped.pdf"),
        &ConvertOptions::default(),
        IndexOptions {
            document_id: Some("fixture-rotated".into()),
            ..IndexOptions::default()
        },
    )
    .unwrap();
    let indexes = again.indexes();
    let reloaded = SessionDocument::new(again.manifest, indexes).unwrap();
    let (next, report) = restored.reopen(&reloaded, options("pdf-2")).unwrap();
    assert!(report.same_display && report.needs_respecify.is_empty());
    assert_eq!(next.current_decisions().len(), 1);
    let evidence = next.decisions[0].evidence.clone().unwrap();
    assert_eq!(evidence.element_ids, ["pdf-path-1-1"]);
    assert_eq!(
        next.annotations.get("valve-box").unwrap().review.status,
        sdk::annotation::ReviewStatus::Accepted
    );
}

#[test]
fn malformed_commands_are_refused_without_changing_the_session() {
    let cases = cases();
    let opened = open(&cases["scenarios"]["review"], "documents/layout-a.json");
    for (command, expected) in [
        (json!({"requestId": "z"}), "invalid_command"),
        (
            json!({"schemaVersion": "2.0", "requestId": "z", "sessionId": "session-a",
                     "documentId": "pump-record", "type": "read"}),
            "unsupported_version",
        ),
        (
            json!({"schemaVersion": "1.0", "requestId": "z", "sessionId": "session-a",
                     "documentId": "pump-record", "type": "approve", "annotationId": "p-85",
                     "expectedRevision": 1}),
            "revision_required",
        ),
        (
            json!({"schemaVersion": "1.0", "requestId": "z", "sessionId": "session-a",
                     "documentId": "pump-record", "type": "view",
                     "view": {"pageId": "page-0009"}}),
            "page_out_of_range",
        ),
        (
            json!({"schemaVersion": "1.0", "requestId": "z", "sessionId": "session-a",
                     "documentId": "pump-record", "type": "view",
                     "view": {"pageId": "page-0001", "rotation": 45}}),
            "invalid_command",
        ),
    ] {
        let result = sdk::json::apply_session(&opened, &command, None).unwrap();
        assert_eq!(code(&result["outcome"]), expected, "{command}");
        assert_eq!(result["session"], opened, "{command}");
        assert_schema(
            "event.schema.json",
            &result["outcome"]["events"][0],
            expected,
        );
    }
    // Approving without the document cannot check the target.
    let display = cases["displayRevisions"]["layout-a"].clone();
    let result = sdk::json::apply_session(
        &opened,
        &json!({"schemaVersion": "1.0", "requestId": "z", "sessionId": "session-a",
                "documentId": "pump-record", "type": "approve", "annotationId": "p-85",
                "expectedRevision": 1, "expectedDisplayRevision": display}),
        None,
    )
    .unwrap();
    assert_eq!(code(&result["outcome"]), "document_required");
}

fn docsvg(arguments: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(arguments)
        .output()
        .unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn the_command_line_opens_replays_reopens_and_validates_sessions() {
    let folder = tempfile::tempdir().unwrap();
    let path = |name: &str| folder.path().join(name).to_string_lossy().into_owned();
    let fixture = |name: &str| fixtures().join(name).to_string_lossy().into_owned();
    let cases = cases();
    let open_case = &cases["scenarios"]["review"]["open"];
    let (status, stdout, stderr) = docsvg(&[
        "session",
        "identity",
        "--document",
        &fixture("documents/layout-a.json"),
    ]);
    assert_eq!(status, 0, "{stderr}");
    let identity: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        identity["displayRevision"],
        cases["displayRevisions"]["layout-a"]
    );

    let (status, _, stderr) = docsvg(&[
        "session",
        "open",
        "--document",
        &fixture("documents/layout-a.json"),
        "--session-id",
        "session-a",
        "--level",
        "review",
        "--allow-output",
        "annotations",
        "--allow-output",
        "decisions",
        "--allow-output",
        "w3c",
        "--annotations",
        &fixture("annotations/proposals.json"),
        "--created-at",
        open_case["createdAt"].as_str().unwrap(),
        "--expires-at",
        open_case["expiresAt"].as_str().unwrap(),
        "--runtime",
        "native",
        "--output",
        &path("open.json"),
    ]);
    assert_eq!(status, 0, "{stderr}");
    let (status, stdout, stderr) = docsvg(&[
        "session",
        "replay",
        &path("open.json"),
        &fixture("commands/review.json"),
        "--document",
        &fixture("documents/layout-a.json"),
        "--output",
        &path("final.json"),
    ]);
    // Some commands of the scenario are meant to be refused.
    assert_eq!(status, 1, "{stderr}");
    let outcomes: Value = serde_json::from_str(&stdout).unwrap();
    check_outcomes(
        "cli",
        outcomes.as_array().unwrap(),
        &cases["scenarios"]["review"]["expected"],
    );
    let written: Value =
        serde_json::from_slice(&std::fs::read(path("final.json")).unwrap()).unwrap();
    assert_eq!(written, read("sessions/review.json"));

    let (status, stdout, _) = docsvg(&[
        "session",
        "validate",
        &path("final.json"),
        "--document",
        &fixture("documents/layout-b.json"),
    ]);
    assert_eq!(status, 1);
    assert!(stdout.contains("reopen"), "{stdout}");
    let (status, _, stderr) = docsvg(&[
        "session",
        "reopen",
        &path("final.json"),
        "--document",
        &fixture("documents/layout-b.json"),
        "--session-id",
        "session-b",
        "--level",
        "edit",
        "--allow-output",
        "annotations",
        "--allow-output",
        "decisions",
        "--created-at",
        "2026-12-13T09:00:00Z",
        "--runtime",
        "native",
        "--output",
        &path("on-b.json"),
    ]);
    assert_eq!(status, 0, "{stderr}");
    let on_b: Value = serde_json::from_slice(&std::fs::read(path("on-b.json")).unwrap()).unwrap();
    assert_eq!(on_b, read("expected/review-on-b.json"));
    assert!(stderr.contains("p-110-rect"), "{stderr}");

    std::fs::write(
        path("approve.json"),
        serde_json::to_string(&json!({"schemaVersion": "1.0", "requestId": "c-1",
            "sessionId": "session-b", "documentId": "pump-record", "type": "approve",
            "annotationId": "p-110-rect", "expectedRevision": 5,
            "expectedDisplayRevision": cases["displayRevisions"]["layout-a"]}))
        .unwrap(),
    )
    .unwrap();
    let (status, stdout, _) = docsvg(&[
        "session",
        "apply",
        &path("on-b.json"),
        &path("approve.json"),
        "--document",
        &fixture("documents/layout-b.json"),
    ]);
    assert_eq!(status, 1);
    let outcome: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(code(&outcome), "display_mismatch");
}
