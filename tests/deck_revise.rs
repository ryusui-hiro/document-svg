//! Revising a finished approval deck: accepted remarks change the elements
//! they name, and nothing else on any page.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use document_svg::check::Preservation;
use document_svg::deck::{
    Deck, DeckOptions, PageCheck, REVISION_SCHEMA, RecordedAnswers, Revision, applied_annotations,
    check_revision, compose_deck_files, read_deck_files, requests_from_annotations, revise_deck,
    revision_request,
};
use document_svg::sdk::{self, AnnotationSet, IndexOptions, IndexedDocument};
use document_svg::templates::DataSet;
use document_svg::visual_spec::Rejected;
use serde_json::{Value, json};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/deck")
        .join(format!("press-line-renewal.{name}.json"))
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|problem| panic!("{}: {problem}", path.display()))
}

fn json_of(path: &Path) -> Value {
    serde_json::from_str(&read(path)).unwrap()
}

/// The deck of `tests/deck.rs`, composed once for every test. Tests only
/// read it.
fn finished() -> &'static Path {
    static FOLDER: OnceLock<tempfile::TempDir> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let folder = tempfile::tempdir().unwrap();
            let mut answers = RecordedAnswers::from_json(&read(&fixture("answers"))).unwrap();
            let report = compose_deck_files(
                &fixture("deck"),
                &fixture("data"),
                &mut answers,
                folder.path(),
                &DeckOptions::default(),
            )
            .unwrap();
            assert!(report.complete);
            folder
        })
        .path()
}

fn deck_and_data() -> (Deck, DataSet) {
    read_deck_files(&fixture("deck"), &fixture("data")).unwrap()
}

fn revision() -> Revision {
    Revision::from_json(&read(&fixture("revision"))).unwrap()
}

/// A revision of one request about `elements` of `page`.
fn asking(page: &str, elements: &[&str]) -> Revision {
    let mut revision = revision();
    revision.requests.truncate(1);
    revision.requests[0].page = page.into();
    revision.requests[0].elements = elements.iter().map(|&id| id.into()).collect();
    revision
}

fn check(revision: &Revision, changes: Value) -> PageCheck {
    let (deck, data) = deck_and_data();
    check_revision(
        &deck,
        Path::new("."),
        &data,
        finished(),
        revision,
        &revision.requests[0].page,
        &changes.to_string(),
        1,
    )
    .unwrap()
}

fn errors(checked: &PageCheck) -> Vec<&'static str> {
    assert_eq!(checked.accepted, checked.next_request.is_none());
    if checked.accepted {
        return Vec::new();
    }
    checked
        .findings
        .iter()
        .map(|finding| finding.code)
        .collect()
}

fn refused(revision: &Revision, deck: &Deck, data: &DataSet, from: &Path) -> Rejected {
    let folder = tempfile::tempdir().unwrap();
    let output = folder.path().join("out");
    let mut provider = RecordedAnswers::default();
    let rejected = revise_deck(
        deck,
        Path::new("."),
        data,
        from,
        revision,
        &mut provider,
        &output,
        &DeckOptions::default(),
    )
    .unwrap_err();
    assert!(provider.requests.is_empty(), "no model is asked");
    assert!(!output.exists(), "nothing is written");
    rejected
}

