//! The annotation SDK against its compatibility fixtures (tests/fixtures/sdk,
//! written by scripts/generate-sdk-fixtures.py) and its JSON Schemas
//! (schemas/1.0).
//!
//! The expected outputs in tests/fixtures/sdk/expected are rewritten with
//! `DOCSVG_UPDATE_SDK_FIXTURES=1 cargo test --test sdk`. They leave out what
//! changes with every release (the converter version, the rendition id and
//! page SVG hashes) and round numbers to 0.001.

use std::path::{Path, PathBuf};
use std::process::Command;

use document_svg::ConvertOptions;
use document_svg::sdk::{
    self, AnnotationSet, IndexOptions, IndexedDocument, ResolutionStatus, Selector,
};
use serde_json::{Value, json};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sdk")
}

fn cases() -> Value {
    serde_json::from_slice(&std::fs::read(fixtures().join("cases.json")).unwrap()).unwrap()
}

fn index(name: &str) -> IndexedDocument {
    let cases = cases();
    let document = cases["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|document| document["name"] == name)
        .unwrap_or_else(|| panic!("no fixture {name}"));
    sdk::index_path(
        &fixtures().join(document["file"].as_str().unwrap()),
        &ConvertOptions::default(),
        IndexOptions {
            document_id: Some(document["documentId"].as_str().unwrap().into()),
            include_svg: true,
            ..IndexOptions::default()
        },
    )
    .unwrap()
}

fn sidecar(name: &str) -> AnnotationSet {
    serde_json::from_slice(&std::fs::read(fixtures().join("annotations").join(name)).unwrap())
        .unwrap()
}

#[test]
fn the_fixture_benchmark_meets_every_expectation() {
    let report = sdk::bench::run(&fixtures()).unwrap();
    assert!(report.passed(), "{}", report.to_markdown());
    assert_eq!(report.explicit_id.accuracy, 1.0);
    assert!(report.round_trip.max_error_pt <= 0.5);
    assert!(report.round_trip.ground_truth.len() >= 7);
    assert!(report.round_trip.ground_truth_max_error_pt <= 0.5);
    assert!(
        report.reanchor.orphaned > 0
            && report.reanchor.ambiguous > 0
            && report.reanchor.resolved > 0
    );
    assert!(report.unintended_change_rate > 0.0);
    assert_eq!(report.patches[0].unintended_changes, Vec::<String>::new());
}

#[test]
fn source_space_selectors_land_where_the_source_drew_them() {
    // A PDF page with a CropBox and /Rotate 90, an SVG whose viewBox starts
    // at 100,50, and a DXF in model space: a box given in the source's own
    // coordinates resolves onto the element drawn from it.
    for (name, element, [x0, y0, x1, y1]) in [
        (
            "rotated-cropped",
            "pdf-path-1-1",
            [100.0, 600.0, 220.0, 640.0],
        ),
        (
            "rotated-cropped",
            "pdf-path-1-3",
            [70.0, 120.0, 120.0, 150.0],
        ),
        ("viewbox-nested", "svg-rect-3", [320.0, 210.0, 360.0, 230.0]),
        ("plan", "@0.0", [200.0, 300.0, 800.0, 300.0]),
    ] {
        let document = index(name);
        let page = &document.manifest.pages[0];
        let elements = &document.pages[0].elements;
        let selector: Selector = serde_json::from_value(json!({
            "type": "RectSelector", "space": "source",
            "x": x0, "y": y0, "width": x1 - x0, "height": y1 - y0
        }))
        .unwrap();
        let resolved = sdk::resolve::resolve_selector(&selector, page, elements);
        assert_eq!(
            resolved.status,
            ResolutionStatus::Resolved,
            "{name}: {resolved:?}"
        );
        let drawn = elements.element(element).unwrap().bbox.unwrap();
        let error = resolved.bbox.unwrap().max_edge_distance(&drawn);
        assert!(error <= 0.5, "{name} {element}: {error} pt off");
        // And back: page points to the source's space and again.
        let to_source = sdk::page_to_space(page, sdk::CoordinateSpace::Source, None).unwrap();
        let to_page = sdk::space_to_page(page, sdk::CoordinateSpace::Source, None).unwrap();
        for corner in drawn.corners() {
            let again = sdk::geometry::apply(to_page, sdk::geometry::apply(to_source, corner));
            assert!(sdk::geometry::distance(corner, again) < 1e-6);
        }
    }
}

#[test]
fn pixel_selectors_follow_zoom_and_device_pixel_ratio() {
    let document = index("rotated-cropped");
    let page = &document.manifest.pages[0];
    let elements = &document.pages[0].elements;
    let drawn = elements.element("pdf-text-1-6").unwrap().bbox.unwrap();
    let centre = [drawn.x + drawn.width / 2.0, drawn.y + drawn.height / 2.0];
    for (zoom, ratio) in [(1.0, 1.0), (1.5, 2.0), (0.5, 3.0)] {
        let viewport = sdk::Viewport {
            width: page.width * zoom,
            height: page.height * zoom,
            device_pixel_ratio: ratio,
        };
        let to_pixel =
            sdk::page_to_space(page, sdk::CoordinateSpace::Pixel, Some(&viewport)).unwrap();
        let [x, y] = sdk::geometry::apply(to_pixel, centre);
        let hits = sdk::hit_test(
            elements,
            sdk::geometry::apply(
                sdk::space_to_page(page, sdk::CoordinateSpace::Pixel, Some(&viewport)).unwrap(),
                [x, y],
            ),
            &sdk::HitTestOptions::default(),
        );
        assert_eq!(
            hits[0].element_id, "pdf-text-1-6",
            "zoom {zoom} ratio {ratio}"
        );
        assert!((x - centre[0] * zoom * ratio).abs() < 1e-9);
    }
}

#[test]
fn indexing_bytes_matches_indexing_the_file() {
    // In memory, as the WebAssembly build reads files: PDF and Office.
    let path = fixtures().join("documents/rotated-cropped.pdf");
    let bytes = std::fs::read(&path).unwrap();
    let options = IndexOptions {
        document_id: Some("fixture-rotated".into()),
        ..IndexOptions::default()
    };
    let from_file = sdk::index_path(&path, &ConvertOptions::default(), options.clone()).unwrap();
    let from_bytes = sdk::index_bytes(
        "rotated-cropped.pdf",
        &bytes,
        &ConvertOptions::default(),
        options,
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&from_file.manifest).unwrap(),
        serde_json::to_value(&from_bytes.manifest).unwrap()
    );
    assert_eq!(
        serde_json::to_value(from_file.indexes()).unwrap(),
        serde_json::to_value(from_bytes.indexes()).unwrap()
    );
}

