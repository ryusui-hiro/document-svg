//! The visual spec: schema, validation, layout, deterministic drawing, the
//! sidecar, changes, the fake provider and the multi-format export report.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use document_svg::visual_spec::{
    ComposeOptions, ExportOptions, FakeProvider, FolderAssets, GenerateOptions, InlineAssetsOnly,
    OutputFormat, Severity, VisualSpec, apply_changes, compose, compose_files, export, generate,
    parse_changes, parse_spec, validate,
};
use serde_json::Value;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/visual-spec")
}

fn read(name: &str) -> String {
    std::fs::read_to_string(fixtures().join(name)).unwrap()
}

fn architecture() -> VisualSpec {
    parse_spec(&read("architecture.json")).unwrap()
}

fn assets() -> FolderAssets {
    FolderAssets::new(fixtures())
}

// --- a small JSON Schema checker: the keywords the spec's schema uses -------

fn resolve<'a>(root: &'a Value, schema: &'a Value) -> &'a Value {
    match schema.get("$ref").and_then(Value::as_str) {
        Some(reference) => {
            let name = reference.strip_prefix("#/$defs/").expect("local $ref");
            resolve(root, &root["$defs"][name])
        }
        None => schema,
    }
}

fn conforms(root: &Value, schema: &Value, value: &Value, path: &str, errors: &mut Vec<String>) {
    let schema = resolve(root, schema);
    if let Some(expected) = schema.get("type").and_then(Value::as_str) {
        let ok = match expected {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "number" => value.is_number(),
            "integer" => value.is_i64() || value.is_u64(),
            "boolean" => value.is_boolean(),
            other => panic!("type {other} is not used by the schema"),
        };
        if !ok {
            errors.push(format!("{path}: not {expected}"));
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
    if let Some(number) = value.as_f64() {
        if let Some(minimum) = schema.get("minimum").and_then(Value::as_f64)
            && number < minimum
        {
            errors.push(format!("{path}: {number} < {minimum}"));
        }
        if let Some(maximum) = schema.get("maximum").and_then(Value::as_f64)
            && number > maximum
        {
            errors.push(format!("{path}: {number} > {maximum}"));
        }
        if let Some(minimum) = schema.get("exclusiveMinimum").and_then(Value::as_f64)
            && number <= minimum
        {
            errors.push(format!("{path}: {number} <= {minimum}"));
        }
    }
    if let Some(text) = value.as_str() {
        let length = text.chars().count() as u64;
        if schema
            .get("minLength")
            .and_then(Value::as_u64)
            .is_some_and(|minimum| length < minimum)
            || schema
                .get("maxLength")
                .and_then(Value::as_u64)
                .is_some_and(|maximum| length > maximum)
        {
            errors.push(format!("{path}: length {length}"));
        }
    }
    if let Some(object) = value.as_object() {
        for name in schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if !object.contains_key(name.as_str().unwrap()) {
                errors.push(format!("{path}: missing {name}"));
            }
        }
        let properties = schema.get("properties").and_then(Value::as_object);
        for (key, item) in object {
            let here = format!("{path}/{key}");
            if let Some(names) = schema.get("propertyNames") {
                conforms(root, names, &Value::String(key.clone()), &here, errors);
            }
            match properties.and_then(|properties| properties.get(key)) {
                Some(property) => conforms(root, property, item, &here, errors),
                None => match schema.get("additionalProperties") {
                    Some(Value::Bool(false)) => errors.push(format!("{here}: not allowed")),
                    Some(Value::Bool(true)) | None => {}
                    Some(additional) => conforms(root, additional, item, &here, errors),
                },
            }
        }
    }
    if let (Some(items), Some(array)) = (schema.get("items"), value.as_array()) {
        for (index, item) in array.iter().enumerate() {
            conforms(root, items, item, &format!("{path}/{index}"), errors);
        }
    }
    let passes = |branch: &Value| {
        let mut inner = Vec::new();
        conforms(root, branch, value, path, &mut inner);
        inner.is_empty()
    };
    if let Some(branches) = schema.get("oneOf").and_then(Value::as_array)
        && branches.iter().filter(|branch| passes(branch)).count() != 1
    {
        errors.push(format!("{path}: not exactly one of oneOf"));
    }
    if let Some(branches) = schema.get("anyOf").and_then(Value::as_array)
        && !branches.iter().any(passes)
    {
        errors.push(format!("{path}: none of anyOf"));
    }
    for branch in schema
        .get("allOf")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        conforms(root, branch, value, path, errors);
    }
    if let (Some(condition), Some(then)) = (schema.get("if"), schema.get("then"))
        && passes(condition)
    {
        conforms(root, then, value, path, errors);
    }
}

