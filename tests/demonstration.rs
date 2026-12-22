//! `docsvg demonstration` end to end: a synthetic demonstration, the steps a
//! model would answer, and the draft card, sketches and annotations made of
//! them. The tray drawing and the work standard are those of
//! `tests/workcard.rs`; no model, camera or robot is used.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

#[path = "support/json_schema.rs"]
mod json_schema;

use json_schema::Schemas;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(arguments)
        .output()
        .unwrap()
}

/// Standard output of a call that ends with `code`.
fn ends(code: i32, arguments: &[&str]) -> String {
    let output = docsvg(arguments);
    let out = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        output.status.code(),
        Some(code),
        "{arguments:?}: {out}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    out
}

fn load(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn save(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

fn valid(file: &str, value: &Value) {
    let path = root().join("schemas").join(file);
    let schemas = Schemas {
        root: path.parent().unwrap().into(),
    };
    let problems = schemas.check(path.file_name().unwrap().to_str().unwrap(), value);
    assert!(problems.is_empty(), "{file}: {problems:#?}");
}

fn hash(path: &Path) -> String {
    document_svg::sdk::manifest::sha256_hex(&std::fs::read(path).unwrap())
}

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;
/// Metres per pixel of the camera that looks straight down on the cell.
const SCALE: f64 = 0.005;

struct Scene {
    dir: tempfile::TempDir,
}

impl Scene {
    fn new() -> Self {
        let scene = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let documents = root().join("tests/fixtures/workcard/documents");
        for name in ["tray-asbuilt.svg", "procedure.pdf"] {
            std::fs::copy(documents.join(name), scene.path(name)).unwrap();
        }
        std::fs::create_dir(scene.path("frames")).unwrap();
        let frames: Vec<Value> = (0..=20u32)
            .map(|index| {
                let picture = image::RgbImage::from_fn(WIDTH, HEIGHT, |x, y| {
                    let hand = x.abs_diff(20 + index * 10) < 8 && y.abs_diff(120) < 8;
                    image::Rgb(if hand {
                        [220, 160, 120]
                    } else {
                        [240, 240, 240]
                    })
                });
                let file = format!("f{index:02}.png");
                picture.save(scene.path("frames").join(&file)).unwrap();
                json!({"timestamp_seconds": f64::from(index) * 0.5, "file": file})
            })
            .collect();
        save(
            &scene.path("frames/frames.json"),
            &json!({"schema": "document-svg/failure-frames", "schema_version": "1.0",
                "recording_sha256": "ab".repeat(32), "frames": frames}),
        );
        save(&scene.path("setup.json"), &setup());
        scene
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn at(&self, name: &str) -> String {
        self.path(name).to_str().unwrap().to_owned()
    }

    fn docs(&self) -> Vec<String> {
        vec![
            "--doc".into(),
            format!("drawing={}", self.at("tray-asbuilt.svg")),
            "--doc".into(),
            format!("procedure={}", self.at("procedure.pdf")),
        ]
    }

    fn context(&self, code: i32) -> Value {
        let mut arguments = vec![
            "demonstration".to_owned(),
            "context".into(),
            self.at("setup.json"),
            "--read".into(),
            self.at("frames"),
        ];
        arguments.extend(self.docs());
        serde_json::from_str(&ends(code, &strs(&arguments))).unwrap()
    }

    fn answer(&self, steps: Vec<Value>) -> Value {
        json!({
            "schema": "document-svg/demonstration-steps",
            "schema_version": "1.0",
            "setup_sha256": hash(&self.path("setup.json")),
            "video_id": format!("recording-{}", "ab".repeat(12)),
            "revision": "ab".repeat(32),
            "origin": {"provider": "example", "model": "fake-model", "run_id": "run-1", "prompt_version": "1"},
            "steps": steps,
        })
    }

    /// The cell from above: a floor with a keepout area on its right.
    fn ground(&self) -> Vec<String> {
        std::fs::write(
            self.path("cell.svg"),
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="240" viewBox="0 0 320 240">
<rect id="floor" x="0" y="0" width="320" height="240" fill="#ffffff"/>
<rect id="press" x="250" y="20" width="60" height="80" fill="#ff0000"/></svg>"##,
        )
        .unwrap();
        let point = |id: &str, x: f64, y: f64| json!({"id": id, "drawing": [x, y], "map": [x * SCALE, (240.0 - y) * SCALE]});
        save(
            &self.path("cell.spec.json"),
            &json!({
                "schema": "document-svg/spatial-spec", "schema_version": "1.0", "frame_id": "cell",
                "calibration": {
                    "revision": "cell-1", "source_sha256": hash(&self.path("cell.svg")),
                    "method": "control_points", "model": "similarity", "map_unit": "m",
                    "max_residual_m": 0.001,
                    "control_points": [point("a", 0.0, 0.0), point("b", 320.0, 0.0),
                        point("c", 320.0, 240.0), point("d", 0.0, 240.0)],
                },
                "rules": [{"class": "free", "ids": ["floor"]}, {"class": "keepout", "ids": ["press"]}],
                "map": {"resolution": 0.02},
            }),
        );
        ends(
            0,
            &[
                "spatial",
                "map",
                &self.at("cell.svg"),
                "--spec",
                &self.at("cell.spec.json"),
                "--output",
                &self.at("map"),
            ],
        );
        save(
            &self.path("plane.json"),
            &json!({
                "calibrationId": "top", "revision": "cal-1", "cameraId": "top-camera",
                "imageWidth": WIDTH, "imageHeight": HEIGHT, "frameId": "cell", "unit": "m",
                "handedness": "right",
                "homography": [SCALE, 0.0, 0.0, 0.0, -SCALE, 240.0 * SCALE, 0.0, 0.0, 1.0],
                "planeZ": 0.0, "validRegion": [0.0, 0.0, 320.0, 230.0],
            }),
        );
        vec![
            "--planar".into(),
            self.at("plane.json"),
            "--map".into(),
            self.at("map"),
        ]
    }

    fn draft(&self, code: i32, answer: &Value, output: &str, more: &[String]) -> String {
        save(&self.path("answer.json"), answer);
        let mut arguments = vec![
            "demonstration".to_owned(),
            "draft".into(),
            self.at("setup.json"),
            "--steps".into(),
            self.at("answer.json"),
            "--read".into(),
            self.at("frames"),
            "--output".into(),
            self.at(output),
        ];
        arguments.extend(self.docs());
        arguments.extend(more.iter().cloned());
        ends(code, &strs(&arguments))
    }

    /// The report of a draft, checked against its schema, and its card.
    fn drafted(&self, code: i32, steps: Vec<Value>, output: &str, more: &[String]) -> Value {
        let answer = self.answer(steps);
        valid("demonstration-steps-1.0.schema.json", &answer);
        self.draft(code, &answer, output, more);
        let report = load(&self.path(output).join("report.json"));
        valid("demonstration-report-1.0.schema.json", &report);
        report
    }

    /// The codes a refusal of `answer` gives.
    fn refused(&self, answer: &Value, more: &[String]) -> Vec<String> {
        let out: Value = serde_json::from_str(&self.draft(3, answer, "refused", more)).unwrap();
        assert!(!self.path("refused").exists());
        codes(&out["refusals"])
    }
}

fn strs(arguments: &[String]) -> Vec<&str> {
    arguments.iter().map(String::as_str).collect()
}

fn codes(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|one| one["code"].as_str().unwrap().to_owned())
        .collect()
}

fn setup() -> Value {
    let part = |id: &str, label: &str, slot: &str, mass: f64| {
        json!({
            "id": id, "label": label, "kind": "part",
            "source": {"document": "drawing", "quote": format!("{id} slot {slot}")},
            "properties": {"mass": {"value": mass, "unit": "g",
                "source": {"document": "drawing", "quote": format!("{id} mass {mass} g")}}},
        })
    };
    let slot = |name: &str| {
        json!({"id": format!("T-1/{name}"), "label": format!("Slot {name}"),
            "source": {"document": "drawing", "quote": format!("Slot {name}")}})
    };
    json!({
        "schema": "document-svg/demonstration-setup", "schema_version": "1.0",
        "card_id": "tray-demo", "title": "Kit parts into tray T-1", "camera_id": "top-camera",
        "documents": [
            {"role": "drawing", "document_id": "DWG-T1"},
            {"role": "procedure", "document_id": "WS-12"},
        ],
        "objects": [part("P-101", "Bracket", "A", 120.0), part("P-102", "Spacer", "B", 85.0),
            {"id": "crate", "label": "Steel crate", "kind": "fixture",
                "properties": {"mass": {"value": 3.0, "unit": "kg"}}}],
        "locations": [slot("A"), slot("B"), slot("C")],
        "limits": [
            {"id": "max-payload", "parameter": "mass", "op": "at_most", "value": 0.5, "unit": "kg",
                "actions": ["pick", "place", "move"],
                "source": {"document": "procedure", "quote": "Max payload 0.5 kg"}},
        ],
    })
}

/// A step from `start` that lasts a second and rests on the payload limit.
fn step(id: &str, start: f64, action: &str, object: &str, destination: Option<&str>) -> Value {
    json!({
        "id": id, "text": format!("The person does {id}."),
        "start_seconds": start, "end_seconds": start + 1.0,
        "action": action, "object": object, "destination": destination,
        "parameters": [],
        "grounds": [ground("Max payload 0.5 kg", Some(0.5))],
        "sketch": sketch(start + 0.5, [0.1, 0.4, 0.2, 0.5], Some([0.4, 0.4, 0.5, 0.5])),
        "confidence": 0.8,
    })
}

fn ground(quote: &str, value: Option<f64>) -> Value {
    json!({"text": "The robot may lift this much.", "document": "procedure", "quote": quote, "page": null,
        "values": value.map(|value| json!({"value": value, "unit": "kg"})).into_iter().collect::<Vec<_>>()})
}

fn sketch(second: f64, object: [f64; 4], destination: Option<[f64; 4]>) -> Value {
    json!({
        "frame_seconds": second, "object_box": object, "destination_box": destination,
        "arrow": destination.map(|d| json!({
            "from": [(object[0] + object[2]) / 2.0, (object[1] + object[3]) / 2.0],
            "to": [(d[0] + d[2]) / 2.0, (d[1] + d[3]) / 2.0],
        })),
    })
}

fn of<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["id"] == id)
        .unwrap()
}

