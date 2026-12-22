//! The plugin's `/deck`, `/remarks`, `/revise`, `/verify-answer` and `/goal`
//! commands: every command line they give an agent is run as written,
//! through the plugin's own script, with fake answers and no key.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use document_svg::sdk::manifest::sha256_hex;
use serde_json::{Value, json};

fn repository() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn plugin() -> PathBuf {
    repository().join("plugins/document-svg")
}

fn read_json(path: &Path) -> Value {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|problem| panic!("{}: {problem}", path.display()));
    serde_json::from_str(&text).unwrap()
}

/// The command lines of `commands/NAME.md`, in order.
fn lines(name: &str) -> Vec<String> {
    let text =
        std::fs::read_to_string(plugin().join("commands").join(format!("{name}.md"))).unwrap();
    let mut inside = false;
    text.lines()
        .map(str::trim)
        .filter(|line| {
            if line.starts_with("```") {
                inside = *line == "```bash";
                return false;
            }
            inside
        })
        .map(str::to_owned)
        .collect()
}

struct Folder(tempfile::TempDir);

impl Folder {
    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn write(&self, name: &str, value: &Value) {
        std::fs::write(self.path(name), value.to_string()).unwrap();
    }

    /// Runs one line as an agent would, with its `<placeholders>` filled in.
    fn run(&self, line: &str, values: &[(&str, &str)]) -> Output {
        // Quoted, as an agent does when the plugin's path holds a space.
        let script = "${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh";
        let mut filled = line.replacen(script, &format!("\"{script}\""), 1);
        for (name, value) in values {
            filled = filled.replace(&format!("<{name}>"), value);
        }
        assert!(!filled.contains('<'), "nothing given for {filled}");
        Command::new("/bin/sh")
            .args(["-c", &filled])
            .current_dir(self.0.path())
            .env("CLAUDE_PLUGIN_ROOT", plugin())
            .env("DOCSVG_BIN", env!("CARGO_BIN_EXE_docsvg"))
            .output()
            .unwrap()
    }

