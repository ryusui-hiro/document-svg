//! `docsvg goal` end to end on the synthetic fixture goal, and the
//! documents it reads and writes against
//! `schemas/improvement-goal-1.0.schema.json`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

#[path = "support/json_schema.rs"]
mod json_schema;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/goal")
}

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("goal")
        .args(arguments)
        .output()
        .unwrap()
}

fn valid(value: &Value) {
    let schemas = json_schema::Schemas {
        root: Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas"),
    };
    let errors = schemas.check("improvement-goal-1.0.schema.json", value);
    assert!(errors.is_empty(), "{errors:#?}");
}

fn json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn scoring_twice_gives_the_same_bytes_and_follows_the_schema() {
    let goal = fixtures().join("goal.json");
    let goal = goal.to_str().unwrap();
    valid(&json(Path::new(goal)));
    let out = tempfile::tempdir().unwrap();
    let first = out.path().join("0000.json");
    let again = out.path().join("again.json");
    let scored = docsvg(&[
        "score",
        goal,
        "--label",
        "base",
        "--output",
        first.to_str().unwrap(),
    ]);
    assert!(
        scored.status.success(),
        "{}",
        String::from_utf8_lossy(&scored.stderr)
    );
    let rescored = docsvg(&[
        "score",
        goal,
        "--label",
        "base",
        "--output",
        again.to_str().unwrap(),
    ]);
    assert!(rescored.status.success());
    // Byte for byte, on standard output and in the file.
    assert_eq!(scored.stdout, rescored.stdout);
    assert_eq!(
        std::fs::read(&first).unwrap(),
        std::fs::read(&again).unwrap()
    );
    assert_eq!(std::fs::read(&first).unwrap(), scored.stdout);
    let text = String::from_utf8(scored.stdout).unwrap();
    for absolute in [
        fixtures().display().to_string(),
        out.path().display().to_string(),
        std::env::temp_dir().display().to_string(),
    ] {
        assert!(!text.contains(&absolute), "{absolute} in the scorecard");
    }
    let card = json(&first);
    valid(&card);
    assert_eq!(card["status"], "baseline");
    assert_eq!(card["summary"]["new"], 4);

    // The same build against itself: nothing moved, but the required check
    // was not reported, so the change is not acceptable yet.
    let incomplete = docsvg(&["score", goal, "--baseline", first.to_str().unwrap()]);
    assert_eq!(incomplete.status.code(), Some(1));
    let incomplete: Value = serde_json::from_slice(&incomplete.stdout).unwrap();
    assert_eq!(incomplete["status"], "incomplete");
    let second = out.path().join("0001.json");
    let same = docsvg(&[
        "score",
        goal,
        "--baseline",
        first.to_str().unwrap(),
        "--label",
        "step-1",
        "--check",
        "unit-tests=passed",
        "--tokens",
        "4200",
        "--output",
        second.to_str().unwrap(),
    ]);
    assert!(same.status.success());
    let card = json(&second);
    valid(&card);
    assert_eq!(card["status"], "no_change");
    assert_eq!(card["cost"]["tokens"], 4200);
    assert_eq!(card["cost"]["reported_by"], "caller");
    let failed = docsvg(&[
        "score",
        goal,
        "--baseline",
        first.to_str().unwrap(),
        "--check",
        "unit-tests=failed",
    ]);
    assert_eq!(failed.status.code(), Some(1));

    let history = out.path().join("history.json");
    let listed = docsvg(&[
        "history",
        goal,
        first.to_str().unwrap(),
        second.to_str().unwrap(),
        "--output",
        history.to_str().unwrap(),
    ]);
    assert!(listed.status.success());
    let history = json(&history);
    valid(&history);
    assert_eq!(history["totals"]["changes"], 1);
    assert_eq!(history["totals"]["tokens"], 4200);
    assert_eq!(history["steps"][1]["chained"], true);
    assert_eq!(history["stop"]["stop"], false);

    let table = docsvg(&["table", second.to_str().unwrap()]);
    assert!(table.status.success());
    let table = String::from_utf8(table.stdout).unwrap();
    assert!(table.contains("**no_change**"), "{table}");
    assert!(table.contains("unit-tests passed"));
}

#[test]
fn refusals_exit_with_status_3_and_measure_nothing() {
    let out = tempfile::tempdir().unwrap();
    let goal = fixtures().join("goal.json");
    let first = out.path().join("0000.json");
    assert!(
        docsvg(&[
            "score",
            goal.to_str().unwrap(),
            "--output",
            first.to_str().unwrap()
        ])
        .status
        .success()
    );
    // A baseline changed after it was written.
    let tampered =
        std::fs::read_to_string(&first)
            .unwrap()
            .replacen("\"worse\": 0", "\"worse\": 1", 1);
    let tampered_path = out.path().join("tampered.json");
    std::fs::write(&tampered_path, tampered).unwrap();
    let refused = docsvg(&[
        "score",
        goal.to_str().unwrap(),
        "--baseline",
        tampered_path.to_str().unwrap(),
    ]);
    assert_eq!(refused.status.code(), Some(3));
    let refusals: Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(refusals["refusals"][0]["code"], "invalid_scorecard");

    // A goal that reaches outside its folder.
    let outside = out.path().join("outside.json");
    let text = std::fs::read_to_string(&goal)
        .unwrap()
        .replace("corpus/parts.csv", "../goal/corpus/parts.csv");
    std::fs::write(&outside, text).unwrap();
    let refused = docsvg(&["score", outside.to_str().unwrap()]);
    assert_eq!(refused.status.code(), Some(3));
    let refusals: Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(refusals["refusals"][0]["code"], "invalid_goal");

    // A check the goal does not require.
    let refused = docsvg(&["score", goal.to_str().unwrap(), "--check", "deploy=passed"]);
    assert_eq!(refused.status.code(), Some(3));

    // The schema is the repository's file.
    let schema = docsvg(&["schema"]);
    assert!(schema.status.success());
    assert_eq!(
        String::from_utf8(schema.stdout).unwrap(),
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/improvement-goal-1.0.schema.json")
        )
        .unwrap()
    );
}
