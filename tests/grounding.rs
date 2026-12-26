//! Grounded answers checked against their documents without any model:
//! the fake answers in tests/fixtures/grounding (written by
//! scripts/generate-grounding-fixtures.py), the PDF report of the SDK
//! fixtures, the JSON Schemas and the command line.

use std::path::{Path, PathBuf};
use std::process::Command;

use document_svg::ConvertOptions;
use document_svg::sdk::grounding::{
    self, CitationStatus, ClaimStatus, GroundedAnswer, GroundingReport, MatchLevel, ReportStatus,
};
use document_svg::sdk::{self, IndexOptions, IndexedDocument, ResolutionStatus};
use serde_json::{Value, json};

#[path = "support/json_schema.rs"]
mod json_schema;
use json_schema::Schemas;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/grounding")
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn expected() -> Value {
    read(&fixtures().join("expected.json"))
}

fn index(path: &Path, document_id: &str) -> IndexedDocument {
    sdk::index_path(
        path,
        &ConvertOptions::default(),
        IndexOptions {
            document_id: Some(document_id.into()),
            include_svg: true,
            ..IndexOptions::default()
        },
    )
    .unwrap()
}

fn answer(name: &str) -> GroundedAnswer {
    serde_json::from_value(read(&fixtures().join(name))).unwrap()
}

fn verify_fixture(name: &str) -> (GroundedAnswer, IndexedDocument, GroundingReport) {
    let expected = expected();
    let document = expected["documents"][name].as_str().unwrap();
    let answer = answer(name);
    let indexed = index(&fixtures().join(document), &answer.document.document_id);
    let report = grounding::verify(&answer, &indexed.manifest, &indexed.indexes());
    (answer, indexed, report)
}

fn schemas() -> Schemas {
    Schemas {
        root: Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/1.0"),
    }
}

#[test]
fn the_fixture_documents_are_the_ones_the_answers_were_written_for() {
    // The answers name the documents' SHA-256; a changed document must be
    // regenerated with scripts/generate-grounding-fixtures.py.
    for (name, document) in expected()["documents"].as_object().unwrap() {
        let answer = answer(name);
        let bytes = std::fs::read(fixtures().join(document.as_str().unwrap())).unwrap();
        let sha = sdk::manifest::sha256_hex(&bytes);
        assert_eq!(
            answer.document.revision.as_deref(),
            Some(sha.as_str()),
            "{name}"
        );
    }
}

#[test]
fn every_claim_of_every_fake_answer_gets_its_expected_status() {
    let expected = expected();
    for (name, claims) in expected["claims"].as_object().unwrap() {
        let (answer, _, report) = verify_fixture(name);
        let statuses: Vec<(String, String)> = report
            .claims
            .iter()
            .map(|claim| (claim.id.clone(), claim.status.name().to_string()))
            .collect();
        let wanted: Vec<(String, String)> = claims
            .as_object()
            .unwrap()
            .iter()
            .map(|(id, status)| (id.clone(), status.as_str().unwrap().to_string()))
            .collect();
        assert_eq!(statuses.len(), answer.claims.len(), "{name}");
        for pair in &wanted {
            assert!(
                statuses.contains(pair),
                "{name}: wanted {pair:?}, got {statuses:?}"
            );
        }
        assert_eq!(statuses.len(), wanted.len(), "{name}");
    }
}

#[test]
fn quotes_are_found_through_line_breaks_full_width_digits_and_table_cells() {
    let (answer, _, report) = verify_fixture("answers/estimate-mixed.json");
    let evidence = |id: &str| report.claim(id).unwrap().evidence[0].clone();

    // A quote across a line break, in half-width digits where the document
    // has full-width ones: found at the nfkc level, reported in the
    // document's own words, the answer's quote left as it was.
    let wrapped = evidence("wrapped-line");
    assert_eq!(wrapped.match_level, Some(MatchLevel::Nfkc));
    assert_eq!(
        wrapped.document_text.as_deref(),
        Some("本見積の有\n効期限は発行日から３０日間です")
    );
    assert_eq!(
        wrapped.quote.as_deref(),
        Some("本見積の有効期限は発行日から30日間です")
    );
    assert_eq!(wrapped.element_ids, ["p_1_37", "p_1_38"]);
    let quoted = &answer
        .claims
        .iter()
        .find(|c| c.id == "wrapped-line")
        .unwrap()
        .citations[0];
    assert_eq!(
        quoted.quote.as_ref().unwrap().exact,
        "本見積の有効期限は発行日から30日間です"
    );

    let full_width = evidence("full-width");
    assert_eq!(full_width.match_level, Some(MatchLevel::Nfkc));
    assert_eq!(
        full_width.document_text.as_deref(),
        Some("納期は受注後４５日以内")
    );

    // A table cell, named by its element id.
    let cell = evidence("table-cell");
    assert_eq!(cell.match_level, Some(MatchLevel::Exact));
    assert_eq!(cell.element_ids, ["tbl_cell_1_29"]);
    assert_eq!(cell.page, Some(1));
    let bbox = cell.bbox.unwrap();
    assert!(bbox.y > 300.0 && bbox.y < 360.0, "{bbox:?}");

    // An element without a quote is evidence for what it holds.
    let element = evidence("element-only");
    assert_eq!(element.document_text.as_deref(), Some("2 台"));

    // A quote of a number does not match inside a longer one.
    let sum = report.claim("bad-sum").unwrap();
    assert_eq!(sum.evidence.len(), 4);
    assert_eq!(sum.evidence[3].document_text.as_deref(), Some("48,000 円"));
    assert_eq!(sum.evidence[3].element_ids, ["tbl_cell_1_30"]);
    let computation = sum.computation.as_ref().unwrap();
    assert_eq!(computation.computed, Some(3_448_000.0));
    assert_eq!(computation.stated, 3_500_000.0);
}

#[test]
fn what_is_not_found_is_dropped_with_its_reason_and_never_moved() {
    let (_, _, report) = verify_fixture("answers/estimate-mixed.json");
    let claim = |id: &str| report.claim(id).unwrap().clone();

    let wrong_page = claim("wrong-page");
    assert!(wrong_page.evidence.is_empty());
    let dropped = &wrong_page.dropped[0];
    assert_eq!(dropped.status, CitationStatus::WrongPage);
    assert_eq!(dropped.page_id.as_deref(), Some("page-0001"));
    assert_eq!(dropped.found_on.len(), 1);
    assert_eq!(dropped.found_on[0].page_id, "page-0002");
    assert_eq!(
        dropped.found_on[0].document_text,
        "保証期間は引渡し後 1 年間とする。"
    );

    let ambiguous = claim("ambiguous");
    assert_eq!(ambiguous.dropped[0].status, CitationStatus::Ambiguous);
    assert_eq!(ambiguous.dropped[0].candidates.len(), 2);

    // One of two citations is invented: the claim is not supported, the
    // found citation is kept as evidence and the other dropped.
    let half = claim("half-cited");
    assert_eq!(half.status, ClaimStatus::QuoteNotFound);
    assert_eq!(half.evidence.len(), 1);
    assert_eq!(half.dropped.len(), 1);
    assert_eq!(half.dropped[0].path, "citations[1]");

    let renumbered = claim("number-changed");
    assert_eq!(renumbered.values[0].value, 12_000.0);
    assert_eq!(
        renumbered.values[0].status,
        grounding::model::ValueStatus::NumberMissing
    );
    let unit = claim("wrong-unit");
    assert_eq!(
        unit.values[0].status,
        grounding::model::ValueStatus::UnitMissing
    );
    assert_eq!(claim("inferred").status, ClaimStatus::InferredOnly);
    assert_eq!(claim("inferred").evidence.len(), 1);

    assert_eq!(report.status, ReportStatus::Unsupported);
    assert_eq!(report.summary.claims, 26);
    assert_eq!(report.summary.supported, 9);
    assert_eq!(report.summary.inferred_only, 1);
    assert_eq!(report.summary.unsupported, 16);
    assert!(report.meaning.contains("does not mean the claim is true"));
    assert_eq!(report.normalization.levels.len(), 4);
}