#[test]
fn element_ids_are_the_ids_in_the_page_svg() {
    for name in ["rotated-cropped", "flow-v1", "viewbox-nested", "report-v2"] {
        let document = index(name);
        let svg = document.pages[0].svg.as_deref().unwrap();
        for element in &document.pages[0].elements.elements {
            if let Some(id) = &element.svg_id {
                assert!(
                    svg.contains(&format!("id=\"{id}\"")),
                    "{name}: {id} is not in the SVG"
                );
                assert_eq!(&element.element_id, id);
            } else {
                assert!(
                    element.element_id.starts_with('@'),
                    "{name}: {}",
                    element.element_id
                );
            }
        }
    }
}

#[test]
fn a_human_decision_survives_a_model_rerun() {
    let document = index("report-v1");
    let mut set = sidecar("report-v1.json");
    let revision = set.revision;
    // A re-run proposes a different label for an annotation a person made,
    // and a new finding.
    let mut changed = set.get("pump").unwrap().clone();
    changed.origin = sdk::Origin::ai("fixture", "fixture-model", "run-2");
    changed.body.label = Some("not-a-finding".into());
    changed.review.status = sdk::ReviewStatus::NeedsReview;
    let mut fresh = changed.clone();
    fresh.id = "new-finding".into();
    fresh.target.selectors = vec![Selector::element("pdf-text-1-3")];
    let report = sdk::merge_candidates(&mut set, vec![changed, fresh], revision).unwrap();
    assert_eq!(
        set.get("pump").unwrap().body.label.as_deref(),
        Some("finding")
    );
    assert_eq!(report.kept, ["pump"], "{report:?}");
    assert!(
        report.conflicts.iter().any(|id| id.starts_with("pump~")),
        "{report:?}"
    );
    assert!(
        set.get("pump~run-2")
            .unwrap()
            .conflicts_with
            .contains(&"pump".to_string())
    );
    assert_eq!(report.added, ["new-finding"], "{report:?}");
    assert!(set.revision > revision);
    // A write based on the old revision is refused.
    assert!(sdk::merge_candidates(&mut set, Vec::new(), revision).is_err());
    let validation = sdk::validate_set(&set, Some(&document.manifest), &document.indexes());
    assert!(validation.valid, "{validation:?}");
}

