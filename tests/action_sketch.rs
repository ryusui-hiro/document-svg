//! Action sketches (RFC #325): the fixtures against the schema and the
//! validator, the recordings replayed, `docsvg sketch` end to end and a
//! drawing sketch resolved through a `docsvg spatial` calibration.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use document_svg::action_sketch::{
    self, DrawingFrameAdapter, ResolutionStatus, RobotSketch, ValidateOptions,
};
use document_svg::spatial;
use serde_json::{Value, json};

#[path = "support/json_schema.rs"]
mod json_schema;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn fixture(name: &str) -> PathBuf {
    root().join("tests/fixtures/action-sketch").join(name)
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn json_file(path: &Path) -> Value {
    serde_json::from_str(&text(path)).unwrap()
}

fn sketch(name: &str) -> RobotSketch {
    action_sketch::parse_sketch(&text(&fixture(name))).unwrap()
}

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("sketch")
        .args(arguments)
        .output()
        .unwrap()
}

fn stdout_json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|problem| {
        panic!(
            "{problem}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn schema_errors(instance: &Value) -> Vec<String> {
    json_schema::Schemas {
        root: root().join("schemas"),
    }
    .check("robot-sketch-0.1.schema.json", instance)
}

#[test]
fn the_fixtures_are_what_the_generator_writes() {
    let status = Command::new("python3")
        .arg(root().join("scripts/generate-action-sketch-fixtures.py"))
        .arg("--check")
        .status();
    // Python is not needed to run the Rust tests; check only where it is.
    if let Ok(status) = status {
        assert!(
            status.success(),
            "run scripts/generate-action-sketch-fixtures.py"
        );
    }
}

#[test]
fn the_schema_accepts_the_documents_and_the_crate_embeds_it() {
    assert_eq!(
        json_file(&root().join("schemas/robot-sketch-0.1.schema.json")),
        serde_json::from_str::<Value>(action_sketch::SCHEMA).unwrap()
    );
    for name in [
        "place-cup.sketch.json",
        "tray-wipe.sketch.json",
        "place-cup.patch.json",
        "place-cup.recording.json",
        "tray-wipe.recording.json",
    ] {
        let errors = schema_errors(&json_file(&fixture(name)));
        assert!(errors.is_empty(), "{name}: {errors:?}");
    }
    // What the crate writes is in the schema too.
    let place = sketch("place-cup.sketch.json");
    let errors = schema_errors(&serde_json::from_str(&place.to_json().unwrap()).unwrap());
    assert!(errors.is_empty(), "{errors:?}");
    let mut wrong = json_file(&fixture("place-cup.sketch.json"));
    wrong["format"] = json!("document-svg/robot-sketch-v2");
    assert!(!schema_errors(&wrong).is_empty());
    let mut wrong = json_file(&fixture("place-cup.sketch.json"));
    wrong["primitives"][0]["kind"] = json!("lasso");
    assert!(!schema_errors(&wrong).is_empty());
    let output = docsvg(&["schema"]);
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        action_sketch::SCHEMA
    );
}

#[test]
fn each_failure_fixture_is_reported_with_its_code() {
    let expected = json_file(&fixture("failures/expected.json"));
    let profile = action_sketch::ActionSketcherLiberoAdapter::demo_profile();
    for (name, expectation) in expected.as_object().unwrap() {
        let options = ValidateOptions {
            profile: expectation["profile"]
                .as_bool()
                .unwrap()
                .then_some(&profile),
        };
        let (_, report) =
            action_sketch::validate_text(&text(&fixture(&format!("failures/{name}"))), &options);
        let mut codes = report.codes();
        codes.sort();
        codes.dedup();
        let mut wanted: Vec<String> = serde_json::from_value(expectation["codes"].clone()).unwrap();
        wanted.sort();
        assert_eq!(codes, wanted, "{name}: {:?}", report.issues);
        assert_eq!(
            report.is_valid(),
            expectation["valid"].as_bool().unwrap(),
            "{name}"
        );
        for issue in &report.issues {
            assert!(
                !issue.message.is_empty() && issue.path.starts_with('$'),
                "{name}: {issue:?}"
            );
        }
    }
    // A box with a point that belongs to it says which one, by id.
    let (_, report) = action_sketch::validate_text(
        &text(&fixture("failures/point-outside-parent.json")),
        &ValidateOptions::default(),
    );
    assert_eq!(
        report.issues[0].primitive_id.as_deref(),
        Some("grasp-point")
    );
}

