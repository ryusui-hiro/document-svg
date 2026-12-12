//! `docsvg trace` end to end, and the documents it reads and writes
//! against `schemas/fwtrace-1.0.schema.json`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use document_svg::fwtrace::{
    IndexSources, Query, QueryOptions, TraceInput, build_index, query, query_element,
};
use serde_json::Value;

// The shared pattern matcher (no extra dependency).
#[path = "support/json_schema.rs"]
mod json_schema;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fwtrace")
}

fn fixture(name: &str) -> String {
    fixtures().join(name).to_str().unwrap().to_string()
}

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("trace")
        .args(arguments)
        .output()
        .unwrap()
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn schema() -> Value {
    serde_json::from_str(&text(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/fwtrace-1.0.schema.json"),
    ))
    .unwrap()
}

/// A small validator for the keywords the schema uses, with `$defs`
/// entry points the shared one does not offer.
fn validate(root: &Value, schema: &Value, value: &Value, at: &str, problems: &mut Vec<String>) {
    let target = |reference: &str| -> Value {
        let name = reference.strip_prefix("#/$defs/").unwrap();
        root["$defs"][name].clone()
    };
    let mut known: Vec<String> = Vec::new();
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        let referenced = target(reference);
        validate(root, &referenced, value, at, problems);
        if let Some(properties) = referenced.get("properties").and_then(Value::as_object) {
            known.extend(properties.keys().cloned());
        }
    }
    if let Some(kind) = schema.get("type") {
        let kinds: Vec<&str> = match kind {
            Value::String(one) => vec![one.as_str()],
            Value::Array(many) => many.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        let fits = kinds.iter().any(|kind| match *kind {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "number" => value.is_number(),
            "integer" => value.is_u64() || value.is_i64(),
            "boolean" => value.is_boolean(),
            other => panic!("type {other}"),
        });
        if !fits {
            problems.push(format!("{at}: {value} is not {kinds:?}"));
            return;
        }
    }
    if let Some(constant) = schema.get("const")
        && constant != value
    {
        problems.push(format!("{at}: {value} is not {constant}"));
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array)
        && !options.contains(value)
    {
        problems.push(format!("{at}: {value} is not one of {options:?}"));
    }
    if let Some(number) = value.as_f64() {
        if let Some(minimum) = schema.get("minimum").and_then(Value::as_f64)
            && number < minimum
        {
            problems.push(format!("{at}: {number} < {minimum}"));
        }
        if let Some(minimum) = schema.get("exclusiveMinimum").and_then(Value::as_f64)
            && number <= minimum
        {
            problems.push(format!("{at}: {number} <= {minimum}"));
        }
    }
    if let Some(string) = value.as_str() {
        if let Some(minimum) = schema.get("minLength").and_then(Value::as_u64)
            && (string.chars().count() as u64) < minimum
        {
            problems.push(format!("{at}: too short"));
        }
        if let Some(pattern) = schema.get("pattern").and_then(Value::as_str)
            && !json_schema::pattern_matches(pattern, string)
        {
            problems.push(format!("{at}: {string:?} does not match {pattern}"));
        }
    }
    if let Some(items) = value.as_array() {
        if let Some(minimum) = schema.get("minItems").and_then(Value::as_u64)
            && (items.len() as u64) < minimum
        {
            problems.push(format!("{at}: fewer than {minimum} items"));
        }
        if let Some(maximum) = schema.get("maxItems").and_then(Value::as_u64)
            && (items.len() as u64) > maximum
        {
            problems.push(format!("{at}: more than {maximum} items"));
        }
        if let Some(item) = schema.get("items") {
            for (index, element) in items.iter().enumerate() {
                validate(root, item, element, &format!("{at}[{index}]"), problems);
            }
        }
    }
    if let Some(object) = value.as_object() {
        for key in schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if !object.contains_key(key.as_str().unwrap()) {
                problems.push(format!("{at}: {key} is required"));
            }
        }
        let properties = schema.get("properties").and_then(Value::as_object);
        if let Some(properties) = properties {
            known.extend(properties.keys().cloned());
        }
        for (key, element) in object {
            let path = format!("{at}.{key}");
            match properties.and_then(|p| p.get(key)) {
                Some(property) => validate(root, property, element, &path, problems),
                None => match schema.get("additionalProperties") {
                    Some(Value::Bool(false)) => problems.push(format!("{path}: not allowed")),
                    Some(extra @ Value::Object(_)) => {
                        validate(root, extra, element, &path, problems);
                    }
                    _ => {
                        if schema.get("unevaluatedProperties") == Some(&Value::Bool(false))
                            && !known.contains(key)
                        {
                            problems.push(format!("{path}: not allowed"));
                        }
                    }
                },
            }
        }
    }
    if let Some(branches) = schema.get("oneOf").and_then(Value::as_array) {
        let passing = branches
            .iter()
            .filter(|branch| {
                let mut inner = Vec::new();
                validate(root, branch, value, at, &mut inner);
                inner.is_empty()
            })
            .count();
        if passing != 1 {
            problems.push(format!("{at}: {passing} branches of oneOf match {value}"));
        }
    }
}