fn schema() -> Value {
    serde_json::from_str(document_svg::visual_spec::SCHEMA).unwrap()
}

fn schema_errors(value: &Value) -> Vec<String> {
    let root = schema();
    let mut errors = Vec::new();
    conforms(&root, &root, value, "", &mut errors);
    errors
}

#[test]
fn the_schema_file_is_the_one_the_crate_ships() {
    let file = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/visual-spec-1.0.schema.json"),
    )
    .unwrap();
    assert_eq!(file, document_svg::visual_spec::SCHEMA);
    let root = schema();
    assert_eq!(root["properties"]["version"]["const"], "1.0");
    assert_eq!(
        root["$defs"]["element"]["properties"]["type"]["enum"],
        serde_json::json!(["text", "shape", "image", "group", "connector"])
    );
}

#[test]
fn fixtures_follow_the_schema_and_bad_ones_do_not() {
    for name in ["architecture.json", "report-checks.json"] {
        let value: Value = serde_json::from_str(&read(name)).unwrap();
        assert_eq!(schema_errors(&value), Vec::<String>::new(), "{name}");
    }
    let invalid: Value = serde_json::from_str(&read("invalid.json")).unwrap();
    let errors = schema_errors(&invalid);
    assert!(
        errors
            .iter()
            .any(|error| error.starts_with("/placement/a/width")),
        "{errors:?}"
    );
    // The spec as written back by the crate follows the schema too.
    let written: Value = serde_json::from_str(&architecture().to_json().unwrap()).unwrap();
    assert_eq!(schema_errors(&written), Vec::<String>::new());
}

#[test]
fn a_spec_round_trips_through_json() {
    let spec = architecture();
    let text = spec.to_json().unwrap();
    let again = parse_spec(&text).unwrap();
    assert_eq!(again, spec);
    assert_eq!(again.to_json().unwrap(), text);
    // Content, relations, assets, placement and data stay in their sections.
    let value: Value = serde_json::from_str(&text).unwrap();
    for section in [
        "elements",
        "relations",
        "assets",
        "placement",
        "data",
        "extensions",
    ] {
        assert!(value.get(section).is_some(), "{section}");
    }
    assert!(value["elements"][2].get("x").is_none());
    assert_eq!(value["placement"]["users"]["x"], 32.0);
}

#[test]
fn ids_data_relations_and_connectors_are_kept_after_drawing() {
    let spec = architecture();
    let composition = compose(&spec, &assets(), &ComposeOptions::default()).unwrap();
    let ids = spec
        .walk()
        .iter()
        .map(|(element, _)| element.id.clone())
        .collect::<Vec<_>>();
    let sidecar_ids = composition
        .sidecar
        .elements
        .iter()
        .map(|element| element.id.clone())
        .collect::<Vec<_>>();
    assert_eq!(sidecar_ids, ids);
    for id in &ids {
        assert!(
            composition.svg.contains(&format!("id=\"{id}\"")),
            "{id} is not an SVG id"
        );
        assert!(
            composition
                .svg
                .contains(&format!("data-source-id=\"{id}\""))
        );
    }
    assert_eq!(composition.sidecar.relations, spec.relations);
    assert_eq!(composition.sidecar.data, spec.data);
    assert_eq!(composition.sidecar.extensions, spec.extensions);
    let db = composition
        .sidecar
        .elements
        .iter()
        .find(|element| element.id == "db")
        .unwrap();
    assert_eq!(db.data, spec.find("db").unwrap().data);
    assert_eq!(db.parent.as_deref(), Some("private"));
    for (connector, from, to, relation) in [
        ("c-users-alb", "users", "alb", "r-request"),
        ("c-alb-web", "alb", "web", "r-forward"),
        ("c-web-db", "web", "db", "r-query"),
    ] {
        let element = composition
            .sidecar
            .elements
            .iter()
            .find(|element| element.id == connector)
            .unwrap();
        assert_eq!(element.from.as_deref(), Some(from));
        assert_eq!(element.to.as_deref(), Some(to));
        assert_eq!(element.relation.as_deref(), Some(relation));
        assert!(element.points.len() >= 2);
    }
    // The elbow connector has only horizontal and vertical segments.
    let elbow = &composition
        .sidecar
        .elements
        .iter()
        .find(|element| element.id == "c-alb-web")
        .unwrap()
        .points;
    assert!(elbow.len() > 2);
    for pair in elbow.windows(2) {
        assert!(
            pair[0][0] == pair[1][0] || pair[0][1] == pair[1][1],
            "{elbow:?}"
        );
    }
    // Japanese and English text are kept as text, and the picture embedded.
    assert!(composition.svg.contains("利用者"));
    assert!(composition.svg.contains("Customers"));
    assert!(composition.svg.contains("data:image/png;base64,"));
    let logo = &composition.sidecar.assets[0];
    assert!(logo.resolved && logo.width_px == Some(48.0) && logo.used_by == ["logo"]);
    // Long labels are wrapped inside their shapes.
    let db_lines = &db.lines;
    assert!(db_lines.len() >= 2, "{db_lines:?}");
}