#[test]
fn an_answer_made_on_another_revision_is_stale_and_abstaining_is_an_answer() {
    let answer = answer("answers/estimate-mixed.json");
    let v2 = index(
        &fixtures().join("documents/estimate-v2.md"),
        "fixture-estimate",
    );
    let report = grounding::verify(&answer, &v2.manifest, &v2.indexes());
    for claim in &report.claims {
        if claim.id == "uncited" {
            assert_eq!(claim.status, ClaimStatus::Uncited);
        } else if claim.id == "other-document" {
            assert_eq!(claim.status, ClaimStatus::WrongDocument);
        } else if claim.id == "old-revision" {
            // Its citation names the second revision, where 1,300 is.
            assert_eq!(claim.status, ClaimStatus::Supported);
        } else {
            assert_eq!(claim.status, ClaimStatus::StaleRevision, "{}", claim.id);
        }
    }
    // Without a revision the quotes are looked for on the new text: the
    // changed price is gone, the unchanged one still there.
    let mut unpinned = answer.clone();
    unpinned.document.revision = None;
    let report = grounding::verify(&unpinned, &v2.manifest, &v2.indexes());
    assert_eq!(
        report.claim("table-cell").unwrap().status,
        ClaimStatus::QuoteNotFound
    );
    assert_eq!(
        report.claim("old-revision").unwrap().status,
        ClaimStatus::Supported
    );
    assert_eq!(
        report.claim("full-width").unwrap().status,
        ClaimStatus::Supported
    );

    let (_, _, abstained) = verify_fixture("answers/estimate-abstain.json");
    assert_eq!(abstained.status, ReportStatus::Abstained);
    assert!(abstained.claims.is_empty());
}

#[test]
fn cited_integers_do_not_inherit_formula_tolerance() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("amounts.svg");
    std::fs::write(
        &input,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="220">
        <text x="10" y="20">1,000,000,000 円</text>
        <text x="10" y="45">45,046,256,440 円</text>
        <text x="10" y="70">−2,000,000,000 円</text>
        <text x="10" y="95">9007199254740991 円</text>
        <text x="10" y="120">9007199254740993 円</text>
        <text x="10" y="145">0.1 kg</text>
        <text x="10" y="170">0.2 kg</text>
    </svg>"#,
    )
    .unwrap();
    let doc = index(&input, "amounts");
    let cite = |quote: &str| json!({"page":1,"quote":{"exact":quote}});
    let claim = |id: &str, quote: &str, value: i64| {
        json!({
            "id":id,"kind":"quoted","text":format!("{value} 円"),
            "citations":[cite(quote)],"values":[{"value":value,"unit":"円"}]
        })
    };
    let billion = "1,000,000,000 円";
    let amount = "45,046,256,440 円";
    let mut inconsistent = claim("text", billion, 1_000_000_000);
    inconsistent["text"] = json!("1,000,000,001 円");
    let answer:GroundedAnswer=serde_json::from_value(json!({
        "schemaVersion":"1.0","document":{"documentId":"amounts"},
        "claims":[
            claim("ok",billion,1_000_000_000),
            claim("off",billion,1_000_000_001),
            inconsistent,
            claim("large",amount,45_046_256_440),
            claim("off45",amount,45_046_256_485),
            claim("off46",amount,45_046_256_486),
            claim("negative","−2,000,000,000 円",-2_000_000_000),
            claim("off-negative","−2,000,000,000 円",-1_999_999_999),
            claim("limit","9007199254740991 円",9_007_199_254_740_991),
            claim("unsafe","9007199254740993 円",9_007_199_254_740_992),
            {"id":"input","kind":"computed","text":"total","computation":{
                "formula":"x + 1","inputs":[{"name":"x","value":1_000_000_001,"citation":cite(billion)}],
                "result":{"value":1_000_000_002}}},
            {"id":"decimal","kind":"computed","text":"0.3 kg","computation":{
                "formula":"x + y","inputs":[
                    {"name":"x","value":0.1,"unit":"kg","citation":cite("0.1 kg")},
                    {"name":"y","value":0.2,"unit":"kg","citation":cite("0.2 kg")}],
                "result":{"value":0.3}}}
        ]
    })).unwrap();
    let report = grounding::verify(&answer, &doc.manifest, &doc.indexes());
    for id in [
        "off",
        "text",
        "off45",
        "off46",
        "off-negative",
        "unsafe",
        "input",
    ] {
        let result = report.claim(id).unwrap();
        assert_eq!(
            result.status,
            ClaimStatus::NumberMismatch,
            "{id}: {result:?}"
        );
    }
    assert!(
        report.claim("unsafe").unwrap().reasons[0]
            .message
            .contains("safe integer range")
    );
    let kept = grounding::kept_answer(&answer, &report);
    assert_eq!(
        kept.claims
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>(),
        ["ok", "large", "negative", "limit", "decimal"]
    );
}

#[test]
fn a_previous_measurement_does_not_supply_the_next_numbers_unit() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="110">
        <text x="10" y="20">10 kg 20</text>
        <text x="10" y="50">2026年5月1日</text>
        <text x="10" y="80">￥1,200</text>
    </svg>"#;
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("measurements.svg");
    std::fs::write(&input, svg).unwrap();
    let doc = index(&input, "measurements");
    let claim = |id: &str, quote: &str, value: u32, unit: &str| {
        json!({
            "id": id, "kind": "quoted", "text":format!("{value} {unit}"),
            "values":[{"value":value,"unit":unit}],
            "citations":[{"page":1,"quote":{"exact":quote}}]
        })
    };
    let answer: GroundedAnswer = serde_json::from_value(json!({
        "schemaVersion":"1.0", "document":{"documentId":doc.manifest.document_id},
        "claims":[
            claim("mass", "10 kg 20",10,"kg"),
            claim("borrowed", "10 kg 20",20,"kg"),
            claim("month", "2026年5月1日",5,"月"),
            claim("as-year", "2026年5月1日",5,"年"),
            claim("as-month", "2026年5月1日",1,"月"),
            claim("yen", "￥1,200",1200,"¥")
        ]
    }))
    .unwrap();
    let report = grounding::verify(&answer, &doc.manifest, &doc.indexes());
    for id in ["borrowed", "as-year", "as-month"] {
        let claim = report.claim(id).unwrap();
        assert_eq!(claim.status, ClaimStatus::UnitMismatch);
        assert_eq!(claim.evidence[0].match_level, Some(MatchLevel::Exact));
    }
    let kept = grounding::kept_answer(&answer, &report);
    assert_eq!(
        kept.claims
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>(),
        ["mass", "month", "yen"]
    );
}

