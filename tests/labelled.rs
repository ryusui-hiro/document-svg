//! `docsvg labelled` from a made-up tray drawing, with pictures drawn here in
//! place of generated ones and made-up inspections. No model is called.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

#[path = "support/json_schema.rs"]
mod json_schema;

use json_schema::Schemas;

/// 200 x 100 user units; the parts are in groups with their own coordinates.
const TRAY: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200" viewBox="10 20 200 100">
<rect id="tray" x="10" y="20" width="200" height="100" fill="#ffffff"/>
<g transform="translate(20 40) scale(2)"><g transform="rotate(90)">
<rect id="bracket" x="0" y="-20" width="20" height="20" fill="#cc2020"/></g></g>
<circle id="spacer" cx="110" cy="60" r="15" fill="#2020cc"/>
<rect id="cover" transform="translate(150 45)" width="40" height="30" fill="#20aa20"/>
<rect id="label" x="20" y="100" width="60" height="10" fill="#111111"/></svg>"##;

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(arguments)
        .output()
        .unwrap()
}

fn ends(code: i32, arguments: &[&str]) -> String {
    let output = docsvg(arguments);
    let out = String::from_utf8_lossy(&output.stdout).into_owned();
    let problems = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(code),
        "{arguments:?}: {out}{problems}"
    );
    if code == 0 { out } else { out + &problems }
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
    let problems = schemas.check(&format!("labelled-{name}-1.0.schema.json"), value);
    assert!(problems.is_empty(), "{name}: {problems:#?}");
}

fn plan() -> Value {
    json!({
        "schema": "document-svg/labelled-plan", "schema_version": "1.0",
        "drawing": {"path": "tray.svg", "revision": "B"}, "width": 400, "height": 200,
        "regions": [{"id": "bracket", "name": "a red bracket"},
            {"id": "spacer", "name": "a blue round spacer"},
            {"id": "cover", "name": "a green cover"}],
        "protect": ["label"],
        "vary": {"swap": ["bracket", "cover"], "remove": ["spacer"]},
        "scenes": [{"id": "blocked", "changes": [
            {"do": "add", "id": "box", "name": "a cardboard box", "rect": [100, 85, 30, 20], "fill": "#aa7733"},
            {"do": "move", "id": "spacer", "by": [20, -10]}]}],
    })
}

struct Shop {
    dir: tempfile::TempDir,
}

impl Shop {
    fn new() -> Self {
        let shop = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        std::fs::write(shop.path("tray.svg"), TRAY).unwrap();
        save(&shop.path("plan.json"), &plan());
        shop
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn at(&self, name: &str) -> String {
        self.path(name).to_str().unwrap().to_owned()
    }

    fn scenes(&self) -> Value {
        ends(
            0,
            &[
                "labelled",
                "scenes",
                &self.at("plan.json"),
                "--output",
                &self.at("scenes"),
            ],
        );
        load(&self.path("scenes/scenes.json"))
    }

    /// Pictures "generated" of three scenes. The one of the swap shows the
    /// parts where they were before: the model did not follow.
    fn pictures(&self) -> Value {
        self.scenes();
        let mut images = Vec::new();
        for (id, scene, drawn, size) in [
            ("one", "base", "base", 800),
            ("two", "swap-bracket-cover", "base", 400),
            ("three", "remove-spacer", "remove-spacer", 400),
            ("four", "blocked", "blocked", 400),
        ] {
            let layout =
                std::fs::read_to_string(self.path(&format!("scenes/{drawn}/layout.svg"))).unwrap();
            // A generated picture never has the text right.
            let layout = layout.replace("#111111", "#dddddd");
            picture(&layout, size, &self.path(&format!("{id}.png")));
            let mut generator = json!({"provider": "example", "model": "fake-images", "seed": "7", "terms": "Example Terms 1"});
            if id == "four" {
                generator.as_object_mut().unwrap().remove("terms");
            }
            images.push(json!({"id": id, "file": format!("{id}.png"), "scene": scene, "generator": generator}));
        }
        let square = TRAY.replace("height=\"200\"", "height=\"400\"");
        picture(&square, 400, &self.path("square.png"));
        images.push(
            json!({"id": "square", "file": "square.png", "scene": "base",
            "generator": {"provider": "example", "model": "fake-images"}}),
        );
        images.push(json!({"id": "again", "file": "one.png", "scene": "base",
            "generator": {"provider": "example", "model": "fake-images"}}));
        let list = json!({"schema": "document-svg/labelled-images", "schema_version": "1.0", "images": images});
        valid("images", &list);
        save(&self.path("images.json"), &list);
        ends(
            0,
            &[
                "labelled",
                "prepare",
                &self.at("scenes"),
                "--images",
                &self.at("images.json"),
                "--output",
                &self.at("pictures"),
            ],
        );
        load(&self.path("pictures/pictures.json"))
    }

    /// An inspection that lets everything pass but `wrong`.
    fn answer(&self, id: &str, inspector: &str, wrong: &[(&str, &str)], extras: Value) -> String {
        let set = load(&self.path("pictures/pictures.json"));
        let picture = set["pictures"]
            .as_array()
            .unwrap()
            .iter()
            .find(|one| one["id"] == id)
            .unwrap();
        let regions: Vec<Value> = picture["regions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|region| {
                let verdict = wrong
                    .iter()
                    .find(|(name, _)| region["region_id"] == *name)
                    .map_or("match", |(_, verdict)| verdict);
                json!({"region_id": region["region_id"], "verdict": verdict, "seen": "something"})
            })
            .collect();
        let model = (inspector == "model").then_some("fake-eyes");
        let answer = json!({
            "schema": "document-svg/labelled-inspection", "schema_version": "1.0",
            "picture_id": id, "picture_sha256": picture["sha256"], "inspector": inspector,
            "origin": {"provider": null, "model": model, "run_id": null, "prompt_version": null},
            "regions": regions, "extras": extras,
        });
        valid("inspection", &answer);
        let file = format!("{id}-{inspector}.json");
        save(&self.path(&file), &answer);
        self.at(&file)
    }

