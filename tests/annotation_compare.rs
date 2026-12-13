//! Several models' annotations and grounded answers compared at the same
//! places without any model: the hand-written fake sidecars and answers in
//! tests/fixtures/annotation-compare, on the made-up estimate of
//! tests/fixtures/grounding (revision 1; revision 2 only by its SHA-256).

use std::path::{Path, PathBuf};
use std::process::Command as Process;

use document_svg::ConvertOptions;
use document_svg::capabilities::Runtime;
use document_svg::sdk::compare::{
    self, CompareInput, CompareOptions, ComparisonReport, Finding, Group, InputKind, MatchMethod,
    SetApartCode, StatementMatch,
};
use document_svg::sdk::session::{Action, Actor, ActorKind, Command, OutcomeStatus};
use document_svg::sdk::{
    self, AccessLevel, DocumentSession, IndexOptions, IndexedDocument, OpenOptions, Permissions,
    ReviewStatus, SessionDocument,
};
use serde_json::{Value, json};

#[path = "support/json_schema.rs"]
mod json_schema;
use json_schema::Schemas;

const REVISION_2: &str = "29eac78701bec92a72b892463ad562530a89a7739cedc58f7a6618f4421c92b1";

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/annotation-compare")
}

fn document_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/grounding/documents/estimate-v1.md")
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn input(name: &str) -> CompareInput {
    CompareInput {
        name: name.into(),
        value: read(&fixtures().join(name)),
    }
}

fn document() -> IndexedDocument {
    sdk::index_path(
        &document_path(),
        &ConvertOptions::default(),
        IndexOptions {
            document_id: Some("fixture-estimate".into()),
            include_svg: true,
            ..IndexOptions::default()
        },
    )
    .unwrap()
}

fn run(names: &[&str], options: &CompareOptions) -> ComparisonReport {
    let document = document();
    let inputs: Vec<CompareInput> = names.iter().map(|name| input(name)).collect();
    compare::compare(&inputs, &document.manifest, &document.indexes(), options).unwrap()
}

/// The finding holding annotation `id`.
fn finding<'a>(report: &'a ComparisonReport, id: &str) -> &'a Finding {
    report
        .findings()
        .find(|finding| finding.items.iter().any(|item| item.annotation_id == id))
        .unwrap_or_else(|| panic!("no finding holds {id}"))
}

fn ids(finding: &Finding) -> Vec<&str> {
    finding
        .items
        .iter()
        .map(|item| item.annotation_id.as_str())
        .collect()
}

fn schemas() -> Schemas {
    Schemas {
        root: Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/1.0"),
    }
}