#[test]
fn a_pdf_report_is_checked_against_its_revisions() {
    let sdk_fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sdk/documents");
    let v1 = index(&sdk_fixtures.join("report-v1.pdf"), "fixture-report");
    let v2 = index(&sdk_fixtures.join("report-v2.pdf"), "fixture-report");
    let answer: GroundedAnswer = serde_json::from_value(json!({
        "schemaVersion": "1.0",
        "document": {"documentId": "fixture-report", "revision": v1.manifest.source_sha256},
        "claims": [
            {"id": "valve", "text": "Valve V-101 is leaking.", "kind": "quoted",
             "citations": [{"page": 1, "quote": {"exact": "Valve V-101: leaking"}}]},
            {"id": "total", "text": "There are 2 findings.", "kind": "quoted",
             "citations": [{"page": 1, "quote": {"exact": "Total findings: 2"}}],
             "values": [{"value": 2}]}
        ]
    }))
    .unwrap();
    let on_v1 = grounding::verify(&answer, &v1.manifest, &v1.indexes());
    assert_eq!(on_v1.status, ReportStatus::Supported, "{on_v1:#?}");
    let on_v2 = grounding::verify(&answer, &v2.manifest, &v2.indexes());
    assert!(
        on_v2
            .claims
            .iter()
            .all(|claim| claim.status == ClaimStatus::StaleRevision)
    );
    let mut unpinned = answer.clone();
    unpinned.document.revision = None;
    let on_v2 = grounding::verify(&unpinned, &v2.manifest, &v2.indexes());
    assert_eq!(
        on_v2.claim("valve").unwrap().status,
        ClaimStatus::QuoteNotFound
    );
    // The second revision repeats the line.
    assert_eq!(on_v2.claim("total").unwrap().status, ClaimStatus::Ambiguous);
}

#[test]
fn kept_claims_become_annotations_that_resolve() {
    let (answer, indexed, report) = verify_fixture("answers/estimate-mixed.json");
    let kept = grounding::kept_answer(&answer, &report);
    let ids: Vec<&str> = kept.claims.iter().map(|claim| claim.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "table-cell",
            "wrapped-line",
            "full-width",
            "date",
            "element-only",
            "computed",
            "prefix",
            "element-narrows",
            "box",
            "inferred"
        ]
    );
    assert_eq!(kept.answer, answer.answer);
    let again = grounding::verify(&kept, &indexed.manifest, &indexed.indexes());
    assert_eq!(again.status, ReportStatus::Supported);

    let set = grounding::evidence_annotations(&answer, &report, &indexed.manifest);
    assert_eq!(set.annotations.len(), 11);
    let value = serde_json::to_value(&set).unwrap();
    assert_eq!(
        schemas().check("annotation.schema.json", &value),
        Vec::<String>::new()
    );
    let validation = sdk::validate(&value, Some(&indexed.manifest), &indexed.indexes());
    assert_eq!(validation.errors, 0, "{validation:#?}");
    let resolutions = sdk::resolve_all(&set, &indexed.manifest, &indexed.indexes());
    assert!(
        resolutions
            .iter()
            .all(|resolution| resolution.status == ResolutionStatus::Resolved),
        "{resolutions:#?}"
    );
}

#[test]
fn answers_and_reports_match_their_schemas() {
    let schemas = schemas();
    for name in expected()["documents"].as_object().unwrap().keys() {
        let value = read(&fixtures().join(name));
        assert_eq!(
            schemas.check("grounded-answer.schema.json", &value),
            Vec::<String>::new(),
            "{name}"
        );
        let (_, _, report) = verify_fixture(name);
        let report = serde_json::to_value(&report).unwrap();
        assert_eq!(
            schemas.check("grounding-report.schema.json", &report),
            Vec::<String>::new(),
            "{name}"
        );
    }
    let strict = read(&fixtures().join("answers/estimate-strict.json"));
    assert_eq!(
        schemas.check("grounded-answer.strict.schema.json", &strict),
        Vec::<String>::new()
    );
    // The full answer is not in the strict shape: fields are left out.
    let full = read(&fixtures().join("answers/estimate-mixed.json"));
    assert!(
        !schemas
            .check("grounded-answer.strict.schema.json", &full)
            .is_empty()
    );
    // A computed claim needs its computation; a quote needs its words.
    let mut broken = strict.clone();
    broken["claims"][1]["computation"] = Value::Null;
    assert!(
        !schemas
            .check("grounded-answer.schema.json", &broken)
            .is_empty()
    );
    let mut broken = full.clone();
    broken["claims"][0]["citations"][0]["quote"]["exact"] = json!("");
    assert!(
        !schemas
            .check("grounded-answer.schema.json", &broken)
            .is_empty()
    );
    // The schemas the crate carries are the files.
    for (embedded, file) in [
        (grounding::ANSWER_SCHEMA, "grounded-answer.schema.json"),
        (
            grounding::STRICT_ANSWER_SCHEMA,
            "grounded-answer.strict.schema.json",
        ),
        (grounding::REPORT_SCHEMA, "grounding-report.schema.json"),
    ] {
        let on_disk = std::fs::read_to_string(schemas.root.join(file)).unwrap();
        assert_eq!(embedded, on_disk, "{file}");
    }
}

/// Structured Outputs in strict mode wants every property required, no
/// additional properties and only plain keywords. Whether a given model
/// accepts the schema is not verified here.
#[test]
fn the_strict_schema_keeps_to_strict_mode_rules() {
    fn walk(node: &Value, path: &str) {
        match node {
            Value::Object(map) => {
                for keyword in [
                    "oneOf",
                    "anyOf",
                    "allOf",
                    "not",
                    "pattern",
                    "minLength",
                    "maxLength",
                    "minItems",
                    "maxItems",
                    "minimum",
                    "maximum",
                    "format",
                ] {
                    assert!(!map.contains_key(keyword), "{path}: {keyword}");
                }
                if let Some(properties) = map.get("properties").and_then(Value::as_object) {
                    let mut required: Vec<&str> = map["required"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|key| key.as_str().unwrap())
                        .collect();
                    required.sort_unstable();
                    let mut keys: Vec<&str> = properties.keys().map(String::as_str).collect();
                    keys.sort_unstable();
                    assert_eq!(required, keys, "{path}");
                    assert_eq!(map["additionalProperties"], json!(false), "{path}");
                }
                for (key, value) in map {
                    walk(value, &format!("{path}.{key}"));
                }
            }
            Value::Array(items) => {
                for item in items {
                    walk(item, path);
                }
            }
            _ => {}
        }
    }
    let schema: Value = serde_json::from_str(grounding::STRICT_ANSWER_SCHEMA).unwrap();
    assert_eq!(schema["type"], "object");
    walk(&schema, "$");
}

