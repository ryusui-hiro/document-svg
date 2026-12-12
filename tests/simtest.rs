//! `docsvg simtest` end to end, and the documents it writes against
//! `schemas/simtest-1.0.schema.json`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use document_svg::simtest::{
    BindOptions, KinematicAdapter, SimAdapter, bind, parse_contract, simulate,
};
use serde_json::Value;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/simtest")
}

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("simtest")
        .args(arguments)
        .output()
        .unwrap()
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn schema() -> Value {
    serde_json::from_str(&text(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/simtest-1.0.schema.json"),
    ))
    .unwrap()
}

/// A small validator for the keywords the schema uses.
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
        let hex = |s: &str, n: usize| {
            s.len() == n && s.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
        };
        match schema.get("pattern").and_then(Value::as_str) {
            Some("^[0-9a-f]{64}$") if !hex(string, 64) => {
                problems.push(format!("{at}: {string} is not a SHA-256"));
            }
            Some("^rend-[0-9a-f]{16}$")
                if !string
                    .strip_prefix("rend-")
                    .is_some_and(|rest| hex(rest, 16)) =>
            {
                problems.push(format!("{at}: {string} is not a rendition id"));
            }
            _ => {}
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
fn contracts_traces_results_and_capabilities_follow_the_schema() {
    let svg = std::fs::read(fixtures().join("cell.svg")).unwrap();
    let adapter = KinematicAdapter::new();
    let capabilities = serde_json::to_value(adapter.capabilities()).unwrap();
    assert_eq!(
        conforms(Some("capabilities"), &capabilities),
        Vec::<String>::new()
    );
    for name in ["normal.json", "dropout.json", "delayed.json"] {
        let raw: Value = serde_json::from_str(&text(&fixtures().join(name))).unwrap();
        assert_eq!(conforms(None, &raw), Vec::<String>::new(), "{name}");
        let draft = parse_contract(&text(&fixtures().join(name))).unwrap();
        let contract = bind(&draft, &svg, &BindOptions::default()).unwrap();
        let bound: Value = serde_json::from_str(&contract.to_json().unwrap()).unwrap();
        assert_eq!(conforms(None, &bound), Vec::<String>::new(), "{name}");
        let (trace, result) = simulate(&contract, &adapter, Some(&svg));
        for line in trace.unwrap().lines() {
            let record: Value = serde_json::from_str(line).unwrap();
            assert_eq!(
                conforms(Some("trace_record"), &record),
                Vec::<String>::new(),
                "{line}"
            );
        }
        let result = serde_json::to_value(&result).unwrap();
        assert_eq!(
            conforms(Some("result"), &result),
            Vec::<String>::new(),
            "{name}"
        );
    }
    // A refused result follows it too, and the schema refuses a reading of 0
    // standing for missing data written as false.
    let draft = parse_contract(&text(&fixtures().join("normal.json"))).unwrap();
    let (_, refused) = simulate(&draft, &adapter, None);
    let refused = serde_json::to_value(&refused).unwrap();
    assert_eq!(conforms(Some("result"), &refused), Vec::<String>::new());
    assert!(!conforms(Some("reading"), &serde_json::json!({"missing": false})).is_empty());
    assert!(!conforms(Some("reading"), &serde_json::json!({"value": 0})).is_empty());
}

#[test]
fn bind_check_run_and_evaluate_on_the_command_line() {
    let folder = tempfile::tempdir().unwrap();
    let svg = fixtures().join("cell.svg");
    let svg = svg.to_str().unwrap();
    let contract = folder.path().join("contract.json");
    let output = docsvg(&[
        "bind",
        fixtures().join("dropout.json").to_str().unwrap(),
        "--svg",
        svg,
        "--output",
        contract.to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{output:?}");
    let contract = contract.to_str().unwrap();

    let check = docsvg(&["check", contract, "--svg", svg]);
    assert!(check.status.success(), "{check:?}");
    assert!(String::from_utf8_lossy(&check.stdout).contains("\"ok\": true"));

    let mut outputs = Vec::new();
    for name in ["first", "second"] {
        let out = folder.path().join(name);
        let run = docsvg(&[
            "run",
            contract,
            "--svg",
            svg,
            "--output",
            out.to_str().unwrap(),
        ]);
        assert!(run.status.success(), "{run:?}");
        let printed = String::from_utf8(run.stdout).unwrap();
        assert!(printed.contains("5 pass, 0 fail, 0 unknown"), "{printed}");
        assert!(out.join("overlay.svg").is_file());
        outputs.push(out);
    }
    // The same contract and seed give the same bytes.
    for file in ["trace.jsonl", "result.json", "overlay.svg"] {
        assert_eq!(
            text(&outputs[0].join(file)),
            text(&outputs[1].join(file)),
            "{file}"
        );
    }
    // Judging the recorded trace gives the same result.
    let judged = folder.path().join("judged");
    let evaluate = docsvg(&[
        "evaluate",
        contract,
        outputs[0].join("trace.jsonl").to_str().unwrap(),
        "--svg",
        svg,
        "--output",
        judged.to_str().unwrap(),
    ]);
    assert!(evaluate.status.success(), "{evaluate:?}");
    assert_eq!(
        text(&judged.join("result.json")),
        text(&outputs[0].join("result.json"))
    );

    // A changed drawing is refused before running, with exit status 3.
    let moved = folder.path().join("moved.svg");
    std::fs::write(
        &moved,
        text(Path::new(svg)).replace("x=\"120\"", "x=\"118\""),
    )
    .unwrap();
    let stale = docsvg(&[
        "run",
        contract,
        "--svg",
        moved.to_str().unwrap(),
        "--output",
        folder.path().join("stale").to_str().unwrap(),
    ]);
    assert_eq!(stale.status.code(), Some(3), "{stale:?}");
    assert!(String::from_utf8_lossy(&stale.stdout).contains("stale_document"));
    assert!(!folder.path().join("stale/trace.jsonl").exists());

    // A calibration the contract does not assume is not a mismatch; one it
    // does assume must match.
    let mut calibrated: Value = serde_json::from_str(&text(Path::new(contract))).unwrap();
    calibrated["frame"]["calibration"] = serde_json::json!({"id": "cell", "version": "2"});
    let calibrated_path = folder.path().join("calibrated.json");
    std::fs::write(&calibrated_path, calibrated.to_string()).unwrap();
    let calibrated_path = calibrated_path.to_str().unwrap();
    let wrong = docsvg(&["check", calibrated_path, "--calibration", "cell@1"]);
    assert_eq!(wrong.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&wrong.stdout).contains("calibration_mismatch"));
    let right = docsvg(&["check", calibrated_path, "--calibration", "cell@2"]);
    assert!(right.status.success(), "{right:?}");

    // The delayed fixture fails one tight expectation: exit status 1.
    let delayed = folder.path().join("delayed.json");
    assert!(
        docsvg(&[
            "bind",
            fixtures().join("delayed.json").to_str().unwrap(),
            "--svg",
            svg,
            "--output",
            delayed.to_str().unwrap(),
        ])
        .status
        .success()
    );
    let run = docsvg(&[
        "run",
        delayed.to_str().unwrap(),
        "--output",
        folder.path().join("delayed").to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(run.status.code(), Some(1));
    let result: Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(result["summary"]["fail"], 1);
    assert_eq!(result["source_check"], "not_checked");
}

#[test]
fn schema_and_adapters_are_printed() {
    let schema = docsvg(&["schema"]);
    assert!(schema.status.success());
    assert_eq!(
        String::from_utf8(schema.stdout).unwrap(),
        document_svg::simtest::SCHEMA
    );
    let adapters = docsvg(&["adapters"]);
    assert!(adapters.status.success());
    let list: Value = serde_json::from_slice(&adapters.stdout).unwrap();
    assert_eq!(list[0]["adapter"], "kinematic");
    assert_eq!(list[0]["clock"], "virtual");
    let bad = docsvg(&[
        "bind",
        fixtures().join("normal.json").to_str().unwrap(),
        "--svg",
    ]);
    assert!(!bad.status.success());
}
