//! `docsvg scout` end to end on made-up "public" files, some of them broken
//! on purpose, with the answer a model would give. Nothing is downloaded and
//! no model is called.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

#[path = "support/json_schema.rs"]
mod json_schema;

use json_schema::Schemas;

/// Words only the public files hold.
const SECRET: &str = "Zanzibar-Quarterly";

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

fn hash(bytes: &[u8]) -> String {
    document_svg::sdk::manifest::sha256_hex(bytes)
}

fn valid(name: &str, value: &Value) {
    let schemas = Schemas {
        root: Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas"),
    };
    let problems = schemas.check(&format!("scout-{name}-1.0.schema.json"), value);
    assert!(problems.is_empty(), "{name}: {problems:#?}");
}

/// A draw.io file with `count` shapes of a library docsvg does not have.
fn library_shapes(count: usize, label: &str) -> String {
    let cells: String = (0..count)
        .map(|n| {
            format!(
                "<mxCell id=\"s{n}\" value=\"{label}\" style=\"shape=mxgraph.made.up{n}\" vertex=\"1\" parent=\"1\"><mxGeometry x=\"{}\" y=\"10\" width=\"40\" height=\"40\" as=\"geometry\"/></mxCell>",
                n * 50
            )
        })
        .collect();
    format!(
        "<mxfile><diagram><mxGraphModel><root><mxCell id=\"0\"/><mxCell id=\"1\" parent=\"0\"/>{cells}</root></mxGraphModel></diagram></mxfile>"
    )
}

fn svg(body: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"120\" height=\"60\" viewBox=\"0 0 120 60\">{body}</svg>"
    )
}

struct Scene {
    dir: tempfile::TempDir,
}

impl Scene {
    /// Five files: fine, broken, many warnings, no text, blank.
    fn new() -> Self {
        let scene = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir(scene.path("cache")).unwrap();
        let files = [
            (
                "fine",
                "csv",
                format!("name,count\n{SECRET},3\n"),
                json!(["text", "ink"]),
            ),
            (
                "broken",
                "drawio",
                format!("<mxfile><diagram name=\"{SECRET}\"><mxGraph"),
                json!([]),
            ),
            ("shapes", "drawio", library_shapes(12, SECRET), json!([])),
            (
                "wordless",
                "svg",
                svg(&format!("<title>{SECRET}</title><path d=\"M5 5h50v20z\"/>")),
                json!(["text"]),
            ),
            (
                "white",
                "svg",
                svg(&format!(
                    "<text x=\"5\" y=\"30\" fill=\"#ffffff\">{SECRET}</text>"
                )),
                json!(["ink"]),
            ),
        ];
        let list: Vec<Value> = files
            .iter()
            .map(|(id, format, content, expects)| {
                let sha256 = hash(content.as_bytes());
                std::fs::write(
                    scene.path("cache").join(format!("{sha256}.{format}")),
                    content,
                )
                .unwrap();
                json!({"id": id, "url": format!("https://example.org/{id}"), "sha256": sha256,
                    "license": "CC0-1.0", "format": format, "expects": expects})
            })
            .collect();
        save(&scene.path("corpus.json"), &corpus(list));
        scene
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn at(&self, name: &str) -> String {
        self.path(name).to_str().unwrap().to_owned()
    }

    fn run(&self, code: i32, output: &str, more: &[&str]) -> Value {
        let (corpus, cache, to) = (self.at("corpus.json"), self.at("cache"), self.at(output));
        let mut arguments = vec!["scout", "run", &corpus, "--cache", &cache, "--output", &to];
        arguments.extend(more);
        ends(code, &arguments);
        let record = load(&self.path(output));
        valid("record", &record);
        record
    }

    fn answer(&self, record: &str, drafts: Vec<Value>) -> Value {
        json!({
            "schema": "document-svg/scout-answer", "schema_version": "1.0",
            "record_sha256": hash(&std::fs::read(self.path(record)).unwrap()),
            "origin": {"provider": "example", "model": "fake-model", "run_id": null, "prompt_version": "1"},
            "judgements": [], "next": [], "drafts": drafts,
        })
    }

    fn draft(&self, code: i32, answer: &Value, output: &str) -> Value {
        save(&self.path("answer.json"), answer);
        let out = ends(
            code,
            &[
                "scout",
                "draft",
                &self.at("corpus.json"),
                &self.at("record.json"),
                "--answer",
                &self.at("answer.json"),
                "--cache",
                &self.at("cache"),
                "--output",
                &self.at(output),
                "--json",
            ],
        );
        serde_json::from_str(&out).unwrap()
    }
}

fn corpus(files: Vec<Value>) -> Value {
    json!({"schema": "document-svg/scout-corpus", "schema_version": "1.0", "files": files})
}

fn text(id: &str, signal: &str, format: &str, content: &str, shows: Option<&str>) -> Value {
    json!({"id": id, "signal": signal, "title": format!("{id} goes wrong"),
        "symptom": "It is left out.", "expected": "It is drawn.",
        "reproduction": {"format": format, "text": content, "parts": null, "shows": shows}})
}

fn of<'a>(list: &'a Value, id: &str) -> &'a Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|one| one["id"] == id)
        .unwrap()
}

