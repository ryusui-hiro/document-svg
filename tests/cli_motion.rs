//! `docsvg motion`: editable motion for still SVG assets.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(arguments)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap()
}

fn fixture(name: &str) -> String {
    Path::new("tests/fixtures/motion")
        .join(name)
        .display()
        .to_string()
}

fn ok(output: &Output) -> String {
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn path(folder: &tempfile::TempDir, name: &str) -> PathBuf {
    folder.path().join(name)
}

#[test]
fn validate_passes_the_fixtures_and_names_unresolved_ids() {
    for name in ["logo", "icon", "caption"] {
        let out = ok(&docsvg(&[
            "motion",
            "validate",
            &fixture(&format!("{name}.svg")),
            &fixture(&format!("{name}.motion.json")),
        ]));
        assert!(out.contains("binding(s) resolve"), "{out}");
        assert!(!out.contains("not valid"), "{out}");
    }
    let folder = tempfile::tempdir().unwrap();
    let renamed = path(&folder, "logo.svg");
    std::fs::write(
        &renamed,
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture("logo.svg")))
            .unwrap()
            .replace(r#"id="word""#, r#"id="wordmark""#),
    )
    .unwrap();
    let output = docsvg(&[
        "motion",
        "validate",
        renamed.to_str().unwrap(),
        &fixture("logo.motion.json"),
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["unresolved"], serde_json::json!(["word"]));
    assert_eq!(report["issues"][0]["code"], "unresolved-id");
}

#[test]
fn export_writes_svg_and_lottie_with_their_reports() {
    let folder = tempfile::tempdir().unwrap();
    let svg = path(&folder, "caption.svg");
    let out = ok(&docsvg(&[
        "motion",
        "export",
        &fixture("caption.svg"),
        &fixture("caption.motion.json"),
        "--output",
        svg.to_str().unwrap(),
        "--text",
        "name=佐藤 太郎",
        "--recolor",
        "#14213d=#7b1e3c",
        "--speed",
        "2",
    ]));
    assert!(out.contains("animated SVG"), "{out}");
    let written = std::fs::read_to_string(&svg).unwrap();
    assert!(written.contains("佐藤 太郎"));
    assert!(written.contains("#7b1e3c"));
    assert!(written.contains(r#"dur="0.6s""#));
    assert!(written.contains("<animateTransform"));
    let lottie = path(&folder, "caption.json");
    let output = docsvg(&[
        "motion",
        "export",
        &fixture("caption.svg"),
        &fixture("caption.motion.json"),
        "--output",
        lottie.to_str().unwrap(),
        "--json",
    ]);
    let report: Value = serde_json::from_str(&ok(&output)).unwrap();
    assert_eq!(report["format"], "lottie");
    assert!(
        report["dropped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d.as_str().unwrap().contains("clip"))
    );
    let document: Value = serde_json::from_str(&std::fs::read_to_string(&lottie).unwrap()).unwrap();
    assert_eq!(document["fr"], 25.0);
    assert_eq!(document["op"], 30.0);
}

#[test]
fn frames_sample_draft_and_schema() {
    let folder = tempfile::tempdir().unwrap();
    let frames = path(&folder, "frames");
    let output = docsvg(&[
        "motion",
        "frames",
        &fixture("icon.svg"),
        &fixture("icon.motion.json"),
        "--output",
        frames.to_str().unwrap(),
        "--state",
        "success",
        "--width",
        "32",
        "--json",
    ]);
    let report: Value = serde_json::from_str(&ok(&output)).unwrap();
    assert_eq!(report["state"], "success");
    // 0.6 s at 20 fps, ends included.
    assert_eq!(report["frames"].as_array().unwrap().len(), 13);
    assert!(frames.join("frame-0013-0.600s.png").is_file());

    let out = ok(&docsvg(&[
        "motion",
        "sample",
        &fixture("logo.motion.json"),
        "--at",
        "0,1",
    ]));
    let samples: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        samples[1]["elements"][0]["scale"],
        serde_json::json!([1.0, 1.0])
    );

    let draft = path(&folder, "draft.json");
    ok(&docsvg(&[
        "motion",
        "draft",
        &fixture("icon.svg"),
        "--prompt",
        "成功したら弾む",
        "--state",
        "success",
        "--duration",
        "0.8",
        "--id",
        "check",
        "--output",
        draft.to_str().unwrap(),
    ]));
    ok(&docsvg(&[
        "motion",
        "validate",
        &fixture("icon.svg"),
        draft.to_str().unwrap(),
    ]));

    let schema: Value = serde_json::from_str(&ok(&docsvg(&["motion", "schema"]))).unwrap();
    assert_eq!(schema["properties"]["motion"]["const"], "1.0");
}