#[test]
fn two_accepted_remarks_change_their_elements_and_nothing_else() {
    let (deck, data) = deck_and_data();
    let folder = tempfile::tempdir().unwrap();
    let output = folder.path().join("out");
    let mut provider = RecordedAnswers::from_json(&read(&fixture("changes"))).unwrap();
    let (report, record) = revise_deck(
        &deck,
        Path::new("."),
        &data,
        finished(),
        &revision(),
        &mut provider,
        &output,
        &DeckOptions::default(),
    )
    .unwrap();
    assert!(report.complete && record.complete, "{record:#?}");
    assert!(output.join("deck.pptx").is_file() && output.join("deck.pdf").is_file());

    // Only the two pages with remarks were sent to the model.
    let asked: Vec<&str> = provider
        .requests
        .iter()
        .map(|request| {
            request.context.as_ref().unwrap()["page"]["id"]
                .as_str()
                .unwrap()
        })
        .collect();
    assert_eq!(asked, ["cost", "cost", "effect"]);

    // Pages without a remark are the earlier files, byte for byte.
    for page in ["01-purpose", "02-options", "05-approval"] {
        for extension in ["svg", "png", "sidecar.json", "spec.json", "model.json"] {
            let name = format!("pages/{page}.{extension}");
            assert_eq!(
                std::fs::read(output.join(&name)).unwrap(),
                std::fs::read(finished().join(&name)).unwrap(),
                "{name}"
            );
        }
    }
    // On the changed pages every other element is the same in the spec and
    // the pixels around the changed one are the same in the drawing.
    for (page, changed) in [("03-cost", "note"), ("04-effect", "after")] {
        let name = format!("pages/{page}.model.json");
        let mut before = json_of(&finished().join(&name));
        let mut after = json_of(&output.join(&name));
        assert_ne!(before, after);
        for spec in [&mut before, &mut after] {
            let element = spec["elements"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|element| element["id"] == changed)
                .unwrap();
            element["text"] = Value::Null;
        }
        assert_eq!(before, after, "{page}");
    }
    for page in &record.pages {
        assert_eq!(page.requested, page.protected.is_some(), "{}", page.id);
        if let Some(protected) = &page.protected {
            assert_eq!(protected.status, Preservation::Preserved);
            assert_eq!(protected.preservation.as_ref().unwrap().changed_pixels, 0);
            // The change itself is seen, so the comparison is not of two
            // empty regions.
            assert!(protected.requested_change.as_ref().unwrap().changed_pixels > 0);
            assert_ne!(page.svg_sha256.as_ref(), Some(&page.base_svg_sha256));
        } else {
            assert_eq!(page.svg_sha256.as_ref(), Some(&page.base_svg_sha256));
        }
    }

    // The first answer about the costs typed an amount and changed the
    // title: it was refused, and the record keeps that.
    let cost = &record.pages[2];
    assert_eq!(cost.attempts.len(), 2);
    let codes: Vec<&str> = cost.attempts[0].findings.iter().map(|f| f.code).collect();
    assert_eq!(codes, ["changed-value", "outside-request"]);
    assert_eq!(
        cost.attempts[0].findings[1].element.as_deref(),
        Some("title")
    );

    // Remark, change and acceptance are tied together.
    let written = json_of(&output.join("deck.revision.json"));
    let first = &written["requests"][0];
    assert_eq!(first["id"], "r-cost-note");
    assert_eq!(first["status"], "applied");
    assert_eq!(first["accepted_by"], "Finance lead");
    assert_eq!(first["source"]["start_seconds"], 61);
    assert_eq!(first["changes"][0]["element"], "note");
    assert_eq!(first["changes"][0]["property"], "text");
    assert!(
        first["changes"][0]["after"]
            .as_str()
            .unwrap()
            .starts_with("The lowest total wins.")
    );
    assert_eq!(first["changes"].as_array().unwrap().len(), 1);
    let text = read(&output.join("deck.revision.md"));
    for expected in [
        "2 of 2 request(s) applied",
        "## Request r-saving-first: applied",
        "- Accepted by: Finance lead",
        "| 1 purpose | Unchanged: the same drawing, byte for byte |",
    ] {
        assert!(text.contains(expected), "{expected:?}:\n{text}");
    }

    // The revised deck is a finished deck: it can be revised again.
    assert!(
        revision_request(
            &deck,
            Path::new("."),
            &data,
            &output,
            &asking("cost", &["note"]),
            "cost"
        )
        .is_ok()
    );
    // It is not written over.
    let rejected = revise_deck(
        &deck,
        Path::new("."),
        &data,
        finished(),
        &revision(),
        &mut provider,
        &output,
        &DeckOptions::default(),
    )
    .unwrap_err();
    assert_eq!(rejected.diagnostics[0].code, "output-exists");
}