#[test]
fn verification_is_deterministic_and_the_same_from_a_written_manifest() {
    let (answer, indexed, report) = verify_fixture("answers/estimate-mixed.json");
    let again = grounding::verify(&answer, &indexed.manifest, &indexed.indexes());
    assert_eq!(
        serde_json::to_string(&report).unwrap(),
        serde_json::to_string(&again).unwrap()
    );
    let folder = tempfile::tempdir().unwrap();
    let output = folder.path().join("anchors");
    sdk::manifest::write_indexed(&indexed, &output).unwrap();
    let (manifest, indexes) = sdk::manifest::read_indexed(&output.join("manifest.json")).unwrap();
    let from_files = grounding::verify(&answer, &manifest, &indexes);
    // The written element index rounds boxes; everything else is the same.
    type Place = (String, String, Vec<Option<[usize; 2]>>);
    let places = |report: &GroundingReport| -> Vec<Place> {
        report
            .claims
            .iter()
            .map(|claim| {
                (
                    claim.id.clone(),
                    claim.status.name().to_string(),
                    claim
                        .evidence
                        .iter()
                        .map(|citation| citation.text_range)
                        .collect(),
                )
            })
            .collect()
    };
    assert_eq!(places(&report), places(&from_files));
    assert_eq!(report.summary, from_files.summary);
}

#[test]
fn malformed_answers_are_reported_not_guessed() {
    let indexed = index(
        &fixtures().join("documents/estimate-v1.md"),
        "fixture-estimate",
    );
    let indexes = indexed.indexes();
    let report = grounding::verify_value(&json!({"claims": "no"}), &indexed.manifest, &indexes);
    assert_eq!(report.status, ReportStatus::Invalid);
    assert!(
        report.issues[0]
            .message
            .starts_with("not a grounded answer")
    );

    let mut value = read(&fixtures().join("answers/estimate-strict.json"));
    value["schemaVersion"] = json!("2.0");
    let report = grounding::verify_value(&value, &indexed.manifest, &indexes);
    assert_eq!(report.status, ReportStatus::Invalid);

    let report = grounding::verify_value(
        &json!({
            "schemaVersion": "1.0",
            "document": {"documentId": "fixture-estimate"},
            "claims": [
                {"id": "a", "text": "x", "kind": "quoted", "citations": [{"quote": {"exact": "仕様書"}}]},
                {"id": "b", "text": "x", "kind": "quoted", "citations": [{"pageId": "page-0002", "page": 1, "quote": {"exact": "仕様書"}}]},
                {"id": "c", "text": "x", "kind": "quoted", "citations": [{"page": 1}]},
                {"id": "d", "text": "x", "kind": "quoted", "citations": [{"page": 1, "quote": {"exact": "  "}}]},
                {"id": "e", "text": "x", "kind": "computed", "citations": []},
                {"id": "f", "text": "1 + 1 = 3", "kind": "computed", "citations": [],
                 "computation": {"formula": "a + ", "inputs": [{"name": "a", "value": 1, "citation": {"page": 1, "quote": {"exact": "1 式"}, "elementIds": ["tbl_cell_1_18"]}}], "result": {"value": 3}}},
                {"id": "a", "text": "x", "kind": "inferred", "citations": []}
            ]
        }),
        &indexed.manifest,
        &indexes,
    );
    let statuses: Vec<&str> = report
        .claims
        .iter()
        .map(|claim| claim.status.name())
        .collect();
    assert_eq!(
        statuses,
        [
            "invalid",
            "invalid",
            "invalid",
            "invalid",
            "invalid",
            "invalid",
            "inferred_only"
        ]
    );
    assert_eq!(report.issues.len(), 1, "{:?}", report.issues);
    assert!(report.issues[0].message.contains("also the id"));
}

