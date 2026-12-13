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

fn frames(dir: &Path, asset: &str, recipe: &str, extra: &[&str]) -> Output {
    let mut args = vec![
        "motion",
        "frames",
        asset,
        recipe,
        "--output",
        dir.to_str().unwrap(),
    ];
    args.extend_from_slice(extra);
    docsvg(&args)
}

fn frame_index(dir: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(dir.join("frames.index.json")).unwrap()).unwrap()
}

#[test]
fn frame_index_preserves_explicit_seconds_edits_and_source_bytes() {
    use document_svg::motion::sha256_hex;
    let folder = tempfile::tempdir().unwrap();
    let asset = fixture("caption.svg");
    let recipe = fixture("caption.motion.json");
    let edits = [
        "--speed",
        "2",
        "--amplitude",
        "0.5",
        "--width",
        "240",
        "--text",
        "name=佐藤 太郎",
        "--recolor",
        "#14213d=#7b1e3c",
    ];
    let mut args = edits.to_vec();
    args.extend(["--at", "0.4001,0.4002,0.05,0.4001", "--index", "--json"]);
    let dir = path(&folder, "first");
    let report: Value = serde_json::from_str(&ok(&frames(&dir, &asset, &recipe, &args))).unwrap();
    let index = frame_index(&dir);
    assert_eq!(index["schema"], "document-svg/motion-frame-index");
    assert_eq!(index["schema_version"], "1.0");
    assert_eq!(
        index["source"]["asset_sha256"],
        sha256_hex(&std::fs::read(&asset).unwrap())
    );
    assert_eq!(
        index["source"]["motion_sha256"],
        sha256_hex(&std::fs::read(&recipe).unwrap())
    );
    assert_eq!(index["sampling"], serde_json::json!({"mode":"explicit"}));
    assert_eq!(index["state"], "in");
    assert_eq!(index["state_duration_seconds"], 0.6);
    assert_eq!(index["loop"], false);
    assert_eq!(
        index["canvas"],
        serde_json::json!({"width":240,"height":60,"background":"transparent"})
    );
    assert_eq!(
        index["render"],
        serde_json::json!({"speed":2.0,"amplitude":0.5,"width":240,
       "text":[["name","佐藤 太郎"]],"recolor":[["#14213d","#7b1e3c"]]})
    );
    let other = path(&folder, "repeat");
    ok(&frames(&other, &asset, &recipe, &args));
    assert_eq!(
        std::fs::read(dir.join("frames.index.json")).unwrap(),
        std::fs::read(other.join("frames.index.json")).unwrap()
    );
    for (i, seconds) in [0.4001, 0.4002, 0.05, 0.4001].into_iter().enumerate() {
        let row = &index["frames"][i];
        assert_eq!(row["seconds"], seconds);
        assert_eq!(row["sequence"], i + 1);
        let filename = format!("frame-{:04}-{seconds:.3}s.png", i + 1);
        assert_eq!(row["png"], filename);
        assert_eq!(report["frames"][i]["seconds"], seconds);
        let bytes = std::fs::read(dir.join(&filename)).unwrap();
        assert_eq!(row["sha256"], sha256_hex(&bytes));
        assert_eq!(bytes, std::fs::read(other.join(&filename)).unwrap());
    }
    // Re-render a selected time with the existing interface, without an index.
    let single = path(&folder, "single");
    let mut one = edits.to_vec();
    let selected = &index["frames"][1];
    let at = selected["seconds"].to_string();
    one.extend(["--at", &at]);
    ok(&frames(&single, &asset, &recipe, &one));
    let png = std::fs::read(single.join("frame-0001-0.400s.png")).unwrap();
    assert_eq!(sha256_hex(&png), selected["sha256"]);
    assert!(!single.join("frames.index.json").exists());
    let pixels = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!(pixels.dimensions(), (240, 60));
    assert!(pixels.pixels().any(|p| p[3] == 0));
    assert!(pixels.pixels().any(|p| p[3] > 0));
}

#[test]
fn frame_index_reports_sampling_source_loop_and_diagnostics() {
    let folder = tempfile::tempdir().unwrap();
    let asset = fixture("icon.svg");
    let recipe = fixture("icon.motion.json");
    let dir = path(&folder, "loop");
    ok(&frames(&dir, &asset, &recipe, &["--index", "--fps", "2"]));
    let index = frame_index(&dir);
    assert_eq!(
        index["sampling"],
        serde_json::json!({"mode":"fps","fps":2.0,"source":"override"})
    );
    assert_eq!(index["loop"], true);
    assert_eq!(index["frames"].as_array().unwrap().len(), 4);
    assert_eq!(index["frames"][3]["seconds"], 1.5);
    let explicit = path(&folder, "endpoints");
    ok(&frames(
        &explicit,
        &asset,
        &recipe,
        &["--index", "--at", "0,2"],
    ));
    let rows = &frame_index(&explicit)["frames"];
    assert_eq!(rows[1]["seconds"], 2.0);
    assert_eq!(rows[0]["sha256"], rows[1]["sha256"]);
    let edited = path(&folder, "script.svg");
    let svg = std::fs::read_to_string(asset)
        .unwrap()
        .replace("</svg>", "<script>ignored()</script></svg>");
    std::fs::write(&edited, svg).unwrap();
    let dir = path(&folder, "notes");
    ok(&frames(
        &dir,
        edited.to_str().unwrap(),
        &recipe,
        &["--index", "--state", "success", "--width", "32"],
    ));
    let index = frame_index(&dir);
    assert_eq!(index["state"], "success");
    assert_eq!(
        index["sampling"],
        serde_json::json!({"mode":"fps","fps":20.0,"source":"motion"})
    );
    assert_eq!(index["frames"].as_array().unwrap().len(), 13);
    assert!(
        index["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n.as_str().unwrap().contains("script(s)"))
    );
}

#[test]
fn failed_frames_do_not_publish_an_index_or_overwrite_a_previous_run() {
    let folder = tempfile::tempdir().unwrap();
    let asset = fixture("icon.svg");
    let recipe = fixture("icon.motion.json");
    let dir = path(&folder, "bad");
    for args in [
        &["--index", "--at", "0", "--fps", "25"][..],
        &["--index", "--fps", "121"],
        &["--index", "--width", "0"],
        &["--index", "--at", "0,NaN"],
    ] {
        assert!(!frames(&dir, &asset, &recipe, args).status.success());
        assert!(!dir.join("frames.index.json").exists());
    }
    let dir = path(&folder, "prior");
    ok(&frames(&dir, &asset, &recipe, &["--index", "--at", "0"]));
    let png = dir.join("frame-0001-0.000s.png");
    let old = std::fs::read(&png).unwrap();
    let index = frame_index(&dir);
    for args in [
        &["--at", "0", "--width", "20", "--index"][..],
        &["--at", "0", "--width", "20"],
    ] {
        assert!(!frames(&dir, &asset, &recipe, args).status.success());
        assert_eq!(std::fs::read(&png).unwrap(), old);
        assert_eq!(frame_index(&dir), index);
    }
    let dir = path(&folder, "unrelated");
    std::fs::create_dir(&dir).unwrap();
    let user_file = dir.join("frame-0002-1.000s.png");
    std::fs::write(&user_file, b"do not replace").unwrap();
    assert!(
        !frames(&dir, &asset, &recipe, &["--index", "--at", "0,1"])
            .status
            .success()
    );
    assert_eq!(std::fs::read(user_file).unwrap(), b"do not replace");
    assert!(!dir.join("frames.index.json").exists());
    assert!(!dir.join("frame-0001-0.000s.png").exists());
}