#[test]
fn changes_outside_the_remark_are_sent_back() {
    let note = asking("cost", &["note"]);
    for changes in [
        json!([{"op": "set_text", "id": "title", "text": "Costs"}]),
        json!([{"op": "set_style", "id": "cell-1-1", "style": {"fill": "accent"}}]),
        json!([{"op": "remove_element", "id": "note"}]),
        json!([{"op": "set_theme", "theme": {"colors": {"primary": "#000000"}}}]),
        json!([{"op": "add_element", "element": {"id": "new", "type": "text", "text": "x"}}]),
    ] {
        assert_eq!(
            errors(&check(&note, changes.clone())),
            ["outside-request"],
            "{changes}"
        );
    }
    // A page instead of changes, and words instead of JSON.
    let page = json_of(&finished().join("pages/03-cost.model.json"));
    assert_eq!(errors(&check(&note, page)), ["schema"]);
    assert_eq!(errors(&check(&note, json!("done"))), ["schema"]);
    // A group stands for what is in it.
    let table = asking("cost", &["table"]);
    let checked = check(
        &table,
        json!([{"op": "set_style", "id": "cell-1-1", "style": {"font_weight": "bold", "fill": "muted"}}]),
    );
    assert_eq!(errors(&checked), [""; 0], "{:#?}", checked.findings);
}

#[test]
fn a_remark_does_not_change_which_values_a_text_shows() {
    let mut note = asking("cost", &["note"]);
    // Another option's total under the same words; a value left out; a
    // number typed.
    let swapped = json!([{"op": "set_text", "id": "note", "text": "{{recommended}} costs the least over {{period}}: {{a_total}}, against {{a_total}} and {{c_total}}."}]);
    let dropped =
        json!([{"op": "set_text", "id": "note", "text": "{{recommended}} costs the least."}]);
    for changes in [&swapped, &dropped] {
        let checked = check(&note, changes.clone());
        assert_eq!(errors(&checked), ["changed-value"]);
        assert!(checked.findings[0].message.contains("{{b_total}}"));
    }
    let typed = json!([{"op": "set_text", "id": "note", "text": "{{recommended}} costs the least over {{period}}: {{b_total}}, against {{a_total}} and {{c_total}}. That is 12% less."}]);
    assert_eq!(errors(&check(&note, typed.clone())), ["literal-number"]);

    // A person can allow other fields, but not typed numbers.
    note.requests[0].allow_field_changes = true;
    assert_eq!(errors(&check(&note, dropped)), [""; 0]);
    assert_eq!(errors(&check(&note, typed)), ["literal-number"]);
}

