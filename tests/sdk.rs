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

// ---------------------------------------------------------------------------
// The JSON Schemas, checked with a small validator for the keywords they
// use (no extra dependency).

struct Schemas {
    root: PathBuf,
}

impl Schemas {
    fn load(&self, file: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.root.join(file)).unwrap()).unwrap()
    }

    fn check(&self, file: &str, instance: &Value) -> Vec<String> {
        let document = self.load(file);
        let mut errors = Vec::new();
        self.walk(&document, &document, instance, "$", &mut errors);
        errors
    }

    fn resolve(&self, document: &Value, reference: &str) -> (Value, Value) {
        let (file, fragment) = reference.split_once('#').unwrap_or((reference, ""));
        let base = if file.is_empty() {
            document.clone()
        } else {
            self.load(file)
        };
        let mut target = base.clone();
        for part in fragment.split('/').filter(|part| !part.is_empty()) {
            target = target[part].clone();
        }
        (base, target)
    }

    fn walk(
        &self,
        document: &Value,
        schema: &Value,
        value: &Value,
        path: &str,
        errors: &mut Vec<String>,
    ) {
        let Some(schema) = schema.as_object() else {
            return;
        };
        if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
            let (base, target) = self.resolve(document, reference);
            self.walk(&base, &target, value, path, errors);
        }
        if let Some(kind) = schema.get("type") {
            let kinds: Vec<&str> = match kind {
                Value::String(kind) => vec![kind.as_str()],
                Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            let matches = kinds.iter().any(|kind| match *kind {
                "object" => value.is_object(),
                "array" => value.is_array(),
                "string" => value.is_string(),
                "number" => value.is_number(),
                "integer" => value.is_u64() || value.is_i64(),
                "boolean" => value.is_boolean(),
                "null" => value.is_null(),
                _ => false,
            });
            if !matches {
                errors.push(format!("{path}: not {kinds:?}"));
                return;
            }
        }
        if let Some(constant) = schema.get("const")
            && constant != value
        {
            errors.push(format!("{path}: not {constant}"));
        }
        if let Some(options) = schema.get("enum").and_then(Value::as_array)
            && !options.contains(value)
        {
            errors.push(format!("{path}: {value} is not one of {options:?}"));
        }
        if let Some(not) = schema.get("not") {
            let mut inner = Vec::new();
            self.walk(document, not, value, path, &mut inner);
            if inner.is_empty() {
                errors.push(format!("{path}: matches what it must not"));
            }
        }
        if let Some(options) = schema.get("oneOf").and_then(Value::as_array) {
            let matching = options
                .iter()
                .filter(|option| {
                    let mut inner = Vec::new();
                    self.walk(document, option, value, path, &mut inner);
                    inner.is_empty()
                })
                .count();
            if matching != 1 {
                errors.push(format!("{path}: matches {matching} of oneOf"));
            }
        }
        if let Some(number) = value.as_f64() {
            if let Some(minimum) = schema.get("minimum").and_then(Value::as_f64)
                && number < minimum
            {
                errors.push(format!("{path}: below {minimum}"));
            }
            if let Some(maximum) = schema.get("maximum").and_then(Value::as_f64)
                && number > maximum
            {
                errors.push(format!("{path}: above {maximum}"));
            }
            if let Some(minimum) = schema.get("exclusiveMinimum").and_then(Value::as_f64)
                && number <= minimum
            {
                errors.push(format!("{path}: not above {minimum}"));
            }
        }
        if let Some(text) = value.as_str() {
            if let Some(length) = schema.get("minLength").and_then(Value::as_u64)
                && (text.chars().count() as u64) < length
            {
                errors.push(format!("{path}: shorter than {length}"));
            }
            if let Some(pattern) = schema.get("pattern").and_then(Value::as_str)
                && !pattern_matches(pattern, text)
            {
                errors.push(format!("{path}: {text:?} does not match {pattern}"));
            }
        }
        if let Some(items) = value.as_array() {
            if let Some(minimum) = schema.get("minItems").and_then(Value::as_u64)
                && (items.len() as u64) < minimum
            {
                errors.push(format!("{path}: fewer than {minimum} items"));
            }
            if let Some(maximum) = schema.get("maxItems").and_then(Value::as_u64)
                && (items.len() as u64) > maximum
            {
                errors.push(format!("{path}: more than {maximum} items"));
            }
            if let Some(item_schema) = schema.get("items") {
                for (position, item) in items.iter().enumerate() {
                    self.walk(
                        document,
                        item_schema,
                        item,
                        &format!("{path}[{position}]"),
                        errors,
                    );
                }
            }
        }
        if let Some(map) = value.as_object() {
            for required in schema
                .get("required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let key = required.as_str().unwrap();
                if !map.contains_key(key) {
                    errors.push(format!("{path}: {key} is required"));
                }
            }
            let properties = schema.get("properties").and_then(Value::as_object);
            for (key, item) in map {
                if let Some(property) = properties.and_then(|properties| properties.get(key)) {
                    self.walk(document, property, item, &format!("{path}.{key}"), errors);
                } else if let Some(additional) = schema.get("additionalProperties") {
                    self.walk(document, additional, item, &format!("{path}.{key}"), errors);
                }
            }
        }
    }
}

/// A character set and how many times it repeats (at least, at most).
type Atom = (Vec<(char, char)>, usize, usize);

/// The patterns the schemas use: anchors, literals, `\.`, `[...]` classes
/// with ranges, and `{n}`, `{n,}` and `+` quantifiers.
fn pattern_matches(pattern: &str, text: &str) -> bool {
    let pattern = pattern
        .strip_prefix('^')
        .unwrap()
        .strip_suffix('$')
        .unwrap();
    let mut atoms: Vec<Atom> = Vec::new();
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let set = match chars[i] {
            '[' => {
                let mut set = Vec::new();
                i += 1;
                while chars[i] != ']' {
                    if chars.get(i + 1) == Some(&'-') && chars[i + 2] != ']' {
                        set.push((chars[i], chars[i + 2]));
                        i += 3;
                    } else {
                        set.push((chars[i], chars[i]));
                        i += 1;
                    }
                }
                set
            }
            '\\' => {
                i += 1;
                vec![(chars[i], chars[i])]
            }
            c => vec![(c, c)],
        };
        i += 1;
        let (mut low, mut high) = (1, 1);
        if chars.get(i) == Some(&'+') {
            high = usize::MAX;
            i += 1;
        } else if chars.get(i) == Some(&'{') {
            let close = i + chars[i..].iter().position(|c| *c == '}').unwrap();
            let inside: String = chars[i + 1..close].iter().collect();
            match inside.split_once(',') {
                Some((a, "")) => (low, high) = (a.parse().unwrap(), usize::MAX),
                Some((a, b)) => (low, high) = (a.parse().unwrap(), b.parse().unwrap()),
                None => (low, high) = (inside.parse().unwrap(), inside.parse().unwrap()),
            }
            i = close + 1;
        }
        atoms.push((set, low, high));
    }
    fn matches(atoms: &[Atom], text: &[char]) -> bool {
        let Some(((set, low, high), rest)) = atoms.split_first() else {
            return text.is_empty();
        };
        let run = text
            .iter()
            .take_while(|c| set.iter().any(|(a, b)| (*a..=*b).contains(*c)))
            .count()
            .min(*high);
        (*low..=run)
            .rev()
            .any(|taken| matches(rest, &text[taken..]))
    }
    matches(&atoms, &text.chars().collect::<Vec<_>>())
}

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
