//! `docsvg counterexample` end to end, and the documents it writes against
//! `schemas/counterexample-1.0.schema.json`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/counterexample")
}

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("counterexample")
        .args(arguments)
        .output()
        .unwrap()
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn schema() -> Value {
    serde_json::from_str(&text(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/counterexample-1.0.schema.json"),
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
            "null" => value.is_null(),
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

/// Every file of a dataset folder, by path relative to it.
fn files(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(folder) = stack.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let relative = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                found.push((relative, std::fs::read(&path).unwrap()));
            }
        }
    }
    found.sort();
    found
}

#[test]
fn specification_cases_manifest_and_replay_follow_the_schema() {
    let spec: Value = serde_json::from_str(&text(&fixtures().join("aisle.json"))).unwrap();
    assert_eq!(conforms(None, &spec), Vec::<String>::new());
    let folder = tempfile::tempdir().unwrap();
    let out = folder.path().join("dataset");
    let generate = docsvg(&[
        "generate",
        fixtures().join("aisle.json").to_str().unwrap(),
        "--output",
        out.to_str().unwrap(),
        "--json",
    ]);
    assert!(generate.status.success(), "{generate:?}");
    let printed: Value = serde_json::from_slice(&generate.stdout).unwrap();
    let manifest: Value = serde_json::from_str(&text(&out.join("manifest.json"))).unwrap();
    assert_eq!(printed, manifest);
    assert_eq!(conforms(Some("manifest"), &manifest), Vec::<String>::new());
    let mut count = 0;
    for line in text(&out.join("cases.jsonl")).lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        assert_eq!(
            conforms(Some("case"), &case),
            Vec::<String>::new(),
            "{line}"
        );
        count += 1;
    }
    assert_eq!(count, 23);
    let replay = docsvg(&["replay", out.to_str().unwrap(), "--json"]);
    assert!(replay.status.success(), "{replay:?}");
    let report: Value = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(
        conforms(Some("replay_report"), &report),
        Vec::<String>::new()
    );
    // A case's contract is a simtest contract.
    let contract: Value =
        serde_json::from_str(&text(&out.join("cases/case-0001/contract.json"))).unwrap();
    assert_eq!(contract["format"], "document-svg/simtest");
    // The schema refuses a case expected to do anything but pass.
    let mut wrong =
        serde_json::from_str::<Value>(text(&out.join("cases.jsonl")).lines().next().unwrap())
            .unwrap();
    wrong["expected"] = "fail".into();
    assert!(!conforms(Some("case"), &wrong).is_empty());
}

#[test]
fn generate_check_and_replay_on_the_command_line() {
    let folder = tempfile::tempdir().unwrap();
    let spec = fixtures().join("aisle.json");
    let spec = spec.to_str().unwrap();
    let check = docsvg(&["check", spec]);
    assert!(check.status.success(), "{check:?}");
    assert!(String::from_utf8_lossy(&check.stdout).contains("\"ok\": true"));

    let mut outputs = Vec::new();
    for name in ["first", "second"] {
        let out = folder.path().join(name);
        let run = docsvg(&["generate", spec, "--output", out.to_str().unwrap()]);
        assert!(run.status.success(), "{run:?}");
        let printed = String::from_utf8(run.stdout).unwrap();
        assert!(
            printed.contains(
                "20 cases: 9 pass, 9 fail, 2 invalid, 0 excluded, 0 incomplete (18 ran); 3 shrunk"
            ),
            "{printed}"
        );
        assert!(printed.contains("falsified clear-of-shelf-b"), "{printed}");
        assert!(
            printed.contains("aisle-gap fails at 20 mm (holds at 20.5)"),
            "{printed}"
        );
        outputs.push(out);
    }
    // The same specification and seed give the same bytes, file for file.
    let first = files(&outputs[0]);
    assert_eq!(first, files(&outputs[1]));
    assert!(
        first
            .iter()
            .any(|(path, _)| path == "cases/case-0001/overlay.svg")
    );
    assert!(first.iter().any(|(path, _)| path == "overlay.svg"));

    let dataset = outputs[0].to_str().unwrap();
    let svg = fixtures().join("warehouse.svg");
    let replay = docsvg(&["replay", dataset, "--svg", svg.to_str().unwrap()]);
    assert!(replay.status.success(), "{replay:?}");
    let printed = String::from_utf8(replay.stdout).unwrap();
    assert!(
        printed.contains("21 judged again (replay): 21 same, 0 different, 2 not run"),
        "{printed}"
    );

    // Traces from another runner: the dataset's own, copied, match.
    let runner = folder.path().join("runner");
    std::fs::create_dir_all(&runner).unwrap();
    for (path, bytes) in &first {
        if let Some(case) = path
            .strip_prefix("cases/")
            .and_then(|p| p.strip_suffix("/trace.jsonl"))
        {
            std::fs::write(runner.join(format!("{case}.jsonl")), bytes).unwrap();
        }
    }
    let external = docsvg(&[
        "replay",
        dataset,
        "--traces",
        runner.to_str().unwrap(),
        "--json",
    ]);
    assert!(external.status.success(), "{external:?}");
    let report: Value = serde_json::from_slice(&external.stdout).unwrap();
    assert_eq!(report["origin"], "external");
    assert_eq!(report["summary"]["same"], 21);

    // A changed result is refused with exit status 3.
    let result = outputs[0].join("cases/case-0003/result.json");
    std::fs::write(&result, text(&result).replace("\"fail\"", "\"pass\"")).unwrap();
    let stale = docsvg(&["replay", dataset]);
    assert_eq!(stale.status.code(), Some(3), "{stale:?}");
    assert!(String::from_utf8_lossy(&stale.stdout).contains("stale_file"));

    // A specification in another unit is refused before generating.
    let mut other: Value = serde_json::from_str(&text(Path::new(spec))).unwrap();
    other["scene"]["frame"]["unit"] = "m".into();
    let copy = fixtures().join("aisle.json");
    let moved = folder.path().join("spec-in-metres.json");
    let mut relative = other.clone();
    relative["scene"]["drawing"]["path"] = copy
        .with_file_name("warehouse.svg")
        .to_str()
        .unwrap()
        .into();
    relative["scene"]["contract"]["path"] = copy
        .with_file_name("warehouse.json")
        .to_str()
        .unwrap()
        .into();
    std::fs::write(&moved, relative.to_string()).unwrap();
    let refused = docsvg(&[
        "generate",
        moved.to_str().unwrap(),
        "--output",
        folder.path().join("none").to_str().unwrap(),
    ]);
    assert_eq!(refused.status.code(), Some(3), "{refused:?}");
    assert!(String::from_utf8_lossy(&refused.stdout).contains("unit_mismatch"));
    assert!(!folder.path().join("none").exists());
}

#[test]
fn the_schema_is_printed() {
    let schema = docsvg(&["schema"]);
    assert!(schema.status.success());
    assert_eq!(
        String::from_utf8(schema.stdout).unwrap(),
        document_svg::counterexample::SCHEMA
    );
}