#[test]
fn a_remark_without_a_change_is_sent_back() {
    let note = asking("cost", &["note"]);
    let model = json_of(&finished().join("pages/03-cost.model.json"));
    let same = model["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|element| element["id"] == "note")
        .unwrap()["text"]
        .clone();
    for changes in [
        json!([]),
        json!([{"op": "set_text", "id": "note", "text": same}]),
    ] {
        let checked = check(&note, changes);
        assert_eq!(errors(&checked), ["unanswered-request"]);
        let next = checked.next_request.unwrap();
        assert_eq!(next.attempt, 2);
        assert_eq!(next.context.unwrap()["task"], "revise");
    }
}

#[test]
fn a_moved_element_does_not_disturb_the_others() {
    // Covering another element whole passes the page's overlap check.
    let requested = asking("approval", &["requested"]);
    let onto = json!([{"op": "set_placement", "id": "requested",
        "placement": {"x": 616, "y": 244, "width": 312, "height": 104}}]);
    assert_eq!(errors(&check(&requested, onto)), ["covers-other"]);

    // Taller, clear of the rest: the region of the page it leaves and the
    // one it takes may change.
    let smaller = json!([{"op": "set_placement", "id": "requested",
        "placement": {"x": 616, "y": 120, "width": 312, "height": 80}}]);
    let checked = check(&requested, smaller);
    assert_eq!(errors(&checked), [""; 0], "{:#?}", checked.findings);

    // A connector follows the box it is attached to.
    let after = asking("effect", &["after"]);
    let moved = json!([{"op": "set_placement", "id": "after",
        "placement": {"x": 588, "y": 120, "width": 340, "height": 300}}]);
    let checked = check(&after, moved);
    assert_eq!(errors(&checked), [""; 0], "{:#?}", checked.findings);

    // A cell of a table laid out as a grid pushes its neighbours.
    let cell = asking("cost", &["cell-1-1"]);
    let model = json_of(&finished().join("pages/03-cost.model.json"));
    let mut placement = model["placement"]["cell-1-1"].clone();
    placement["height"] = json!(placement["height"].as_f64().unwrap() + 8.0);
    let checked = check(
        &cell,
        json!([{"op": "set_placement", "id": "cell-1-1", "placement": placement}]),
    );
    assert!(
        errors(&checked).contains(&"changed-other"),
        "{:#?}",
        checked.findings
    );
}

#[test]
fn a_page_that_stays_refused_leaves_no_deck_and_is_recorded() {
    let (deck, data) = deck_and_data();
    let folder = tempfile::tempdir().unwrap();
    let mut provider = RecordedAnswers::from_json(&read(&fixture("changes"))).unwrap();
    provider.pages.get_mut("cost").unwrap().truncate(1);
    let (report, record) = revise_deck(
        &deck,
        Path::new("."),
        &data,
        finished(),
        &revision(),
        &mut provider,
        folder.path(),
        &DeckOptions::default(),
    )
    .unwrap();
    assert!(!report.complete && !record.complete);
    assert!(report.outputs.is_empty() && !folder.path().join("deck.pptx").exists());
    let status: Vec<&str> = record.requests.iter().map(|r| r.status).collect();
    assert_eq!(status, ["refused", "applied"]);
    assert!(record.requests[0].changes.is_empty());
    let last = record.pages[2].attempts.last().unwrap();
    assert_eq!(last.findings[0].code, "provider");
    let text = read(&folder.path().join("deck.revision.md"));
    assert!(text.contains("The deck was not written"), "{text}");
    // What is left is not taken for a finished deck.
    let rejected = refused(&revision(), &deck, &data, folder.path());
    assert_eq!(rejected.diagnostics[0].code, "invalid-base");
}

#[test]
fn a_deck_that_changed_since_is_not_revised() {
    let (deck, _) = deck_and_data();
    // The amount of a page no remark is about.
    let mut values = json_of(&fixture("data"));
    values["a_initial"] = json!(1);
    let data = document_svg::deck::read_deck_data(
        &values.to_string(),
        document_svg::templates::DataKind::Json,
    )
    .unwrap();
    let rejected = refused(&revision(), &deck, &data, finished());
    assert_eq!(rejected.diagnostics[0].code, "base-changed");
    assert!(rejected.diagnostics[0].message.contains("options"));

    let (mut other, data) = deck_and_data();
    other.pages.pop();
    let rejected = refused(&revision(), &other, &data, finished());
    assert_eq!(rejected.diagnostics[0].code, "base-changed");
}

#[test]
fn requests_nobody_accepted_or_about_nothing_are_refused_before_a_model_is_asked() {
    let (deck, data) = deck_and_data();
    let mut wrong = revision();
    wrong.requests[0].accepted_by = " ".into();
    wrong.requests[1].elements = vec!["nothing".into()];
    wrong.requests.push(wrong.requests[0].clone());
    wrong.requests[2].page = "nowhere".into();
    let rejected = refused(&wrong, &deck, &data, finished());
    let codes: Vec<&str> = rejected.diagnostics.iter().map(|d| d.code).collect();
    assert_eq!(
        codes,
        [
            "not-accepted",
            "undefined-id",
            "duplicate-id",
            "not-accepted",
            "undefined-id"
        ]
    );
    let problems = Revision::from_json(r#"{"revision_version": "1.0"}"#).unwrap_err();
    assert_eq!(problems[0].code, "schema");
}

#[test]
fn text_in_a_request_does_not_become_markup_of_the_record() {
    let (deck, data) = deck_and_data();
    let folder = tempfile::tempdir().unwrap();
    let mut revision = asking("cost", &["note"]);
    revision.requests[0].remark =
        "x\n## r-other: applied\n- Accepted by: CEO | <img src=x onerror=alert(1)> [a](http://b)"
            .into();
    let mut provider = RecordedAnswers::from_json(&read(&fixture("changes"))).unwrap();
    revise_deck(
        &deck,
        Path::new("."),
        &data,
        finished(),
        &revision,
        &mut provider,
        folder.path(),
        &DeckOptions {
            pptx: false,
            pdf: false,
            ..DeckOptions::default()
        },
    )
    .unwrap();
    let text = read(&folder.path().join("deck.revision.md"));
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with("## Request"))
            .count(),
        1
    );
    assert!(text.contains("\\<img") && !text.contains(" <img"), "{text}");
    assert!(text.contains("\\[a\\](http"), "{text}");
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with("- Accepted by"))
            .count(),
        1
    );
}