fn files_under(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_under(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[test]
fn broken_files_are_found_and_drafted_with_small_made_up_ones() {
    let scene = Scene::new();
    valid("corpus", &load(&scene.path("corpus.json")));
    let record = scene.run(0, "record.json", &[]);
    assert_eq!(record["stopped"], "all_tried");
    assert_eq!(record["totals"]["files"], 5);
    let files = &record["files"];
    assert_eq!(of(files, "fine")["status"], "quiet", "{record:#}");
    for (id, code) in [
        ("broken", "convert_failed"),
        ("shapes", "many_warnings"),
        ("wordless", "no_text"),
        ("white", "blank_page"),
    ] {
        let signals = &of(files, id)["signals"];
        assert_eq!(signals[0]["code"], code, "{record:#}");
        assert_eq!(signals[0]["id"], format!("{id}.1"));
        assert_eq!(signals.as_array().unwrap().len(), 1);
    }
    assert_eq!(of(files, "shapes")["signals"][0]["count"], 12);

    let context: Value = serde_json::from_str(&ends(
        0,
        &[
            "scout",
            "context",
            &scene.at("corpus.json"),
            &scene.at("record.json"),
        ],
    ))
    .unwrap();
    assert_eq!(
        context["answer_schema"]["properties"]["drafts"]["items"]["properties"]["signal"]["enum"],
        json!(["broken.1", "shapes.1", "wordless.1", "white.1"])
    );

    let mut answer = scene.answer(
        "record.json",
        vec![
            text(
                "two-shapes",
                "shapes.1",
                "drawio",
                &library_shapes(2, "x"),
                None,
            ),
            text(
                "one-shape",
                "shapes.1",
                "drawio",
                &library_shapes(1, "@octocat"),
                None,
            ),
            text(
                "three-shapes",
                "shapes.1",
                "drawio",
                &library_shapes(3, "x"),
                None,
            ),
            text(
                "no-shape",
                "shapes.1",
                "drawio",
                &library_shapes(0, "x"),
                None,
            ),
            text(
                "white-text",
                "white.1",
                "svg",
                &svg("<text x=\"5\" y=\"30\" fill=\"#ffffff\">made up</text>"),
                Some("made up"),
            ),
            text("empty", "white.1", "svg", &svg(""), None),
            text(
                "dark-text",
                "white.1",
                "svg",
                &svg("<text x=\"5\" y=\"30\">made up</text>"),
                Some("made up"),
            ),
            text("other-format", "wordless.1", "csv", "a,b\n", Some("a")),
        ],
    );
    answer["judgements"] = json!([
        {"signal": "shapes.1", "verdict": "defect", "why": "The shapes are left out."},
        {"signal": "wordless.1", "verdict": "defect", "why": "There should be text."},
        {"signal": "broken.1", "verdict": "not_defect", "why": "The file is cut off."},
    ]);
    valid("answer", &answer);
    let report = scene.draft(1, &answer, "drafts");
    valid("report", &report);
    for (id, status) in [
        ("two-shapes", "duplicate"),
        ("one-shape", "reproduced"),
        ("three-shapes", "duplicate"),
        ("no-shape", "not_reproduced"),
        ("white-text", "reproduced"),
        ("empty", "invalid"),
        ("dark-text", "not_reproduced"),
        ("other-format", "invalid"),
    ] {
        assert_eq!(of(&report["drafts"], id)["status"], status, "{report:#}");
    }
    assert_eq!(report["open"], json!(["wordless.1"]));
    assert_eq!(
        report["verdicts"],
        json!({"defect": 2, "none": 1, "not_defect": 1})
    );

    // Only what was confirmed is written.
    let drafts = scene.path("drafts");
    let mut names: Vec<String> = files_under(&drafts)
        .iter()
        .map(|path| {
            path.strip_prefix(&drafts)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/")
        })
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "issues/one-shape.md",
            "issues/white-text.md",
            "report.json",
            "reproductions/one-shape.drawio",
            "reproductions/white-text.svg",
        ]
    );
    let issue = std::fs::read_to_string(drafts.join("issues/one-shape.md")).unwrap();
    assert!(issue.contains("https://example.org/shapes"));
    assert!(issue.contains("nobody has read it"));

    // No public file, and no word of one, is anywhere but in the cache.
    for path in files_under(scene.dir.path()) {
        if path.starts_with(scene.path("cache")) {
            continue;
        }
        let content = std::fs::read(&path).unwrap();
        assert!(
            !String::from_utf8_lossy(&content).contains(SECRET),
            "{}",
            path.display()
        );
    }
}

