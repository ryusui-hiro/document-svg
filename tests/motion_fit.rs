//! `docsvg motion fit` with a synthetic reference: frames drawn from known
//! keyframes, and the answers a model would give. No model is called and no
//! video is decoded.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

#[path = "support/json_schema.rs"]
mod json_schema;

use json_schema::Schemas;

const ASSET: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="90" viewBox="0 0 160 90">
<rect width="160" height="90" fill="#ffffff"/>
<circle id="ball" cx="20" cy="45" r="12" fill="#3454d1"/>
<g id="bar"><rect x="100" y="10" width="40" height="8" fill="#222222"/></g></svg>"##;

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(arguments)
        .output()
        .unwrap()
}

/// Standard output and error of a call that ends with `code`.
fn ends(code: i32, arguments: &[&str]) -> String {
    let output = docsvg(arguments);
    let out = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{arguments:?}: {out}");
    out
}

fn load(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn save(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

fn hash(path: &Path) -> String {
    document_svg::motion::sha256_hex(&std::fs::read(path).unwrap())
}

fn valid(file: &str, value: &Value) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("schemas")
        .join(file);
    let schemas = Schemas {
        root: path.parent().unwrap().into(),
    };
    let problems = schemas.check(path.file_name().unwrap().to_str().unwrap(), value);
    assert!(problems.is_empty(), "{file}: {problems:#?}");
}

/// A motion of one second that moves the ball `far` to the right.
fn motion(far: f64) -> Value {
    json!({
        "motion": "1.0", "timeBase": "seconds",
        "units": {"time": "s", "length": "user", "angle": "deg"},
        "bindings": {"ball": {}}, "initial": "main",
        "states": {"main": {"duration": 1, "tracks": [{"target": "ball", "property": "translate",
            "keyframes": [{"time": 0, "value": [0, 0], "easing": "ease-in-out"},
                {"time": 1, "value": [far, 0]}]}]}},
    })
}

struct Scene {
    dir: tempfile::TempDir,
}

impl Scene {
    /// The asset, and a reference of 11 frames in which the ball goes 80.
    fn new() -> Self {
        let scene = Self::with_reference(ASSET, &motion(80.0));
        std::fs::write(scene.path("asset.svg"), ASSET).unwrap();
        scene
    }

    fn with_reference(svg: &str, moved: &Value) -> Self {
        let scene = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        std::fs::write(scene.path("video.svg"), svg).unwrap();
        save(&scene.path("true.json"), moved);
        let at: Vec<String> = (0..=10)
            .map(|n| format!("{}", f64::from(n) / 10.0))
            .collect();
        ends(
            0,
            &[
                "motion",
                "frames",
                &scene.at("video.svg"),
                &scene.at("true.json"),
                "--at",
                &at.join(","),
                "--output",
                &scene.at("reference"),
            ],
        );
        let mut files: Vec<String> = std::fs::read_dir(scene.path("reference"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        let frames: Vec<Value> = files
            .iter()
            .enumerate()
            .map(|(n, file)| json!({"timestamp_seconds": n as f64 / 10.0, "file": file}))
            .collect();
        save(
            &scene.path("reference/frames.json"),
            &json!({"schema": "document-svg/failure-frames", "schema_version": "1.0",
                "recording_sha256": "cd".repeat(32), "frames": frames}),
        );
        scene
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn at(&self, name: &str) -> String {
        self.path(name).to_str().unwrap().to_owned()
    }

    fn answer(&self, base: Option<&str>, tracks: Value, observations: Value) -> Value {
        let answer = json!({
            "schema": "document-svg/motion-fit-answer", "schema_version": "1.0",
            "motion_sha256": base.map(|name| hash(&self.path(name))),
            "revision": "cd".repeat(32),
            "origin": {"provider": "example", "model": "fake-model", "run_id": "r-1", "prompt_version": null},
            "tracks": tracks, "observations": observations,
        });
        valid("motion-fit-answer-1.0.schema.json", &answer);
        answer
    }

    fn round(
        &self,
        code: i32,
        base: Option<&str>,
        answer: Option<&Value>,
        output: &str,
        more: &[&str],
    ) -> Value {
        let mut arguments: Vec<String> = ["motion", "fit", "round"].map(Into::into).to_vec();
        arguments.push(self.at("asset.svg"));
        arguments.extend(base.map(|name| self.at(name)));
        arguments.extend(["--reference".into(), self.at("reference")]);
        if let Some(answer) = answer {
            save(&self.path("answer.json"), answer);
            arguments.extend(["--answer".into(), self.at("answer.json")]);
        }
        arguments.extend(["--output".into(), self.at(output)]);
        arguments.extend(more.iter().map(|&one| one.to_owned()));
        let list: Vec<&str> = arguments.iter().map(String::as_str).collect();
        ends(code, &list);
        let record = load(&self.path(output).join("fit.json"));
        valid("motion-fit-1.0.schema.json", &record);
        record
    }
}

fn slide(far: f64, easing: &str) -> Value {
    json!([{"target": "ball", "property": "translate", "keyframes": [
        {"time": 0, "value": [0, 0], "easing": easing},
        {"time": 1, "value": [far, 0], "easing": "linear"}]}])
}

#[test]
fn wrong_keyframes_come_closer_round_by_round() {
    let scene = Scene::new();
    let still = scene.round(1, None, None, "r0", &[]);
    assert_eq!(still["round"], 0);
    assert_eq!(still["times"].as_array().unwrap().len(), 11);
    assert_eq!(still["times"][0]["error"], 0.0);
    // The ball is furthest off at the end of its way.
    assert!(
        still["worst"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t.as_f64().unwrap() >= 0.4)
    );

    let half = scene.answer(Some("r0/motion.json"), slide(50.0, "linear"), json!([]));
    let r0 = scene.at("r0");
    let first = scene.round(
        1,
        Some("r0/motion.json"),
        Some(&half),
        "r1",
        &["--previous", &r0],
    );
    let right = scene.answer(
        Some("r1/motion.json"),
        slide(80.0, "ease-in-out"),
        json!([]),
    );
    let r1 = scene.at("r1");
    let second = scene.round(
        0,
        Some("r1/motion.json"),
        Some(&right),
        "r2",
        &["--previous", &r1],
    );
    let error = |record: &Value| record["error"].as_f64().unwrap();
    assert!(error(&first) < error(&still), "{first:#}");
    assert_eq!(error(&second), 0.0);
    assert_eq!(second["stop"], "within");
    assert_eq!(second["round"], 2);
    assert_eq!(second["best_round"], 2);
    assert_eq!(second["history"].as_array().unwrap().len(), 3);
    assert_eq!(second["worst"], json!([]));

    // The worst seconds are drawn, and wait for a person.
    let worst = first["worst"][0].as_f64().unwrap();
    assert!(
        scene
            .path("r1")
            .join(format!("drawn-{worst:.3}s.png"))
            .is_file()
    );
    let notes = load(&scene.path("r1/annotations.json"));
    valid("1.0/annotation.schema.json", &notes);
    assert_eq!(
        notes["annotations"][0]["body"]["value"]["reference_seconds"],
        worst
    );
    assert_eq!(notes["annotations"][0]["review"]["status"], "needs_review");

    // Only the asset is drawn there: no frame of the reference is kept.
    let mut names: Vec<String> = std::fs::read_dir(scene.path("r1"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.starts_with("drawn-"))
        .collect();
    names.sort();
    assert_eq!(names, ["annotations.json", "fit.json", "motion.json"]);
    assert_eq!(
        first["times"][5]["frame_sha256"],
        hash(&scene.path("reference/frame-0006-0.500s.png"))
    );
}

#[test]
fn a_video_that_looks_different_is_compared_by_place() {
    // The scene is in the middle of a dark frame twice as large, and the
    // ball is a red square there.
    let video = r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180" viewBox="0 0 320 180">
<rect width="320" height="180" fill="#102030"/>
<rect id="ball" x="90" y="80" width="20" height="20" fill="#cc2020"/></svg>"##;
    let mut moved = motion(80.0);
    let keys = &mut moved["states"]["main"]["tracks"][0]["keyframes"];
    *keys = json!([{"time": 0, "value": [0, 0]}, {"time": 0.2, "value": [0, 0]}, {"time": 1, "value": [80, 0]}]);
    let scene = Scene::with_reference(video, &moved);
    std::fs::write(scene.path("asset.svg"), ASSET).unwrap();
    // It starts to move at 0.2 s; the frame is 320 wide and 180 high.
    let seen: Vec<Value> = [0.2, 0.6, 1.0]
        .map(|at| {
            let x = 100.0 + 80.0 * (at - 0.2) / 0.8;
            json!({"element_id": "ball", "seconds": at, "center": [x / 320.0, 0.5]})
        })
        .to_vec();
    let more = [
        "--by",
        "position",
        "--crop",
        "0.25,0.25,0.5,0.5",
        "--start",
        "0.2",
    ];
    let tracks = |far: f64| {
        json!([{"target": "ball", "property": "translate", "keyframes": [
            {"time": 0, "value": [0, 0], "easing": "linear"},
            {"time": 0.8, "value": [far, 0], "easing": "linear"}]}])
    };
    let answer = scene.answer(None, tracks(40.0), json!(seen));
    let first = scene.round(1, None, Some(&answer), "r1", &more);
    assert_eq!(first["reference"]["frames_outside"], 2);
    let last = first["times"].as_array().unwrap().last().unwrap();
    assert_eq!(last["offsets"][0]["observed"], json!([100.0, 45.0]));
    assert_eq!(last["offsets"][0]["drawn"], json!([60.0, 45.0]));
    assert_eq!(first["worst"], json!([1.0, 0.6]));
    // A frame nothing was seen in says nothing.
    assert_eq!(first["times"][1]["error"], Value::Null);

    // What was seen is kept for the next round.
    let answer = scene.answer(Some("r1/motion.json"), tracks(80.0), json!([]));
    let r1 = scene.at("r1");
    let mut next = more.to_vec();
    next.extend(["--previous", &r1]);
    let second = scene.round(0, Some("r1/motion.json"), Some(&answer), "r2", &next);
    assert!(second["error"].as_f64().unwrap() < 1e-5, "{second:#}");
    assert_eq!(second["stop"], "within");
}

#[test]
fn it_stops_when_rounds_bring_nothing() {
    let scene = Scene::new();
    let mut before = "r0".to_owned();
    scene.round(1, None, None, "r0", &[]);
    for (round, far) in [(1, 60.0), (2, 20.0), (3, 30.0), (4, 40.0)] {
        let base = format!("{before}/motion.json");
        let answer = scene.answer(Some(&base), slide(far, "ease-in-out"), json!([]));
        let (output, previous) = (format!("r{round}"), scene.at(&before));
        let record = scene.round(
            1,
            Some(&base),
            Some(&answer),
            &output,
            &["--previous", &previous],
        );
        assert_eq!(record["best_round"], 1);
        assert_eq!(
            record["stop"],
            if round == 4 {
                json!("no_improvement")
            } else {
                Value::Null
            }
        );
        before = output;
    }
    let record = scene.round(1, None, None, "most", &["--max-rounds", "1"]);
    assert_eq!(record["stop"], Value::Null);
    let answer = scene.answer(None, slide(10.0, "linear"), json!([]));
    let record = scene.round(1, None, Some(&answer), "one", &["--max-rounds", "1"]);
    assert_eq!(record["stop"], "max_rounds");
}

#[test]
fn the_context_names_only_what_can_move() {
    let scene = Scene::new();
    scene.round(1, None, None, "r0", &[]);
    let context: Value = serde_json::from_str(&ends(
        0,
        &[
            "motion",
            "fit",
            "context",
            &scene.at("asset.svg"),
            &scene.at("r0/motion.json"),
            "--reference",
            &scene.at("reference"),
            "--previous",
            &scene.at("r0"),
        ],
    ))
    .unwrap();
    assert_eq!(
        context["elements"][0],
        json!({"id": "ball", "label": null, "center": [20.0, 45.0]})
    );
    assert_eq!(context["elements"][1]["center"], json!([120.0, 14.0]));
    let schema = &context["answer_schema"]["properties"];
    assert_eq!(
        schema["tracks"]["items"]["properties"]["target"]["enum"],
        json!(["ball", "bar"])
    );
    assert_eq!(
        schema["motion_sha256"]["const"],
        hash(&scene.path("r0/motion.json"))
    );
    let worst = &context["last_round"]["worst"][0];
    assert!(
        scene
            .path("r0")
            .join(worst["drawn"].as_str().unwrap())
            .is_file()
    );

    // Strict structured output: every field required, nothing else taken.
    fn strict(schema: &Value) {
        if let Some(properties) = schema["properties"].as_object() {
            assert_eq!(schema["additionalProperties"], false);
            assert_eq!(
                schema["required"].as_array().unwrap().len(),
                properties.len()
            );
        }
        match schema {
            Value::Object(map) => map.values().for_each(strict),
            Value::Array(items) => items.iter().for_each(strict),
            _ => {}
        }
    }
    strict(&context["answer_schema"]);
}

#[test]
fn an_answer_that_does_not_fit_is_refused() {
    let scene = Scene::new();
    scene.round(1, None, None, "r0", &[]);
    let good = scene.answer(None, slide(80.0, "linear"), json!([]));
    let refuse = |answer: &Value, words: &str, more: &[&str]| {
        save(&scene.path("answer.json"), answer);
        let (asset, reference, file, output) = (
            scene.at("asset.svg"),
            scene.at("reference"),
            scene.at("answer.json"),
            scene.at("refused"),
        );
        let mut arguments = vec![
            "motion",
            "fit",
            "round",
            &asset,
            "--reference",
            &reference,
            "--answer",
            &file,
            "--output",
            &output,
        ];
        arguments.extend(more);
        let out = ends(1, &arguments);
        assert!(out.contains(words), "{words}: {out}");
        assert!(!scene.path("refused").exists());
    };
    let with = |key: &str, value: Value| {
        let mut answer = good.clone();
        answer[key] = value;
        answer
    };
    refuse(&with("motion_sha256", json!("0")), "another motion", &[]);
    refuse(&with("revision", json!("0")), "another reference", &[]);
    let mut nobody = slide(80.0, "linear");
    nobody[0]["target"] = json!("nobody");
    refuse(&with("tracks", nobody), "no element", &[]);
    let mut late = slide(80.0, "linear");
    late[0]["keyframes"][1]["time"] = json!(5.0);
    refuse(&with("tracks", late), "not valid", &[]);
    refuse(
        &with(
            "observations",
            json!([{"element_id": "ball", "seconds": 0.55, "center": [0.5, 0.5]}]),
        ),
        "no reference frame",
        &[],
    );
    refuse(&good, "needs an observation", &["--by", "position"]);
    refuse(&good, "crop", &["--crop", "0.5,0,0.6,1"]);
    refuse(
        &good,
        "no reference frame falls",
        &["--start", "5", "--duration", "1"],
    );
    let r0 = scene.at("r0");
    refuse(
        &good,
        "another start or crop",
        &["--previous", &r0, "--start", "0.1"],
    );
    refuse(
        &good,
        "by something else",
        &["--previous", &r0, "--by", "position"],
    );
}