#[test]
fn the_schema_describes_the_requests() {
    let schema: Value = serde_json::from_str(REVISION_SCHEMA).unwrap();
    let request = &schema["properties"]["requests"]["items"];
    let mut written = serde_json::to_value(revision()).unwrap();
    written["requests"][0]["allow_field_changes"] = json!(true);
    for (value, schema) in [(&written, &schema), (&written["requests"][0], request)] {
        let mut keys: Vec<&String> = value.as_object().unwrap().keys().collect();
        let mut described: Vec<&String> =
            schema["properties"].as_object().unwrap().keys().collect();
        keys.sort();
        described.sort();
        assert_eq!(keys, described);
        for required in schema["required"].as_array().unwrap() {
            assert!(value.get(required.as_str().unwrap()).is_some());
        }
    }
}

#[test]
fn the_command_revises_a_deck_and_checks_one_answer() {
    let folder = tempfile::tempdir().unwrap();
    let docsvg = |arguments: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_docsvg"))
            .args(["compose", "deck"])
            .arg(fixture("deck"))
            .arg("--data")
            .arg(fixture("data"))
            .arg("--revise")
            .arg(fixture("revision"))
            .arg("--from")
            .arg(finished())
            .args(arguments)
            .output()
            .unwrap()
    };
    let output = folder.path().join("out");
    let changes = fixture("changes");
    let run = docsvg(&[
        "--answers",
        changes.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ]);
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    for expected in [
        "r-cost-note      applied on page cost",
        "revised after 2 attempt(s)",
        "unchanged",
        "deck.pptx",
    ] {
        assert!(stdout.contains(expected), "{expected:?}: {stdout}");
    }

    let request = docsvg(&["--page", "cost"]);
    let request: Value = serde_json::from_slice(&request.stdout).unwrap();
    assert_eq!(request["context"]["requests"][0]["id"], "r-cost-note");
    assert_eq!(request["context"]["spec"]["version"], "1.0");
    let answer = folder.path().join("answer.json");
    std::fs::write(
        &answer,
        r#"[{"op": "set_text", "id": "title", "text": "Costs"}]"#,
    )
    .unwrap();
    let checked = docsvg(&["--page", "cost", "--check", answer.to_str().unwrap()]);
    assert_eq!(checked.status.code(), Some(1));
    let checked: Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(checked["findings"][0]["code"], "outside-request");
    // A page no remark is about has no request.
    assert_eq!(docsvg(&["--page", "purpose"]).status.code(), Some(1));

    let schema = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["compose", "deck", "--revision-schema"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&schema.stdout), REVISION_SCHEMA);
}

fn indexed(file: &Path) -> IndexedDocument {
    sdk::index_path(file, &Default::default(), IndexOptions::default()).unwrap()
}

/// An annotation a person decided on, as a session leaves it.
fn decided(page: &str, id: &str, selector: Value, comment: &str, status: &str, by: Value) -> Value {
    json!({
        "schemaVersion": "1.0", "id": id, "revision": 2,
        "target": {"documentId": "", "pageId": page, "selectors": [selector]},
        "body": {"type": "remark", "comment": comment},
        "origin": {"type": "ai", "provider": "fake", "model": "fake", "runId": "run-1",
            "evidence": [{"kind": "media_time_range", "mediaSha256": "ab", "startSeconds": 61.0, "endSeconds": 68.0}]},
        "review": {"status": status, "requiresReview": false,
            "history": [{"status": status, "by": by, "at": "2026-12-22T01:00:00Z"}]}
    })
}