#[test]
fn the_same_spec_and_settings_draw_the_same_bytes() {
    let spec = architecture();
    let first = compose(&spec, &assets(), &ComposeOptions::default()).unwrap();
    let second = compose(&spec, &assets(), &ComposeOptions::default()).unwrap();
    assert_eq!(first.svg, second.svg);
    assert_eq!(
        first.sidecar_json().unwrap(),
        second.sidecar_json().unwrap()
    );
    let folder = tempfile::tempdir().unwrap();
    let (a, b) = (folder.path().join("a"), folder.path().join("b"));
    export(&first, &a, &ExportOptions::default()).unwrap();
    export(&second, &b, &ExportOptions::default()).unwrap();
    for name in [
        "diagram.svg",
        "diagram.sidecar.json",
        "diagram.png",
        "diagram.pdf",
        "diagram.pptx",
    ] {
        assert_eq!(
            std::fs::read(a.join(name)).unwrap(),
            std::fs::read(b.join(name)).unwrap(),
            "{name} differs between two runs"
        );
    }
}

#[test]
fn validation_explains_undefined_ids_unresolved_assets_and_bad_coordinates() {
    let spec = parse_spec(&read("invalid.json")).unwrap();
    let diagnostics = validate(&spec, &assets(), &ComposeOptions::default());
    let codes = diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect::<BTreeSet<_>>();
    for code in [
        "undefined-id",
        "undefined-asset",
        "unresolved-asset",
        "invalid-coordinate",
        "missing-placement",
        "missing-endpoint",
    ] {
        assert!(codes.contains(code), "{code} not in {codes:?}");
    }
    for diagnostic in &diagnostics {
        assert!(!diagnostic.message.is_empty());
        assert!(diagnostic.path.starts_with('/'), "{diagnostic}");
    }
    let find = |code: &str, path: &str| {
        diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == code && diagnostic.path == path)
            .unwrap_or_else(|| panic!("no {code} at {path}: {diagnostics:#?}"))
    };
    assert!(
        find("undefined-id", "/elements/4/to")
            .message
            .contains("nowhere")
    );
    assert!(
        find("undefined-id", "/placement/unknown")
            .message
            .contains("unknown")
    );
    assert!(
        find("unresolved-asset", "/assets/photo")
            .message
            .contains("does not exist")
    );
    assert!(
        find("invalid-coordinate", "/placement/a/width")
            .message
            .contains("-40")
    );
    let rejected = compose(&spec, &assets(), &ComposeOptions::default()).unwrap_err();
    assert_eq!(rejected.diagnostics, diagnostics);
    assert!(rejected.to_string().contains("undefined-id"));

    // Pictures are never fetched, and paths do not leave the spec's folder.
    let mut remote = architecture();
    remote.assets.get_mut("logo").unwrap().src = "https://example.com/logo.png".into();
    let diagnostics = validate(&remote, &assets(), &ComposeOptions::default());
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == "unresolved-asset" && d.message.contains("not fetched"))
    );
    remote.assets.get_mut("logo").unwrap().src = "../visual-spec/assets/logo.png".into();
    let diagnostics = validate(&remote, &assets(), &ComposeOptions::default());
    assert!(diagnostics.iter().any(|d| d.code == "unresolved-asset"));
    // In the browser build only data: URIs are read.
    let diagnostics = validate(
        &architecture(),
        &InlineAssetsOnly,
        &ComposeOptions::default(),
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == "unresolved-asset" && d.message.contains("data:"))
    );
}