    fn ok(&self, line: &str, values: &[(&str, &str)]) -> String {
        let output = self.run(line, values);
        assert!(
            output.status.success(),
            "{line}\n{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
}

#[test]
fn a_deck_is_written_remarked_on_and_revised_with_the_commands() {
    let folder = Folder(tempfile::tempdir().unwrap());
    let fixtures = repository().join("tests/fixtures/deck");
    for name in ["deck", "data", "answers", "changes"] {
        std::fs::copy(
            fixtures.join(format!("press-line-renewal.{name}.json")),
            folder.path(&format!("{name}.json")),
        )
        .unwrap();
    }

    // /deck
    let answers = read_json(&folder.path("answers.json"));
    folder.write(
        "answer.json",
        answers["pages"]["cost"].as_array().unwrap().last().unwrap(),
    );
    let values = [
        ("deck.json", "deck.json"),
        ("data.json", "data.json"),
        ("page-id", "cost"),
        ("answer.json", "answer.json"),
        ("page.png", "page.png"),
        ("answers.json", "answers.json"),
        ("output-directory", "out"),
    ];
    let [request, check, write] = &lines("deck")[..] else {
        panic!("the lines of deck.md changed");
    };
    let request: Value = serde_json::from_str(&folder.ok(request, &values)).unwrap();
    assert_eq!(request["context"]["page"]["id"], "cost");
    folder.ok(check, &values);
    assert!(folder.path("page.png").is_file());
    folder.ok(write, &values);

    // /remarks: the frame is the page as it was shown.
    let revision = sha256_hex(&std::fs::read(folder.path("out/deck.pptx")).unwrap());
    let recording = "0f".repeat(32);
    folder.write("frames.json", &json!({
        "schema": "document-svg/recording-frames", "schemaVersion": "1.0",
        "recordingSha256": recording,
        "frames": [{"seconds": 64, "path": "out/pages/03-cost.png"}, {"seconds": 90, "path": "out/pages/04-effect.png"}]
    }));
    let remark = |id: &str, start: u32, summary: &str, quote: &str| {
        json!({"id": id, "startSeconds": start, "endSeconds": start + 6, "summary": summary,
            "quote": quote, "pages": [], "observation": "observed", "revision": null, "confidence": null})
    };
    folder.write("remarks.json", &json!({
        "schema": "document-svg/meeting-remarks", "schemaVersion": "1.0",
        "document": {"documentId": null, "revision": revision},
        "recording": {"sha256": recording, "durationSeconds": 120},
        "origin": {"provider": "fake", "model": "fake", "runId": "run-1", "promptVersion": null},
        "remarks": [
            remark("r-note", 61, "Say what the comparison means first.", "Replace costs the least over 5 years"),
            remark("r-now", 88, "Is this figure for the whole site?", "Downtime 310 h a year"),
        ]
    }));
    let values = [
        ("deck-file", "out/deck.pptx"),
        ("manifest-directory", "v1"),
        ("remarks.json", "remarks.json"),
        ("frames.json", "frames.json"),
        ("annotations.json", "notes.json"),
        ("report.json", "report.json"),
    ];
    for line in lines("remarks") {
        folder.ok(&line, &values);
    }
    let mut notes = read_json(&folder.path("notes.json"));
    assert_eq!(notes["annotations"].as_array().unwrap().len(), 2);

    // /revise. Nothing is a request before a person decides.
    let revise = lines("revise");
    let values = [
        ("annotations.json", "notes.json"),
        ("manifest-directory", "v1"),
        ("finished-deck-directory", "out"),
        ("requests.json", "requests.json"),
        ("deck.json", "deck.json"),
        ("data.json", "data.json"),
        ("page-id", "cost"),
        ("changes-of-page.json", "changes-of-page.json"),
        ("page.png", "revised.png"),
        ("changes.json", "changes.json"),
        ("new-directory", "out-2"),
        ("new-manifest-directory", "v2"),
        ("new-annotations.json", "notes-2.json"),
    ];
    assert_eq!(folder.run(&revise[0], &values).status.code(), Some(1));
    assert!(!folder.path("requests.json").exists());
    let accepted = notes["annotations"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|note| note["target"]["pageId"] == "page-0003")
        .unwrap();
    accepted["review"]["status"] = json!("accepted");
    accepted["review"]["history"] = json!([{"status": "accepted", "by": "Finance lead"}]);
    folder.write("notes.json", &notes);

    let changes = read_json(&folder.path("changes.json"));
    folder.write("changes-of-page.json", &changes["pages"]["cost"][1]);
    for line in &revise {
        folder.ok(line, &values);
    }
    let record = read_json(&folder.path("out-2/deck.revision.json"));
    assert_eq!(record["requests"][0]["status"], "applied");
    assert_eq!(record["requests"][0]["accepted_by"], "Finance lead");
    assert_eq!(record["requests"][0]["elements"], json!(["note"]));
    assert_eq!(
        record["requests"][0]["source"]["evidence"][0]["mediaSha256"],
        recording.as_str()
    );
    let left = read_json(&folder.path("notes-2.json"));
    assert_eq!(left["annotations"].as_array().unwrap().len(), 1);
    assert_eq!(left["annotations"][0]["review"]["status"], "needs_review");
}

#[test]
fn an_answer_is_checked_with_the_command() {
    let folder = Folder(tempfile::tempdir().unwrap());
    std::fs::write(folder.path("quote.md"), "# Quotation\n\nTotal 1,200 yen\n").unwrap();
    let values = [
        ("document", "quote.md"),
        ("manifest-directory", "anchors"),
        ("answer.json", "answer.json"),
    ];
    let [manifest, verify] = &lines("verify-answer")[..] else {
        panic!("the lines of verify-answer.md changed");
    };
    folder.ok(manifest, &values);
    let described = read_json(&folder.path("anchors/manifest.json"));
    let answer = |amount: &str| {
        json!({
            "schemaVersion": "1.0",
            "document": {"documentId": described["documentId"], "revision": described["sourceSha256"]},
            "answerStatus": "answered",
            "claims": [{"id": "total", "text": format!("The total is {amount} yen"), "kind": "quoted",
                "citations": [{"page": 1, "quote": {"exact": "Total 1,200 yen"}}]}]
        })
    };
    folder.write("answer.json", &answer("1,200"));
    let report: Value = serde_json::from_str(&folder.ok(verify, &values)).unwrap();
    assert_eq!(report["claims"][0]["status"], "supported");
    folder.write("answer.json", &answer("1,300"));
    assert_eq!(folder.run(verify, &values).status.code(), Some(1));
}

#[test]
fn a_goal_is_scored_with_the_command() {
    let folder = Folder(tempfile::tempdir().unwrap());
    let goal = format!(
        "'{}'",
        repository().join("tests/fixtures/goal/goal.json").display()
    );
    let values = [
        ("goal.json", goal.as_str()),
        ("baseline.json", "0000.json"),
        ("scorecard.json", "0001.json"),
        ("step", "step-1"),
        ("check-id", "unit-tests"),
    ];
    let outputs: Vec<String> = lines("goal")
        .iter()
        .map(|line| folder.ok(line, &values))
        .collect();
    assert_eq!(read_json(&folder.path("0000.json"))["status"], "baseline");
    assert_eq!(read_json(&folder.path("0001.json"))["status"], "no_change");
    assert!(outputs.last().unwrap().contains("**no_change**"));
}

#[test]
fn every_command_names_itself_and_only_the_plugins_scripts() {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(plugin().join("commands")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let text = std::fs::read_to_string(&path).unwrap();
        for key in ["\ndescription: ", "\nargument-hint: ", "\nallowed-tools: "] {
            let head = text.split("\n---\n").next().unwrap();
            assert!(head.contains(key) || name == "setup", "{name}: {key:?}");
        }
        for line in lines(&name) {
            assert!(
                line.starts_with("${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/"),
                "{name}: {line}"
            );
        }
        // Both places that list the commands know it.
        for guide in ["PLUGIN_INSTALLATION.md", "GITHUB_INTEGRATION.md"] {
            let guide = std::fs::read_to_string(repository().join("docs").join(guide)).unwrap();
            assert!(guide.contains(&format!("`/document-svg:{name}")), "{name}");
        }
        names.push(name);
    }
    for expected in ["deck", "remarks", "revise", "verify-answer", "goal"] {
        assert!(names.iter().any(|name| name == expected), "{expected}");
    }
}