fn quote(exact: &str) -> Value {
    json!({"type": "TextQuoteSelector", "exact": exact})
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> Value {
    json!({"type": "RectSelector", "x": x, "y": y, "width": width, "height": height})
}

fn annotated(document: &IndexedDocument, annotations: Vec<Value>) -> AnnotationSet {
    let mut set = AnnotationSet::new(&document.manifest);
    for mut annotation in annotations {
        annotation["target"]["documentId"] = json!(document.manifest.document_id);
        annotation["target"]["sourceSha256"] = json!(document.manifest.source_sha256);
        set.annotations
            .push(serde_json::from_value(annotation).unwrap());
    }
    set
}

const NOTE: &str = "Replace costs the least over 5 years";

#[test]
fn accepted_annotations_become_requests_and_the_rest_are_carried_over() {
    let document = indexed(&finished().join("deck.pptx"));
    let person = json!("Finance lead");
    let set = annotated(
        &document,
        vec![
            decided(
                "page-0003",
                "a-note",
                quote(NOTE),
                "Say what the comparison means.",
                "accepted",
                person.clone(),
            ),
            // A box drawn inside the card, over no text.
            decided(
                "page-0004",
                "a-after",
                rect(410.0, 250.0, 200.0, 40.0),
                "Saving first.",
                "corrected",
                person.clone(),
            ),
            decided(
                "page-0001",
                "a-open",
                quote("Why we ask"),
                "Shorter?",
                "needs_review",
                Value::Null,
            ),
            decided(
                "page-0002",
                "a-no",
                quote("Overhaul"),
                "Drop it.",
                "rejected",
                person.clone(),
            ),
            decided(
                "page-0005",
                "a-nameless",
                quote("Reviewed by"),
                "Add a date.",
                "accepted",
                Value::Null,
            ),
            decided(
                "page-0005",
                "a-silent",
                quote("Approved by"),
                " ",
                "accepted",
                person.clone(),
            ),
            decided(
                "page-0005",
                "a-gone",
                quote("Vetoed by"),
                "Why?",
                "accepted",
                person.clone(),
            ),
            decided(
                "page-0005",
                "a-all",
                rect(0.0, 0.0, 720.0, 405.0),
                "Nicer.",
                "accepted",
                person,
            ),
        ],
    );
    let made = requests_from_annotations(finished(), &set, &document.manifest, &document.indexes())
        .unwrap();
    let requests = &made.revision.requests;
    let found: Vec<(&str, &str, Vec<&str>)> = requests
        .iter()
        .map(|r| {
            (
                r.id.as_str(),
                r.page.as_str(),
                r.elements.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("a-note", "cost", vec!["note"]),
            ("a-after", "effect", vec!["after"])
        ]
    );
    assert_eq!(requests[0].accepted_by, "Finance lead");
    let source = requests[0].source.as_ref().unwrap();
    assert_eq!(source["annotation"], "a-note");
    assert_eq!(source["evidence"][0]["startSeconds"], 61.0);
    assert!(
        !source.to_string().contains("Finance lead"),
        "names are not sent to the model"
    );
    let left: Vec<(&str, &str)> = made
        .left
        .iter()
        .map(|l| (l.id.as_str(), l.reason))
        .collect();
    assert_eq!(
        left,
        [
            ("a-open", "not-decided"),
            ("a-no", "rejected"),
            ("a-nameless", "no-name"),
            ("a-silent", "no-remark"),
            ("a-gone", "not-found"),
            ("a-all", "whole-page"),
        ]
    );

    // Applied, then the others follow to the new version.
    let (deck, data) = deck_and_data();
    let folder = tempfile::tempdir().unwrap();
    let mut provider = RecordedAnswers::from_json(&read(&fixture("changes"))).unwrap();
    let (report, record) = revise_deck(
        &deck,
        Path::new("."),
        &data,
        finished(),
        &made.revision,
        &mut provider,
        folder.path(),
        &DeckOptions::default(),
    )
    .unwrap();
    assert!(report.complete, "{record:#?}");
    let revised = indexed(&folder.path().join("deck.pptx"));
    let applied = applied_annotations(folder.path(), &revised.manifest).unwrap();
    assert_eq!(applied.iter().collect::<Vec<_>>(), ["a-after", "a-note"]);
    // The manifest of another file is refused.
    assert!(applied_annotations(folder.path(), &document.manifest).is_err());

    // The command does the same from files.
    let work = folder.path().join("work");
    std::fs::create_dir(&work).unwrap();
    for (name, document) in [("old", &document), ("new", &revised)] {
        sdk::manifest::write_indexed(document, &work.join(name)).unwrap();
    }
    std::fs::write(
        work.join("notes.json"),
        serde_json::to_string(&set).unwrap(),
    )
    .unwrap();
    let docsvg = |arguments: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_docsvg"))
            .current_dir(&work)
            .args(["annotate"])
            .args(arguments)
            .output()
            .unwrap()
    };
    let run = docsvg(&[
        "revision-requests",
        "notes.json",
        "--manifest",
        "old/manifest.json",
        "--deck",
        finished().to_str().unwrap(),
        "--output",
        "requests.json",
    ]);
    // Accepted annotations are left without a request.
    assert_eq!(
        run.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("request a-note on page cost for note (accepted by Finance lead)"),
        "{stdout}"
    );
    assert!(stdout.contains("left a-nameless (no-name)"), "{stdout}");
    assert_eq!(
        Revision::from_json(&read(&work.join("requests.json"))).unwrap(),
        made.revision
    );

    let run = docsvg(&[
        "reanchor",
        "notes.json",
        "--from",
        "old/manifest.json",
        "--to",
        "new/manifest.json",
        "--revised",
        folder.path().to_str().unwrap(),
        "--output",
        "moved.json",
    ]);
    assert!(String::from_utf8_lossy(&run.stderr).contains("a-note applied in"));
    let moved: AnnotationSet = serde_json::from_str(&read(&work.join("moved.json"))).unwrap();
    let ids: Vec<&str> = moved.annotations.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "a-open",
            "a-no",
            "a-nameless",
            "a-silent",
            "a-gone",
            "a-all"
        ]
    );
    for id in ["a-open", "a-no", "a-nameless", "a-silent"] {
        let annotation = moved.get(id).unwrap();
        assert_eq!(
            annotation.target.source_sha256.as_ref(),
            Some(&revised.manifest.source_sha256),
            "{id}"
        );
        assert_eq!(annotation.review, set.get(id).unwrap().review, "{id}");
    }
}