fn conforms(definition: Option<&str>, value: &Value) -> Vec<String> {
    let root = schema();
    let schema = match definition {
        Some(name) => root["$defs"][name].clone(),
        None => root.clone(),
    };
    let mut problems = Vec::new();
    validate(&root, &schema, value, "$", &mut problems);
    problems
}

#[test]
fn inputs_index_and_query_results_follow_the_schema() {
    for run in ["normal", "stop", "skew"] {
        let session: Value =
            serde_json::from_str(&text(&fixtures().join(format!("{run}/session.json")))).unwrap();
        assert_eq!(conforms(None, &session), Vec::<String>::new(), "{run}");
        for (file, definition) in [
            ("actions.jsonl", "action_record"),
            ("cpu0.jsonl", "instruction_record"),
        ] {
            for line in text(&fixtures().join(format!("{run}/{file}"))).lines() {
                let record: Value = serde_json::from_str(line).unwrap();
                assert_eq!(
                    conforms(Some(definition), &record),
                    Vec::<String>::new(),
                    "{line}"
                );
            }
        }
        let read = |name: &str| std::fs::read(fixtures().join(name)).unwrap();
        let (session, actions, trace, symbols, svg) = (
            read(&format!("{run}/session.json")),
            read(&format!("{run}/actions.jsonl")),
            read(&format!("{run}/cpu0.jsonl")),
            read("symbols.json"),
            read("plot.svg"),
        );
        let index = build_index(&IndexSources {
            session: &session,
            actions: &actions,
            instructions: vec![TraceInput {
                stream: None,
                bytes: &trace,
            }],
            symbols: Some(&symbols),
            svg: Some(&svg),
            cancel: None,
        })
        .unwrap();
        let value = serde_json::to_value(&index).unwrap();
        assert_eq!(
            conforms(Some("index"), &value),
            Vec::<String>::new(),
            "{run}"
        );
        for element in ["stroke-a", "stroke-b", "stroke-c", "border"] {
            let result =
                serde_json::to_value(query_element(&index, element, &QueryOptions::default()))
                    .unwrap();
            assert_eq!(
                conforms(Some("query_result"), &result),
                Vec::<String>::new(),
                "{run} {element}"
            );
        }
        let refused = query(
            &index,
            &Query::Code {
                pc: None,
                range: None,
                function: Some("main".into()),
                line: None,
                build_id: Some("other".into()),
            },
            &QueryOptions::default(),
        );
        let refused = serde_json::to_value(refused).unwrap();
        assert_eq!(
            conforms(Some("query_result"), &refused),
            Vec::<String>::new()
        );
    }
    for name in [
        "symbols.json",
        "symbols-other-build.json",
        "symbols-stripped.json",
    ] {
        let table: Value = serde_json::from_str(&text(&fixtures().join(name))).unwrap();
        assert_eq!(
            conforms(Some("symbols"), &table),
            Vec::<String>::new(),
            "{name}"
        );
    }
    // The schema refuses a host time standing in for the order of records.
    assert!(!conforms(
        Some("instruction_record"),
        &serde_json::json!({"record": "insn", "epoch": 0, "sequence": 0, "pc": "0x1", "host_t": 1.0})
    )
    .is_empty());
}