#[test]
fn the_overlay_is_separate_and_escapes_what_annotations_say() {
    let document = index("report-v1");
    let mut set = sidecar("report-v1.json");
    set.annotations[0].body.label = Some("<script>alert(1)</script>\" onload=\"x".into());
    let resolutions = sdk::resolve_all(&set, &document.manifest, &document.indexes());
    let annotations: Vec<_> = set.annotations.iter().collect();
    let page = &document.manifest.pages[0];
    let overlay = sdk::render_overlay(
        page,
        &annotations,
        &resolutions,
        &sdk::OverlayOptions::default(),
    );
    assert!(!overlay.contains("<script"), "{overlay}");
    assert!(!overlay.contains("\" onload"), "{overlay}");
    assert!(overlay.contains("&lt;script&gt;"));
    let page_svg = document.pages[0].svg.as_deref().unwrap();
    let composed = sdk::compose(
        page,
        page_svg.as_bytes(),
        &annotations,
        &resolutions,
        &sdk::OverlayOptions::default(),
    );
    // The page is embedded byte for byte.
    let start = composed.find("base64,").unwrap() + 7;
    let end = start + composed[start..].find('"').unwrap();
    use base64::Engine;
    let embedded = base64::engine::general_purpose::STANDARD
        .decode(&composed[start..end])
        .unwrap();
    assert_eq!(embedded, page_svg.as_bytes());
    assert!(
        document_svg::check::check_svg(composed.as_bytes())
            .issues
            .iter()
            .all(|issue| issue.kind != "malformed")
    );
}

#[test]
fn exports_say_what_they_lose() {
    let document = index("rotated-cropped");
    let set = sidecar("rotated-cropped.json");
    let resolutions = sdk::resolve_all(&set, &document.manifest, &document.indexes());
    let w3c = sdk::export(
        &set,
        &document.manifest,
        &resolutions,
        sdk::ExportFormat::W3c,
    );
    let value: Value = serde_json::from_str(&w3c.content).unwrap();
    assert_eq!(value["type"], "AnnotationCollection");
    assert!(w3c.content.contains("docsvg:ElementSelector"));
    assert!(
        w3c.warnings
            .iter()
            .any(|warning| warning.contains("W3C consumers do not read"))
    );
    let coco = sdk::export(
        &set,
        &document.manifest,
        &resolutions,
        sdk::ExportFormat::Coco,
    );
    let value: Value = serde_json::from_str(&coco.content).unwrap();
    let resolved = resolutions
        .iter()
        .filter(|r| r.status == ResolutionStatus::Resolved)
        .count();
    assert_eq!(value["annotations"].as_array().unwrap().len(), resolved);
    assert!(
        coco.warnings
            .iter()
            .any(|warning| warning.contains("not resolved"))
    );
    let yolo = sdk::export(
        &set,
        &document.manifest,
        &resolutions,
        sdk::ExportFormat::Yolo,
    );
    for line in yolo.files["page-0001.txt"].lines() {
        let numbers: Vec<f64> = line
            .split(' ')
            .skip(1)
            .map(|n| n.parse().unwrap())
            .collect();
        assert!(numbers.iter().all(|n| (0.0..=1.0).contains(n)), "{line}");
    }
    let jsonl = sdk::export(
        &set,
        &document.manifest,
        &resolutions,
        sdk::ExportFormat::Jsonl,
    );
    assert_eq!(jsonl.content.lines().count(), set.annotations.len());
}

// ---------------------------------------------------------------------------
// Expected outputs.

fn rounded(value: Value) -> Value {
    match value {
        Value::Number(number) if number.is_f64() => {
            let rounded = (number.as_f64().unwrap() * 1000.0).round() / 1000.0;
            json!(if rounded == 0.0 { 0.0 } else { rounded })
        }
        Value::Array(items) => Value::Array(items.into_iter().map(rounded).collect()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| (key, rounded(value)))
                .collect(),
        ),
        other => other,
    }
}

fn without_release(mut manifest: Value) -> Value {
    manifest["converter"]["version"] = json!("(version)");
    manifest["renditionId"] = json!("(rendition)");
    for page in manifest["pages"].as_array_mut().unwrap() {
        page.as_object_mut().unwrap().remove("svgSha256");
    }
    manifest
}

fn renditions_removed(mut value: Value) -> Value {
    match &mut value {
        Value::Object(map) => {
            for key in ["renditionId", "fromRenditionId", "sourceSha256"] {
                if map.contains_key(key) {
                    map.insert(key.into(), json!("(removed)"));
                }
            }
            for item in map.values_mut() {
                *item = renditions_removed(item.take());
            }
        }
        Value::Array(items) => {
            for item in items {
                *item = renditions_removed(item.take());
            }
        }
        _ => {}
    }
    value
}