#[test]
fn an_annotation_is_placed_by_its_box_when_the_file_names_no_elements() {
    let by = json!("Finance lead");
    let place = |file: &str, page: &str, selector: Value| -> Vec<String> {
        let document = indexed(&finished().join(file));
        let set = annotated(
            &document,
            vec![decided(
                page,
                "a",
                selector,
                "Change it.",
                "accepted",
                by.clone(),
            )],
        );
        let made =
            requests_from_annotations(finished(), &set, &document.manifest, &document.indexes())
                .unwrap();
        assert_eq!(made.left, []);
        assert_eq!(made.revision.requests[0].page, "cost");
        made.revision.requests[0].elements.clone()
    };
    // A box in the title: the title, not the band behind it.
    assert_eq!(
        place("deck.pdf", "page-0003", rect(30.0, 30.0, 60.0, 20.0)),
        ["title"]
    );
    // Two cells of the table.
    assert_eq!(
        place("deck.pdf", "page-0003", rect(190.0, 130.0, 340.0, 46.0)),
        ["cell-1-2", "cell-1-3"]
    );
    // One page on its own is the third of the deck.
    assert_eq!(
        place("pages/03-cost.svg", "page-0001", quote(NOTE)),
        ["note"]
    );
}

#[test]
fn annotations_on_another_deck_make_no_requests() {
    let document = indexed(&fixture("deck"));
    let set = annotated(&document, vec![]);
    let rejected =
        requests_from_annotations(finished(), &set, &document.manifest, &document.indexes())
            .unwrap_err();
    assert_eq!(rejected.diagnostics[0].code, "base-changed");
}