    fn collect(&self, answers: &[&str]) -> Value {
        let (pictures, output) = (self.at("pictures"), self.at("dataset"));
        let mut arguments = vec![
            "labelled",
            "collect",
            &pictures,
            "--output",
            &output,
            "--answers",
        ];
        arguments.extend(answers);
        ends(0, &arguments);
        let record = load(&self.path("dataset/dataset.json"));
        valid("dataset", &record);
        record
    }
}

/// Draws an SVG `width` pixels wide.
fn picture(svg: &str, width: u32, to: &Path) {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).unwrap();
    let scale = width as f32 / tree.size().width();
    let height = (tree.size().height() * scale).round() as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height).unwrap();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap.save_png(to).unwrap();
}

fn pixel(path: &Path, x: u32, y: u32) -> [u8; 4] {
    image::open(path).unwrap().into_rgba8().get_pixel(x, y).0
}

fn scene<'a>(set: &'a Value, id: &str) -> &'a Value {
    set["scenes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["id"] == id)
        .unwrap()
}

#[test]
fn each_scene_changes_one_thing_and_keeps_the_values() {
    let shop = Shop::new();
    valid("plan", &plan());
    let set = shop.scenes();
    valid("scenes", &set);
    let ids: Vec<&str> = set["scenes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| one["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["base", "swap-bracket-cover", "remove-spacer", "blocked"]
    );
    // At two pixels a unit the bracket is 40 x 40 units at (20, 40), the
    // cover 40 x 30 at (150, 45).
    let boxes = |id: &str| -> Vec<Value> {
        scene(&set, id)["regions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|region| region["bbox_pixels"].clone())
            .collect()
    };
    let base = boxes("base");
    assert_eq!(
        base,
        [
            json!([20, 40, 80, 80]),
            json!([170, 50, 60, 60]),
            json!([280, 50, 80, 60])
        ]
    );
    // The two traded centres, though one is scaled and turned by its groups.
    let swapped = boxes("swap-bracket-cover");
    assert_eq!(
        swapped,
        [
            json!([280, 40, 80, 80]),
            json!([170, 50, 60, 60]),
            json!([20, 50, 80, 60])
        ]
    );

    let mask = |id: &str, x, y| pixel(&shop.path(&format!("scenes/{id}/id-mask.png")), x, y)[0];
    assert_eq!(
        [
            mask("base", 60, 80),
            mask("base", 200, 80),
            mask("base", 320, 80)
        ],
        [1, 2, 3]
    );
    assert_eq!(
        [
            mask("swap-bracket-cover", 60, 80),
            mask("swap-bracket-cover", 320, 80)
        ],
        [3, 1]
    );
    // Without the spacer the cover is still 3, and the empty place is asked about.
    assert_eq!(
        [
            mask("remove-spacer", 200, 80),
            mask("remove-spacer", 320, 80)
        ],
        [0, 3]
    );
    let gone = &scene(&set, "remove-spacer")["regions"][1];
    assert_eq!(gone["present"], false);
    assert_eq!(gone["bbox_pixels"], json!([170, 50, 60, 60]));
    // The manifest names the same values.
    let manifest = load(&shop.path("scenes/remove-spacer/manifest.json"));
    assert_eq!(manifest["regions"][1]["value"], 3);
    assert_eq!(boxes("blocked")[1], json!([210, 30, 60, 60]));
    assert_eq!(scene(&set, "blocked")["regions"][3]["value"], 4);
    assert_eq!(mask("blocked", 210, 150), 4);
}

#[test]
fn a_picture_with_one_thing_drawn_wrong_is_left_out() {
    let shop = Shop::new();
    let set = shop.pictures();
    valid("pictures", &set);
    let unusable = set["unusable"].as_array().unwrap();
    assert_eq!(unusable.len(), 2);
    assert!(
        unusable[0]["reason"]
            .as_str()
            .unwrap()
            .contains("the mask would not fit")
    );
    assert!(
        unusable[1]["reason"]
            .as_str()
            .unwrap()
            .contains("the same file as \"one\"")
    );

    // The label is laid back over the picture, at the picture's own size, and
    // the mask is as large as the picture and has no new values.
    assert_eq!(
        pixel(&shop.path("one.png"), 100, 340),
        [0xdd, 0xdd, 0xdd, 255]
    );
    assert_eq!(
        pixel(&shop.path("pictures/images/one.png"), 100, 340),
        [0x11, 0x11, 0x11, 255]
    );
    let mask = image::open(shop.path("pictures/masks/one.png"))
        .unwrap()
        .into_luma8();
    assert_eq!(mask.dimensions(), (800, 400));
    assert!(mask.iter().all(|value| *value < 4));
    assert_eq!(
        set["pictures"][0]["regions"][0]["bbox_pixels"],
        json!([40, 80, 160, 160])
    );

    let context = load(&shop.path("pictures/contexts/three.json"));
    assert_eq!(context["regions"][1]["present"], false);
    assert_eq!(
        context["answer_schema"]["properties"]["regions"]["items"]["properties"]["region_id"]["enum"],
        json!(["bracket", "spacer", "cover"])
    );

    let one = shop.answer("one", "model", &[], json!([]));
    let two = shop.answer(
        "two",
        "model",
        &[("bracket", "wrong"), ("cover", "wrong")],
        json!([]),
    );
    let four = shop.answer("four", "model", &[], json!([]));
    // One inspector lets it pass and the other sees a thing nobody asked for.
    let person = shop.answer(
        "four",
        "person",
        &[],
        json!([{"what": "a hand", "bbox_pixels": [0, 0, 9, 9]}]),
    );
    let record = shop.collect(&[&one, &two, &four, &person]);
    assert_eq!(
        record["counts"],
        json!({"generated": 6, "accepted": 1, "rejected": 2, "uninspected": 1, "unusable": 2})
    );
    assert_eq!(record["uninspected"], json!(["three"]));
    assert_eq!(record["rejected"][0]["reasons"][0]["region_id"], "bracket");
    assert_eq!(
        record["rejected"][1]["reasons"],
        json!([{"inspector": "person", "seen": "a hand"}])
    );

    // What is kept says where it comes from.
    let kept = &record["images"][0];
    assert_eq!(kept["picture"]["generator"]["seed"], "7");
    assert_eq!(kept["picture"]["scene"], "base");
    assert_eq!(kept["inspections"][0]["origin"]["model"], "fake-eyes");
    assert_eq!(record["drawing"]["revision"], "B");
    for (file, hash) in [("file", "sha256"), ("mask_file", "mask_sha256")] {
        let bytes = std::fs::read(
            shop.path("dataset")
                .join(kept["picture"][file].as_str().unwrap()),
        )
        .unwrap();
        assert_eq!(
            kept["picture"][hash],
            document_svg::motion::sha256_hex(&bytes)
        );
    }
    assert!(!shop.path("dataset/images/two.png").exists());
}

#[test]
fn a_models_inspections_are_held_against_a_persons() {
    let shop = Shop::new();
    shop.pictures();
    let files = [
        shop.answer("one", "person", &[], json!([])),
        shop.answer("one", "model", &[("cover", "unclear")], json!([])),
        shop.answer(
            "two",
            "person",
            &[("bracket", "wrong"), ("cover", "wrong")],
            json!([]),
        ),
        shop.answer("two", "model", &[("bracket", "wrong")], json!([])),
        shop.answer("three", "model", &[], json!([])),
    ];
    let pictures = shop.at("pictures");
    let mut arguments = vec!["labelled", "agreement", &pictures, "--answers"];
    arguments.extend(files.iter().map(String::as_str));
    let report: Value = serde_json::from_str(&ends(0, &arguments)).unwrap();
    valid("agreement", &report);
    assert_eq!(report["person_inspected"], 2);
    let model = &report["models"][0];
    assert_eq!(model["model"], "fake-eyes");
    assert_eq!(
        model["regions"],
        json!({"compared": 6, "agreed": 4, "passed_wrongly": 1, "refused_wrongly": 1, "rate": 0.6667})
    );
    // Both refused the second picture, if not for all of the same reasons.
    assert_eq!(
        model["pictures"],
        json!({"compared": 2, "agreed": 1, "passed_wrongly": 0, "refused_wrongly": 1, "rate": 0.5})
    );
    assert_eq!(model["disagreements"].as_array().unwrap().len(), 2);
}

#[test]
fn what_does_not_fit_is_refused() {
    let shop = Shop::new();
    let refuse = |change: &dyn Fn(&mut Value), words: &str| {
        let mut wrong = plan();
        change(&mut wrong);
        save(&shop.path("wrong.json"), &wrong);
        let out = ends(
            1,
            &[
                "labelled",
                "scenes",
                &shop.at("wrong.json"),
                "--output",
                &shop.at("no"),
            ],
        );
        assert!(out.contains(words), "{words}: {out}");
        let _ = std::fs::remove_dir_all(shop.path("no"));
    };
    refuse(
        &|p| {
            p["regions"][0]["id"] = json!("nothing");
            p["vary"] = json!({});
        },
        "nothing",
    );
    refuse(
        &|p| p["vary"]["swap"] = json!(["bracket", "label"]),
        "is no region",
    );
    refuse(&|p| p["scenes"][0]["id"] = json!("../up"), "scene id");
    refuse(
        &|p| p["scenes"][0]["changes"][0]["id"] = json!("cover"),
        "already has",
    );
    refuse(
        &|p| p["scenes"][0]["changes"][0]["fill"] = json!("\"/><script/>"),
        "not a color",
    );
    refuse(
        &|p| p["scenes"][0]["changes"][1]["by"] = json!([900, 0]),
        "cannot be seen",
    );
    // The box hides the whole spacer.
    refuse(
        &|p| {
            p["scenes"][0]["changes"] =
                json!([{"do": "add", "id": "box", "name": "a box", "rect": [80, 30, 60, 60]}])
        },
        "covered by another",
    );

    shop.pictures();
    let good = shop.answer("one", "model", &[], json!([]));
    let (pictures, output) = (shop.at("pictures"), shop.at("dataset"));
    let refuse = |change: &dyn Fn(&mut Value), words: &str| {
        let mut answer = load(Path::new(&good));
        change(&mut answer);
        save(&shop.path("bad.json"), &answer);
        let out = ends(
            1,
            &[
                "labelled",
                "collect",
                &pictures,
                "--answers",
                &shop.at("bad.json"),
                "--output",
                &output,
            ],
        );
        assert!(out.contains(words), "{words}: {out}");
        assert!(!shop.path("dataset").exists());
    };
    refuse(&|a| a["picture_sha256"] = json!("0"), "another version");
    refuse(&|a| a["picture_id"] = json!("ten"), "no picture here");
    refuse(
        &|a| {
            a["regions"].as_array_mut().unwrap().pop();
        },
        "exactly once",
    );
    refuse(
        &|a| a["regions"][0]["region_id"] = json!("cover"),
        "exactly once",
    );
    // A picture changed after it was inspected does not get in.
    std::fs::copy(shop.path("two.png"), shop.path("pictures/images/one.png")).unwrap();
    let out = ends(
        1,
        &[
            "labelled",
            "collect",
            &pictures,
            "--answers",
            &good,
            "--output",
            &output,
        ],
    );
    assert!(out.contains("was changed"), "{out}");
}