#[test]
fn the_command_line_verifies_keeps_and_draws_the_evidence() {
    let folder = tempfile::tempdir().unwrap();
    let docsvg = env!("CARGO_BIN_EXE_docsvg");
    let output = Command::new(docsvg)
        .args(["annotate", "verify-answer"])
        .arg(fixtures().join("answers/estimate-mixed.json"))
        .arg("--input")
        .arg(fixtures().join("documents/estimate-v1.md"))
        .arg("--json")
        .arg("--kept")
        .arg(folder.path().join("kept.json"))
        .arg("--annotations")
        .arg(folder.path().join("evidence.json"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], "unsupported");
    assert_eq!(report["summary"]["supported"], 9);

    // Index once, then check the kept answer against the written manifest.
    let anchors = folder.path().join("anchors");
    let status = Command::new(docsvg)
        .arg("manifest")
        .arg(fixtures().join("documents/estimate-v1.md"))
        .args(["--document-id", "fixture-estimate", "--output"])
        .arg(&anchors)
        .output()
        .unwrap();
    assert!(status.status.success(), "{status:?}");
    let output = Command::new(docsvg)
        .args(["annotate", "verify-answer"])
        .arg(folder.path().join("kept.json"))
        .arg("--manifest")
        .arg(anchors.join("manifest.json"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("wrapped-line supported"), "{text}");
    assert!(text.contains("matched at level nfkc"), "{text}");
    assert!(text.contains("does not mean the claim is true"), "{text}");

    let overlay = folder.path().join("overlay.svg");
    let output = Command::new(docsvg)
        .args(["annotate", "overlay"])
        .arg(folder.path().join("evidence.json"))
        .arg("--manifest")
        .arg(anchors.join("manifest.json"))
        .args(["--page", "page-0001", "--output"])
        .arg(&overlay)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let svg = std::fs::read_to_string(&overlay).unwrap();
    assert!(svg.contains("table-cell-evidence-1"), "{svg}");

    let output = Command::new(docsvg)
        .args(["annotate", "answer-schema", "--strict"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        grounding::STRICT_ANSWER_SCHEMA
    );
    let output = Command::new(docsvg)
        .args(["annotate", "verify-answer"])
        .arg(fixtures().join("answers/estimate-abstain.json"))
        .arg("--input")
        .arg(fixtures().join("documents/estimate-v1.md"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .starts_with("abstained")
    );
}

#[test]
fn quotes_cannot_bridge_uncited_text_elements() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("lines.svg");
    std::fs::write(
        &input,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="220" height="160">
            <text x="10" y="20">上段</text>
            <text x="10" y="70">中</text>
            <text x="10" y="120">下段</text>
        </svg>"#,
    )
    .unwrap();
    let indexed = index(&input, "lines");
    let indexes = indexed.indexes();
    let ids: Vec<_> = indexes[0]
        .elements
        .iter()
        .filter(|e| e.text_range.is_some())
        .map(|e| e.element_id.as_str())
        .collect();
    let [a, b, c] = ids[..] else {
        panic!("expected three text elements")
    };
    let claim = |id: &str, exact: &str, elements: &[&str]| {
        json!({
            "id":id, "kind":"quoted", "text":exact,
            "citations":[{"page":1, "quote":{"exact":exact}, "elementIds":elements}]
        })
    };
    let answer = json!({
        "schemaVersion":"1.0", "answerStatus":"answered",
        "document":{"documentId":"lines", "revision":indexed.manifest.source_sha256},
        "claims":[
            claim("gap","中",&[a,c]),
            claim("skipped","段\n中\n下",&[a,c]),
            claim("partial","上段中",&[a,c]),
            claim("wrapped","段\n中\n下",&[c,a,b]),
            claim("normalized","上段中",&[a,b]),
            claim("unrestricted","中",&[]),
        ]
    });
    let path = dir.path().join("answer.json");
    std::fs::write(&path, answer.to_string()).unwrap();
    let kept = dir.path().join("kept.json");
    let output = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["annotate", "verify-answer"])
        .arg(&path)
        .arg("--input")
        .arg(&input)
        .arg("--json")
        .arg("--kept")
        .arg(&kept)
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let statuses: Vec<_> = report["claims"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["status"].as_str().unwrap())
        .collect();
    assert_eq!(
        statuses,
        [
            "location_mismatch",
            "location_mismatch",
            "location_mismatch",
            "supported",
            "supported",
            "supported"
        ]
    );
    assert_eq!(output.status.code(), Some(1));
    let kept = read(&kept);
    let retained: Vec<_> = kept["claims"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(retained, ["wrapped", "normalized", "unrestricted"]);
}

#[test]
fn quoteless_citations_prove_values_only_with_the_text_they_select() {
    let dir = tempfile::tempdir().unwrap();
    let verify_svg = |name: &str, svg: &str, claims: Value| {
        let input = dir.path().join(format!("{name}.svg"));
        std::fs::write(&input, svg).unwrap();
        let indexed = index(&input, name);
        let ids: Vec<String> = indexed.indexes()[0]
            .elements
            .iter()
            .filter(|e| e.text_range.is_some())
            .map(|e| e.element_id.clone())
            .collect();
        let claims: Vec<Value> = claims
            .as_array()
            .unwrap()
            .iter()
            .map(|claim| {
                let mut claim = claim.clone();
                let picked: Vec<Value> = claim["picks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|n| json!(ids[n.as_u64().unwrap() as usize]))
                    .collect();
                claim["citations"] = json!([{"page": 1, "elementIds": picked}]);
                claim.as_object_mut().unwrap().remove("picks");
                claim
            })
            .collect();
        let answer: GroundedAnswer = serde_json::from_value(json!({
            "schemaVersion": "1.0", "answerStatus": "answered",
            "document": {"documentId": name, "revision": indexed.manifest.source_sha256},
            "claims": claims
        }))
        .unwrap();
        let report = grounding::verify(&answer, &indexed.manifest, &indexed.indexes());
        (answer, indexed, report)
    };
    let value = |id: &str, picks: &[usize]| {
        json!({"id": id, "kind": "quoted", "text": "12 mm", "picks": picks,
               "values": [{"value": 12, "unit": "mm", "text": "12 mm"}]})
    };

    // Three lines; the middle one holds the value.
    let (answer, indexed, report) = verify_svg(
        "gaps",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="170"><text x="10" y="20">Left</text><text x="10" y="80">12 mm</text><text x="10" y="140">Right</text></svg>"#,
        json!([
            value("around", &[0, 2]),
            value("around-reversed", &[2, 0]),
            value("first", &[0]),
            value("last", &[2]),
            value("target", &[1]),
            value("with-neighbour", &[0, 1]),
            {"id": "shapes-only", "kind": "quoted", "text": "Left and Right", "picks": [0, 2]},
        ]),
    );
    let statuses: Vec<_> = report.claims.iter().map(|c| c.status).collect();
    assert_eq!(
        statuses,
        [
            ClaimStatus::NumberMismatch,
            ClaimStatus::NumberMismatch,
            ClaimStatus::NumberMismatch,
            ClaimStatus::NumberMismatch,
            ClaimStatus::Supported,
            ClaimStatus::Supported,
            ClaimStatus::Supported,
        ],
        "{report:#?}"
    );
    // The unselected middle line is not shown as evidence, and the two
    // separate runs have no single text range.
    for claim in &report.claims[..2] {
        let citation = claim.evidence.iter().chain(&claim.dropped).next().unwrap();
        assert_eq!(citation.document_text.as_deref(), Some("Left\nRight"));
        assert_eq!(citation.text_range, None);
    }
    let shapes = &report.claims[6].evidence[0];
    assert_eq!(shapes.text_range, None);
    assert_eq!(shapes.element_ids.len(), 2);
    // Neighbouring lines are one run, as before.
    let neighbours = &report.claims[5].evidence[0];
    assert_eq!(neighbours.document_text.as_deref(), Some("Left\n12 mm"));
    assert!(neighbours.text_range.is_some());
    // Kept evidence of separate runs points at the elements, which resolve.
    let annotations = grounding::evidence_annotations(&answer, &report, &indexed.manifest);
    let shapes_annotation = annotations
        .annotations
        .iter()
        .find(|a| a.id.starts_with("shapes-only"))
        .unwrap();
    assert_eq!(shapes_annotation.target.selectors.len(), 2);
    for selector in &shapes_annotation.target.selectors {
        let page = &indexed.manifest.pages[0];
        let resolved = sdk::resolve::resolve_selector(selector, page, &indexed.indexes()[0]);
        assert_eq!(resolved.status, ResolutionStatus::Resolved);
    }

    // A number in one element and a unit in another, with text between,
    // do not make "12 mm".
    let (_, _, report) = verify_svg(
        "split",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="170"><text x="10" y="20">12</text><text x="10" y="80">Left</text><text x="10" y="140">mm</text></svg>"#,
        json!([value("number-and-unit", &[0, 2])]),
    );
    assert_eq!(report.claims[0].status, ClaimStatus::UnitMismatch);
}

#[test]
fn a_compound_unit_cannot_be_cut_short_in_a_verified_answer() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("units.svg");
    std::fs::write(
        &input,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="160">
        <text x="10" y="20">35μg/m³</text>
        <text x="10" y="50">23 m²</text>
        <text x="10" y="80">147件/万人</text>
        <text x="10" y="110">40 km</text>
        <text x="10" y="135">/h</text>
        </svg>"#,
    )
    .unwrap();
    let cases = [
        ("35μg/m³", 35, "µg/m3", true),
        ("35μg/m³", 35, "μg", false),
        ("35μg/m³", 35, "μg/m", false),
        ("23 m²", 23, "m²", true),
        ("23 m²", 23, "m", false),
        ("147件/万人", 147, "件/万人", true),
        ("147件/万人", 147, "件", false),
        ("40 km\n/h", 40, "km\n/h", true),
        ("40 km\n/h", 40, "km", false),
    ];
    let claims: Vec<_> = cases
        .iter()
        .enumerate()
        .map(|(i, (quote, value, unit, _))| {
            json!({
                "id":format!("case{i}"), "kind":"quoted", "text":format!("{value} {unit}"),
                "values":[{"value":value,"unit":unit}],
                "citations":[{"page":1,"quote":{"exact":quote}}]
            })
        })
        .collect();
    let answer = dir.path().join("answer.json");
    let kept = dir.path().join("kept.json");
    std::fs::write(
        &answer,
        json!({
            "schemaVersion":"1.0","document":{"documentId":"units"},"claims":claims
        })
        .to_string(),
    )
    .unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["annotate", "verify-answer"])
        .arg(answer)
        .arg("--input")
        .arg(input)
        .arg("--json")
        .arg("--kept")
        .arg(&kept)
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    let retained = read(&kept);
    for (i, (quote, _, unit, valid)) in cases.iter().enumerate() {
        let claim = &report["claims"][i];
        assert_eq!(claim["evidence"][0]["documentText"], *quote);
        assert_eq!(
            claim["status"],
            if *valid { "supported" } else { "unit_mismatch" },
            "{quote}: {unit}"
        );
        assert_eq!(
            retained["claims"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["id"] == claim["id"]),
            *valid
        );
    }
    assert_eq!(result.status.code(), Some(1));
}

#[test]
fn decimal_percentages_support_the_rate_not_the_pieces() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("rates.svg");
    std::fs::write(
        &input,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="130">
        <text x="10" y="20">0,25 %</text>
        <text x="10" y="45">1,5 %</text>
        <text x="10" y="70">1,250 %</text>
        <text x="10" y="95">2,</text><text x="110" y="95">7 %</text>
    </svg>"#,
    )
    .unwrap();
    let doc = index(&input, "rates");
    let cases = [
        ("0,25 %", 0.25, ClaimStatus::Supported),
        ("0,25 %", 25.0, ClaimStatus::NumberMismatch),
        ("0,25 %", 0.0, ClaimStatus::NumberMismatch),
        ("1,5 %", 1.5, ClaimStatus::Supported),
        ("1,5 %", 5.0, ClaimStatus::NumberMismatch),
        ("1,250 %", 1250.0, ClaimStatus::Supported),
        ("2,\n7 %", 2.7, ClaimStatus::NumberMismatch),
        ("2,\n7 %", 7.0, ClaimStatus::Supported),
    ];
    let claims: Vec<_> = cases
        .iter()
        .enumerate()
        .map(|(i, (quote, value, _))| {
            json!({
                "id":format!("rate{i}"), "kind":"quoted", "text":format!("{value} %"),
                "values":[{"value":value,"unit":"%"}],
                "citations":[{"page":1,"quote":{"exact":quote}}]
            })
        })
        .collect();
    let answer: GroundedAnswer = serde_json::from_value(json!({
        "schemaVersion":"1.0","document":{"documentId":"rates"},"claims":claims
    }))
    .unwrap();
    let report = grounding::verify(&answer, &doc.manifest, &doc.indexes());
    for (i, (quote, _, status)) in cases.iter().enumerate() {
        let claim = &report.claims[i];
        assert_eq!(&claim.status, status, "{}", claim.id);
        assert_eq!(claim.evidence[0].document_text.as_deref(), Some(*quote));
        assert_eq!(claim.evidence[0].match_level, Some(MatchLevel::Exact));
    }
    let kept = grounding::kept_answer(&answer, &report);
    assert_eq!(
        kept.claims
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>(),
        ["rate0", "rate3", "rate5", "rate7"]
    );
}