#[test]
fn a_demonstration_becomes_a_draft_card_with_its_evidence_and_sketches() {
    let scene = Scene::new();
    valid("demonstration-setup-1.0.schema.json", &setup());
    let ground = scene.ground();
    let steps = vec![
        step("pick-1", 1.0, "pick", "P-101", None),
        step("place-1", 2.0, "place", "P-101", Some("T-1/A")),
    ];
    let report = scene.drafted(0, steps.clone(), "draft", &ground);
    assert_eq!(report["card"]["status"], "draft");
    assert_eq!(report["card"].get("problems"), None, "{report:#}");
    assert_eq!(report["keepout"]["areas"], json!(["press"]));
    for id in ["pick-1", "place-1"] {
        let step = of(&report, id);
        assert_eq!(step["status"], "drafted", "{step:#}");
        assert_eq!(step["grounds"][0]["status"], "supported");
        assert_eq!(step["limits"][0]["status"], "within");
        assert_eq!(step["sketch"]["place"], "clear");
        assert_eq!(step["holds"], json!([]));
    }

    let draft = scene.path("draft");
    let card = load(&draft.join("card.json"));
    valid("1.0/work-card.schema.json", &card);
    assert_eq!(card["review"]["status"], "draft");
    let place = &card["steps"][1];
    assert_eq!(place["after"], json!(["pick-1"]));
    assert_eq!(place["destination"], "T-1/A");
    assert_eq!(place["expected"][0]["check"]["location"], "T-1/A");
    let rests: Vec<&str> = place["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap())
        .collect();
    for id in [
        "ground-1-of-place-1",
        "object-1-mass",
        "location-1",
        "limit-1",
    ] {
        assert!(rests.contains(&id), "{id} in {rests:?}");
    }
    assert_eq!(
        card["extensions"]["demonstration"]["steps"]["place-1"]["startSeconds"],
        2.0
    );

    // The sketch is the model's proposal on the frame named.
    let sketch = load(&draft.join("sketches/place-1.json"));
    valid("robot-sketch-0.1.schema.json", &sketch);
    assert_eq!(sketch["provenance"]["kind"], "model-proposed");
    assert_eq!(sketch["review"]["status"], "proposed");
    assert_eq!(
        sketch["primitives"][0]["xyxy"],
        json!([32.0, 96.0, 64.0, 120.0])
    );
    assert_eq!(sketch["relations"][0]["kind"], "move-to");
    assert_eq!(
        sketch["source"]["contentHash"],
        format!("sha256:{}", hash(&scene.path("frames/f05.png")))
    );

    // The annotations tie the quote and the slot to the seconds.
    let notes = load(&draft.join("annotations/procedure.json"));
    valid("1.0/annotation.schema.json", &notes);
    let quoted = notes["annotations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|note| note["id"] == "ground-1-of-place-1-evidence-1")
        .unwrap();
    assert_eq!(quoted["origin"]["evidence"][0]["startSeconds"], 2.0);
    assert_eq!(
        quoted["origin"]["evidence"][0]["mediaSha256"],
        "ab".repeat(32)
    );
    assert_eq!(quoted["review"]["status"], "needs_review");
    let notes = load(&draft.join("annotations/drawing.json"));
    valid("1.0/annotation.schema.json", &notes);
    assert!(
        notes["annotations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note["id"] == "time-of-place-1"
                && note["body"]["value"]["step"] == "place-1")
    );

    // The same input makes the same files.
    scene.draft(0, &scene.answer(steps), "again", &ground);
    for file in [
        "report.json",
        "card.json",
        "annotations/drawing.json",
        "sketches/pick-1.svg",
    ] {
        assert_eq!(
            std::fs::read(draft.join(file)).unwrap(),
            std::fs::read(scene.path("again").join(file)).unwrap(),
            "{file}"
        );
    }
}

/// The adapter refuses the draft, runs it once a person approved it, and
/// still stops at a step that was never confirmed.
#[test]
fn a_draft_does_not_run_until_a_person_approves_it_and_releases_its_holds() {
    let scene = Scene::new();
    let ground = scene.ground();
    let mut unsure = step("pick-1", 1.0, "pick", "P-101", None);
    unsure["grounds"] = json!([]);
    scene.drafted(1, vec![unsure], "draft", &ground);
    let card = scene.at("draft/card.json");
    save(
        &scene.path("fake.json"),
        &json!({
            "capabilities": {"adapterId": "fake-1", "kind": "fake", "capabilities": ["pick"], "frames": ["cell"]},
            "initial": {"observationId": "o-0", "frameId": "cell", "objects": []},
            "steps": {"pick-1": {"reported": "success", "observation": {"observationId": "o-1", "frameId": "cell", "objects": []}}},
        }),
    );
    let with_docs = |head: &[&str]| {
        let mut arguments: Vec<String> = head.iter().map(|&one| one.to_owned()).collect();
        arguments.extend(scene.docs());
        arguments
    };
    let run = |output: &str| {
        let output = scene.at(output);
        let arguments = with_docs(&[
            "workcard",
            "run",
            &card,
            "--adapter",
            &scene.at("fake.json"),
            "--output",
            &output,
        ]);
        docsvg(&strs(&arguments));
        load(Path::new(&output))
    };
    let refused = run("run-1.json");
    assert_eq!(refused["status"], "refused");
    assert_eq!(refused["steps"], json!([]));

    ends(0, &["workcard", "review", &card, "submit", "--by", "alice"]);
    ends(
        0,
        &strs(&with_docs(&[
            "workcard", "review", &card, "approve", "--by", "bob",
        ])),
    );
    let held = run("run-2.json");
    assert_eq!(held["steps"][0]["status"], "held", "{held:#}");
    assert!(
        held["steps"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("confirm-pick-1")
    );
    ends(
        0,
        &[
            "workcard", "sign-off", &card, "--role", "operator", "--by", "carol",
        ],
    );
    assert_ne!(run("run-3.json")["steps"][0]["status"], "held");
}

#[test]
fn a_quote_or_a_number_that_is_not_in_the_standard_stays_unconfirmed() {
    let scene = Scene::new();
    let map = scene.ground();
    let mut number = step("number", 0.0, "pick", "P-101", None);
    number["grounds"] = json!([ground("Max payload 0.5 kg", Some(0.8))]);
    let mut words = step("words", 1.0, "pick", "P-101", None);
    words["grounds"] = json!([ground("Lift with two hands", None)]);
    let mut silent = step("silent", 2.0, "pick", "P-101", None);
    silent["grounds"] = json!([]);
    let mut late = step("late", 3.0, "pick", "P-101", None);
    late["sketch"]["frame_seconds"] = json!(9.0);
    let mut unseen = step("unseen", 40.0, "pick", "P-101", None);
    unseen["sketch"] = Value::Null;
    let mut both = step("both", 3.5, "pick", "P-101", None);
    both["sketch"]["frame_seconds"] = json!(4.0);
    let report = scene.drafted(
        1,
        vec![number, words, silent, late, unseen, both],
        "draft",
        &map,
    );
    for (id, expected) in [
        ("number", vec!["number_mismatch"]),
        ("words", vec!["quote_not_found"]),
        ("silent", vec!["uncited"]),
        ("late", vec!["sketch_not_shown"]),
        ("unseen", vec!["not_shown", "no_sketch"]),
        ("both", vec!["overlap"]),
    ] {
        let step = of(&report, id);
        assert_eq!(step["status"], "unconfirmed", "{step:#}");
        assert_eq!(codes(&step["reasons"]), expected, "{step:#}");
        assert_eq!(step["holds"], json!([format!("confirm-{id}")]));
    }
    // It is on the card, without the evidence that was not found.
    let card = load(&scene.path("draft/card.json"));
    assert_eq!(card["steps"].as_array().unwrap().len(), 6);
    assert!(
        !card["steps"][0]["evidence"]
            .as_array()
            .unwrap()
            .contains(&json!("ground-1-of-number"))
    );
}

#[test]
fn a_sketch_in_a_keepout_area_is_rejected_with_the_reason() {
    let scene = Scene::new();
    let mut ground = scene.ground();
    let mut crossing = step("crossing", 1.0, "place", "P-101", Some("T-1/A"));
    // Both boxes are outside; only the arrow between them crosses.
    crossing["sketch"] = sketch(1.5, [0.65, 0.2, 0.7, 0.25], Some([0.975, 0.2, 0.995, 0.25]));
    let mut beside = step("beside", 3.0, "place", "P-102", Some("T-1/B"));
    beside["sketch"] = sketch(3.5, [0.1, 0.4, 0.2, 0.5], Some([0.7, 0.2, 0.75, 0.3]));
    let mut low = step("low", 5.0, "pick", "P-101", None);
    low["sketch"] = sketch(5.5, [0.1, 0.9, 0.2, 0.99], None);
    let steps = vec![crossing, beside, low];
    let report = scene.drafted(1, steps.clone(), "draft", &ground);
    let step = of(&report, "crossing");
    assert_eq!(step["status"], "rejected");
    assert_eq!(codes(&step["reasons"]), ["keepout"]);
    assert_eq!(step["sketch"]["keepouts"], json!(["press"]));
    assert_eq!(step["sketch"]["review"], "rejected");
    let sketch = load(&scene.path("draft/sketches/crossing.json"));
    valid("robot-sketch-0.1.schema.json", &sketch);
    assert!(sketch["review"]["note"].as_str().unwrap().contains("press"));
    let checked = ends(
        0,
        &[
            "sketch",
            "validate",
            &scene.at("draft/sketches/crossing.json"),
        ],
    );
    assert!(!checked.contains("stale_confirmation"));

    // What follows the gap waits for a person.
    assert_eq!(of(&report, "beside")["status"], "drafted");
    assert_eq!(of(&report, "beside")["holds"], json!(["gap-crossing"]));
    // Off the calibrated plane is not the same as clear.
    assert_eq!(codes(&of(&report, "low")["reasons"]), ["place_not_checked"]);
    let card = load(&scene.path("draft/card.json"));
    assert_eq!(card["steps"][0]["stepId"], "beside");
    assert_eq!(card["safetyHolds"][0]["holdId"], "gap-crossing");

    // 0.05 m from the area: rejected once more room is asked for.
    ground.extend(["--clearance".into(), "0.1".into()]);
    let report = scene.drafted(1, steps.clone(), "wide", &ground);
    assert_eq!(codes(&of(&report, "beside")["reasons"]), ["keepout"]);

    // Without a map nothing is called clear, and every such step waits.
    let report = scene.drafted(0, steps, "unchecked", &[]);
    assert_eq!(report["keepout"], Value::Null);
    for step in report["steps"].as_array().unwrap() {
        assert_eq!(step["sketch"]["place"], "not_checked");
        assert_eq!(step["holds"], json!(["keepout-not-checked"]));
    }
}

#[test]
fn a_step_over_a_limit_is_rejected_and_one_nothing_measures_is_not() {
    let scene = Scene::new();
    let mut setup = setup();
    setup["limits"].as_array_mut().unwrap().push(json!({
        "id": "settle", "parameter": "duration", "op": "at_least", "value": 1.5, "unit": "s",
        "actions": ["wait"], "source": {"document": "procedure", "quote": "Gripper opening 40 mm"},
    }));
    // A limit whose number is not in its quote stops everything.
    save(&scene.path("setup.json"), &setup);
    let refusal = scene.context(3);
    assert_eq!(codes(&refusal["refusals"]), ["source_not_found"]);
    assert_eq!(refusal["refusals"][0]["subject"], "settle");

    setup["limits"][1] = json!({
        "id": "opening", "parameter": "opening", "op": "at_most", "value": 40, "unit": "mm",
        "actions": ["pick"], "source": {"document": "procedure", "quote": "Gripper opening 40 mm"},
    });
    setup["limits"][0]["actions"] = json!(["pick"]);
    save(&scene.path("setup.json"), &setup);
    let ground = scene.ground();
    let mut wide = step("wide", 0.0, "pick", "P-101", None);
    wide["parameters"] = json!([{"name": "opening", "value": 5, "unit": "cm"}]);
    let mut heavy = step("heavy", 1.0, "pick", "crate", None);
    heavy["parameters"] = json!([{"name": "opening", "value": 40, "unit": "mm"},
        // The setup's mass holds, whatever the model says.
        {"name": "mass", "value": 0.1, "unit": "kg"}]);
    let unknown = step("unknown", 2.0, "pick", "P-101", None);
    let report = scene.drafted(1, vec![wide, heavy, unknown], "draft", &ground);
    let step = of(&report, "wide");
    assert_eq!(step["status"], "rejected");
    assert_eq!(codes(&step["reasons"]), ["limit_broken"]);
    assert_eq!(codes(&of(&report, "heavy")["reasons"]), ["limit_broken"]);
    assert_eq!(of(&report, "heavy")["limits"][0]["value"]["value"], 3.0);
    assert_eq!(
        codes(&of(&report, "unknown")["reasons"]),
        ["limit_not_checked"]
    );
    assert_eq!(
        of(&report, "unknown")["holds"],
        json!(["gap-wide", "gap-heavy", "confirm-unknown"])
    );
}

#[test]
fn what_is_no_action_of_a_robot_is_left_for_a_person() {
    let scene = Scene::new();
    let mut wipe = step("wipe", 1.0, "pick", "P-101", None);
    wipe["action"] = Value::Null;
    wipe["text"] = json!("Wipes the {tray} | with a cloth");
    let nowhere = step("nowhere", 3.0, "place", "P-101", None);
    let ghost = step("ghost", 5.0, "pick", "P-999", None);
    let report = scene.drafted(1, vec![wipe, nowhere, ghost], "draft", &[]);
    for (id, code) in [
        ("wipe", "no_action"),
        ("nowhere", "missing_location"),
        ("ghost", "unknown_object"),
    ] {
        assert_eq!(of(&report, id)["status"], "unmapped");
        assert_eq!(codes(&of(&report, id)["reasons"])[0], code);
    }
    assert_eq!(report["card"], json!({"status": "no_step"}));
    assert!(!scene.path("draft/card.json").exists());
    let text = std::fs::read_to_string(scene.path("draft/report.md")).unwrap();
    assert!(
        text.contains("4 unmapped") || text.contains("3 unmapped"),
        "{text}"
    );
}

#[test]
fn text_of_a_model_is_only_text_on_the_card() {
    let scene = Scene::new();
    let mut odd = step("odd", 1.0, "pick", "P-101", None);
    odd["text"] = json!("Takes {limit-1} <script>alert(1)</script>");
    let report = scene.drafted(0, vec![odd], "draft", &scene.ground());
    assert_eq!(report["card"]["status"], "draft");
    let card = load(&scene.path("draft/card.json"));
    assert_eq!(
        card["steps"][0]["description"],
        "Takes (limit-1) <script>alert(1)</script>"
    );
    let markdown = std::fs::read_to_string(scene.path("draft/report.md")).unwrap();
    assert!(!markdown.contains("<script>"));
    let drawn = std::fs::read_to_string(scene.path("draft/sketches/odd.svg")).unwrap();
    assert!(!drawn.contains("<script>"));
}

#[test]
fn the_context_names_only_what_the_setup_lists() {
    let scene = Scene::new();
    let context = scene.context(0);
    let step = &context["answer_schema"]["properties"]["steps"]["items"]["properties"];
    assert_eq!(
        step["object"]["enum"],
        json!(["P-101", "P-102", "crate", null])
    );
    assert_eq!(
        step["destination"]["enum"],
        json!(["T-1/A", "T-1/B", "T-1/C", null])
    );
    assert_eq!(
        step["grounds"]["items"]["properties"]["document"]["enum"],
        json!(["drawing", "procedure"])
    );
    assert_eq!(context["recording"]["frames"].as_array().unwrap().len(), 21);
    assert_eq!(context["actions"].as_array().unwrap().len(), 6);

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
fn an_answer_about_something_else_is_refused() {
    let scene = Scene::new();
    let good = scene.answer(vec![step("pick-1", 1.0, "pick", "P-101", None)]);
    for (field, value, code) in [
        ("setup_sha256", json!("0".repeat(64)), "stale_answer"),
        ("revision", json!("0".repeat(64)), "stale_answer"),
        ("steps", json!([]), "invalid_answer"),
    ] {
        let mut answer = good.clone();
        answer[field] = value;
        assert_eq!(scene.refused(&answer, &[]), [code], "{field}");
    }
    let steps = |change: &dyn Fn(&mut Value)| {
        let mut answer = good.clone();
        change(&mut answer["steps"][0]);
        answer
    };
    for answer in [
        steps(&|step| step["id"] = json!("../escape")),
        steps(&|step| step["text"] = json!(" ")),
        steps(&|step| step["end_seconds"] = json!(0.5)),
        steps(&|step| step["parameters"] = json!([{"name": "a b", "value": 1, "unit": "g"}])),
    ] {
        assert_eq!(scene.refused(&answer, &[]), ["invalid_answer"]);
    }
    let mut twice = good.clone();
    let mut again = step("PICK-1", 3.0, "pick", "P-101", None);
    again["text"] = json!("again");
    twice["steps"].as_array_mut().unwrap().push(again);
    assert_eq!(scene.refused(&twice, &[]), ["invalid_answer"]);

    // Another camera or frame than the calibration's.
    let ground = scene.ground();
    let mut plane = load(&scene.path("plane.json"));
    plane["cameraId"] = json!("side-camera");
    save(&scene.path("plane.json"), &plane);
    assert_eq!(scene.refused(&good, &ground), ["camera_mismatch"]);
    plane["frameId"] = json!("elsewhere");
    save(&scene.path("plane.json"), &plane);
    assert_eq!(scene.refused(&good, &ground), ["frame_mismatch"]);
}
