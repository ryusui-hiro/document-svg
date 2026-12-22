//! `docsvg failure` end to end: a synthetic failed run, the answer a model
//! would give, the runs that try it and the frames laid side by side.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

#[path = "support/json_schema.rs"]
mod json_schema;
#[path = "support/robotlog.rs"]
mod robotlog;

use json_schema::Schemas;
use robotlog::{CAMERA, COMPRESSED, POSE, Row, amcl, at, compressed, jpeg, near};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(arguments)
        .output()
        .unwrap()
}

fn ok(arguments: &[&str]) -> String {
    let output = docsvg(arguments);
    assert!(
        output.status.success(),
        "{arguments:?}: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// The codes and subjects of a refusal.
fn refused(arguments: &[&str]) -> Vec<(String, String)> {
    let output = docsvg(arguments);
    let out = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(
        output.status.code(),
        Some(3),
        "{out}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_str(&out).unwrap();
    value["refusals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["code"].as_str().unwrap().to_owned(),
                r["subject"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect()
}

fn load(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn save(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

fn valid(file: &str, value: &Value) {
    let schemas = Schemas {
        root: root()
            .join("schemas")
            .join(Path::new(file).parent().unwrap()),
    };
    let name = Path::new(file).file_name().unwrap().to_str().unwrap();
    let problems = schemas.check(name, value);
    assert!(problems.is_empty(), "{file}: {problems:#?}");
}

fn hash(path: &Path) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(std::fs::read(path).unwrap())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// When the recorded run starts and when it stops, in seconds of the log.
const START: f64 = 1.0;
const STOP: f64 = 2.3;

/// The recorded robot, in millimetres on the drawing: it leaves the dock at
/// 50 mm/s and stops for no visible reason.
fn robot(second: f64) -> [f64; 2] {
    let driven = (second.min(STOP) - START).max(0.0);
    [15.0 + 50.0 * driven, 50.0]
}

/// A folder with the counterexample scene, the recording of a run that
/// stopped in the aisle, and what `docsvg robotlog read` returned of it.
struct Scene {
    dir: tempfile::TempDir,
}

impl Scene {
    fn new() -> Self {
        let scene = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        for name in ["aisle.json", "warehouse.json", "warehouse.svg"] {
            std::fs::copy(
                root().join("tests/fixtures/counterexample").join(name),
                scene.path(name),
            )
            .unwrap();
        }
        let mut rows: Vec<Row> = Vec::new();
        for index in 0..=20u8 {
            let second = f64::from(index) * 0.25;
            let stamp = at(second);
            let [x, y] = robot(second);
            // One drawing millimetre is 50 mm of floor, y up from the
            // lower edge.
            let pose = [x * 0.05, (100.0 - y) * 0.05, 0.0];
            rows.push((
                CAMERA,
                COMPRESSED,
                stamp,
                compressed(stamp, "camera", "jpeg", &jpeg(index * 10)),
            ));
            rows.push(("/amcl_pose", POSE, stamp, amcl(stamp, "map", pose, 0.01)));
        }
        robotlog::write(&scene.path("run.mcap"), rows, robotlog::Store::Lz4);
        ok(&[
            "robotlog",
            "read",
            &scene.at("run.mcap"),
            "--camera",
            CAMERA,
            "--pose",
            "/amcl_pose",
            "--start",
            "0",
            "--end",
            "5",
            "--fps",
            "4",
            "--output",
            &scene.at("read"),
        ]);
        scene
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn at(&self, name: &str) -> String {
        self.path(name).to_str().unwrap().to_owned()
    }

    /// The drawing calibrated to the map the robot was localised on.
    fn map(&self) -> String {
        let point = |id: &str, x: f64, y: f64| json!({"id": id, "drawing": [x, y], "map": [x * 0.05, (100.0 - y) * 0.05]});
        save(
            &self.path("map.spec.json"),
            &json!({
                "schema": "document-svg/spatial-spec",
                "schema_version": "1.0",
                "calibration": {
                    "revision": "aisle-1",
                    "source_sha256": hash(&self.path("warehouse.svg")),
                    "method": "control_points",
                    "model": "similarity",
                    "map_unit": "m",
                    "drawing_unit": "mm",
                    "drawing_scale": 50,
                    "max_residual_m": 0.001,
                    "control_points": [
                        point("a", 0.0, 0.0), point("b", 200.0, 0.0),
                        point("c", 200.0, 100.0), point("d", 0.0, 100.0),
                    ],
                },
                "rules": [
                    {"class": "free", "ids": ["floor"]},
                    {"class": "obstacle", "ids": ["shelf-a", "shelf-b", "pallet"]},
                ],
                "map": {"resolution": 0.1},
            }),
        );
        docsvg(&[
            "spatial",
            "map",
            &self.at("warehouse.svg"),
            "--spec",
            &self.at("map.spec.json"),
            "--output",
            &self.at("map"),
        ]);
        assert!(self.path("map").is_dir());
        self.at("map")
    }

    /// What a model would answer, about this recording.
    fn answer(&self, hypotheses: Vec<Value>) -> Value {
        let context: Value = serde_json::from_str(&ok(&[
            "failure",
            "context",
            &self.at("aisle.json"),
            "--read",
            &self.at("read"),
        ]))
        .unwrap();
        json!({
            "schema": "document-svg/failure-hypotheses",
            "schema_version": "1.0",
            "spec_id": context["spec"]["id"],
            "spec_sha256": context["spec"]["sha256"],
            "video_id": context["recording"]["video_id"],
            "revision": context["recording"]["revision"],
            "origin": {"provider": "example", "model": "fake-model", "run_id": "run-1", "prompt_version": "1"},
            "failure": {
                "at_seconds": 2.25,
                "expectations": ["reaches-goal", "never-stops"],
                "text": "The robot stops halfway down the aisle with nothing in front of it.",
            },
            "hypotheses": hypotheses,
        })
    }

    /// Arguments of a test of `answer`, written to a file, into `output`.
    fn test(&self, answer: &Value, output: &str, more: &[&str]) -> Vec<String> {
        save(&self.path("answer.json"), answer);
        let mut arguments: Vec<String> = [
            "failure",
            "test",
            &self.at("aisle.json"),
            "--hypotheses",
            &self.at("answer.json"),
            "--read",
            &self.at("read"),
            "--output",
            &self.at(output),
        ]
        .map(str::to_owned)
        .to_vec();
        arguments.extend(more.iter().map(|&one| one.to_owned()));
        arguments
    }

    fn report(&self, answer: &Value, output: &str, more: &[&str]) -> Value {
        ok(&strs(&self.test(answer, output, more)));
        let report = load(&self.path(output).join("report.json"));
        valid("failure-report-1.0.schema.json", &report);
        report
    }
}

fn strs(arguments: &[String]) -> Vec<&str> {
    arguments.iter().map(String::as_str).collect()
}

fn hypothesis(id: &str, variable: Option<&str>, value: Option<f64>) -> Value {
    json!({
        "id": id,
        "text": format!("what {id} says"),
        "variable": variable,
        "value": value,
        "evidence": [{"frame_seconds": 2.25, "trace_id": null, "text": "it stands still"}],
        "confidence": null,
    })
}

fn tested<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["hypotheses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tested| tested["id"] == id)
        .unwrap()
}

#[test]
fn a_reproduced_failure_is_laid_beside_the_recording_at_the_same_seconds() {
    let scene = Scene::new();
    let map = scene.map();
    let answer = scene.answer(vec![hypothesis("dropout", Some("x-dropout"), Some(5.0))]);
    valid("failure-hypotheses-1.0.schema.json", &answer);
    let report = scene.report(&answer, "report", &["--start", "1", "--map", &map]);

    let dropout = tested(&report, "dropout");
    assert_eq!(dropout["outcome"], "reproduced");
    assert_eq!(dropout["at_value"], true);
    assert_eq!(dropout["case_value"], 5.0);
    assert_eq!(dropout["evidence_found"], true);
    // The watchdog stops the robot at the third missing sample.
    let thresholds = dropout["thresholds"].as_array().unwrap();
    assert_eq!(thresholds.len(), 2);
    for threshold in thresholds {
        assert_eq!(threshold["fails_at"], 3.0);
        assert_eq!(threshold["holds_at"], 2.0);
    }
    assert!(
        report["meaning"]
            .as_str()
            .unwrap()
            .contains("not the cause")
    );

    // The specification derived from it runs by itself and names its origin.
    let folder = scene.path("report");
    let dataset = folder.join(dropout["dataset"].as_str().unwrap());
    let spec = load(&dataset.join("spec.json"));
    valid("counterexample-1.0.schema.json", &spec);
    assert_eq!(spec["parameters"].as_array().unwrap().len(), 1);
    assert_eq!(spec["proposals"][0]["origin"], "ai");
    assert_eq!(spec["proposals"][0]["by"], "fake-model");

    let comparison = &dropout["comparison"];
    assert_eq!(comparison["alignment"]["basis"], "start");
    assert_eq!(comparison["alignment"]["offset_seconds"], 1.0);
    let failed = comparison["alignment"]["simulated_failure_seconds"]
        .as_f64()
        .unwrap();
    near(
        comparison["alignment"]["failure_difference_seconds"]
            .as_f64()
            .unwrap(),
        2.25 - 1.0 - failed,
        1e-6,
    );
    let pairs = comparison["pairs"].as_array().unwrap();
    assert!(pairs.len() >= 5, "{}", pairs.len());
    // The recording begins before the run, and those frames are counted.
    assert!(comparison["outside_run"].as_u64().unwrap() >= 4);
    let mut furthest: f64 = 0.0;
    for pair in pairs {
        let [recorded, simulated] =
            ["recorded", "simulated"].map(|side| pair[side]["seconds"].as_f64().unwrap());
        near(recorded - simulated, 1.0, 1e-6);
        for side in ["recorded", "simulated"] {
            let frame = folder.join(pair[side]["frame"].as_str().unwrap());
            assert_eq!(hash(&frame), pair[side]["sha256"].as_str().unwrap());
        }
        let place = &pair["recorded"]["position"];
        let [x, y] = robot(recorded);
        near(place[0].as_f64().unwrap(), x, 0.01);
        near(place[1].as_f64().unwrap(), y, 0.01);
        let distance = pair["distance"].as_f64().unwrap();
        if recorded < 2.0 {
            // Both drive at 50 mm/s from the dock.
            assert!(distance < 1.5, "{pair}");
        }
        furthest = furthest.max(distance);
    }
    // The recorded robot drove on for longer than the simulated one.
    assert!(furthest > 5.0, "{furthest}");

    // The motion is one docsvg motion reads by itself, to the same picture.
    let first = &pairs[1]["simulated"];
    let start = first["seconds"].as_f64().unwrap();
    ok(&[
        "motion",
        "read",
        folder
            .join(comparison["scene"].as_str().unwrap())
            .to_str()
            .unwrap(),
        folder
            .join(comparison["motion"].as_str().unwrap())
            .to_str()
            .unwrap(),
        "--video-id",
        comparison["video_id"].as_str().unwrap(),
        "--start",
        &start.to_string(),
        "--end",
        &(start + 0.001).to_string(),
        "--fps",
        "1",
        "--output",
        &scene.at("again"),
    ]);

    let sheet =
        std::fs::read_to_string(folder.join(comparison["sheet"].as_str().unwrap())).unwrap();
    assert_eq!(sheet.matches("<image ").count(), pairs.len() * 2);
    let overlay = std::fs::read_to_string(folder.join("overlay.svg")).unwrap();
    assert!(overlay.contains("data-path=\"recorded\""));
    assert!(overlay.contains("data-hypothesis=\"dropout\""));

    // Every file is listed with its hash, and nothing else is there.
    let files = report["files"].as_array().unwrap();
    for file in files {
        let path = folder.join(file["path"].as_str().unwrap());
        assert_eq!(hash(&path), file["sha256"].as_str().unwrap());
    }
    let on_disk = walk(&folder);
    assert_eq!(on_disk, files.len() + 1);
}

fn walk(folder: &Path) -> usize {
    std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() { walk(&path) } else { 1 }
        })
        .sum()
}

#[test]
fn what_the_specification_cannot_say_stays_inexpressible_and_is_not_run() {
    let scene = Scene::new();
    let mut ghost = hypothesis("ghost", Some("wheel-slip"), Some(0.3));
    ghost["evidence"] = json!([
        {"frame_seconds": 2.26, "trace_id": null, "text": "between two frames"},
        {"frame_seconds": 2.25, "trace_id": "op-1", "text": "cites a trace nobody gave"},
        {"frame_seconds": null, "trace_id": null, "text": "nothing"},
    ]);
    let answer = scene.answer(vec![
        hypothesis("slip", None, None),
        ghost,
        hypothesis("far", Some("aisle-gap"), Some(400.0)),
        hypothesis("half", Some("x-dropout"), Some(2.5)),
        hypothesis("same", Some("speed"), Some(50.0)),
        hypothesis("gap", Some("aisle-gap"), Some(20.0)),
        hypothesis("levels", Some("x-dropout"), None),
    ]);
    let report = scene.report(&answer, "report", &[]);
    for (id, reason) in [
        ("slip", "no_variable"),
        ("ghost", "unknown_variable"),
        ("far", "outside_range"),
        ("half", "not_integer"),
        ("same", "base_value"),
    ] {
        let one = tested(&report, id);
        assert_eq!(one["outcome"], "inexpressible", "{id}");
        assert_eq!(one["reason"], reason, "{id}");
        assert_eq!(one["cases"]["total"], 0, "{id}");
        assert!(one.get("dataset").is_none(), "{id}");
        assert_eq!(one["text"], format!("what {id} says"));
    }
    let ghost = tested(&report, "ghost");
    let status: Vec<_> = ghost["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| one["status"].as_str().unwrap())
        .collect();
    assert_eq!(status, ["not_shown", "no_trace", "empty"]);
    assert_eq!(ghost["evidence_found"], false);

    // A narrower aisle fails another expectation, not the recorded ones.
    let gap = tested(&report, "gap");
    assert_eq!(gap["outcome"], "not_reproduced");
    assert_eq!(gap["reason"], "failure_absent");
    assert!(gap["cases"]["other"].as_u64().unwrap() > 0);
    assert!(gap.get("comparison").is_none());

    // Without a value the levels of the specification are tried.
    let levels = tested(&report, "levels");
    assert_eq!(levels["outcome"], "reproduced");
    assert!(levels.get("at_value").is_none());
    // Without a start the failures are laid on each other, which cannot
    // show a difference in timing.
    let comparison = &levels["comparison"];
    assert_eq!(comparison["alignment"]["basis"], "failure");
    assert!(
        comparison["alignment"]
            .get("failure_difference_seconds")
            .is_none()
    );
    let pair = &comparison["pairs"][0];
    assert!(pair.get("distance").is_none());
    assert_eq!(pair["distance_missing"], "no calibrated map was given");

    // Each hypothesis is on the drawing, undecided.
    let set = load(&scene.path("report/annotations.json"));
    let annotations = set["annotations"].as_array().unwrap();
    assert_eq!(annotations.len(), 7);
    for annotation in annotations {
        assert_eq!(annotation["review"]["status"], "needs_review");
        assert_eq!(annotation["origin"]["type"], "ai");
    }
    valid("1.0/annotation.schema.json", &set);
}

#[test]
fn an_answer_about_something_else_is_refused_before_anything_runs() {
    let scene = Scene::new();
    let good = scene.answer(vec![hypothesis("dropout", Some("x-dropout"), Some(5.0))]);
    let case = |change: &dyn Fn(&mut Value), more: &[&str]| {
        let mut answer = good.clone();
        change(&mut answer);
        let codes = refused(&strs(&scene.test(&answer, "refused", more)));
        assert!(!scene.path("refused").exists());
        codes
    };
    let pair = |code: &str, subject: &str| vec![(code.to_owned(), subject.to_owned())];
    assert_eq!(
        case(&|a| a["spec_sha256"] = "0".repeat(64).into(), &[]),
        pair("stale_hypotheses", "spec_sha256")
    );
    assert_eq!(
        case(&|a| a["video_id"] = "other".into(), &[]),
        pair("stale_hypotheses", "video_id")
    );
    assert_eq!(
        case(&|a| a["revision"] = "other".into(), &[]),
        pair("stale_hypotheses", "revision")
    );
    assert_eq!(
        case(&|a| a["failure"]["expectations"] = json!([]), &[]),
        pair("invalid_hypotheses", "failure.expectations")
    );
    assert_eq!(
        case(&|a| a["failure"]["expectations"] = json!(["nope"]), &[]),
        pair("unknown_expectation", "nope")
    );
    assert_eq!(
        case(&|_| (), &["--expectation", "nope"]),
        pair("unknown_expectation", "nope")
    );
    // A folder name could leave the report, or two could be one.
    for id in ["../out", "", ".hidden", "a/b", "dot."] {
        assert_eq!(
            case(&|a| a["hypotheses"][0]["id"] = id.into(), &[]),
            pair("invalid_hypotheses", id)
        );
    }
    let twice = |a: &mut Value| {
        let mut other = a["hypotheses"][0].clone();
        other["id"] = "DROPOUT".into();
        a["hypotheses"].as_array_mut().unwrap().push(other);
    };
    assert_eq!(case(&twice, &[]), pair("invalid_hypotheses", "DROPOUT"));

    // A scene that fails without any hypothesis shows nothing.
    let mut contract = load(&scene.path("warehouse.json"));
    contract["expectations"][0]["within"] = json!(1);
    save(&scene.path("warehouse.json"), &contract);
    assert_eq!(
        case(&|_| (), &[]),
        pair("base_does_not_pass", "reaches-goal")
    );
}

#[test]
fn a_person_can_say_which_expectations_the_recording_fails() {
    let scene = Scene::new();
    let mut answer = scene.answer(vec![
        hypothesis("gap", Some("aisle-gap"), Some(20.0)),
        hypothesis("dropout", Some("x-dropout"), Some(5.0)),
    ]);
    // Together they are never met by one case: only partly.
    answer["failure"]["expectations"] = json!(["reaches-goal", "clear-of-shelf-b"]);
    let report = scene.report(&answer, "model", &[]);
    assert_eq!(report["expectations_from"], "model");
    assert_eq!(tested(&report, "dropout")["reason"], "failure_partly");

    let report = scene.report(&answer, "person", &["--expectation", "never-stops"]);
    assert_eq!(report["expectations_from"], "person");
    assert_eq!(report["failure"]["expectations"], json!(["never-stops"]));
    assert_eq!(tested(&report, "dropout")["outcome"], "reproduced");
}

#[test]
fn a_model_is_told_what_it_may_name_and_its_schema_takes_no_other() {
    let scene = Scene::new();
    let context: Value = serde_json::from_str(&ok(&[
        "failure",
        "context",
        &scene.at("aisle.json"),
        "--read",
        &scene.at("read"),
    ]))
    .unwrap();
    let names: Vec<_> = context["variables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["aisle-gap", "pallet-y", "x-dropout", "speed"]);
    assert_eq!(context["recording"]["frames"].as_array().unwrap().len(), 20);
    assert!(
        context["not_modelled"]
            .as_array()
            .unwrap()
            .iter()
            .any(|one| one["name"] == "friction")
    );
    let answers = &context["answer_schema"]["properties"];
    assert_eq!(
        answers["hypotheses"]["items"]["properties"]["variable"]["enum"],
        json!(["aisle-gap", "pallet-y", "x-dropout", "speed", null])
    );
    assert_eq!(answers["spec_sha256"]["const"], context["spec"]["sha256"]);

    // Strict structured output: every field required, none added.
    for name in ["hypotheses", "differences"] {
        let schema = load(&root().join(format!("schemas/failure-{name}-1.0.schema.json")));
        strict(&schema);
    }
    let printed: Value = serde_json::from_str(&ok(&["failure", "schema"])).unwrap();
    assert_eq!(
        printed,
        load(&root().join("schemas/failure-hypotheses-1.0.schema.json"))
    );
}

fn strict(schema: &Value) {
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        assert_eq!(schema["additionalProperties"], false);
        let required = schema["required"].as_array().unwrap();
        assert_eq!(required.len(), properties.len());
        properties.values().for_each(strict);
    }
    if let Some(items) = schema.get("items") {
        strict(items);
    }
}

#[test]
fn differences_are_kept_with_what_was_measured_and_only_for_real_pairs() {
    let scene = Scene::new();
    let map = scene.map();
    let answer = scene.answer(vec![
        hypothesis("dropout", Some("x-dropout"), Some(5.0)),
        hypothesis("slip", None, None),
    ]);
    let report = scene.report(&answer, "report", &["--start", "1", "--map", &map]);
    let pair = tested(&report, "dropout")["comparison"]["pairs"][2].clone();
    let difference = |id: &str, hypothesis: &str, seconds: f64| {
        json!({
            "id": id, "hypothesis": hypothesis, "recorded_seconds": seconds,
            "kind": "position", "text": "the recorded robot is further on", "confidence": 0.7,
        })
    };
    let at = pair["recorded"]["seconds"].as_f64().unwrap();
    let mut given = json!({
        "schema": "document-svg/failure-differences",
        "schema_version": "1.0",
        "report_sha256": hash(&scene.path("report/report.json")),
        "origin": {"provider": null, "model": "fake-model", "run_id": null, "prompt_version": null},
        "differences": [
            difference("a", "dropout", at),
            difference("a", "dropout", at),
            difference("b", "slip", at),
            difference("c", "dropout", at + 0.1),
        ],
    });
    valid("failure-differences-1.0.schema.json", &given);
    save(&scene.path("differences.json"), &given);
    let report_folder = scene.at("report");
    let answers = scene.at("differences.json");
    let gaps = scene.at("gaps.json");
    let arguments = |output| {
        [
            "failure",
            "differences",
            &report_folder,
            "--differences",
            &answers,
            "--output",
            output,
        ]
    };
    assert_eq!(docsvg(&arguments(&gaps)).status.code(), Some(1));
    let record = load(&scene.path("gaps.json"));
    let schemas = Schemas {
        root: root().join("schemas"),
    };
    let mut wrapper = load(&schemas.root.join("failure-report-1.0.schema.json"));
    let defs = wrapper["$defs"].take();
    let mut only = defs["gaps"].clone();
    only["$defs"] = defs;
    let other = Schemas {
        root: scene.dir.path().to_owned(),
    };
    save(&scene.path("gaps.schema.json"), &only);
    let problems = other.check("gaps.schema.json", &record);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(record["gaps"].as_array().unwrap().len(), 1);
    assert_eq!(record["gaps"][0]["distance"], pair["distance"]);
    assert_eq!(record["gaps"][0]["review"], "needs_review");
    let reasons: Vec<_> = record["dropped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| one["reason"].as_str().unwrap())
        .collect();
    assert_eq!(reasons, ["duplicate_id", "not_compared", "no_pair"]);

    given["report_sha256"] = "0".repeat(64).into();
    save(&scene.path("differences.json"), &given);
    let elsewhere = scene.at("other.json");
    assert_eq!(
        refused(&arguments(&elsewhere)),
        [("stale_differences".to_owned(), "report_sha256".to_owned())]
    );
}

#[test]
fn frames_of_an_ordinary_video_are_taken_and_changed_ones_are_not() {
    let scene = Scene::new();
    let frames = scene.path("video");
    std::fs::create_dir(&frames).unwrap();
    let mut listed = Vec::new();
    for index in 0..8u32 {
        let name = format!("f{index}.png");
        image::RgbImage::from_pixel(32, 24, image::Rgb([index as u8 * 20; 3]))
            .save(frames.join(&name))
            .unwrap();
        listed.push(json!({"timestamp_seconds": 1.0 + f64::from(index) * 0.25, "file": name}));
    }
    let list = |frames: &[Value]| {
        json!({
            "schema": "document-svg/failure-frames",
            "schema_version": "1.0",
            "recording_sha256": "ab".repeat(32),
            "frames": frames,
        })
    };
    save(&frames.join("frames.json"), &list(&listed));
    let mut answer = scene.answer(vec![hypothesis("dropout", Some("x-dropout"), Some(5.0))]);
    answer["revision"] = "ab".repeat(32).into();
    answer["video_id"] = format!("recording-{}", "ab".repeat(12)).into();
    // The reads of the robot's log are of another recording.
    let video = frames.to_str().unwrap();
    let report = scene.report(&answer, "report", &["--read", video, "--start", "1"]);
    assert_eq!(report["recording"]["kind"], "frames");
    assert_eq!(report["recording"]["reads_ignored"], 1);
    let comparison = &tested(&report, "dropout")["comparison"];
    assert_eq!(
        comparison["pairs"][0]["distance_missing"],
        "the recording has no positions"
    );

    // A file outside the folder is not read.
    listed[0]["file"] = "../warehouse.svg".into();
    save(&frames.join("frames.json"), &list(&listed));
    let codes = refused(&strs(&scene.test(&answer, "other", &["--read", video])));
    assert_eq!(codes[0].0, "invalid_recording");

    // Nor is a frame that is not the one the read recorded.
    let read = scene.path("read");
    let changed = std::fs::read_dir(&read)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|e| e == "png"))
        .unwrap();
    std::fs::copy(frames.join("f0.png"), changed).unwrap();
    let codes = refused(&strs(&scene.test(&answer, "other", &[])));
    assert_eq!(codes[0].0, "invalid_recording");
}

#[test]
fn a_map_or_a_trace_of_another_drawing_is_refused() {
    let scene = Scene::new();
    let map = scene.map();
    let answer = scene.answer(vec![hypothesis("dropout", Some("x-dropout"), Some(5.0))]);
    let drawing = std::fs::read_to_string(scene.path("warehouse.svg")).unwrap();
    std::fs::write(
        scene.path("warehouse.svg"),
        drawing.replace("Warehouse aisle", "Another aisle"),
    )
    .unwrap();
    let codes = refused(&strs(&scene.test(&answer, "other", &["--map", &map])));
    assert_eq!(codes[0].0, "stale_map");
}

#[test]
fn words_of_a_model_do_not_become_markup() {
    let scene = Scene::new();
    let mut one = hypothesis("slip", None, None);
    one["text"] = "<script>alert(1)</script>\n# Cause found\n| a | [x](javascript:1) |".into();
    let mut named = hypothesis("odd", Some("</text><script>x</script>"), Some(1.0));
    named["evidence"] = json!([]);
    let report = scene.report(&scene.answer(vec![one, named]), "report", &[]);
    assert_eq!(tested(&report, "odd")["reason"], "unknown_variable");
    let text = std::fs::read_to_string(scene.path("report/report.md")).unwrap();
    assert!(!text.contains("<script>") || text.contains("\\<script\\>"));
    assert!(!text.contains("\n# Cause found"));
    assert!(!text.contains("[x](javascript"));
    let overlay = std::fs::read_to_string(scene.path("report/overlay.svg")).unwrap();
    assert!(!overlay.contains("<script>"));
}

/// An index of the firmware of another run, said to be of this drawing.
fn trace_index(scene: &Scene) -> Value {
    let fixture = |name: &str| {
        root()
            .join("tests/fixtures/fwtrace")
            .join(name)
            .to_str()
            .unwrap()
            .to_owned()
    };
    ok(&[
        "trace",
        "index",
        &fixture("stop/session.json"),
        "--actions",
        &fixture("stop/actions.jsonl"),
        "--instructions",
        &fixture("stop/cpu0.jsonl"),
        "--symbols",
        &fixture("symbols.json"),
        "--output",
        &scene.at("index.json"),
    ]);
    load(&scene.path("index.json"))
}

#[test]
fn a_firmware_trace_can_be_cited_when_it_is_of_the_same_drawing() {
    let scene = Scene::new();
    let mut index = trace_index(&scene);
    let id = index["operations"][0]["operation_id"].clone();
    let mut one = hypothesis("dropout", Some("x-dropout"), Some(5.0));
    one["evidence"] = json!([
        {"frame_seconds": null, "trace_id": id, "text": "the last operation"},
        {"frame_seconds": null, "trace_id": "no-such", "text": "made up"},
    ]);
    let answer = scene.answer(vec![one]);
    let path = scene.at("index.json");

    index["source"]["sha256"] = "0".repeat(64).into();
    save(&scene.path("index.json"), &index);
    assert_eq!(
        refused(&strs(&scene.test(&answer, "other", &["--trace", &path]))),
        [("stale_trace".to_owned(), "trace".to_owned())]
    );

    index["source"]["sha256"] = hash(&scene.path("warehouse.svg")).into();
    save(&scene.path("index.json"), &index);
    let report = scene.report(&answer, "report", &["--trace", &path]);
    assert_eq!(report["trace_run_id"], index["run_id"]);
    let evidence = &tested(&report, "dropout")["evidence"];
    assert_eq!(evidence[0]["status"], "found");
    assert_eq!(evidence[1]["status"], "not_in_trace");
    let context: Value = serde_json::from_str(&ok(&[
        "failure",
        "context",
        &scene.at("aisle.json"),
        "--read",
        &scene.at("read"),
        "--trace",
        &path,
    ]))
    .unwrap();
    assert_eq!(context["trace"]["operations"][0]["operation_id"], id);
}

#[test]
fn a_turning_robot_on_a_frame_with_y_up_is_compared_in_that_frame() {
    let scene = Scene::new();
    let map = scene.map();
    let mut contract = load(&scene.path("warehouse.json"));
    contract["frame"]["y_axis"] = "up".into();
    contract["channels"][1]["range"] = json!([-100, 0]);
    contract["channels"].as_array_mut().unwrap().push(json!({
        "id": "imu", "quantity": "heading", "unit": "rad", "range": [-4, 4],
        "interface": "imu0", "direction": "sensor",
    }));
    contract["scenario"]["model"] =
        json!({"kind": "differential_drive", "version": "1", "max_speed": 80, "max_turn_rate": 6});
    contract["scenario"]["controller"]["sensors"] = json!(["x-encoder", "y-encoder", "imu"]);
    save(&scene.path("warehouse.json"), &contract);
    let mut spec = load(&scene.path("aisle.json"));
    spec["scene"]["frame"]["y_axis"] = "up".into();
    save(&scene.path("aisle.json"), &spec);

    let answer = scene.answer(vec![hypothesis("dropout", Some("x-dropout"), Some(5.0))]);
    let report = scene.report(&answer, "report", &["--start", "1", "--map", &map]);
    let comparison = &tested(&report, "dropout")["comparison"];
    let pair = &comparison["pairs"][2];
    near(
        pair["recorded"]["position"][1].as_f64().unwrap(),
        -50.0,
        0.01,
    );
    assert!(pair["distance"].as_f64().unwrap() < 2.0, "{pair}");
    let motion = load(
        &scene
            .path("report")
            .join(comparison["motion"].as_str().unwrap()),
    );
    let tracks = motion["states"]["run"]["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 2);
}