/// A one-page PDF in Helvetica 10 pt with this content stream.
fn pdf_with_content(content: &str) -> Vec<u8> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 220] /Contents 4 0 R \
         /Resources << /Font << /F1 5 0 R >> >> >>"
            .to_string(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_string(),
    ];
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (number, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend(format!("{} 0 obj\n{object}\nendobj\n", number + 1).bytes());
    }
    let xref = pdf.len();
    pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for offset in offsets {
        pdf.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    pdf.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    pdf
}

#[test]
fn a_number_one_pdf_operator_draws_in_pieces_is_read_whole() {
    // The first line is how a kerned "(2,05 %)" is written: the digits are
    // strings of one TJ array, a hundredth of the font size apart, and the
    // unit comes from other operators. The lines under it look alike in
    // the index but are not one number: a column gap and a word space in
    // one array, pieces from separate operators, and a rate of its own.
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("rates.pdf");
    std::fs::write(
        &input,
        pdf_with_content(
            "BT /F1 10 Tf 40 190 Td (taux \\() Tj [(2,) -1.1 (0) -12.3 (5)] TJ ( ) Tj (%\\)) Tj ET\n\
             BT /F1 10 Tf 40 160 Td [(7) -3000 (4)] TJ ( %) Tj ET\n\
             BT /F1 10 Tf 40 130 Td [(6) -280 (8)] TJ ( %) Tj ET\n\
             BT /F1 10 Tf 40 100 Td (3,) Tj (0) Tj (9) Tj ( %) Tj ET\n\
             BT /F1 10 Tf 40 70 Td [(1,) -5 (2) -5 (50)] TJ ( kg) Tj ET\n\
             BT /F1 10 Tf 200 40 Td (5 %) Tj ET",
        ),
    )
    .unwrap();
    let doc = index(&input, "rates");
    let indexes = doc.indexes();
    let page = &indexes[0];
    assert_eq!(
        page.text,
        "taux (\n2,\n0\n5\n \n%)\n7\n4\n %\n6\n8\n %\n3,\n0\n9\n %\n1,\n2\n50\n kg\n5 %"
    );
    let texts: Vec<(&str, &str, bool)> = page
        .elements
        .iter()
        .filter(|element| element.text_range.is_some())
        .map(|element| {
            (
                element.element_id.as_str(),
                element.text.as_deref().unwrap(),
                element.continues_previous_text,
            )
        })
        .collect();
    let continuing: Vec<&str> = texts
        .iter()
        .filter(|(_, _, continues)| *continues)
        .map(|(_, text, _)| *text)
        .collect();
    assert_eq!(continuing, ["0", "5", "2", "50"]);
    // The pieces stay separate elements with their own ranges.
    let id = |position: usize| texts[position].0;
    assert_eq!(page.element(id(1)).unwrap().text_range, Some([7, 9]));
    assert_eq!(page.element(id(3)).unwrap().text_range, Some([12, 13]));

    let rate = "2,\n0\n5\n \n%";
    let none: &[&str] = &[];
    let pieces = [id(1), id(2), id(3), id(4), id(5)];
    let tail = [id(3), id(4), id(5)];
    // The quote, the cited elements, the stated value and unit, the verdict.
    type Case<'a> = (Option<&'a str>, &'a [&'a str], f64, &'a str, ClaimStatus);
    let cases: Vec<Case> = vec![
        // The rate is 2,05 %, with the quote and with the elements.
        (Some(rate), none, 2.05, "%", ClaimStatus::Supported),
        (Some(rate), &pieces, 2.05, "%", ClaimStatus::Supported),
        (None, &pieces, 2.05, "%", ClaimStatus::Supported),
        // Its last piece is not 5 %, however it is cited.
        (Some(rate), none, 5.0, "%", ClaimStatus::NumberMismatch),
        (Some(rate), &pieces, 5.0, "%", ClaimStatus::NumberMismatch),
        (None, &pieces, 5.0, "%", ClaimStatus::NumberMismatch),
        (Some("5\n \n%"), none, 5.0, "%", ClaimStatus::NumberMismatch),
        (None, &tail, 5.0, "%", ClaimStatus::NumberMismatch),
        (
            Some("0\n5\n \n%"),
            none,
            5.0,
            "%",
            ClaimStatus::NumberMismatch,
        ),
        (Some("2,\n0"), none, 2.0, "", ClaimStatus::NumberMismatch),
        // Nor are its pieces other numbers.
        (Some(rate), none, 2.0, "", ClaimStatus::NumberMismatch),
        (Some(rate), none, 0.0, "", ClaimStatus::NumberMismatch),
        (Some(rate), none, 205.0, "", ClaimStatus::NumberMismatch),
        // Columns and words of one array are separate readings.
        (Some("7\n4\n %"), none, 4.0, "%", ClaimStatus::Supported),
        (Some("7\n4\n %"), none, 7.0, "", ClaimStatus::Supported),
        (
            Some("7\n4\n %"),
            none,
            74.0,
            "%",
            ClaimStatus::NumberMismatch,
        ),
        (Some("6\n8\n %"), none, 8.0, "%", ClaimStatus::Supported),
        (
            Some("6\n8\n %"),
            none,
            68.0,
            "%",
            ClaimStatus::NumberMismatch,
        ),
        // Pieces of separate operators are not joined on being close.
        (Some("3,\n0\n9\n %"), none, 9.0, "%", ClaimStatus::Supported),
        (
            Some("3,\n0\n9\n %"),
            none,
            3.09,
            "%",
            ClaimStatus::NumberMismatch,
        ),
        // A grouped number in pieces, and a unit after it.
        (
            Some("1,\n2\n50\n kg"),
            none,
            1250.0,
            "kg",
            ClaimStatus::Supported,
        ),
        (
            Some("1,\n2\n50\n kg"),
            none,
            50.0,
            "kg",
            ClaimStatus::NumberMismatch,
        ),
        (
            Some("2\n50\n kg"),
            none,
            250.0,
            "kg",
            ClaimStatus::NumberMismatch,
        ),
        // A rate written on its own elsewhere is still that rate.
        (Some("5 %"), none, 5.0, "%", ClaimStatus::Supported),
    ];
    let claims: Vec<Value> = cases
        .iter()
        .enumerate()
        .map(|(i, (quote, elements, value, unit, _))| {
            let mut citation = json!({"page":1, "elementIds":elements});
            if let Some(quote) = quote {
                citation["quote"] = json!({"exact":quote});
            }
            let mut stated = json!({"value":value});
            if !unit.is_empty() {
                stated["unit"] = json!(unit);
            }
            json!({
                "id":format!("case{i}"), "kind":"quoted", "text":format!("{value} {unit}"),
                "values":[stated], "citations":[citation]
            })
        })
        .collect();
    let answer: GroundedAnswer = serde_json::from_value(json!({
        "schemaVersion":"1.0",
        "document":{"documentId":"rates","revision":doc.manifest.source_sha256},
        "claims":claims
    }))
    .unwrap();
    let report = grounding::verify(&answer, &doc.manifest, &indexes);
    for (i, (quote, _, value, unit, status)) in cases.iter().enumerate() {
        let claim = &report.claims[i];
        assert_eq!(
            &claim.status, status,
            "case{i}: {quote:?} {value} {unit}: {:?}",
            claim.reasons
        );
        // The citation itself is found either way, as the document's own
        // words at the range they have in the index.
        let evidence = &claim.evidence[0];
        assert_eq!(evidence.status, CitationStatus::Found, "case{i}");
        if let Some(quote) = quote {
            assert_eq!(evidence.document_text.as_deref(), Some(*quote), "case{i}");
            assert_eq!(evidence.match_level, Some(MatchLevel::Exact), "case{i}");
        }
    }
    let whole = &report.claims[0].evidence[0];
    assert_eq!(whole.text_range, Some([7, 17]));
    assert_eq!(whole.element_ids, pieces);

    // The same verdicts from the command line, from the PDF and from a
    // written manifest.
    let docsvg = env!("CARGO_BIN_EXE_docsvg");
    let anchors = dir.path().join("anchors");
    let output = Command::new(docsvg)
        .arg("manifest")
        .arg(&input)
        .args(["--document-id", "rates", "--output"])
        .arg(&anchors)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    for (value, code, status, kept) in [(5.0, 1, "number_mismatch", 0), (2.05, 0, "supported", 1)] {
        let answer = dir.path().join(format!("answer-{value}.json"));
        std::fs::write(
            &answer,
            json!({
                "schemaVersion":"1.0",
                "document":{"documentId":"rates","revision":doc.manifest.source_sha256},
                "claims":[{
                    "id":"rate", "kind":"quoted", "text":format!("{value} %"),
                    "citations":[{"page":1, "quote":{"exact":rate}}],
                    "values":[{"value":value, "unit":"%"}]
                }]
            })
            .to_string(),
        )
        .unwrap();
        let from_pdf = ["--input".as_ref(), input.as_os_str()];
        let manifest = anchors.join("manifest.json");
        let from_manifest = ["--manifest".as_ref(), manifest.as_os_str()];
        for source in [from_pdf, from_manifest] {
            let kept_path = dir.path().join("kept.json");
            let output = Command::new(docsvg)
                .args(["annotate", "verify-answer"])
                .arg(&answer)
                .args(source)
                .arg("--json")
                .arg("--kept")
                .arg(&kept_path)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(code), "{value} {source:?}");
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["claims"][0]["status"], status, "{value} {source:?}");
            assert_eq!(
                read(&kept_path)["claims"].as_array().unwrap().len(),
                kept,
                "{value} {source:?}"
            );
        }
    }
}