fn expect(name: &str, actual: Value) {
    let path = fixtures().join("expected").join(name);
    let actual = rounded(actual);
    if std::env::var_os("DOCSVG_UPDATE_SDK_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_string_pretty(&actual).unwrap() + "\n").unwrap();
        return;
    }
    let expected: Value = serde_json::from_slice(&std::fs::read(&path).unwrap_or_else(|_| {
        panic!(
            "{} is missing; set DOCSVG_UPDATE_SDK_FIXTURES=1",
            path.display()
        )
    }))
    .unwrap();
    assert_eq!(
        expected, actual,
        "{name} changed; if that is intended, run DOCSVG_UPDATE_SDK_FIXTURES=1 cargo test --test sdk and review the diff"
    );
}

#[test]
fn manifests_indexes_resolutions_and_reanchoring_match_the_expected_outputs() {
    let cases = cases();
    for document in cases["documents"].as_array().unwrap() {
        let name = document["name"].as_str().unwrap();
        let indexed = index(name);
        expect(
            &format!("{name}.manifest.json"),
            without_release(serde_json::to_value(&indexed.manifest).unwrap()),
        );
        expect(
            &format!("{name}.elements.json"),
            serde_json::to_value(indexed.indexes()).unwrap(),
        );
    }
    for case in cases["resolve"].as_array().unwrap() {
        let document = index(case["document"].as_str().unwrap());
        let file = case["sidecar"]
            .as_str()
            .unwrap()
            .trim_start_matches("annotations/");
        let set = sidecar(file);
        let resolutions = sdk::resolve_all(&set, &document.manifest, &document.indexes());
        expect(
            &file.replace(".json", ".resolutions.json"),
            serde_json::to_value(resolutions).unwrap(),
        );
    }
    for case in cases["reanchor"].as_array().unwrap() {
        let (from, to) = (case["from"].as_str().unwrap(), case["to"].as_str().unwrap());
        let (old, new) = (index(from), index(to));
        let file = case["sidecar"]
            .as_str()
            .unwrap()
            .trim_start_matches("annotations/");
        let results = sdk::reanchor_all(
            &sidecar(file),
            (&old.manifest, &old.indexes()),
            (&new.manifest, &new.indexes()),
        );
        expect(
            &format!("{from}-to-{to}.reanchor.json"),
            renditions_removed(serde_json::to_value(results).unwrap()),
        );
    }
}

// The JSON Schemas, checked with a small validator for the keywords they
// use (no extra dependency): tests/support/json_schema.rs.

#[path = "support/json_schema.rs"]
mod json_schema;
use json_schema::{Schemas, pattern_matches};

#[test]
fn the_pattern_matcher_reads_the_schema_patterns() {
    assert!(pattern_matches("^page-[0-9]{4,}$", "page-0001"));
    assert!(!pattern_matches("^page-[0-9]{4,}$", "page-01"));
    assert!(pattern_matches("^1\\.[0-9]+$", "1.0"));
    assert!(!pattern_matches("^1\\.[0-9]+$", "2.0"));
    assert!(pattern_matches(
        "^sha256:[0-9a-f]{64}$",
        &format!("sha256:{}", "a".repeat(64))
    ));
}