#[test]
fn text_that_does_not_parse_says_where() {
    let problems = parse_spec("{\"version\": \"1.0\", \"canvas\": {\"width\": 10}}").unwrap_err();
    assert_eq!(problems[0].code, "schema");
    assert!(
        problems[0].path.starts_with("line 1 column"),
        "{:?}",
        problems[0]
    );
    assert!(problems[0].message.contains("height"));
    let problems = parse_spec(
        r#"{"version": "1.0", "canvas": {"width": 10, "height": 10}, "elements": [{"id": "a", "type": "shape", "colour": "red"}]}"#,
    )
    .unwrap_err();
    assert!(problems[0].message.contains("colour"), "{:?}", problems[0]);
    // A fenced block, as models often write, is read.
    let fenced = format!("```json\n{}\n```", read("architecture.json"));
    assert_eq!(parse_spec(&fenced).unwrap(), architecture());
}

#[test]
fn layout_findings_are_warnings_with_reasons() {
    let spec = parse_spec(&read("report-checks.json")).unwrap();
    let strict = validate(&spec, &assets(), &ComposeOptions::default());
    assert!(
        strict
            .iter()
            .any(|d| d.code == "unresolved-asset" && d.severity == Severity::Error)
    );
    let options = ComposeOptions {
        allow_missing_assets: true,
        ..ComposeOptions::default()
    };
    let composition = compose(&spec, &assets(), &options).unwrap();
    let by_code = |code: &str| {
        composition
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == code)
            .map(|diagnostic| diagnostic.element.clone().unwrap_or_default())
            .collect::<Vec<_>>()
    };
    assert_eq!(by_code("text-overflow"), ["tight"]);
    assert_eq!(by_code("text-clipped"), ["cut"]);
    assert!(
        composition
            .diagnostics
            .iter()
            .all(|d| d.severity == Severity::Warning)
    );
    assert_eq!(composition.placeholders, ["hole"]);
    assert!(composition.svg.contains("missing picture: missing"));
    assert!(composition.svg.contains("clip-path=\"url(#cut.clip)\""));

    let mut off = architecture();
    off.placement.get_mut("users").unwrap().x = Some(900.0);
    let diagnostics = validate(&off, &assets(), &ComposeOptions::default());
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == "outside-canvas" && d.element.as_deref() == Some("users"))
    );
}