/// One quoted claim: the quote, the element ids, the box and the value.
type CitedValue<'a> = (Option<&'a str>, Vec<String>, Option<Value>, f64);

/// Verifies one quoted claim per case.
fn verify_cases(
    doc: &IndexedDocument,
    document_id: &str,
    cases: &[CitedValue<'_>],
    options: &grounding::VerifyOptions,
) -> GroundingReport {
    let claims: Vec<Value> = cases
        .iter()
        .enumerate()
        .map(|(i, (quote, elements, bbox, value))| {
            let mut citation = json!({"page":1, "elementIds":elements});
            if let Some(quote) = quote {
                citation["quote"] = json!({"exact":quote});
            }
            if let Some(bbox) = bbox {
                citation["bbox"] = bbox.clone();
            }
            json!({
                "id":format!("case{i}"), "kind":"quoted", "text":"the value",
                "values":[{"value":value}], "citations":[citation]
            })
        })
        .collect();
    let answer: GroundedAnswer = serde_json::from_value(json!({
        "schemaVersion":"1.0",
        "document":{"documentId":document_id,"revision":doc.manifest.source_sha256},
        "claims":claims
    }))
    .unwrap();
    grounding::verify_with(&answer, &doc.manifest, &doc.indexes(), options)
}

#[test]
fn a_value_struck_through_by_a_separate_line_is_not_supported() {
    // A corrected PDF: the old amount crossed out by a line drawn apart
    // from the text, as PDFs draw strikes, and the new amount beside it.
    // Under them, lines that are not strikes: an underline just under the
    // baseline and a rule across the page through a row; then a strike
    // drawn as a thin filled bar.
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("corrected.pdf");
    std::fs::write(
        &input,
        pdf_with_content(
            "BT /F1 10 Tf 40 190 Td (Total: ) Tj ET\n\
             BT /F1 10 Tf 80 190 Td (1,200,000) Tj ET\n\
             0.8 w 78 193.5 m 128 193.5 l S\n\
             BT /F1 10 Tf 140 190 Td (1,350,000) Tj ET\n\
             BT /F1 10 Tf 40 150 Td (Fee: ) Tj ET\n\
             BT /F1 10 Tf 80 150 Td (5,000) Tj ET\n\
             0.5 w 80 148 m 108 148 l S\n\
             BT /F1 10 Tf 40 110 Td (Tax: ) Tj ET\n\
             BT /F1 10 Tf 80 110 Td (9,000) Tj ET\n\
             0.5 w 20 113 m 280 113 l S\n\
             BT /F1 10 Tf 40 70 Td (Deposit: ) Tj ET\n\
             BT /F1 10 Tf 90 70 Td (300) Tj ET\n\
             90 72.5 20 1 re f",
        ),
    )
    .unwrap();
    let doc = index(&input, "corrected");
    let indexes = doc.indexes();
    let page = &indexes[0];
    let struck: Vec<(&str, &str)> = page
        .elements
        .iter()
        .flat_map(|element| {
            element.struck.iter().map(|run| {
                let text: String = page
                    .text
                    .chars()
                    .skip(run.range[0])
                    .take(run.range[1] - run.range[0])
                    .collect();
                (
                    Box::leak(text.into_boxed_str()) as &str,
                    match run.by {
                        sdk::manifest::StrikeKind::Stroke => "stroke",
                        sdk::manifest::StrikeKind::LineThrough => "line-through",
                    },
                )
            })
        })
        .collect();
    assert_eq!(struck, [("1,200,000", "stroke"), ("300", "stroke")]);

    let cases = vec![
        (Some("1,200,000"), vec![], None, 1_200_000.0),
        (Some("1,350,000"), vec![], None, 1_350_000.0),
        // Quoting both does not make the old one current.
        (Some("1,200,000\n1,350,000"), vec![], None, 1_200_000.0),
        (Some("1,200,000\n1,350,000"), vec![], None, 1_350_000.0),
        (Some("5,000"), vec![], None, 5000.0),
        (Some("9,000"), vec![], None, 9000.0),
        (Some("300"), vec![], None, 300.0),
    ];
    let report = verify_cases(&doc, "corrected", &cases, &Default::default());
    let statuses: Vec<ClaimStatus> = report.claims.iter().map(|claim| claim.status).collect();
    assert_eq!(
        statuses,
        [
            ClaimStatus::StruckValue,
            ClaimStatus::Supported,
            ClaimStatus::StruckValue,
            ClaimStatus::Supported,
            ClaimStatus::Supported,
            ClaimStatus::Supported,
            ClaimStatus::StruckValue,
        ]
    );
    // The citation itself is found: the words are there, crossed out.
    assert_eq!(report.claims[0].evidence.len(), 1);
    assert!(
        report.claims[0].reasons[0]
            .message
            .contains("struck through")
    );
}

#[test]
fn a_value_struck_through_in_the_text_style_is_not_supported() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("estimate.md");
    std::fs::write(
        &input,
        "# Estimate\n\nTotal: ~~1,200,000~~ 1,350,000 yen\n\n| Item | Price |\n|---|---|\n| Fee | ~~500~~ 600 |\n",
    )
    .unwrap();
    let doc = index(&input, "estimate");
    let cases = vec![
        (Some("1,200,000"), vec![], None, 1_200_000.0),
        (Some("1,350,000"), vec![], None, 1_350_000.0),
        (Some("500 600"), vec![], None, 500.0),
        (Some("500 600"), vec![], None, 600.0),
    ];
    let report = verify_cases(&doc, "estimate", &cases, &Default::default());
    let statuses: Vec<ClaimStatus> = report.claims.iter().map(|claim| claim.status).collect();
    assert_eq!(
        statuses,
        [
            ClaimStatus::StruckValue,
            ClaimStatus::Supported,
            ClaimStatus::StruckValue,
            ClaimStatus::Supported,
        ]
    );
    let page = &doc.indexes()[0];
    assert!(
        page.elements
            .iter()
            .flat_map(|element| &element.struck)
            .all(|run| run.by == sdk::manifest::StrikeKind::LineThrough)
    );
}