#[test]
fn what_the_sdk_writes_matches_its_json_schemas() {
    let schemas = Schemas {
        root: Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/1.0"),
    };
    let cases = cases();
    for document in cases["documents"].as_array().unwrap() {
        let indexed = index(document["name"].as_str().unwrap());
        let manifest = serde_json::to_value(&indexed.manifest).unwrap();
        assert_eq!(
            schemas.check("manifest.schema.json", &manifest),
            Vec::<String>::new(),
            "{}",
            document["name"]
        );
        for index in indexed.indexes() {
            let value = serde_json::to_value(&index).unwrap();
            assert_eq!(
                schemas.check("element-index.schema.json", &value),
                Vec::<String>::new()
            );
        }
    }
    for entry in std::fs::read_dir(fixtures().join("annotations")).unwrap() {
        let path = entry.unwrap().path();
        let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            schemas.check("annotation.schema.json", &value),
            Vec::<String>::new(),
            "{}",
            path.display()
        );
        // What the SDK writes back is the same contract.
        let set: AnnotationSet = serde_json::from_value(value.clone()).unwrap();
        let written = serde_json::to_value(&set).unwrap();
        assert_eq!(
            schemas.check("annotation.schema.json", &written),
            Vec::<String>::new()
        );
    }
    // Every selector type, and one this version does not know.
    for selector in [
        json!({"type": "ElementSelector", "id": "a"}),
        json!({"type": "SourceSelector", "sourceId": "Sheet1!B3"}),
        json!({"type": "RectSelector", "x": 1, "y": 2, "width": 3, "height": 4}),
        json!({"type": "PolygonSelector", "space": "normalized", "points": [[0, 0], [1, 0], [1, 1]]}),
        json!({"type": "PolylineSelector", "points": [[0, 0], [1, 1]]}),
        json!({"type": "QuadSelector", "points": [[0, 0], [1, 0], [1, 1], [0, 1]]}),
        json!({"type": "PointSelector", "space": "pixel", "viewport": {"width": 800, "height": 600, "devicePixelRatio": 2}, "x": 1, "y": 2}),
        json!({"type": "TextQuoteSelector", "exact": "x", "prefix": "a", "suffix": "b"}),
        json!({"type": "TextPositionSelector", "start": 0, "end": 3}),
        json!({"type": "MultiRegionSelector", "selectors": [{"type": "ElementSelector", "id": "a"}]}),
        json!({"type": "TimeRangeSelector", "start": 0, "end": 1.5}),
        json!({"type": "LayerSelector", "layer": "language", "id": "caption-1"}),
        json!({"type": "VendorSelector", "anything": true}),
    ] {
        assert_eq!(
            schemas.check("selector.schema.json", &selector),
            Vec::<String>::new(),
            "{selector}"
        );
        let parsed: Selector = serde_json::from_value(selector.clone()).unwrap();
        let written = serde_json::to_value(&parsed).unwrap();
        assert_eq!(
            schemas.check("selector.schema.json", &written),
            Vec::<String>::new(),
            "{written}"
        );
        assert_eq!(serde_json::from_value::<Selector>(written).unwrap(), parsed);
    }
    for bad in [
        json!({"type": "RectSelector", "x": 1, "y": 2, "width": -3, "height": 4}),
        json!({"type": "PolygonSelector", "points": [[0, 0], [1, 0]]}),
        json!({"type": "LayerSelector", "layer": "smell"}),
    ] {
        assert!(
            !schemas.check("selector.schema.json", &bad).is_empty(),
            "{bad}"
        );
    }
    let mut broken: Value =
        serde_json::from_slice(&std::fs::read(fixtures().join("annotations/plan.json")).unwrap())
            .unwrap();
    broken.as_object_mut().unwrap().remove("documentId");
    broken["annotations"][0]["revision"] = json!(0);
    assert_eq!(schemas.check("annotation.schema.json", &broken).len(), 2);
}

// ---------------------------------------------------------------------------
// The command line.

