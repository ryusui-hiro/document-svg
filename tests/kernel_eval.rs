//! `docsvg kernel-eval` end to end, and the documents it reads and writes
//! against `schemas/kernel-eval-1.0.schema.json`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

#[path = "support/json_schema.rs"]
mod json_schema;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kernel-eval")
}

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("kernel-eval")
        .args(arguments)
        .output()
        .unwrap()
}

fn schemas() -> json_schema::Schemas {
    json_schema::Schemas {
        root: Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas"),
    }
}

fn valid(value: &Value) {
    let errors = schemas().check("kernel-eval-1.0.schema.json", value);
    assert!(errors.is_empty(), "{errors:#?}");
}

fn json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn the_fixtures_and_traces_follow_the_schema() {
    for name in ["plan.json", "nonfinite-plan.json"] {
        valid(&json(&fixtures().join(name)));
    }
    for name in ["trace-measured.jsonl", "trace-static.jsonl"] {
        for line in std::fs::read_to_string(fixtures().join(name))
            .unwrap()
            .lines()
        {
            valid(&serde_json::from_str(line).unwrap());
        }
    }
    let mut broken = json(&fixtures().join("plan.json"));
    broken["unit"] = "px".into();
    assert!(
        !schemas()
            .check("kernel-eval-1.0.schema.json", &broken)
            .is_empty()
    );
}