#[test]
fn index_query_overlay_and_import_on_the_command_line() {
    let folder = tempfile::tempdir().unwrap();
    let index = folder.path().join("index.json");
    let index_path = index.to_str().unwrap();
    let build = |run: &str, output: &str, extra: &[&str]| {
        let mut arguments = vec![
            "index".to_string(),
            fixture(&format!("{run}/session.json")),
            "--actions".into(),
            fixture(&format!("{run}/actions.jsonl")),
            "--instructions".into(),
            fixture(&format!("{run}/cpu0.jsonl")),
            "--symbols".into(),
            fixture("symbols.json"),
            "--svg".into(),
            fixture("plot.svg"),
            "--output".into(),
            output.to_string(),
        ];
        arguments.extend(extra.iter().map(|s| s.to_string()));
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        docsvg(&arguments)
    };
    let built = build("stop", index_path, &[]);
    assert!(built.status.success(), "{built:?}");
    let printed = String::from_utf8_lossy(&built.stdout);
    assert!(
        printed.contains("6 confirmed, 0 probable, 0 ambiguous"),
        "{printed}"
    );
    // The same inputs give the same bytes.
    let again = folder.path().join("again.json");
    assert!(build("stop", again.to_str().unwrap(), &[]).status.success());
    assert_eq!(text(&index), text(&again));

    let ask = |arguments: &[&str]| -> (Option<i32>, Value) {
        let mut all = vec!["query", index_path];
        all.extend_from_slice(arguments);
        let output = docsvg(&all);
        (
            output.status.code(),
            serde_json::from_slice(&output.stdout).unwrap_or(Value::Null),
        )
    };
    let (code, element) = ask(&["--element", "stroke-b"]);
    assert_eq!(code, Some(0));
    assert_eq!(element["status"], "found");
    assert_eq!(element["events"][0]["kind"], "stop");
    let (_, isr) = ask(&[
        "--function",
        "limit_switch_isr",
        "--build-id",
        "fw-xy-1.4.0+a1b2c3",
    ]);
    assert_eq!(isr["elements"], serde_json::json!(["stroke-b"]));
    let (_, by_line) = ask(&["--line", "src/isr.c:8"]);
    assert_eq!(by_line["elements"], serde_json::json!(["stroke-b"]));
    let (_, by_range) = ask(&["--range", "0x80000300..0x8000032f"]);
    assert_eq!(by_range["elements"], serde_json::json!(["stroke-b"]));
    let (_, at) = ask(&["--time", "3.07..3.095"]);
    assert_eq!(at["total"], 2);
    let (_, empty) = ask(&["--element", "stroke-c"]);
    assert_eq!(empty["status"], "empty");
    assert_eq!(empty["reasons"][0]["code"], "no_operations");
    let (code, other) = ask(&["--pc", "0x80000300", "--build-id", "fw-xy-1.3.9+ffff00"]);
    assert_eq!(code, Some(3));
    assert_eq!(other["refusals"][0]["code"], "build_id_mismatch");
    let (_, paged) = ask(&["--element", "stroke-b", "--limit", "2"]);
    assert_eq!(paged["next_cursor"], 2);
    assert!(
        !docsvg(&["query", index_path, "--element", "a", "--operation", "b"])
            .status
            .success()
    );

    // A drawing of another revision is refused, exit status 3.
    let moved = folder.path().join("moved.svg");
    std::fs::write(
        &moved,
        text(&fixtures().join("plot.svg")).replace("M20 60", "M22 60"),
    )
    .unwrap();
    let (code, stale) = ask(&["--element", "stroke-b", "--svg", moved.to_str().unwrap()]);
    assert_eq!(code, Some(3));
    assert_eq!(stale["refusals"][0]["code"], "stale_document");
    // A trace of another build is not joined.
    let mut arguments = vec![
        "index".to_string(),
        fixture("normal/session.json"),
        "--actions".into(),
        fixture("normal/actions.jsonl"),
        "--instructions".into(),
        fixture("normal/cpu0-other-build.jsonl"),
        "--output".into(),
        folder
            .path()
            .join("other.json")
            .to_str()
            .unwrap()
            .to_string(),
    ];
    let other = docsvg(&arguments.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(other.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&other.stdout).contains("build_id_mismatch"));
    assert!(!folder.path().join("other.json").exists());
    // A partial index (lost records, lost synchronisation) exits 1.
    let skew = folder.path().join("skew.json");
    assert_eq!(
        build("skew", skew.to_str().unwrap(), &[]).status.code(),
        Some(1)
    );

    // The overlay.
    let drawn = folder.path().join("overlay.svg");
    let overlay = docsvg(&[
        "overlay",
        index_path,
        "--svg",
        &fixture("plot.svg"),
        "--output",
        drawn.to_str().unwrap(),
        "--function",
        "limit_switch_isr",
    ]);
    assert!(overlay.status.success(), "{overlay:?}");
    let drawn = text(&drawn);
    assert!(drawn.contains("data-element-id=\"stroke-b\""));
    assert!(!drawn.contains("data-element-id=\"stroke-a\""));

    // Importing a Renode trace with the session's declared build.
    let mut session: Value =
        serde_json::from_str(&text(&fixtures().join("normal/session.json"))).unwrap();
    session["streams"][1]["format"] = "renode-text".into();
    session["streams"][1]["build_id"] = "fw-xy-1.4.0+a1b2c3".into();
    let session_path = folder.path().join("session.json");
    std::fs::write(&session_path, session.to_string()).unwrap();
    let imported = folder.path().join("cpu0.jsonl");
    let import = docsvg(&[
        "import",
        &fixture("renode/cpu0.txt"),
        "--session",
        session_path.to_str().unwrap(),
        "--stream",
        "cpu0",
        "--output",
        imported.to_str().unwrap(),
    ]);
    assert!(import.status.success(), "{import:?}");
    let report: Value = serde_json::from_slice(&import.stdout).unwrap();
    assert_eq!(report["verified"], false);
    assert_eq!(report["build_id_source"], "declared");
    for line in text(&imported).lines() {
        let record: Value = serde_json::from_str(line).unwrap();
        assert_eq!(
            conforms(Some("instruction_record"), &record),
            Vec::<String>::new()
        );
    }
    arguments = vec![
        "index".to_string(),
        session_path.to_str().unwrap().to_string(),
        "--actions".into(),
        fixture("normal/actions.jsonl"),
        "--instructions".into(),
        format!("cpu0={}", fixture("renode/cpu0.txt")),
        "--output".into(),
        folder
            .path()
            .join("renode.json")
            .to_str()
            .unwrap()
            .to_string(),
    ];
    let renode = docsvg(&arguments.iter().map(String::as_str).collect::<Vec<_>>());
    assert!(renode.status.success(), "{renode:?}");
    assert!(String::from_utf8_lossy(&renode.stdout).contains("unverified_adapter"));
}

#[test]
fn schema_and_adapters_are_printed() {
    let schema = docsvg(&["schema"]);
    assert!(schema.status.success());
    assert_eq!(
        String::from_utf8(schema.stdout).unwrap(),
        document_svg::fwtrace::SCHEMA
    );
    let adapters = docsvg(&["adapters"]);
    let list: Value = serde_json::from_slice(&adapters.stdout).unwrap();
    assert_eq!(list[0]["name"], "jsonl");
    assert_eq!(list[1]["name"], "renode-text");
    assert_eq!(list[1]["verified"], false);
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .any(|a| a["name"] == "itm-swo" && a["implemented"] == false)
    );
}