fn docsvg(arguments: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(arguments)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn a_quote_spanning_elements_uses_the_index_newline() {
    let folder = tempfile::tempdir().unwrap();
    let out = |name: &str| folder.path().join(name).to_string_lossy().into_owned();
    std::fs::write(
        out("split.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 240 100">
            <text x="10" y="30">Val</text><text x="34" y="30">ve</text>
        </svg>"#,
    )
    .unwrap();
    let (code, stdout, stderr) =
        docsvg(&["manifest", &out("split.svg"), "--output", &out("index")]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let index: Value =
        serde_json::from_slice(&std::fs::read(out("index/page-0001.elements.json")).unwrap())
            .unwrap();
    assert_eq!(index["text"], "Val\nve");
    let manifest = out("index/manifest.json");
    let sidecar = out("notes.json");
    for (exact, expected, exit) in [("Valve", "orphaned", 1), ("Val\nve", "resolved", 0)] {
        let note = json!({
            "schemaVersion": "1.0", "documentId": index["documentId"], "revision": 1,
            "annotations": [{
                "schemaVersion": "1.0", "id": "split", "revision": 1,
                "target": {"documentId": index["documentId"], "pageId": index["pageId"],
                    "selectors": [{"type": "TextQuoteSelector", "exact": exact}]},
                "body": {"kind": "label", "label": "test"},
                "origin": {"type": "manual", "author": "test"},
                "review": {"status": "accepted"}
            }]
        });
        std::fs::write(&sidecar, note.to_string()).unwrap();
        let (code, stdout, stderr) = docsvg(&[
            "annotate",
            "validate",
            &sidecar,
            "--manifest",
            &manifest,
            "--json",
        ]);
        assert_eq!(code, 0, "{stdout}{stderr}");
        let (code, stdout, stderr) = docsvg(&[
            "annotate",
            "resolve",
            &sidecar,
            "--manifest",
            &manifest,
            "--json",
        ]);
        assert_eq!(code, exit, "{stdout}{stderr}");
        let results: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(results[0]["status"], expected);
        let selector = &results[0]["selectors"][0];
        if expected == "resolved" {
            assert_eq!(selector["textRange"], json!([0, 6]));
            assert_eq!(selector["elementIds"].as_array().unwrap().len(), 2);
        } else {
            assert!(selector.get("textRange").is_none());
        }
    }
}

#[test]
fn the_command_line_indexes_checks_and_carries_annotations() {
    let folder = tempfile::tempdir().unwrap();
    let out = |name: &str| folder.path().join(name).to_string_lossy().into_owned();
    let fixture = |name: &str| fixtures().join(name).to_string_lossy().into_owned();
    for (document, directory) in [
        ("documents/report-v1.pdf", "v1"),
        ("documents/report-v2.pdf", "v2"),
    ] {
        let (code, stdout, stderr) = docsvg(&[
            "manifest",
            &fixture(document),
            "--output",
            &out(directory),
            "--document-id",
            "fixture-report",
        ]);
        assert_eq!(code, 0, "{stdout}{stderr}");
        assert!(
            folder
                .path()
                .join(directory)
                .join("page-0001.elements.json")
                .is_file()
        );
        assert!(
            folder
                .path()
                .join(directory)
                .join("page-0001.svg")
                .is_file()
        );
    }
    // A second run into the same folder is refused rather than mixed in.
    let (code, ..) = docsvg(&[
        "manifest",
        &fixture("documents/report-v1.pdf"),
        "--output",
        &out("v1"),
    ]);
    assert_ne!(code, 0);
    let v1 = out("v1/manifest.json");
    let sidecar = fixture("annotations/report-v1.json");
    let (code, stdout, _) = docsvg(&["annotate", "validate", &sidecar, "--manifest", &v1]);
    assert_eq!(code, 0, "{stdout}");
    let (code, stdout, _) = docsvg(&["annotate", "resolve", &sidecar, "--manifest", &v1, "--json"]);
    assert_eq!(code, 0, "{stdout}");
    let resolutions: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(resolutions.as_array().unwrap().len(), 5);
    let (code, stdout, _) = docsvg(&[
        "annotate",
        "hit-test",
        "--manifest",
        &v1,
        "--page",
        "page-0001",
        "--x",
        "0.1",
        "--y",
        "0.135",
        "--space",
        "normalized",
    ]);
    assert_eq!(code, 0);
    assert!(stdout.contains("pdf-text-1-4"), "{stdout}");
    let (code, stdout, stderr) = docsvg(&[
        "annotate",
        "overlay",
        &sidecar,
        "--manifest",
        &v1,
        "--page",
        "page-0001",
        "--output",
        &out("overlay.svg"),
        "--compose",
    ]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        std::fs::read_to_string(out("overlay.svg"))
            .unwrap()
            .contains("docsvg-annotations")
    );
    let (code, stdout, _) = docsvg(&[
        "annotate",
        "reanchor",
        &sidecar,
        "--from",
        &v1,
        "--to",
        &out("v2/manifest.json"),
        "--output",
        &out("moved.json"),
        "--json",
    ]);
    assert_eq!(
        code, 1,
        "orphaned and ambiguous annotations make the exit status 1: {stdout}"
    );
    let moved: AnnotationSet =
        serde_json::from_slice(&std::fs::read(out("moved.json")).unwrap()).unwrap();
    assert_eq!(
        moved.get("pump").unwrap().target.selectors,
        vec![Selector::element("pdf-text-1-5")]
    );
    assert!(moved.get("valve").unwrap().reanchored.is_none());
    let (code, stdout, stderr) = docsvg(&[
        "annotate",
        "export",
        &sidecar,
        "--manifest",
        &v1,
        "--format",
        "w3c",
        "--output",
        &out("notes.w3c.json"),
    ]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stderr.contains("warning:"));
    // A sidecar with several problems reports all of them.
    let mut broken: Value = serde_json::from_slice(&std::fs::read(&sidecar).unwrap()).unwrap();
    broken["annotations"][0]["target"]["selectors"] =
        json!([{"type": "ElementSelector", "id": "nope"}]);
    broken["annotations"][1]["revision"] = json!(0);
    broken["annotations"][2]["target"]["pageId"] = json!("page-0009");
    std::fs::write(out("broken.json"), broken.to_string()).unwrap();
    let (code, stdout, _) = docsvg(&[
        "annotate",
        "validate",
        &out("broken.json"),
        "--manifest",
        &v1,
        "--json",
    ]);
    assert_eq!(code, 1);
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert!(report["errors"].as_u64().unwrap() >= 3, "{report}");
    let (code, stdout, _) = docsvg(&["annotate", "bench", "--json"]);
    assert_eq!(code, 0, "{stdout}");
    let (code, stdout, _) = docsvg(&[
        "annotate",
        "media",
        &fixture("documents/viewbox-nested.svg"),
    ]);
    assert_eq!(code, 0);
    assert!(stdout.contains("\"experimental\": true"));
}

/// A one-page PDF drawing one filled rectangle, written here byte by byte:
/// the page boxes, `/Rotate` and `/UserUnit` are the test's own.
fn user_unit_pdf(page_entries: &str, content: &str) -> Vec<u8> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R {page_entries} >>"),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len() + 1
        ),
    ];
    let mut out = b"%PDF-1.6\n".to_vec();
    let mut offsets = Vec::new();
    for (number, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", number + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

#[test]
fn pdf_user_unit_keeps_the_visible_box_raw_and_the_scale_in_to_page() {
    // #548: with /UserUnit, one PDF user space unit is not one point. The
    // manifest keeps `visibleBox` in the page's raw user space coordinates
    // and `unit` as "pt" (the size of the unit before /UserUnit), exactly as
    // manifests have always been written; `toPage` carries the scale, the
    // rotation and the box origin, and is what turns a raw length into
    // points.
    struct Case {
        name: &'static str,
        page_entries: &'static str,
        /// The filled rectangle, x y width height in raw user space.
        rect: [f64; 4],
        user_unit: f64,
        rotation: i32,
        visible_box: [f64; 4],
        size: [f64; 2],
        to_page: [f64; 6],
    }
    let cases = [
        // The shape of the file in the issue: 8.5 x 11 units of 72 pt.
        Case {
            name: "original",
            page_entries: "/MediaBox [0 0 8.5 11] /UserUnit 72",
            rect: [1.0, 2.0, 3.0, 4.0],
            user_unit: 72.0,
            rotation: 0,
            visible_box: [0.0, 0.0, 8.5, 11.0],
            size: [612.0, 792.0],
            to_page: [72.0, 0.0, 0.0, -72.0, 0.0, 792.0],
        },
        // The same page in the default unit: the box is already in points.
        Case {
            name: "default-unit",
            page_entries: "/MediaBox [0 0 612 792]",
            rect: [72.0, 144.0, 216.0, 288.0],
            user_unit: 1.0,
            rotation: 0,
            visible_box: [0.0, 0.0, 612.0, 792.0],
            size: [612.0, 792.0],
            to_page: [1.0, 0.0, 0.0, -1.0, 0.0, 792.0],
        },
        // Turned, cropped away from the origin, and scaled.
        Case {
            name: "rotated-nonzero-origin",
            page_entries: "/MediaBox [0 0 10 12] /CropBox [1 2 7.5 10] /Rotate 90 /UserUnit 72",
            rect: [2.0, 3.0, 3.0, 4.0],
            user_unit: 72.0,
            rotation: 90,
            visible_box: [1.0, 2.0, 7.5, 10.0],
            size: [576.0, 468.0],
            to_page: [0.0, 72.0, 72.0, 0.0, -144.0, -72.0],
        },
        Case {
            name: "rotated-270-fractional-unit",
            page_entries: "/MediaBox [-20 -30 180 270] /CropBox [-10 -20 150 220] /Rotate 270 /UserUnit 2.5",
            rect: [20.0, 40.0, 60.0, 80.0],
            user_unit: 2.5,
            rotation: 270,
            visible_box: [-10.0, -20.0, 150.0, 220.0],
            size: [600.0, 400.0],
            to_page: [0.0, -2.5, -2.5, 0.0, 550.0, 375.0],
        },
    ];
    for case in cases {
        let name = case.name;
        let [rx, ry, rw, rh] = case.rect;
        let bytes = user_unit_pdf(
            case.page_entries,
            &format!("0 0 1 rg {rx} {ry} {rw} {rh} re f"),
        );
        let document = sdk::index_bytes(
            &format!("{name}.pdf"),
            &bytes,
            &ConvertOptions::default(),
            IndexOptions::default(),
        )
        .unwrap();
        let page = &document.manifest.pages[0];
        assert_eq!([page.width, page.height], case.size, "{name}");

        // The serialized source space: the fields and labels manifests have
        // always had, nothing renamed, relabelled or added.
        let value = serde_json::to_value(&document.manifest).unwrap();
        let space = &value["pages"][0]["sourceSpace"];
        let mut keys: Vec<&str> = space
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["name", "rotation", "toPage", "unit", "visibleBox"],
            "{name}"
        );
        assert_eq!(space["name"], "pdf-user-space", "{name}");
        assert_eq!(space["unit"], "pt", "{name}");
        assert_eq!(space["rotation"], case.rotation, "{name}");
        assert_eq!(space["visibleBox"], json!(case.visible_box), "{name}");
        let to_page = page.source_space.as_ref().unwrap().to_page;
        for (got, want) in to_page.iter().zip(case.to_page) {
            assert!((got - want).abs() < 1e-9, "{name}: toPage {to_page:?}");
        }
        // A reader of the manifest alone (an older binding, another
        // language) gets the same page back.
        let reread: sdk::DocumentManifest = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(reread.pages[0].source_space, page.source_space, "{name}");

        // The scale of `toPage` is the page's /UserUnit: points per raw
        // unit. It is 1 only when the label "pt" is also the size of one
        // raw coordinate.
        let [a, b, c, d, ..] = to_page;
        let scale = (a * d - b * c).abs().sqrt();
        assert!((scale - case.user_unit).abs() < 1e-9, "{name}: {scale}");

        // The raw box, taken through the full matrix, is the page: its
        // corners land on the corners of 0,0..width,height in points. The
        // raw spans alone are not the page size unless the scale is 1.
        let [x0, y0, x1, y1] = case.visible_box;
        let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
            .map(|corner| sdk::geometry::apply(to_page, corner));
        let low = |axis: usize| corners.iter().map(|p| p[axis]).fold(f64::MAX, f64::min);
        let high = |axis: usize| corners.iter().map(|p| p[axis]).fold(f64::MIN, f64::max);
        for (got, want) in [
            (low(0), 0.0),
            (low(1), 0.0),
            (high(0), page.width),
            (high(1), page.height),
        ] {
            assert!((got - want).abs() < 1e-9, "{name}: corners {corners:?}");
        }
        let raw_spans = [x1 - x0, y1 - y0];
        let page_spans = if case.rotation % 180 == 0 {
            [page.width, page.height]
        } else {
            [page.height, page.width]
        };
        for (raw, points) in raw_spans.iter().zip(page_spans) {
            assert!((raw * scale - points).abs() < 1e-9, "{name}");
        }

        // The rectangle the content stream filled, given in raw source
        // coordinates, is where the converter drew it.
        let elements = &document.pages[0].elements;
        let selector: Selector = serde_json::from_value(json!({
            "type": "RectSelector", "space": "source",
            "x": rx, "y": ry, "width": rw, "height": rh
        }))
        .unwrap();
        let resolved = sdk::resolve::resolve_selector(&selector, page, elements);
        assert_eq!(resolved.status, ResolutionStatus::Resolved, "{name}");
        let drawn = elements.element("pdf-path-1-1").unwrap().bbox.unwrap();
        let error = resolved.bbox.unwrap().max_edge_distance(&drawn);
        assert!(error <= 0.5, "{name}: {error} pt off");
        assert!(
            (drawn.width * drawn.height - rw * rh * scale * scale).abs() < 0.5,
            "{name}: {drawn:?}"
        );

        // source -> normalized -> source, through the JSON functions the
        // Node.js, Python and WebAssembly bindings call: the box corners
        // are the corners of 0..1, and every point comes back.
        let as_json = sdk::json::document_value(&document);
        let page_id = page.page_id.as_str();
        let points = [
            [x0, y0],
            [x1, y1],
            [rx, ry],
            [rx + rw, ry + rh],
            [(x0 + x1) / 2.0, (y0 * 3.0 + y1) / 4.0],
        ];
        for point in points {
            let normalized =
                sdk::json::map_point(&as_json, page_id, point, "source", "normalized", None)
                    .unwrap();
            for value in normalized {
                assert!((-1e-9..=1.0 + 1e-9).contains(&value), "{name}: {value}");
            }
            let again =
                sdk::json::map_point(&as_json, page_id, normalized, "normalized", "source", None)
                    .unwrap();
            assert!(
                sdk::geometry::distance(point, again) < 1e-9,
                "{name}: {point:?} came back as {again:?}"
            );
            // The same through page points.
            let in_points =
                sdk::json::map_point(&as_json, page_id, point, "source", "page-pt", None).unwrap();
            assert!(
                sdk::geometry::distance(in_points, sdk::geometry::apply(to_page, point)) < 1e-9,
                "{name}"
            );
        }
        let corner =
            sdk::json::map_point(&as_json, page_id, [x0, y0], "source", "normalized", None)
                .unwrap();
        assert!(
            corner
                .iter()
                .all(|v| v.abs() < 1e-9 || (v - 1.0).abs() < 1e-9),
            "{name}: {corner:?}"
        );
    }
}