#[test]
fn every_export_reports_what_stayed_editable_and_what_went_wrong() {
    let spec = parse_spec(&read("report-checks.json")).unwrap();
    let options = ComposeOptions {
        allow_missing_assets: true,
        ..ComposeOptions::default()
    };
    let composition = compose(&spec, &assets(), &options).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let report = export(&composition, folder.path(), &ExportOptions::default()).unwrap();
    assert_eq!(report.outputs.len(), 4);
    for item in &report.outputs {
        assert!(Path::new(&item.path).is_file());
        assert!(item.bytes > 0);
    }
    let output = |format: OutputFormat| {
        report
            .outputs
            .iter()
            .find(|item| item.format == format)
            .unwrap()
    };
    let svg = output(OutputFormat::Svg);
    assert_eq!(svg.fidelity, "vector");
    assert!(svg.editable.text > 0 && svg.editable.shapes > 0);
    assert_eq!(svg.editable.pictures, 0);
    for raster in [OutputFormat::Png, OutputFormat::Pdf] {
        let item = output(raster);
        assert_eq!(item.fidelity, "raster");
        assert_eq!(item.editable.text, 0);
        assert_eq!(item.editable.pictures, 1);
        assert_eq!(item.kept_as_pictures, ["the whole page"]);
    }
    assert_eq!(output(OutputFormat::Png).pixel_size, Some([480, 267]));
    assert!(
        output(OutputFormat::Pdf)
            .unsupported
            .iter()
            .any(|note| note.contains("vector PDF"))
    );
    let pptx = output(OutputFormat::Pptx);
    assert_eq!(pptx.fidelity, "vector");
    assert!(
        pptx.editable.text > 0 && pptx.editable.shapes > 0,
        "{pptx:?}"
    );
    assert!(pptx.unsupported.iter().any(|note| note.contains("glue")));

    // Missing glyphs, text out of its frame and the unresolved picture.
    let glyphs = report
        .text
        .missing_glyphs
        .iter()
        .find(|missing| missing.element == "glyphs")
        .expect("U+0378 has no glyph in any font");
    assert!(glyphs.codepoints.contains(&"U+0378".to_owned()));
    if report.text.font_faces > 0 {
        assert!(
            report
                .text
                .overflow
                .iter()
                .any(|f| f.element == "tight" && f.kind == "overflow")
        );
        assert!(
            report
                .text
                .overflow
                .iter()
                .any(|f| f.element == "cut" && f.kind == "clipped")
        );
    }
    assert_eq!(report.unresolved_assets, ["missing"]);
    assert_eq!(report.placeholders, ["hole"]);
    assert!(
        report
            .not_reconstructed
            .iter()
            .any(|note| note.contains("formulas"))
    );
    let json = serde_json::to_value(&report).unwrap();
    assert!(json["timings"]["layout_ms"].is_number());
    assert!(json["outputs"][0]["elapsed_ms"].is_number());
}

#[test]
fn one_change_to_the_spec_regenerates_every_output() {
    let folder = tempfile::tempdir().unwrap();
    let out = folder.path().join("out");
    let spec_path = fixtures().join("architecture.json");
    let before = compose_files(
        &spec_path,
        &out,
        &[],
        &ComposeOptions::default(),
        &ExportOptions::default(),
    )
    .unwrap();
    let old_svg = std::fs::read_to_string(out.join("diagram.svg")).unwrap();
    assert!(old_svg.contains("Web アプリケーションサーバー"));
    assert_eq!(before.outputs.len(), 4);

    let changes = parse_changes(&read("changes.json")).unwrap();
    let after = compose_files(
        &spec_path,
        &out,
        &changes,
        &ComposeOptions::default(),
        &ExportOptions::default(),
    )
    .unwrap();
    let svg = std::fs::read_to_string(out.join("diagram.svg")).unwrap();
    assert!(svg.contains("注文 API サーバー"), "the text change");
    assert!(!svg.contains("Web アプリケーションサーバー"));
    assert!(svg.contains("#111827"), "the dark theme's background");
    assert!(svg.contains("id=\"cache\"") && svg.contains("id=\"c-web-cache\""));
    let sidecar: Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("diagram.sidecar.json")).unwrap())
            .unwrap();
    let connector = sidecar["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|element| element["id"] == "c-web-cache")
        .unwrap();
    assert_eq!(connector["from"], "web");
    assert_eq!(connector["to"], "cache");
    assert_eq!(connector["data"]["ttl_seconds"], 60);
    assert!(
        sidecar["relations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "r-cache")
    );
    let written =
        parse_spec(&std::fs::read_to_string(out.join("diagram.spec.json")).unwrap()).unwrap();
    assert_eq!(written, apply_changes(&architecture(), &changes).unwrap());
    // PPTX names its parts by the spec's ids, and carries the new text.
    let slide = pptx_slide(&out.join("diagram.pptx"));
    assert!(slide.contains("name=\"cache\""), "{slide}");
    assert!(slide.contains("注文 API サーバー"));
    assert_eq!(after.elements, before.elements + 2);
    assert_eq!(after.connectors, before.connectors + 1);
    // The PNG and PDF were drawn again from the changed spec.
    assert_ne!(
        before.outputs[1].bytes, after.outputs[1].bytes,
        "the PNG did not change"
    );
}

fn pptx_slide(path: &Path) -> String {
    let file = std::fs::File::open(path).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let mut slide = archive.by_name("ppt/slides/slide1.xml").unwrap();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut slide, &mut text).unwrap();
    text
}