#[test]
fn the_recordings_replay_as_recorded() {
    for name in ["place-cup.recording.json", "tray-wipe.recording.json"] {
        let recording = action_sketch::parse_recording(&text(&fixture(name))).unwrap();
        let report = action_sketch::replay(&recording);
        let mismatched: Vec<_> = report.steps.iter().filter(|step| !step.matched).collect();
        assert!(
            report.passed && mismatched.is_empty(),
            "{name}: {mismatched:#?}"
        );
        // The same recording gives the same report.
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            serde_json::to_value(action_sketch::replay(&recording)).unwrap()
        );
    }
    // An expectation that does not hold is a mismatch, not a pass.
    let mut value = json_file(&fixture("place-cup.recording.json"));
    let events = value["events"].as_array_mut().unwrap();
    let late = events
        .iter_mut()
        .find(|event| event["expect"] == json!(["late_result_discarded"]))
        .unwrap();
    late["expect"] = json!(["action_candidate"]);
    let recording = action_sketch::parse_recording(&value.to_string()).unwrap();
    let report = action_sketch::replay(&recording);
    assert!(!report.passed);
    assert_eq!(report.mismatches, 1);
}

#[test]
fn render_and_import_round_trip_and_hand_edits_become_a_patch() {
    let folder = tempfile::tempdir().unwrap();
    let out = folder.path().join("render");
    let tray = fixture("tray-wipe.sketch.json");
    let output = docsvg(&[
        "render",
        tray.to_str().unwrap(),
        "--output",
        out.to_str().unwrap(),
        "--png",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let manifest = json_file(&out.join("manifest.json"));
    assert_eq!(
        manifest["overlay"]["viewBox"],
        json!([0.0, 0.0, 600.0, 600.0])
    );
    assert_eq!(
        manifest["policyRaster"]["notDrawn"],
        json!([
            "wipe-path (path is not in the profile)",
            "turn (rotation-cue is not in the profile)"
        ])
    );
    assert_eq!(manifest["policyRaster"]["verifiedAgainstTraining"], false);
    assert!(out.join("policy-raster.png").is_file());
    let overlay = text(&out.join("overlay.svg"));
    assert!(overlay.contains("transform=\"matrix(-1.25 0 0 1.25 700 0)\""));

    // Unchanged, the overlay reads back as the same sketch.
    let output = docsvg(&["import", out.join("overlay.svg").to_str().unwrap()]);
    assert!(output.status.success());
    let read = stdout_json(&output);
    assert_eq!(read["changes"], json!([]));
    assert_eq!(read["patch"], Value::Null);
    assert_eq!(read["contentHash"], manifest["sketch"]["contentHash"]);

    // Moved, added inside a translated group, and deleted by hand.
    let edited = overlay
        .replace(
            "id=\"sk-end\" data-sketch-id=\"end\" data-sketch-kind=\"point\" cx=\"500\"",
            "id=\"sk-end\" data-sketch-id=\"end\" data-sketch-kind=\"point\" cx=\"520\"",
        )
        .replace(
            "<g id=\"docsvg-sketch-primitives\">",
            "<g id=\"docsvg-sketch-primitives\">\n<g transform=\"translate(10 5)\"><rect data-sketch-id=\"lid\" data-sketch-kind=\"box\" x=\"300\" y=\"300\" width=\"40\" height=\"20\"/></g>",
        );
    let edited: String = edited
        .lines()
        .filter(|line| !line.contains("id=\"sk-wipe-path\""))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(folder.path().join("edited.svg"), &edited).unwrap();
    let next = folder.path().join("next.json");
    let output = docsvg(&[
        "import",
        folder.path().join("edited.svg").to_str().unwrap(),
        "--actor",
        "tester",
        "--output",
        next.to_str().unwrap(),
    ]);
    assert!(output.status.success());
    let read = stdout_json(&output);
    let ops: Vec<_> = read["patch"]["ops"]
        .as_array()
        .unwrap()
        .iter()
        .map(|op| op["op"].clone())
        .collect();
    assert_eq!(ops, [json!("add"), json!("set-geometry"), json!("delete")]);
    assert_eq!(
        read["patch"]["ops"][0]["primitive"]["xyxy"],
        json!([310.0, 305.0, 350.0, 325.0])
    );
    assert_eq!(
        read["patch"]["ops"][1]["primitive"]["xy"],
        json!([520.0, 300.0])
    );
    assert_eq!(read["planRevision"], 2);
    let next = action_sketch::parse_sketch(&text(&next)).unwrap();
    assert_eq!(next.provenance.parent_revision, Some(1));
    assert!(next.primitive("wipe-path").is_none());
    assert_eq!(
        next.source.content_hash,
        sketch("tray-wipe.sketch.json").source.content_hash
    );

    // Without its metadata an SVG needs the sketch it came from.
    let stripped: String = edited
        .lines()
        .filter(|line| !line.contains("<metadata"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(folder.path().join("stripped.svg"), &stripped).unwrap();
    let output = docsvg(&[
        "import",
        folder.path().join("stripped.svg").to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing_sketch_metadata"));
    let output = docsvg(&[
        "import",
        folder.path().join("stripped.svg").to_str().unwrap(),
        "--base",
        tray.to_str().unwrap(),
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(stdout_json(&output)["sketchFrom"], "base");

    // A background must be the picture the sketch was drawn on.
    std::fs::write(folder.path().join("other.png"), b"\x89PNG not this one").unwrap();
    let output = docsvg(&[
        "render",
        tray.to_str().unwrap(),
        "--output",
        folder.path().join("again").to_str().unwrap(),
        "--background",
        folder.path().join("other.png").to_str().unwrap(),
    ]);
    assert!(!output.status.success());
}

#[test]
fn patches_apply_on_their_revision_only() {
    let folder = tempfile::tempdir().unwrap();
    let next = folder.path().join("next.json");
    let place = fixture("place-cup.sketch.json");
    let patch = fixture("place-cup.patch.json");
    let output = docsvg(&[
        "patch",
        place.to_str().unwrap(),
        patch.to_str().unwrap(),
        "--output",
        next.to_str().unwrap(),
    ]);
    assert!(output.status.success());
    let applied = action_sketch::parse_sketch(&text(&next)).unwrap();
    assert_eq!(applied.plan_revision, 5);
    assert_eq!(
        applied.primitive("goal-point").unwrap().xy,
        Some([450.0, 250.0])
    );
    assert_eq!(
        applied.primitive("goal-alt").unwrap().xy,
        Some([450.0, 310.0])
    );
    let output = docsvg(&["patch", next.to_str().unwrap(), patch.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout_json(&output)["code"], "revision_conflict");
}

#[test]
fn validate_encode_decode_project_and_resolve_from_the_command_line() {
    let place = fixture("place-cup.sketch.json");
    let place = place.to_str().unwrap();
    let output = docsvg(&["validate", place, "--profile"]);
    assert!(output.status.success());
    assert_eq!(
        stdout_json(&output)["profile"],
        "action-sketcher-libero-demo@0.1-demo"
    );
    let bad = fixture("failures/dangling-arrow.json");
    let output = docsvg(&["validate", bad.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout_json(&output)["issues"][0]["code"],
        "dangling_reference"
    );

    let output = docsvg(&["encode", place]);
    assert!(output.status.success());
    let bundle = stdout_json(&output);
    assert_eq!(
        bundle["answer"]["bbox"],
        json!([[48.0, 96.0, 88.0, 154.67]])
    );
    assert_eq!(
        bundle["answer"]["arrow"],
        json!([[[68.0, 122.67], [172.0, 138.67]]])
    );
    let output = docsvg(&["encode", fixture("tray-wipe.sketch.json").to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));

    let folder = tempfile::tempdir().unwrap();
    let proposed = folder.path().join("proposed.json");
    let output = docsvg(&[
        "decode",
        place,
        fixture("place-cup.response.json").to_str().unwrap(),
        "--output",
        proposed.to_str().unwrap(),
    ]);
    assert!(output.status.success());
    let decision = stdout_json(&output);
    assert_eq!(decision["status"], "sketch-proposed");
    assert_eq!(decision["actionDiscarded"], true);
    assert!(decision.get("action").is_none());
    let proposed = action_sketch::parse_sketch(&text(&proposed)).unwrap();
    assert_eq!(proposed.plan_revision, 5);
    assert_eq!(
        proposed.review.status,
        action_sketch::ReviewStatus::Proposed
    );
    assert_eq!(
        proposed.provenance.kind,
        action_sketch::ProvenanceKind::ModelProposed
    );
    let cup = proposed
        .primitives
        .iter()
        .find(|primitive| primitive.kind == action_sketch::PrimitiveKind::Box)
        .unwrap();
    let [x0, y0, x1, y1] = cup.xyxy.unwrap();
    assert!(
        (x0 - 120.0).abs() < 0.05
            && (y0 - 180.0).abs() < 0.05
            && (x1 - 220.0).abs() < 0.05
            && (y1 - 290.0).abs() < 0.05
    );

    let output = docsvg(&[
        "project",
        place,
        "--to",
        "page",
        "--page-id",
        "p1",
        "--page-rect",
        "72,72,320,240",
    ]);
    assert!(output.status.success());
    let projection = stdout_json(&output);
    assert_eq!(projection["unit"], "pt");
    assert_eq!(
        projection["primitives"][1]["projected"],
        json!([[157.0, 187.0]])
    );
    let output = docsvg(&["project", place, "--to", "page"]);
    assert!(!output.status.success());

    let tray = fixture("tray-wipe.sketch.json");
    let output = docsvg(&[
        "resolve",
        tray.to_str().unwrap(),
        "--planar",
        fixture("table-plane.calibration.json").to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    let resolution = stdout_json(&output);
    assert_eq!(resolution["status"], "unsupported");
    assert_eq!(resolution["cartesianIntent"]["status"], "refused");
    let start = resolution["points"]
        .as_array()
        .unwrap()
        .iter()
        .find(|point| point["primitiveId"] == "start")
        .unwrap();
    assert_eq!(start["status"], "resolved");
    assert_eq!(start["frameXy"], json!([-0.19, 0.12]));
    let sponge = resolution["points"]
        .as_array()
        .unwrap()
        .iter()
        .find(|point| point["primitiveId"] == "sponge")
        .unwrap();
    assert_eq!(sponge["status"], "ambiguous");

    let output = docsvg(&[
        "metrics",
        tray.to_str().unwrap(),
        "--sizes",
        "5",
        "--runs",
        "2",
    ]);
    assert!(output.status.success());
    let metrics = stdout_json(&output);
    assert_eq!(metrics["roundTrip"]["idsKept"], true);
    assert_eq!(metrics["roundTrip"]["svgIdentical"], true);
    assert_eq!(metrics["reproducible"], true);

    let output = docsvg(&[
        "replay",
        fixture("place-cup.recording.json").to_str().unwrap(),
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let output = docsvg(&["profile"]);
    assert!(output.status.success());
    let profile = stdout_json(&output);
    assert_eq!(
        profile["profile"]["distribution"]["reproduction"],
        "not-run"
    );
    assert!(
        profile["officialMapping"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["officialKey"] == "rotation_x_cw"
                && row["status"] == "described-unverified")
    );
}

#[test]
fn a_drawing_sketch_resolves_through_a_spatial_calibration() {
    let folder = tempfile::tempdir().unwrap();
    let drawing = root().join("tests/fixtures/spatial/floor-mm.svg");
    let spec =
        spatial::load_spec(&root().join("tests/fixtures/spatial/floor-mm.spec.json")).unwrap();
    let manifest = spatial::build(&drawing, &spec, folder.path()).unwrap();
    let bytes = std::fs::read(&drawing).unwrap();
    let mut value = json_file(&fixture("place-cup.sketch.json"));
    value["sketchId"] = json!("floor-sketch");
    value["referenceObservationId"] = json!("floor-mm");
    value["source"] = json!({"kind": "drawing", "contentHash": action_sketch::source_hash(&bytes), "fileName": "floor-mm.svg"});
    value["observation"]["id"] = json!("floor-mm");
    value["observation"]["width"] = json!(260);
    value["observation"]["height"] = json!(200);
    value["observation"]["calibrationRevision"] = json!("floor1-2026-12");
    value["space"] = json!({"kind": "drawing-unit", "origin": "top-left", "unit": "user-unit"});
    value["primitives"] = json!([
        {"id": "dock", "kind": "point", "xy": [10, 170]},
        {"id": "room", "kind": "box", "xyxy": [20, 20, 120, 160]}
    ]);
    value["relations"] = json!([]);
    value["intent"] = json!({"operation": "inspect", "targetRef": "room", "destinationRef": "dock", "resolution": "image-only"});
    let floor = action_sketch::parse_sketch(&value.to_string()).unwrap();
    let report = action_sketch::validate(&floor, &ValidateOptions::default());
    assert!(report.is_valid(), "{:?}", report.issues);
    let adapter = DrawingFrameAdapter {
        manifest: manifest.clone(),
    };
    let resolution = action_sketch::resolve_physical(&floor, &adapter);
    assert_eq!(resolution.status, ResolutionStatus::Resolved);
    let dock = resolution
        .points
        .iter()
        .find(|point| point.primitive_id == "dock")
        .unwrap();
    let [x, y] = dock.frame_xy.unwrap();
    // Control point A of the spatial fixture: drawing (10, 170) is map (2, -3).
    assert!((x - 2.0).abs() < 0.02 && (y + 3.0).abs() < 0.02, "{x} {y}");
    assert_eq!(resolution.cartesian_intent.status, "refused");

    // Another revision of the drawing is not this calibration's.
    let mut moved = floor.clone();
    moved.source.content_hash = action_sketch::source_hash(b"another floor plan");
    let resolution = action_sketch::resolve_physical(&moved, &adapter);
    assert_eq!(resolution.status, ResolutionStatus::StaleCalibration);
    assert!(
        resolution
            .points
            .iter()
            .all(|point| point.frame_xy.is_none())
    );
    // A camera frame is not resolved through a drawing calibration.
    let resolution = action_sketch::resolve_physical(&sketch("place-cup.sketch.json"), &adapter);
    assert_eq!(resolution.status, ResolutionStatus::Unsupported);
}