#[test]
fn two_models_are_sorted_into_agree_disagree_only_in_unresolved_and_set_apart() {
    let report = run(
        &["model-a.json", "model-b.json"],
        &CompareOptions::default(),
    );
    assert_eq!(report.summary.compared, 2);

    // The same finding on the same element: one by a box around the cell,
    // one by the element id.
    let total = finding(&report, "total");
    assert_eq!(total.group, Group::Agree);
    assert_eq!(ids(total), ["total", "b2"]);
    assert_eq!(total.statement, Some(StatementMatch::Exact));
    assert_eq!(total.pairs[0].method, MatchMethod::Element);
    // The same words, "1,200" and 1200, "price" and "Price".
    let unit = finding(&report, "unit-price");
    assert_eq!(unit.group, Group::Agree);
    assert_eq!(unit.statement, Some(StatementMatch::Normalized));
    assert_eq!(unit.pairs[0].method, MatchMethod::Text);
    assert!(unit.review.is_empty());

    // A different verdict on the same region.
    let commissioning = finding(&report, "commissioning");
    assert_eq!(commissioning.group, Group::Disagree);
    assert_eq!(ids(commissioning), ["commissioning", "b3"]);
    assert_eq!(commissioning.statement, Some(StatementMatch::Mismatch));
    assert_eq!(commissioning.pairs[0].method, MatchMethod::Region);
    assert!(commissioning.pairs[0].score > 0.5 && commissioning.pairs[0].score < 0.6);
    // Which model said what stays with every item.
    let models: Vec<_> = commissioning
        .items
        .iter()
        .map(|item| {
            (
                item.origin.provider.as_deref(),
                item.origin.model.as_deref(),
                item.origin.run_id.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        models,
        [
            (Some("fixture"), Some("fake-model-a"), Some("run-a")),
            (Some("fixture"), Some("fake-model-b"), Some("run-b"))
        ]
    );

    // One-sided findings, either way. Two phrases of one paragraph are two
    // places, not one element.
    for (id, missing) in [("removal", 2), ("delivery", 2), ("b4", 1), ("b5", 1)] {
        let only = finding(&report, id);
        assert_eq!(only.group, Group::OnlyIn, "{id}");
        assert_eq!(only.items.len(), 1, "{id}");
        assert_eq!(only.missing, [missing], "{id}");
    }

    // Selectors that do not resolve.
    let unresolved: Vec<_> = report
        .unresolved
        .iter()
        .map(|entry| {
            (
                entry.input,
                entry.annotation_id.as_str(),
                entry.status.as_str(),
            )
        })
        .collect();
    assert_eq!(
        unresolved,
        [(1, "lump-sum", "ambiguous"), (2, "b6", "orphaned")]
    );
    // An annotation made on another revision is not compared.
    assert_eq!(report.set_apart.len(), 1);
    assert_eq!(
        report.set_apart[0].annotation_id.as_deref(),
        Some("old-revision")
    );
    assert_eq!(report.set_apart[0].code, SetApartCode::StaleRevision);
    assert!(report.set_apart[0].reason.contains("reanchor"));

    assert_eq!(
        (
            report.summary.agree,
            report.summary.disagree,
            report.summary.only_in,
            report.summary.review
        ),
        (2, 1, 4, 6)
    );
    // Only disagree and only_in are queued, disagreements first.
    assert_eq!(report.review_queue.len(), 6);
    assert_eq!(report.review_queue[..2], commissioning.review[..]);
}

#[test]
fn three_models_take_no_majority_and_another_revision_is_set_apart() {
    let report = run(
        &[
            "model-a.json",
            "model-b.json",
            "model-c.json",
            "model-d-v2.json",
        ],
        &CompareOptions::default(),
    );
    let stale = report
        .inputs
        .iter()
        .find(|input| input.name == "model-d-v2.json")
        .unwrap();
    assert!(!stale.compared);
    assert_eq!(stale.set_apart, Some(SetApartCode::StaleRevision));
    assert_eq!(stale.source_sha256.as_deref(), Some(REVISION_2));
    assert_eq!(report.summary.compared, 3);
    assert!(report.findings().all(|finding| {
        finding
            .items
            .iter()
            .all(|item| item.origin.model.as_deref() != Some("fake-model-d"))
    }));

    // Two models say error and one says ok: still a disagreement for a
    // person, not an error adopted by two votes to one.
    let commissioning = finding(&report, "commissioning");
    assert_eq!(commissioning.group, Group::Disagree);
    assert_eq!(
        ids(commissioning),
        ["commissioning", "b3", "c-commissioning"]
    );
    assert_eq!(commissioning.review.len(), 3);
    // All three on the total agree.
    let total = finding(&report, "total");
    assert_eq!(total.group, Group::Agree);
    assert_eq!(total.items.len(), 3);
    // Two of three: one-sided, with the third named as missing.
    let unit = finding(&report, "unit-price");
    assert_eq!(unit.group, Group::OnlyIn);
    assert_eq!(unit.items.len(), 2);
    let model_c = report
        .inputs
        .iter()
        .find(|input| input.name == "model-c.json")
        .unwrap()
        .input;
    assert_eq!(unit.missing, [model_c]);
}

#[test]
fn the_order_of_the_inputs_does_not_change_the_report() {
    let names = [
        "model-a.json",
        "model-b.json",
        "model-c.json",
        "model-d-v2.json",
    ];
    let document = document();
    let indexes = document.indexes();
    let mut outputs = Vec::new();
    // Every order of the four inputs.
    let mut order: Vec<usize> = (0..names.len()).collect();
    loop {
        let inputs: Vec<CompareInput> = order.iter().map(|&k| input(names[k])).collect();
        let report = compare::compare(
            &inputs,
            &document.manifest,
            &indexes,
            &CompareOptions::default(),
        )
        .unwrap();
        outputs.push((
            serde_json::to_vec(&report).unwrap(),
            serde_json::to_vec(&compare::review_set(&report)).unwrap(),
        ));
        if !next_permutation(&mut order) {
            break;
        }
    }
    assert_eq!(outputs.len(), 24);
    assert!(outputs.iter().all(|output| *output == outputs[0]));
    // Nothing in it comes from a clock.
    let text = String::from_utf8(outputs[0].0.clone()).unwrap();
    for key in ["\"at\"", "\"created\"", "\"modified\"", "\"createdAt\""] {
        assert!(!text.contains(key), "{key}");
    }
}

fn next_permutation(order: &mut [usize]) -> bool {
    let Some(pivot) = (1..order.len()).rev().find(|&i| order[i - 1] < order[i]) else {
        return false;
    };
    let swap = (pivot..order.len())
        .rev()
        .find(|&j| order[j] > order[pivot - 1])
        .unwrap();
    order.swap(pivot - 1, swap);
    order[pivot..].reverse();
    true
}

#[test]
fn grounded_answers_are_compared_by_their_claims_evidence() {
    let report = run(
        &["answer-a.json", "answer-b.json"],
        &CompareOptions::default(),
    );
    assert!(
        report
            .inputs
            .iter()
            .all(|input| input.kind == InputKind::GroundedAnswer)
    );
    // The same number and unit at the same quote, worded differently.
    let unit = finding(&report, "unit-evidence-1");
    assert_eq!(unit.group, Group::Agree);
    assert_eq!(ids(unit), ["unit-evidence-1", "price-evidence-1"]);
    assert_eq!(unit.statement, Some(StatementMatch::Exact));
    // Overlapping quotes, different claims without numbers.
    let payment = finding(&report, "payment-evidence-1");
    assert_eq!(payment.group, Group::Disagree);
    assert_eq!(payment.pairs[0].method, MatchMethod::Text);
    // A claim whose quote is not in the document is unresolved with its
    // grounding status, not compared.
    assert_eq!(report.unresolved.len(), 1);
    assert_eq!(report.unresolved[0].annotation_id, "validity");
    assert_eq!(report.unresolved[0].status, "quote_not_found");
    assert_eq!(
        report.unresolved[0].origin.model.as_deref(),
        Some("fake-model-a")
    );
}

#[test]
fn thresholds_have_defaults_between_the_fixtures_same_and_different_places() {
    // On the fixtures every pair the defaults match is the same place, and
    // every two items of different inputs left apart are different places.
    let options = CompareOptions::default();
    for pair in [
        ["model-a.json", "model-b.json"],
        ["model-a.json", "model-c.json"],
        ["answer-a.json", "answer-b.json"],
    ] {
        let report = run(&pair, &options);
        let matched: Vec<f64> = report
            .findings()
            .flat_map(|finding| finding.pairs.iter().map(|pair| pair.score))
            .collect();
        assert!(!matched.is_empty());
        // The weakest match on the fixtures is 0.556 (text) and 0.588 (box).
        assert!(
            matched.iter().all(|score| *score >= 0.55),
            "{pair:?}: {matched:?}"
        );
        // Items apart: their boxes and text ranges do not overlap at all.
        let singles: Vec<_> = report
            .only_in
            .iter()
            .filter(|finding| finding.items.len() == 1)
            .map(|finding| &finding.items[0])
            .collect();
        for (position, a) in singles.iter().enumerate() {
            for b in singles.iter().skip(position + 1) {
                if a.input == b.input || a.page_id != b.page_id {
                    continue;
                }
                if let (Some(x), Some(y)) = (a.text_range, b.text_range) {
                    assert!(x[1] <= y[0] || y[1] <= x[0], "{pair:?}");
                }
            }
        }
    }
    // Raising a threshold above a fixture's overlap splits that place.
    let strict = run(
        &["model-a.json", "model-b.json"],
        &CompareOptions {
            iou: 0.6,
            ..CompareOptions::default()
        },
    );
    assert_eq!(finding(&strict, "commissioning").group, Group::OnlyIn);
    assert_eq!(finding(&strict, "b3").group, Group::OnlyIn);
    let strict = run(
        &["answer-a.json", "answer-b.json"],
        &CompareOptions {
            text_overlap: 0.6,
            ..CompareOptions::default()
        },
    );
    assert_eq!(finding(&strict, "payment-evidence-1").group, Group::OnlyIn);
    // Out of range.
    let document = document();
    for bad in [0.0, 1.5, f64::NAN] {
        assert!(
            compare::compare(
                &[input("model-a.json"), input("model-b.json")],
                &document.manifest,
                &document.indexes(),
                &CompareOptions {
                    iou: bad,
                    ..CompareOptions::default()
                },
            )
            .is_err()
        );
    }
}

#[test]
fn another_document_an_unreadable_input_and_a_duplicate_are_set_apart() {
    let document = document();
    let mut other = read(&fixtures().join("model-b.json"));
    other["documentId"] = json!("another-document");
    let inputs = [
        input("model-a.json"),
        CompareInput {
            name: "other.json".into(),
            value: other,
        },
        CompareInput {
            name: "nothing.json".into(),
            value: json!({"hello": "world"}),
        },
        CompareInput {
            name: "copy-of-a.json".into(),
            value: read(&fixtures().join("model-a.json")),
        },
    ];
    let report = compare::compare(
        &inputs,
        &document.manifest,
        &document.indexes(),
        &CompareOptions::default(),
    )
    .unwrap();
    let code = |name: &str| {
        report
            .inputs
            .iter()
            .find(|input| input.name == name)
            .unwrap()
            .set_apart
    };
    assert_eq!(code("other.json"), Some(SetApartCode::WrongDocument));
    assert_eq!(code("nothing.json"), Some(SetApartCode::Unreadable));
    // model-a.json and its copy have the same JSON: the one named first in
    // name order stays.
    assert_eq!(code("model-a.json"), Some(SetApartCode::Duplicate));
    assert_eq!(code("copy-of-a.json"), None);
    // One input left: nothing is compared, nothing queued.
    assert_eq!(report.summary.compared, 1);
    assert_eq!(report.summary.review, 0);
    assert!(report.findings().next().is_none());
    assert!(!report.notes.is_empty());
}

#[test]
fn the_report_and_the_review_queue_match_their_schemas() {
    let schemas = schemas();
    for names in [
        &[
            "model-a.json",
            "model-b.json",
            "model-c.json",
            "model-d-v2.json",
        ][..],
        &["answer-a.json", "answer-b.json"][..],
    ] {
        let report = run(names, &CompareOptions::default());
        let value = serde_json::to_value(&report).unwrap();
        assert_eq!(
            schemas.check("annotation-comparison.schema.json", &value),
            Vec::<String>::new()
        );
        let review = serde_json::to_value(compare::review_set(&report)).unwrap();
        assert_eq!(
            schemas.check("annotation.schema.json", &review),
            Vec::<String>::new()
        );
    }
    let on_disk =
        std::fs::read_to_string(schemas.root.join("annotation-comparison.schema.json")).unwrap();
    assert_eq!(compare::REPORT_SCHEMA, on_disk);
}

#[test]
fn the_review_queue_is_undecided_and_a_persons_decision_stays_in_the_session() {
    let indexed = document();
    let document = SessionDocument::new(indexed.manifest.clone(), indexed.indexes()).unwrap();
    let report = run(
        &["model-a.json", "model-b.json"],
        &CompareOptions::default(),
    );
    let review = compare::review_set(&report);
    assert_eq!(review.annotations.len(), report.summary.review);
    assert!(review.annotations.iter().all(|annotation| {
        annotation.review.status == ReviewStatus::NeedsReview
            && annotation.review.requires_review
            && annotation.review.history.is_empty()
    }));
    // Nothing that agreed is in it.
    assert!(report.agree.iter().all(|finding| finding.review.is_empty()));
    // The two sides of a disagreement name each other.
    let disagreement = &report.disagree[0];
    let first = review.get(&disagreement.review[0]).unwrap();
    assert_eq!(first.conflicts_with, [disagreement.review[1].clone()]);
    assert_eq!(first.origin.model.as_deref(), Some("fake-model-a"));

    let mut session = DocumentSession::open(
        &document,
        OpenOptions {
            session_id: "s-compare".into(),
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
    let commands = compare::review_commands(&report, &session).unwrap();
    assert_eq!(commands.len(), report.summary.review);
    for command in &commands {
        let outcome = session.apply(command, Some(&document));
        assert_eq!(outcome.status, OutcomeStatus::Applied, "{outcome:?}");
    }
    assert!(
        session
            .annotations
            .annotations
            .iter()
            .all(|annotation| annotation.review.status == ReviewStatus::NeedsReview)
    );
    assert!(session.decisions.is_empty());

    // A person rejects model b's side of the disagreement.
    let rejected = disagreement.review[1].clone();
    let outcome = session.apply(
        &Command {
            schema_version: "1.0".into(),
            request_id: "person-1".into(),
            session_id: session.session_id.clone(),
            document_id: session.source.document_id.clone(),
            expected_revision: Some(session.annotations.revision),
            expected_display_revision: Some(session.display.display_revision.clone()),
            actor: Some(Actor {
                id: "reviewer".into(),
                kind: ActorKind::Person,
            }),
            at: Some("2026-12-13T10:00:00Z".into()),
            action: Action::Reject {
                annotation_id: rejected.clone(),
                note: None,
            },
        },
        Some(&document),
    );
    assert_eq!(outcome.status, OutcomeStatus::Applied, "{outcome:?}");

    // Comparing again and queueing again leaves the decision as it is.
    let again = compare::review_commands(&report, &session).unwrap();
    for command in &again {
        let outcome = session.apply(command, Some(&document));
        assert_eq!(outcome.status, OutcomeStatus::Applied, "{outcome:?}");
    }
    assert_eq!(
        session.annotations.get(&rejected).unwrap().review.status,
        ReviewStatus::Rejected
    );
    assert_eq!(session.decisions.len(), 1);
    assert_eq!(session.decisions[0].annotation_id, rejected);
    assert!(
        session
            .annotations
            .annotations
            .iter()
            .filter(|annotation| annotation.id != rejected)
            .all(|annotation| annotation.review.status == ReviewStatus::NeedsReview)
    );

    // A session on another revision is refused.
    let mut stale = session.clone();
    stale.source.source_sha256 = REVISION_2.into();
    assert!(compare::review_commands(&report, &stale).is_err());
}

#[test]
fn the_overlay_colours_each_finding_by_its_group() {
    let indexed = document();
    let report = run(
        &["model-a.json", "model-b.json"],
        &CompareOptions::default(),
    );
    let svg = compare::overlay(
        &report,
        &indexed.manifest,
        &indexed.indexes(),
        "page-0001",
        None,
    )
    .unwrap();
    assert_eq!(svg.matches("<g data-annotation-id=\"cmp-").count(), 10);
    for (color, count) in [("#1a7f37", 4), ("#cf222e", 2), ("#9a6700", 4)] {
        assert_eq!(
            svg.matches(&format!("stroke=\"{color}\" stroke-dasharray"))
                .count(),
            count,
            "{color}"
        );
    }
    assert!(svg.contains("disagree: fake-model-b: error"));
    // With the page under it.
    let page_svg = indexed.pages[0].svg.clone().unwrap();
    let composed = compare::overlay(
        &report,
        &indexed.manifest,
        &indexed.indexes(),
        "page-0001",
        Some(page_svg.as_bytes()),
    )
    .unwrap();
    assert!(composed.contains("<image id=\"docsvg-page\""));
    assert!(
        compare::overlay(
            &report,
            &indexed.manifest,
            &indexed.indexes(),
            "page-0009",
            None
        )
        .is_err()
    );
}

#[test]
fn the_command_line_compares_in_any_order_and_writes_the_review_queue() {
    let folder = tempfile::tempdir().unwrap();
    let docsvg = env!("CARGO_BIN_EXE_docsvg");
    let names = [
        "model-a.json",
        "model-b.json",
        "model-c.json",
        "model-d-v2.json",
    ];
    let paths: Vec<PathBuf> = names.iter().map(|name| fixtures().join(name)).collect();
    let mut outputs = Vec::new();
    for order in [[0, 1, 2, 3], [3, 2, 1, 0], [2, 0, 3, 1]] {
        let output = Process::new(docsvg)
            .args(["annotate", "compare"])
            .args(order.iter().map(|&k| &paths[k]))
            .arg("--input")
            .arg(document_path())
            .arg("--json")
            .output()
            .unwrap();
        // Something is left for a person.
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        outputs.push(output.stdout);
    }
    assert!(outputs.iter().all(|output| *output == outputs[0]));
    let report: Value = serde_json::from_slice(&outputs[0]).unwrap();
    assert_eq!(report["report"], "document-svg/annotation-comparison");
    assert_eq!(report["summary"]["disagree"], 1);

    let review = folder.path().join("review.json");
    let overlay = folder.path().join("overlay");
    let output = Process::new(docsvg)
        .args(["annotate", "compare"])
        .args(&paths[..2])
        .arg("--input")
        .arg(document_path())
        .arg("--review")
        .arg(&review)
        .arg("--overlay")
        .arg(&overlay)
        .arg("--iou")
        .arg("0.5")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.contains("2 agree, 1 disagree, 4 only in some inputs"),
        "{text}"
    );
    assert!(text.contains("no majority"), "{text}");
    assert_eq!(read(&review)["annotations"].as_array().unwrap().len(), 6);
    let drawn = std::fs::read_to_string(overlay.join("page-0001.svg")).unwrap();
    assert!(drawn.contains("#cf222e"));

    // A threshold out of range is refused.
    let output = Process::new(docsvg)
        .args(["annotate", "compare"])
        .arg(&paths[0])
        .arg(fixtures().join("model-c.json"))
        .arg("--input")
        .arg(document_path())
        .args(["--iou", "1.5"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("iou"));
}