#[test]
fn changes_apply_all_or_nothing() {
    let spec = architecture();
    let changes = parse_changes(
        r#"[{"op": "set_text", "id": "web", "text": "x"}, {"op": "set_text", "id": "nope", "text": "y"}]"#,
    )
    .unwrap();
    let problems = apply_changes(&spec, &changes).unwrap_err();
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].path, "/changes/1");
    let problems = parse_changes(r#"[{"op": "paint_it_black"}]"#).unwrap_err();
    assert_eq!(problems[0].code, "schema");
    let duplicate =
        parse_changes(r#"{"op": "add_element", "element": {"id": "web", "type": "shape"}}"#)
            .unwrap();
    assert!(
        apply_changes(&spec, &duplicate).unwrap_err()[0]
            .message
            .contains("already used")
    );
    let removed = apply_changes(
        &spec,
        &parse_changes(r#"{"op": "remove_element", "id": "db"}"#).unwrap(),
    )
    .unwrap();
    assert!(removed.find("db").is_none() && !removed.placement.contains_key("db"));
    // The connector and relation still pointing at it are reported.
    let diagnostics = validate(&removed, &assets(), &ComposeOptions::default());
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == "undefined-id" && d.message.contains("\"db\""))
    );
}

#[test]
fn a_fake_provider_exercises_the_model_loop_offline() {
    let good = read("architecture.json");
    let undefined = good.replace("\"relation\": \"r-forward\"", "\"relation\": \"r-nope\"");
    let mut provider = FakeProvider::new([
        "Here is your diagram!".to_owned(),
        undefined.clone(),
        format!("```json\n{good}\n```"),
    ]);
    let generated = generate(
        &mut provider,
        "Draw the order system for a slide and a web page",
        &assets(),
        &GenerateOptions::default(),
    )
    .unwrap();
    assert_eq!(generated.attempts, 3);
    assert_eq!(generated.spec, architecture());
    assert_eq!(provider.requests.len(), 3);
    assert!(provider.requests[0].diagnostics.is_empty());
    assert_eq!(provider.requests[1].diagnostics[0].code, "schema");
    assert!(
        provider.requests[2]
            .diagnostics
            .iter()
            .any(|d| d.code == "undefined-id" && d.message.contains("r-nope"))
    );
    assert_eq!(
        provider.requests[2].previous_output.as_deref(),
        Some(undefined.as_str())
    );
    assert!(
        provider
            .requests
            .iter()
            .all(|r| r.instruction.contains("order system"))
    );

    let mut stubborn = FakeProvider::new([undefined]);
    let failure = generate(
        &mut stubborn,
        "draw",
        &assets(),
        &GenerateOptions {
            max_attempts: 1,
            ..GenerateOptions::default()
        },
    )
    .unwrap_err();
    assert_eq!(failure.attempts, 1);
    assert!(failure.to_string().contains("undefined-id"));

    let mut broken = FakeProvider::default().then_fail("rate limited");
    let failure =
        generate(&mut broken, "draw", &assets(), &GenerateOptions::default()).unwrap_err();
    assert_eq!(failure.diagnostics[0].code, "provider");
    assert!(failure.diagnostics[0].message.contains("rate limited"));
}

#[test]
fn the_cli_composes_checks_and_prints_the_schema() {
    let folder = tempfile::tempdir().unwrap();
    let spec = fixtures().join("architecture.json");
    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["compose"])
        .arg(&spec)
        .arg("--output")
        .arg(folder.path())
        .args(["--format", "svg,pptx", "--name", "arch", "--json"])
        .arg("--change")
        .arg(fixtures().join("changes.json"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["outputs"].as_array().unwrap().len(), 2);
    for name in [
        "arch.svg",
        "arch.pptx",
        "arch.sidecar.json",
        "arch.spec.json",
        "arch.report.json",
    ] {
        assert!(folder.path().join(name).is_file(), "{name}");
    }
    assert!(!folder.path().join("arch.png").exists());

    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["compose", "--check"])
        .arg(fixtures().join("invalid.json"))
        .output()
        .unwrap();
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("undefined-id at /elements/4/to"),
        "{stderr}"
    );

    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["compose", "--schema"])
        .output()
        .unwrap();
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        document_svg::visual_spec::SCHEMA
    );
}