#[test]
fn symbols_and_blank_cells_are_not_numbers() {
    // A statistics table: X for a withheld value, - for none, an ellipsis,
    // a blank cell, and a real 0.
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("stats.md");
    std::fs::write(
        &input,
        "| Area | 2023 | 2024 |\n|---|---|---|\n| Tokyo | 120 | X |\n| Osaka | - | 95 |\n| Fukuoka |  | 0 |\n| Total | … | 215 |\n",
    )
    .unwrap();
    let doc = index(&input, "stats");
    let indexes = doc.indexes();
    let page = &indexes[0];
    let cell = |text: &str| {
        page.elements
            .iter()
            .find(|element| element.text.as_deref() == Some(text))
            .unwrap_or_else(|| panic!("no cell {text:?}"))
    };
    // The blank: the 2023 column (under "120") on the Fukuoka row (beside
    // "Fukuoka").
    let column = cell("120").bbox.unwrap();
    let row = cell("Fukuoka").bbox.unwrap();
    let blank = json!({"x":column.x, "y":row.y, "width":column.width, "height":row.height});
    let id = |text: &str| vec![cell(text).element_id.clone()];
    let cases = vec![
        (Some("X"), vec![], None, 0.0),
        (None, id("X"), None, 0.0),
        (Some("-"), vec![], None, 0.0),
        (Some("…"), vec![], None, 0.0),
        (None, vec![], Some(blank.clone()), 0.0),
        (Some("0"), vec![], None, 0.0),
        // A number cited from a cell holding another number is still a
        // number mismatch.
        (Some("95"), vec![], None, 0.0),
    ];
    let legend = grounding::VerifyOptions {
        legend: [
            ("X".to_string(), "withheld".to_string()),
            ("-".to_string(), "none".to_string()),
            ("".to_string(), "not surveyed".to_string()),
        ]
        .into(),
    };
    for (options, meanings) in [
        (
            grounding::VerifyOptions::default(),
            [None, None, None, None, None],
        ),
        (
            legend,
            [
                Some("withheld"),
                Some("withheld"),
                Some("none"),
                None,
                Some("not surveyed"),
            ],
        ),
    ] {
        let report = verify_cases(&doc, "stats", &cases, &options);
        let statuses: Vec<ClaimStatus> = report.claims.iter().map(|claim| claim.status).collect();
        assert_eq!(
            statuses,
            [
                ClaimStatus::SymbolNotNumber,
                ClaimStatus::SymbolNotNumber,
                ClaimStatus::SymbolNotNumber,
                ClaimStatus::SymbolNotNumber,
                ClaimStatus::BlankCell,
                ClaimStatus::Supported,
                ClaimStatus::NumberMismatch,
            ]
        );
        for (claim, meaning) in report.claims.iter().zip(meanings) {
            assert_eq!(claim.reasons[0].meaning.as_deref(), meaning, "{}", claim.id);
        }
        assert!(report.claims[4].evidence[0].blank);
        // The report keeps to its schema.
        assert_eq!(
            schemas().check(
                "grounding-report.schema.json",
                &serde_json::to_value(&report).unwrap()
            ),
            Vec::<String>::new()
        );
    }
}

#[test]
fn a_strike_through_drawn_text_strikes_what_stands_for_it() {
    // "1,200" drawn as other characters, crossed out by a line; then a
    // replacement whose line stops halfway.
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("replaced.pdf");
    std::fs::write(
        &input,
        pdf_with_content(
            "/Span << /ActualText (1,200) >> BDC BT /F1 10 Tf 80 190 Td (abcdefg) Tj ET EMC\n\
             0.8 w 78 193.5 m 118 193.5 l S\n\
             /Span << /ActualText (3,400) >> BDC BT /F1 10 Tf 80 110 Td (abcdefg) Tj ET EMC\n\
             0.8 w 78 113.5 m 97 113.5 l S",
        ),
    )
    .unwrap();
    let doc = index(&input, "replaced");
    let indexes = doc.indexes();
    let page = &indexes[0];
    assert!(page.text.contains("1,200") && page.text.contains("3,400"));
    let start = page.text.find("1,200").unwrap();
    let struck = page
        .elements
        .iter()
        .flat_map(|element| &element.struck)
        .map(|run| run.range)
        .collect::<Vec<_>>();
    assert_eq!(struck, [[start, start + 5]]);
}