#[test]
fn a_limit_stops_it_and_the_record_says_how_far_it_came() {
    let scene = Scene::new();
    let first = scene.run(1, "record.json", &["--max-files", "2", "--next", "white"]);
    assert_eq!(first["stopped"], "max_files");
    assert_eq!(first["totals"]["files"], 2);
    let ids: Vec<&Value> = first["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| &f["id"])
        .collect();
    assert_eq!(ids, ["white", "fine"]);
    assert_eq!(first["untried"], json!(["broken", "shapes", "wordless"]));

    // The totals go on, and so do the limits.
    let resume = scene.at("record.json");
    let same = scene.run(1, "same.json", &["--resume", &resume, "--max-files", "2"]);
    assert_eq!(same["totals"]["files"], 2);
    let tokens = scene.run(
        1,
        "tokens.json",
        &[
            "--resume",
            &resume,
            "--max-tokens",
            "1000",
            "--tokens",
            "1000",
        ],
    );
    assert_eq!(tokens["stopped"], "max_tokens");
    assert_eq!(tokens["totals"]["tokens"], 1000);
    let rest = scene.run(0, "rest.json", &["--resume", &resume, "--next", "shapes"]);
    assert_eq!(rest["totals"]["files"], 5);
    assert_eq!(rest["files"][2]["id"], "shapes");

    // The whole's time limit ends a file without blaming it.
    let brief = scene.run(1, "brief.json", &["--max-seconds", "0.001"]);
    assert_eq!(brief["stopped"], "max_seconds");
    assert_eq!(brief["untried"].as_array().unwrap().len(), 5);
    assert_eq!(brief["files"], json!([]));
    // A file's own limit is a signal.
    let slow = scene.run(0, "slow.json", &["--file-seconds", "0.001"]);
    assert_eq!(slow["files"][0]["signals"][0]["code"], "timed_out");
}

#[test]
fn a_file_that_is_missing_or_changed_is_not_converted() {
    let scene = Scene::new();
    let corpus = load(&scene.path("corpus.json"));
    let name = |k: usize| {
        let file = &corpus["files"][k];
        scene.path("cache").join(format!(
            "{}.{}",
            file["sha256"].as_str().unwrap(),
            file["format"].as_str().unwrap()
        ))
    };
    let content = std::fs::read(name(0)).unwrap();
    std::fs::remove_file(name(0)).unwrap();
    std::fs::write(name(1), "something else").unwrap();
    let record = scene.run(1, "record.json", &[]);
    assert_eq!(record["files"][0]["status"], "missing");
    assert_eq!(record["files"][1]["status"], "other_bytes");
    assert_eq!(record["totals"]["files"], 3);
    assert_eq!(record["untried"], json!(["fine", "broken"]));
    let list = ends(
        1,
        &[
            "scout",
            "list",
            &scene.at("corpus.json"),
            "--cache",
            &scene.at("cache"),
        ],
    );
    assert!(list.contains("missing fine https://example.org/fine (CC0-1.0)"));

    // Once it is there it is tried.
    std::fs::write(name(0), content).unwrap();
    let resume = scene.at("record.json");
    let record = scene.run(1, "next.json", &["--resume", &resume]);
    assert_eq!(record["totals"]["files"], 4);
    assert_eq!(record["untried"], json!(["broken"]));
}

#[test]
fn a_made_up_file_is_not_a_copy_and_a_zip_is_built_of_parts() {
    let scene = Scene::new();
    scene.run(0, "record.json", &[]);
    let corpus = load(&scene.path("corpus.json"));
    let public = scene.path("cache").join(format!(
        "{}.drawio",
        corpus["files"][2]["sha256"].as_str().unwrap()
    ));
    let content = std::fs::read_to_string(public).unwrap();
    let mut both = text("both", "shapes.1", "drawio", "<mxfile/>", None);
    both["reproduction"]["parts"] = json!([{"path": "a", "text": "b"}]);
    let mut leaving = text("leaving", "shapes.1", "drawio", "", None);
    leaving["reproduction"]["text"] = Value::Null;
    leaving["reproduction"]["parts"] = json!([{"path": "../a", "text": "b"}]);
    let mut zipped = leaving.clone();
    zipped["id"] = json!("zipped");
    zipped["reproduction"]["parts"] = json!([{"path": "dir/a.xml", "text": "<a/>"}]);
    let answer = scene.answer(
        "record.json",
        vec![
            // Moved along and cut short, it is still a copy.
            text(
                "copy",
                "shapes.1",
                "drawio",
                &format!("<!-- x -->{}", &content[..700]),
                None,
            ),
            text("large", "shapes.1", "drawio", &" ".repeat(70_000), None),
            both,
            leaving,
            zipped,
        ],
    );
    let report = scene.draft(1, &answer, "drafts");
    for (id, status, words) in [
        ("copy", "invalid", "in a row"),
        ("large", "invalid", "70000 bytes"),
        ("both", "invalid", "either"),
        ("leaving", "invalid", "../a"),
        ("zipped", "not_reproduced", "symptom"),
    ] {
        let draft = of(&report["drafts"], id);
        assert_eq!(draft["status"], status, "{draft:#}");
        assert!(
            draft["message"].as_str().unwrap().contains(words),
            "{draft:#}"
        );
    }
    assert!(!scene.path("drafts/issues").exists());
}

#[test]
fn a_page_unlike_its_reference_is_a_signal_only_a_person_can_settle() {
    let scene = Scene::new();
    let corpus = load(&scene.path("corpus.json"));
    let folder = scene
        .path("references")
        .join(corpus["files"][3]["sha256"].as_str().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    image::RgbImage::from_fn(120, 60, |x, y| {
        image::Rgb(if (x / 6 + y / 6) % 2 == 0 {
            [0; 3]
        } else {
            [255; 3]
        })
    })
    .save(folder.join("page-1.png"))
    .unwrap();
    let references = scene.at("references");
    let record = scene.run(0, "record.json", &["--references", &references]);
    let signals = &of(&record["files"], "wordless")["signals"];
    assert_eq!(signals[1]["code"], "unlike_reference", "{record:#}");
    assert_eq!(signals[1]["pages"], json!([1]));
    let answer = scene.answer(
        "record.json",
        vec![text("other", "wordless.2", "svg", &svg(""), None)],
    );
    let report = scene.draft(1, &answer, "drafts");
    assert_eq!(report["drafts"][0]["status"], "cannot_tell");
}

/// A docsvg that panics is a finding, not the end of the run.
#[cfg(unix)]
#[test]
fn a_crash_is_a_signal_and_the_next_file_is_tried() {
    use document_svg::scout::{Exploration, Limits, explore, parse_corpus};
    use std::os::unix::fs::PermissionsExt;
    let scene = Scene::new();
    let program = scene.path("panics.sh");
    std::fs::write(
        &program,
        "#!/bin/sh\necho \"thread 'main' panicked at /build/one/src/ooxml/xlsx.rs:12:5:\" >&2\nexit 101\n",
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bytes = std::fs::read(scene.path("corpus.json")).unwrap();
    let corpus = parse_corpus(&bytes).unwrap();
    let record = explore(&Exploration {
        corpus: &corpus,
        corpus_sha256: &hash(&bytes),
        cache: &scene.path("cache"),
        references: None,
        program: &program,
        limits: &Limits::default(),
        resume: None,
        next: &[],
        tokens: 0,
    })
    .unwrap();
    assert_eq!(record.files.len(), 5);
    for file in &record.files {
        assert_eq!(file.signals[0].code.name(), "crashed");
        assert_eq!(
            file.signals[0].kind.as_deref(),
            Some("panic in ooxml/xlsx.rs")
        );
    }
}

#[test]
fn what_is_not_usable_is_refused() {
    let scene = Scene::new();
    let refused = |arguments: &[&str]| -> Vec<String> {
        let out: Value = serde_json::from_str(&ends(3, arguments)).unwrap();
        out["refusals"]
            .as_array()
            .unwrap()
            .iter()
            .map(|one| one["code"].as_str().unwrap().to_owned())
            .collect()
    };
    let good = load(&scene.path("corpus.json"));
    for (field, value, code) in [
        ("license", json!("unknown"), "unknown_license"),
        ("license", json!(""), "unknown_license"),
        ("url", json!("http://example.org/a"), "invalid_url"),
        (
            "url",
            json!("https://user:pass@example.org/a"),
            "invalid_url",
        ),
        ("url", json!("https://example.org/a>b"), "invalid_url"),
        ("sha256", json!("abc"), "invalid_corpus"),
        ("format", json!("../x"), "invalid_corpus"),
        ("id", json!("a/b"), "invalid_corpus"),
        ("id", json!("BROKEN"), "invalid_corpus"),
    ] {
        let mut corpus = good.clone();
        corpus["files"][0][field] = value;
        save(&scene.path("bad.json"), &corpus);
        assert_eq!(
            refused(&[
                "scout",
                "list",
                &scene.at("bad.json"),
                "--cache",
                &scene.at("cache")
            ]),
            [code],
            "{field}"
        );
    }
    scene.run(0, "record.json", &[]);
    let run = |more: &[&str]| {
        let (corpus, cache, out) = (
            scene.at("corpus.json"),
            scene.at("cache"),
            scene.at("no.json"),
        );
        let mut arguments = vec!["scout", "run", &corpus, "--cache", &cache, "--output", &out];
        arguments.extend(more);
        refused(&arguments)
    };
    assert_eq!(run(&["--next", "nobody"]), ["unknown_file"]);
    assert_eq!(run(&["--max-seconds", "0"]), ["invalid_limit"]);
    let mut record = load(&scene.path("record.json"));
    record["converter"] = json!("docsvg 0.0.1");
    save(&scene.path("old.json"), &record);
    assert_eq!(run(&["--resume", &scene.at("old.json")]), ["stale_record"]);

    let answer = scene.answer(
        "record.json",
        vec![text("a", "shapes.1", "drawio", "x", None)],
    );
    for (change, code) in [
        (json!({"record_sha256": "0"}), "stale_answer"),
        (json!({"next": ["fine"]}), "invalid_answer"),
        (
            json!({"judgements": [{"signal": "no.1", "verdict": "defect", "why": "x"}]}),
            "invalid_answer",
        ),
        (
            json!({"drafts": [text("../a", "shapes.1", "drawio", "x", None)]}),
            "invalid_answer",
        ),
    ] {
        let mut bad = answer.clone();
        for (key, value) in change.as_object().unwrap() {
            bad[key] = value.clone();
        }
        let out = scene.draft(3, &bad, "drafts");
        assert_eq!(out["refusals"][0]["code"], code);
        assert!(!scene.path("drafts").exists());
    }
}