#[test]
fn run_import_compare_and_refuse_from_the_command_line() {
    let out = tempfile::tempdir().unwrap();
    let dir = out.path().to_str().unwrap();
    let plan = fixtures().join("plan.json");
    let run = docsvg(&["run", plan.to_str().unwrap(), "--output", dir]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let table = String::from_utf8(run.stdout).unwrap();
    assert!(table.contains("flatten.adaptive@1/dense/tolerance=0.05"));
    assert!(table.contains("recommended: flatten.adaptive@1/dense/tolerance=0.05"));
    let report_path = out.path().join("report.json");
    let report = json(&report_path);
    valid(&report);
    let svg = std::fs::read_to_string(out.path().join("pareto.svg")).unwrap();
    assert!(svg.contains("data-row=\"flatten.uniform@1/dense/steps=16\""));
    assert!(svg.contains(report["digest"].as_str().unwrap()));

    // Byte for byte the same on a second run.
    let again = tempfile::tempdir().unwrap();
    let run = docsvg(&[
        "run",
        plan.to_str().unwrap(),
        "--output",
        again.path().to_str().unwrap(),
    ]);
    assert!(run.status.success());
    for name in ["report.json", "pareto.svg"] {
        assert_eq!(
            std::fs::read(out.path().join(name)).unwrap(),
            std::fs::read(again.path().join(name)).unwrap(),
            "{name}"
        );
    }

    let measured = out.path().join("measured.json");
    let import = docsvg(&[
        "import",
        report_path.to_str().unwrap(),
        fixtures().join("trace-measured.jsonl").to_str().unwrap(),
        "--output",
        measured.to_str().unwrap(),
    ]);
    assert!(
        import.status.success(),
        "{}",
        String::from_utf8_lossy(&import.stderr)
    );
    let measured_report = json(&measured);
    valid(&measured_report);
    let set = &measured_report["measurements"][0];
    assert_eq!(set["kind"], "measured");
    assert_eq!(
        set["rows"][0]["metrics"]["cycles"]["samples"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
    assert_eq!(
        set["rows"][0]["metrics"]["cycles"]["outliers"],
        serde_json::json!([5])
    );
    assert_eq!(set["rows"][0]["timeouts"], 1);

    let estimated = out.path().join("estimated.json");
    let import = docsvg(&[
        "import",
        measured.to_str().unwrap(),
        fixtures().join("trace-static.jsonl").to_str().unwrap(),
        "--output",
        estimated.to_str().unwrap(),
    ]);
    assert!(import.status.success());
    let estimated_report = json(&estimated);
    valid(&estimated_report);
    assert_eq!(estimated_report["measurements"][1]["status"], "unsupported");
    assert_eq!(estimated_report["measurements"][0]["kind"], "measured");

    // Another build of the same kernel on the same target is not mixed in.
    let other_build = std::fs::read_to_string(fixtures().join("trace-measured.jsonl"))
        .unwrap()
        .replace("example-fw-1", "example-fw-2");
    let other_path = out.path().join("other.jsonl");
    std::fs::write(&other_path, other_build).unwrap();
    let refused = docsvg(&[
        "import",
        measured.to_str().unwrap(),
        other_path.to_str().unwrap(),
        "--output",
        out.path().join("mixed.json").to_str().unwrap(),
    ]);
    assert_eq!(refused.status.code(), Some(3));
    let refusals: Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(refusals["refusals"][0]["code"], "build_mismatch");
    assert!(!out.path().join("mixed.json").exists());

    let comparison_path = out.path().join("comparison.json");
    let compare = docsvg(&[
        "compare",
        report_path.to_str().unwrap(),
        "--base-kernel",
        "flatten.uniform@1",
        "--candidate-kernel",
        "flatten.adaptive@1",
        "--output",
        comparison_path.to_str().unwrap(),
    ]);
    let comparison = json(&comparison_path);
    valid(&comparison);
    assert_eq!(comparison["mode"], "at_equal_quality");
    assert_eq!(
        compare.status.code(),
        Some(if comparison["status"] == "rejected" {
            1
        } else {
            0
        })
    );
    let same = docsvg(&[
        "compare",
        report_path.to_str().unwrap(),
        "--base-kernel",
        "flatten.adaptive@1",
        "--candidate-kernel",
        "flatten.adaptive@1",
    ]);
    assert!(same.status.success());
    let mismatch = docsvg(&[
        "compare",
        report_path.to_str().unwrap(),
        "--base-kernel",
        "flatten.adaptive@1",
        "--candidate-kernel",
        "raster.resvg@1",
    ]);
    assert_eq!(mismatch.status.code(), Some(3));

    // A changed report is refused rather than trusted.
    let tampered = std::fs::read_to_string(&report_path).unwrap().replacen(
        "\"status\": \"ok\"",
        "\"status\": \"failed\"",
        1,
    );
    let tampered_path = out.path().join("tampered.json");
    std::fs::write(&tampered_path, tampered).unwrap();
    assert_eq!(
        docsvg(&["table", tampered_path.to_str().unwrap()])
            .status
            .code(),
        Some(3)
    );
}

#[test]
fn a_stale_case_is_refused_with_exit_status_3() {
    let folder = tempfile::tempdir().unwrap();
    for name in ["small.svg", "boundary.svg", "dense.svg", "plan.json"] {
        std::fs::copy(fixtures().join(name), folder.path().join(name)).unwrap();
    }
    let svg = folder.path().join("small.svg");
    let text = std::fs::read_to_string(&svg)
        .unwrap()
        .replace("r=\"0.5\"", "r=\"0.6\"");
    std::fs::write(&svg, text).unwrap();
    let output = docsvg(&[
        "run",
        folder.path().join("plan.json").to_str().unwrap(),
        "--output",
        folder.path().join("out").to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(3));
    let refusals: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(refusals["refusals"][0]["code"], "stale_case");
    assert!(!folder.path().join("out").exists());
}

#[test]
fn kernels_and_schema_are_listed() {
    let kernels: Value = serde_json::from_slice(&docsvg(&["kernels"]).stdout).unwrap();
    let ids: Vec<&str> = kernels
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "flatten.adaptive",
            "flatten.uniform",
            "flatten.work_ir",
            "simplify.rdp",
            "compact.path_data",
            "raster.resvg"
        ]
    );
    let schema = docsvg(&["schema"]);
    assert_eq!(
        schema.stdout,
        std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/kernel-eval-1.0.schema.json")
        )
        .unwrap()
    );
}
