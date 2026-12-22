//! `docsvg redraw` with the work fixture: a photograph made here, at an angle,
//! of a drawing with a line left out, and made-up answers. No model is
//! called and no machine is moved.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

#[path = "support/json_schema.rs"]
mod json_schema;

use json_schema::Schemas;

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(arguments)
        .output()
        .unwrap()
}

fn ends(code: i32, arguments: &[&str]) -> String {
    let output = docsvg(arguments);
    let out = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{arguments:?}: {out}");
    out
}

fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn load(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn save(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

fn valid(name: &str, value: &Value) {
    let schemas = Schemas {
        root: Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas"),
    };
    let problems = schemas.check(&format!("redraw-{name}-1.0.schema.json"), value);
    assert!(problems.is_empty(), "{name}: {problems:#?}");
}

/// Where a pixel of the photograph is on the desk in mm: the camera stands
/// at an angle.
fn on_desk(x: f64, y: f64) -> [f64; 2] {
    let w = 1.0 + 0.000_12 * x + 0.000_2 * y;
    [
        (0.25 * x + 0.02 * y - 2.0) / w,
        (-0.015 * x + 0.27 * y + 8.0) / w,
    ]
}

struct Desk {
    dir: tempfile::TempDir,
}

impl Desk {
    fn new() -> Self {
        let desk = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let plan = desk.at("plan.json");
        ends(
            0,
            &[
                "work",
                "plan",
                &fixture("work/drawing.svg"),
                "--job",
                &fixture("work/job.json"),
                "--profile",
                &fixture("work/profile.json"),
                "--output",
                &plan,
            ],
        );
        let marks: Vec<Value> = [
            [60.0, 40.0],
            [1140.0, 60.0],
            [1100.0, 850.0],
            [50.0, 860.0],
            [600.0, 450.0],
        ]
        .iter()
        .map(|[x, y]| json!({"surface": on_desk(*x, *y), "pixel": [x, y]}))
        .collect();
        let photo = json!({"schema": "document-svg/redraw-photo", "schema_version": "1.0",
            "file": "sheet.png", "marks": marks, "max_residual": 2.0, "tolerance": 0.8});
        valid("photo", &photo);
        save(&desk.path("photo.json"), &photo);
        desk
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn at(&self, name: &str) -> String {
        self.path(name).to_str().unwrap().to_owned()
    }

    /// Photographs the drawing after `edit` changed what is on the paper:
    /// cream paper, darker to one side, with a dark blue pen.
    fn photograph(&self, edit: impl Fn(String) -> String) {
        let svg = std::fs::read_to_string(fixture("work/drawing.svg"))
            .unwrap()
            .replace("stroke=\"red\"", "stroke=\"none\"")
            .replace(
                "stroke=\"black\"",
                "stroke=\"#203060\" stroke-width=\"0.6\"",
            );
        let svg = edit(svg);
        let scale = 6.0;
        let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
        let mut page = resvg::tiny_skia::Pixmap::new(1200, 900).unwrap();
        page.fill(resvg::tiny_skia::Color::from_rgba8(240, 232, 214, 255));
        let fit = 1200.0 / tree.size().width();
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(fit, fit),
            &mut page.as_mut(),
        );
        let photo = image::RgbImage::from_fn(1200, 900, |x, y| {
            let [sx, sy] = on_desk(f64::from(x) + 0.5, f64::from(y) + 0.5);
            // The job puts the page 20 mm in from the desk's corner.
            let (px, py) = ((sx - 20.0) * scale, (sy - 20.0) * scale);
            let color = if px >= 0.0 && py >= 0.0 {
                page.pixel(px as u32, py as u32)
            } else {
                None
            };
            let light = 1.0 - f64::from(x) * 0.000_25;
            let [r, g, b] = color.map_or([240, 232, 214], |c| [c.red(), c.green(), c.blue()]);
            image::Rgb([r, g, b].map(|v| (f64::from(v) * light) as u8))
        });
        photo.save(self.path("sheet.png")).unwrap();
    }

    fn context(&self) -> Value {
        ends(
            0,
            &[
                "redraw",
                "context",
                &self.at("plan.json"),
                "--photo",
                &self.at("photo.json"),
                "--output",
                &self.at("look"),
            ],
        );
        load(&self.path("look/context.json"))
    }

    /// The plan's name for an element by its id in the SVG.
    fn element(&self, svg_id: &str) -> String {
        self.operation(svg_id)["source"]["elementId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn operation(&self, svg_id: &str) -> Value {
        load(&self.path("plan.json"))["operations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|op| op["source"]["svgId"] == svg_id && op["kind"] == "tracePath")
            .unwrap()
            .clone()
    }

    fn answer(&self, lines: &[(&str, &str)], stray: Value) -> Value {
        let photo = std::fs::read(self.path("sheet.png")).unwrap();
        let lines: Vec<Value> = lines
            .iter()
            .map(|(id, flaw)| json!({"element_id": self.element(id), "flaw": flaw, "note": "as seen"}))
            .collect();
        let answer = json!({
            "schema": "document-svg/redraw-answer", "schema_version": "1.0",
            "plan_id": load(&self.path("plan.json"))["planId"],
            "photo_sha256": document_svg::motion::sha256_hex(&photo),
            "origin": {"provider": "example", "model": "fake-model", "run_id": null, "prompt_version": null},
            "lines": lines, "stray": stray,
        });
        valid("answer", &answer);
        save(&self.path("answer.json"), &answer);
        answer
    }

    fn judge(&self, code: i32, output: &str, more: &[&str]) -> String {
        let (plan, photo, answer, output) = (
            self.at("plan.json"),
            self.at("photo.json"),
            self.at("answer.json"),
            self.at(output),
        );
        let mut arguments = vec![
            "redraw", "judge", &plan, "--photo", &photo, "--answer", &answer, "--output", &output,
        ];
        arguments.extend(more);
        ends(code, &arguments)
    }
}

/// The drawing without its wave.
fn without_wave(svg: String) -> String {
    let changed = svg.replace("<path id=\"wave\"", "<path id=\"wave\" opacity=\"0\"");
    assert_ne!(svg, changed);
    changed
}

fn standing<'a>(report: &'a Value, element: &str) -> &'a str {
    report["claims"]
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["element_id"] == element)
        .unwrap()["standing"]
        .as_str()
        .unwrap()
}

#[test]
fn only_the_missing_line_is_drawn_again() {
    let desk = Desk::new();
    desk.photograph(without_wave);
    let context = desk.context();
    let ids = context["answer_schema"]["properties"]["lines"]["items"]["properties"]["element_id"]
        ["enum"]
        .as_array()
        .unwrap();
    assert!(ids.contains(&json!(desk.element("wave"))));
    // The photograph lies on the plan: ink where the sun's edge is planned.
    let sun = context["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["svg_id"] == "sun")
        .unwrap();
    let bbox: Vec<f64> = sun["bbox_pixels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    for name in ["look/photo.png", "look/plan.png"] {
        let picture = image::open(desk.path(name)).unwrap().into_rgba8();
        let y = (bbox[1] + bbox[3] / 2.0) as u32;
        let dark = (0..7).any(|d| picture.get_pixel((bbox[0] - 3.0) as u32 + d, y)[0] < 130);
        assert!(dark, "{name}");
    }

    // The model is right about the wave and wrong about the roof.
    desk.answer(&[("wave", "missing"), ("roof", "missing")], json!([]));
    desk.judge(0, "again", &[]);
    let report = load(&desk.path("again/redraw.json"));
    valid("report", &report);
    assert_eq!(standing(&report, &desk.element("wave")), "supported");
    assert_eq!(standing(&report, &desk.element("roof")), "refuted");
    let wave = desk.operation("wave");
    assert_eq!(report["redraw"], json!([wave["operationId"]]));
    assert_eq!(report["not_claimed"], json!([]));
    assert!(report["mark_residual"].as_f64().unwrap() < 0.1);

    // A firmware trace of the run is added to it, if it is of this drawing.
    ends(
        0,
        &[
            "trace",
            "index",
            &fixture("fwtrace/normal/session.json"),
            "--actions",
            &fixture("fwtrace/normal/actions.jsonl"),
            "--instructions",
            &fixture("fwtrace/normal/cpu0.jsonl"),
            "--symbols",
            &fixture("fwtrace/symbols.json"),
            "--svg",
            &fixture("fwtrace/plot.svg"),
            "--output",
            &desk.at("index.json"),
        ],
    );
    let out = desk.judge(1, "no", &["--trace", &desk.at("index.json")]);
    assert!(out.contains("another drawing"), "{out}");
    let mut index = load(&desk.path("index.json"));
    index["source"]["sha256"] = load(&desk.path("plan.json"))["source"]["sourceSha256"].clone();
    let text = index.to_string().replace("stroke-b", "wave");
    std::fs::write(desk.path("index.json"), text).unwrap();
    desk.judge(0, "traced", &["--trace", &desk.at("index.json")]);
    let traced = load(&desk.path("traced/redraw.json"));
    valid("report", &traced);
    assert!(
        !traced["claims"][0]["trace"]["operations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(traced["claims"][1].get("trace").is_none());

    // The existing G-code writer draws the wave alone and photographs again.
    let run = desk.at("again/run.json");
    ends(
        0,
        &[
            "work",
            "gcode",
            &desk.at("plan.json"),
            "--profile",
            &fixture("work/profile.json"),
            "--svg",
            &fixture("work/drawing.svg"),
            "--run",
            &run,
            "--output",
            &desk.at("again.nc"),
        ],
    );
    let program = std::fs::read_to_string(desk.path("again.nc")).unwrap();
    assert_eq!(program.matches("tracePath").count(), 1, "{program}");
    assert!(program.contains(wave["operationId"].as_str().unwrap()));
    assert_eq!(program.matches("captureAtPoint").count(), 1);
    // It starts where the wave does, with the pen up.
    let start = &wave["path"][0];
    let first = program.lines().find(|line| line.starts_with("G1")).unwrap();
    let before = program.split(first).next().unwrap();
    assert!(
        before.contains(&format!("G0 X{}", start[0].as_f64().unwrap())),
        "{before}"
    );
}

#[test]
fn what_the_photograph_does_not_show_is_not_taken() {
    let desk = Desk::new();
    // The hill is pale, a stroke nobody planned is there, and the wave is
    // missing, which the model overlooks.
    desk.photograph(|svg| {
        without_wave(svg)
            .replace(
                "<path id=\"hill\"",
                "<path id=\"hill\" stroke-opacity=\"0.3\"",
            )
            .replace(
                "</svg>",
                "<path d=\"M188 60 L196 80\" stroke=\"#203060\" stroke-width=\"0.6\"/></svg>",
            )
    });
    let context = desk.context();
    let boxed = |id: &str| -> Vec<f64> {
        context["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["svg_id"] == id)
            .unwrap()["bbox_pixels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect()
    };
    // From the base line (20 to 180 mm across, at 130 mm) to pixels.
    let base = boxed("base");
    let scale = base[2] / 160.0;
    let at = |x: f64, y: f64| [base[0] + (x - 20.0) * scale, base[1] + (y - 130.0) * scale];
    let ([sx, sy], [ex, ey]) = (at(186.0, 60.0), at(125.0, 66.0));
    desk.answer(
        &[("hill", "faint"), ("sun", "faint"), ("base", "missing")],
        json!([
            {"bbox_pixels": [sx, sy, 12.0 * scale, 20.0 * scale], "note": "a stroke"},
            {"bbox_pixels": [ex, ey, 20.0 * scale, 15.0 * scale], "note": "nothing really"}
        ]),
    );
    desk.judge(0, "again", &[]);
    let report = load(&desk.path("again/redraw.json"));
    valid("report", &report);
    assert_eq!(standing(&report, &desk.element("hill")), "supported");
    assert_eq!(standing(&report, &desk.element("sun")), "refuted");
    assert_eq!(standing(&report, &desk.element("base")), "refuted");
    assert_eq!(report["stray"][0]["standing"], "supported");
    assert_eq!(report["stray"][1]["standing"], "refuted");
    // Said, and left to a person.
    assert_eq!(report["not_claimed"][0]["element_id"], desk.element("wave"));
    assert_eq!(
        report["redraw"],
        json!([desk.operation("hill")["operationId"]])
    );

    // Cut off below, the photograph no longer tells about the base line.
    let whole = std::fs::read(desk.path("sheet.png")).unwrap();
    let cut = image::load_from_memory(&whole)
        .unwrap()
        .crop_imm(0, 0, 1200, 700);
    cut.save(desk.path("sheet.png")).unwrap();
    desk.answer(&[("base", "missing"), ("sun", "missing")], json!([]));
    desk.judge(1, "cut", &[]);
    let report = load(&desk.path("cut/redraw.json"));
    assert_eq!(standing(&report, &desk.element("base")), "cannot_tell");
    assert_eq!(standing(&report, &desk.element("sun")), "refuted");
    std::fs::write(desk.path("sheet.png"), &whole).unwrap();

    // With nothing borne out there is nothing to draw, nor to photograph.
    desk.answer(&[("sun", "missing")], json!([]));
    desk.judge(1, "nothing", &[]);
    assert_eq!(
        load(&desk.path("nothing/run.json"))["progress"]["pending"],
        0
    );
}

#[test]
fn a_run_says_what_was_never_drawn() {
    let desk = Desk::new();
    desk.photograph(without_wave);
    let (plan, run) = (desk.at("plan.json"), desk.at("run.json"));
    ends(
        1,
        &[
            "work",
            "simulate",
            &plan,
            "--profile",
            &fixture("work/profile.json"),
            "--run",
            &run,
            "--max-operations",
            "3",
        ],
    );
    let before = load(&desk.path("run.json"));
    let pending = |run: &Value| -> Vec<Value> {
        run["operations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|op| op["status"] == "pending")
            .map(|op| op["operationId"].clone())
            .collect()
    };
    let waiting = pending(&before);
    assert!(waiting.len() > 3);
    desk.answer(&[], json!([]));
    desk.judge(1, "again", &["--run", &run]);
    let after = load(&desk.path("again/run.json"));
    assert_eq!(after["parentRunId"], before["runId"]);
    assert_eq!(pending(&after), waiting);

    // An operation whose result is not known is settled first.
    let mut open = before.clone();
    open["operations"][0]["status"] = json!("uncertain");
    save(&desk.path("open.json"), &open);
    let out = desk.judge(1, "no", &["--run", &desk.at("open.json")]);
    assert!(out.contains("reconcile"), "{out}");
}

#[test]
fn marks_and_answers_that_do_not_fit_are_refused() {
    let desk = Desk::new();
    desk.photograph(|svg| svg);
    desk.answer(&[], json!([]));
    let good = load(&desk.path("answer.json"));
    let photo = load(&desk.path("photo.json"));
    let refuse = |file: &str, original: &Value, change: &dyn Fn(&mut Value), words: &str| {
        let mut wrong = original.clone();
        change(&mut wrong);
        save(&desk.path(file), &wrong);
        let out = desk.judge(1, "no", &[]);
        assert!(out.contains(words), "{words}: {out}");
        assert!(!desk.path("no").exists());
        save(&desk.path(file), original);
    };
    refuse(
        "answer.json",
        &good,
        &|a| a["plan_id"] = json!("plan-0"),
        "another plan",
    );
    refuse(
        "answer.json",
        &good,
        &|a| a["photo_sha256"] = json!("0"),
        "another photograph",
    );
    refuse(
        "answer.json",
        &good,
        &|a| a["lines"] = json!([{"element_id": "svg-none-1", "flaw": "missing", "note": ""}]),
        "has no element",
    );
    refuse(
        "photo.json",
        &photo,
        &|p| {
            p["marks"].as_array_mut().unwrap().truncate(3);
        },
        "four marks",
    );
    refuse(
        "photo.json",
        &photo,
        &|p| p["marks"][4]["pixel"] = json!([640.0, 450.0]),
        "measure them again",
    );
    refuse(
        "photo.json",
        &photo,
        &|p| {
            for (n, mark) in p["marks"].as_array_mut().unwrap().iter_mut().enumerate() {
                let n = n as f64;
                *mark = json!({"surface": [n * 10.0, n * 10.0], "pixel": [n * 50.0, n * 50.0]});
            }
        },
        "on a line",
    );
}

#[test]
fn a_layered_picture_gives_only_its_lines() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
    let out = ends(
        0,
        &[
            "redraw",
            "lines",
            &fixture("layered/promo/promo.layers.json"),
            "--output",
            &at("lines.svg"),
        ],
    );
    assert!(out.contains("badge, button"), "{out}");
    assert!(
        out.contains("left out product: it is or holds a picture"),
        "{out}"
    );
    assert!(out.contains("left out title: it is text"), "{out}");
    let svg = std::fs::read_to_string(dir.path().join("lines.svg")).unwrap();
    assert!(!svg.contains("<image") && !svg.contains("<text"));
    let out = ends(
        0,
        &[
            "redraw",
            "lines",
            &fixture("layered/icon/icon.layers.json"),
            "--output",
            &at("icon.svg"),
        ],
    );
    assert!(out.contains("left out ring: it is clipped"), "{out}");

    // It goes through the plan to G-code.
    let mut job = load(Path::new(&fixture("work/job.json")));
    job["placement"] = json!({"method": "scale", "unitsPerUserUnit": 0.5, "origin": [20, 20]});
    job.as_object_mut().unwrap().remove("capture");
    save(&dir.path().join("job.json"), &job);
    let profile = fixture("work/profile.json");
    ends(
        0,
        &[
            "work",
            "plan",
            &at("lines.svg"),
            "--job",
            &at("job.json"),
            "--profile",
            &profile,
            "--output",
            &at("plan.json"),
        ],
    );
    ends(
        0,
        &[
            "work",
            "gcode",
            &at("plan.json"),
            "--profile",
            &profile,
            "--svg",
            &at("lines.svg"),
            "--output",
            &at("plan.nc"),
        ],
    );
    let program = std::fs::read_to_string(dir.path().join("plan.nc")).unwrap();
    assert_eq!(program.matches("tracePath").count(), 3, "{program}");
}
