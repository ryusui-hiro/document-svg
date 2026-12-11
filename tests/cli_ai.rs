//! `docsvg prompt`, `docsvg check` and `docsvg mcp`: the commands for AI agents.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

fn docsvg(arguments: &[&str], directory: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(arguments)
        .current_dir(directory)
        .output()
        .unwrap()
}

fn repository() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn prompt_text_mode_is_compact_and_ordered() {
    let output = docsvg(
        &["prompt", "samples/source/sample.pdf", "--mode", "text"],
        repository(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.starts_with("<document source=\"sample.pdf\" format=\"pdf\" pages=\"2\">"));
    assert!(text.contains("(48, 34) document-svg sample"));
    assert!(!text.contains("<svg"));
    let first = text.find("Format").unwrap();
    assert!(
        first < text.find("Input").unwrap(),
        "a table row reads left to right"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("2 of 2 page(s), about"));
}

#[test]
fn prompt_budget_and_pages() {
    let output = docsvg(
        &[
            "prompt",
            "samples/source/sample.pdf",
            "--pages",
            "2,1",
            "--mode",
            "both",
            "--max-tokens",
            "2000",
            "--format",
            "json",
        ],
        repository(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["pages"].as_array().unwrap().len(), 1);
    assert_eq!(bundle["pages"][0]["number"], 2);
    assert_eq!(bundle["omitted"], json!([1]));
    assert!(
        bundle["pages"][0]["svg"]
            .as_str()
            .unwrap()
            .starts_with("<svg")
    );
    assert!(bundle["approx_tokens"].as_u64().unwrap() <= 2000);

    let missing = docsvg(
        &["prompt", "samples/source/sample.pdf", "--pages", "9"],
        repository(),
    );
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("there is no page 9"));
}

#[test]
fn check_reports_and_exits_by_result() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(
        folder.path().join("good.svg"),
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 60"><rect x="5" y="5" width="150" height="30" fill="#eee"/><text x="10" y="25" font-size="12">Approve</text></svg>"##,
    )
    .unwrap();
    std::fs::write(
        folder.path().join("bad.svg"),
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 60"><rect x="5" y="5" width="40" height="30" fill="#eee"/><text x="10" y="25" font-size="12">Approve the request</text><script>alert(1)</script></svg>"##,
    )
    .unwrap();
    let good = docsvg(&["check", "good.svg", "--png", "good.png"], folder.path());
    assert!(
        good.status.success(),
        "{}",
        String::from_utf8_lossy(&good.stdout)
    );
    assert!(String::from_utf8_lossy(&good.stdout).contains("good.svg: ok"));
    assert!(
        std::fs::read(folder.path().join("good.png"))
            .unwrap()
            .starts_with(b"\x89PNG")
    );

    let bad = docsvg(&["check", "bad.svg", "--json"], folder.path());
    assert_eq!(bad.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&bad.stdout).unwrap();
    let kinds: Vec<_> = report[0]["report"]["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| issue["kind"].as_str().unwrap().to_string())
        .collect();
    assert!(kinds.contains(&"text-overflow".to_string()), "{kinds:?}");
    assert!(kinds.contains(&"active-content".to_string()), "{kinds:?}");

    let missing = docsvg(&["check", "nope.svg"], folder.path());
    assert_eq!(missing.status.code(), Some(2));
}

#[test]
fn mcp_session_converts_reads_and_stays_in_its_folder() {
    let folder = tempfile::tempdir().unwrap();
    let work = folder.path().join("work");
    std::fs::create_dir(&work).unwrap();
    std::fs::copy(
        repository().join("samples/source/sample.pptx"),
        work.join("deck.pptx"),
    )
    .unwrap();
    std::fs::write(folder.path().join("outside.svg"), "<svg/>").unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["mcp", "--library"])
        .arg(folder.path().join("library"))
        .current_dir(&work)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let requests = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
               "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                          "clientInfo": {"name": "test", "version": "1"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
               "params": {"name": "convert_document", "arguments": {"input": "deck.pptx", "tags": ["q3"]}}}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
               "params": {"name": "library_search", "arguments": {"query": "q3"}}}),
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call",
               "params": {"name": "check_svg", "arguments": {"path": "../outside.svg"}}}),
    ];
    {
        let mut stdin = child.stdin.take().unwrap();
        for request in &requests {
            writeln!(stdin, "{request}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 4, "the notification gets no reply");
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "docsvg");

    let converted = replies[1]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        converted.starts_with("Converted into entry "),
        "{converted}"
    );
    let id = converted
        .trim_start_matches("Converted into entry ")
        .split_whitespace()
        .next()
        .unwrap()
        .to_string();
    assert!(
        replies[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(&id)
    );
    assert_eq!(replies[3]["result"]["isError"], true);

    // The same entry, read in a second session by its id.
    let mut child = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["mcp", "--library"])
        .arg(folder.path().join("library"))
        .current_dir(&work)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                   "params": {"name": "read_pages", "arguments": {"input": &id[..8], "pages": "2"}}})
        )
        .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("<document source=\"deck.pptx\""), "{text}");
    assert!(text.contains("<page number=\"2\""));
}

/// An SVG that moves and plays sound as code, in the layout Qwen-SVG
/// publishes: SMIL and @keyframes motion, captions that take turns at one
/// spot, `<cosine>`/`<band>` audio windows and the script that would play them.
const CODE_MEDIA: &str = "tests/fixtures/code-media-kite.svg";

#[test]
fn check_sums_up_motion_and_audio_written_as_code() {
    let output = docsvg(&["check", CODE_MEDIA, "--json"], repository());
    assert_eq!(output.status.code(), Some(1), "the script is reported");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let report = &report[0]["report"];
    let layers = &report["layers"];
    assert_eq!(layers["animations"], 2);
    assert_eq!(layers["keyframes"], 1);
    assert_eq!(layers["motion_seconds"], 6.0);
    assert_eq!(layers["audio_windows"], 3);
    assert_eq!(layers["noise_bands"], 1);
    assert_eq!(layers["text_elements"], 2);
    let kinds: Vec<&str> = report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| issue["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        ["active-content", "caption-audio"],
        "captions taking turns do not overlap; the second has no sound"
    );
    assert_eq!(report["issues"][1]["subject"], "Hold the string tight!");
    assert_eq!(layers["audio_format"]["hop"], 512);
    assert_eq!(layers["captions"][0]["end"], 2.5);
    assert!(
        report["issues"][0]["message"]
            .as_str()
            .unwrap()
            .contains("decoder that plays the audio")
    );

    let folder = tempfile::tempdir().unwrap();
    let png = folder.path().join("still.png");
    let output = docsvg(
        &["check", CODE_MEDIA, "--png", png.to_str().unwrap()],
        repository(),
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("media: moves for 6.0 s"), "{text}");
    assert!(text.contains("one still frame with no sound"), "{text}");
    assert!(text.contains("as a still frame"), "{text}");
    assert!(std::fs::read(&png).unwrap().starts_with(b"\x89PNG"));
}

#[test]
fn check_names_malformed_audio_windows() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(
        folder.path().join("bad.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><cosine at="0.5s" bins="7"/></svg>"#,
    )
    .unwrap();
    let output = docsvg(&["check", "bad.svg"], folder.path());
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("audio-code: <cosine> bins are runs of a starting bin"),
        "{text}"
    );
}

#[test]
fn prompt_leaves_audio_coefficients_out_unless_asked() {
    let output = docsvg(&["prompt", CODE_MEDIA, "--mode", "both"], repository());
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("<media>moves for 6.0 s"), "{text}");
    assert!(text.contains("its 4 audio element(s) are left out"));
    assert!(
        text.contains(
            "<timeline>\n[0-2.5 s] The wind picks up.\n[2.5-6 s] Hold the string tight!\n</timeline>"
        ),
        "{text}"
    );
    assert!(!text.contains("<cosine"));
    assert!(text.contains("Hold the string tight!"));

    let kept = docsvg(
        &["prompt", CODE_MEDIA, "--mode", "svg", "--keep-audio"],
        repository(),
    );
    let kept = String::from_utf8(kept.stdout).unwrap();
    assert!(kept.contains("<cosine at=\"0.032s\""));
    assert!(!kept.contains("left out"));
}

#[test]
fn check_compares_a_drawing_with_its_reference() {
    let folder = tempfile::tempdir().unwrap();
    let reference = folder.path().join("reference.png");
    let output = docsvg(
        &["check", CODE_MEDIA, "--png", reference.to_str().unwrap()],
        repository(),
    );
    assert_eq!(output.status.code(), Some(1));
    let moved = std::fs::read_to_string(repository().join(CODE_MEDIA))
        .unwrap()
        .replace(
            "M160 30 L185 60 L160 100 L135 60 Z",
            "M200 30 L225 60 L200 100 L175 60 Z",
        );
    std::fs::write(folder.path().join("moved.svg"), moved).unwrap();

    let same = docsvg(
        &[
            "check",
            CODE_MEDIA,
            "--reference",
            reference.to_str().unwrap(),
            "--json",
        ],
        repository(),
    );
    let same: Value = serde_json::from_slice(&same.stdout).unwrap();
    assert!(same[0]["similarity"]["pixels"].as_f64().unwrap() > 0.999);
    assert!(same[0]["similarity"]["edges"].as_f64().unwrap() > 0.999);

    let output = docsvg(
        &[
            "check",
            "moved.svg",
            "--reference",
            "reference.png",
            "--diff",
            "diff.png",
            "--json",
        ],
        folder.path(),
    );
    let moved: Value = serde_json::from_slice(&output.stdout).unwrap();
    let similarity = &moved[0]["similarity"];
    assert!(similarity["edges"].as_f64().unwrap() < 0.9, "{similarity}");
    assert!(
        similarity["structure"].as_f64().unwrap() < 0.99,
        "{similarity}"
    );
    assert_eq!(similarity["width"], 320);
    assert!(similarity["svg_tokens"].as_u64().unwrap() > 100);
    assert!(
        std::fs::read(folder.path().join("diff.png"))
            .unwrap()
            .starts_with(b"\x89PNG")
    );
}

#[test]
fn check_holds_an_edit_to_the_ids_it_was_meant_to_change() {
    let folder = tempfile::tempdir().unwrap();
    let edited = std::fs::read_to_string(repository().join(CODE_MEDIA))
        .unwrap()
        .replace("fill=\"#f2643a\"", "fill=\"#2a9d8f\"")
        .replace("stroke=\"#7a3cff\"", "stroke=\"#111111\"");
    std::fs::write(folder.path().join("edited.svg"), edited).unwrap();
    let before = repository().join(CODE_MEDIA);
    let output = docsvg(
        &[
            "check",
            "edited.svg",
            "--before",
            before.to_str().unwrap(),
            "--allow",
            "kite-sail",
            "--json",
        ],
        folder.path(),
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report[0]["edits"]["changed"],
        json!([["kite-sail", ["fill"]], ["kite-tail", ["stroke"]]])
    );
    let unexpected: Vec<&Value> = report[0]["report"]["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|issue| issue["kind"] == "unexpected-edit")
        .collect();
    assert_eq!(unexpected.len(), 1);
    assert_eq!(unexpected[0]["subject"], "kite-tail");
}

#[test]
fn check_protects_unnamed_art_owned_by_a_named_group() {
    let folder = tempfile::tempdir().unwrap();
    let before = r#"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512"><g id="art"><g><rect x="20" y="80" width="8" height="8"/></g></g><g id="balloon"><rect x="200" y="200" width="80" height="35"/></g></svg>"#;
    let allowed = before.replace("width=\"80\"", "width=\"84\"");
    let spill = allowed.replace("x=\"20\" y=", "x=\"52\" y=");
    std::fs::write(folder.path().join("before.svg"), before).unwrap();
    for (candidate, expected) in [(&allowed, None), (&spill, Some("art"))] {
        std::fs::write(folder.path().join("after.svg"), candidate).unwrap();
        let output = docsvg(
            &[
                "check",
                "after.svg",
                "--before",
                "before.svg",
                "--allow",
                "balloon",
                "--json",
            ],
            folder.path(),
        );
        assert_eq!(
            output.status.code(),
            Some(if expected.is_none() { 0 } else { 1 })
        );
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let issues = report[0]["report"]["issues"].as_array().unwrap();
        let subjects: Vec<_> = issues
            .iter()
            .filter(|issue| issue["kind"] == "unexpected-edit")
            .map(|issue| issue["subject"].as_str().unwrap())
            .collect();
        assert_eq!(subjects, expected.into_iter().collect::<Vec<_>>());
        let edits = &report[0]["edits"]["changed"];
        if expected.is_some() {
            assert_eq!(
                edits,
                &json!([
                    ["art", ["unnamed-descendants"]],
                    ["balloon", ["unnamed-descendants"]]
                ])
            );
        } else {
            assert_eq!(edits, &json!([["balloon", ["unnamed-descendants"]]]));
        }
    }
}

#[test]
fn check_never_approves_an_ambiguous_edit_comparison() {
    let folder = tempfile::tempdir().unwrap();
    let valid = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><rect id="art" x="5" y="5" width="8" height="8"/></svg>"#;
    let duplicate = valid.replace(
        "</svg>",
        r#"<rect id="&#97;rt" x="20" y="5" width="8" height="8"/></svg>"#,
    );
    let truncated = valid.replace("</svg>", "");
    for (before, after, reason) in [
        (duplicate.as_str(), valid, "Before SVG: duplicate ID"),
        (valid, duplicate.as_str(), "After SVG: duplicate ID"),
        (
            truncated.as_str(),
            valid,
            "Before SVG: missing or unclosed SVG root",
        ),
    ] {
        std::fs::write(folder.path().join("before.svg"), before).unwrap();
        std::fs::write(folder.path().join("after.svg"), after).unwrap();
        let output = docsvg(
            &[
                "check",
                "after.svg",
                "--before",
                "before.svg",
                "--allow",
                "balloon",
                "--json",
            ],
            folder.path(),
        );
        assert_eq!(output.status.code(), Some(1));
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let issue = report[0]["edits"]["comparison_issue"].as_str().unwrap();
        assert!(issue.starts_with(reason), "{issue}");
        assert!(
            report[0]["report"]["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|issue| issue["kind"] == "edit-unverified")
        );
    }
}

#[test]
fn prompt_outline_names_the_parts() {
    let output = docsvg(&["prompt", CODE_MEDIA, "--mode", "outline"], repository());
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.contains("<outline>\nrect#background [0, 0, 320, 180]\ng#kite [135, 30, 185, 165] 2 shape(s)\n  path#kite-sail [135, 30, 185, 100]\n"),
        "{text}"
    );
    assert!(text.contains("g#captions [160, 170, 160, 170] 2 text(s)"));
    assert!(!text.contains("<svg"));
}

#[test]
fn mcp_compares_with_a_reference_and_checks_edits() {
    let folder = tempfile::tempdir().unwrap();
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40"><rect id="box" x="5" y="5" width="20" height="20" fill="#2a6"/><g id="dot"><circle cx="30" cy="30" r="4"/></g></svg>"##;
    std::fs::write(folder.path().join("a.svg"), svg).unwrap();
    let drawn = docsvg(&["check", "a.svg", "--png", "a.png"], folder.path());
    assert!(drawn.status.success());
    let mut child = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["mcp", "--library"])
        .arg(folder.path().join("library"))
        .current_dir(folder.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let moved = svg.replace("x=\"5\"", "x=\"12\"");
    let spill = moved.replace("cx=\"30\"", "cx=\"33\"");
    let requests = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
               "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                          "clientInfo": {"name": "test", "version": "1"}}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
               "params": {"name": "render_svg", "arguments": {"svg": moved, "reference": "a.png"}}}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
               "params": {"name": "check_svg", "arguments": {"svg": moved, "before_path": "a.svg", "allow": ["dot"]}}}),
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call",
               "params": {"name": "check_svg", "arguments": {"svg": spill, "before_path": "a.svg", "allow": ["box"]}}}),
        json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call",
               "params": {"name": "check_svg", "arguments": {"svg": svg, "before_svg": "<svg><g id=\"a\"/>", "allow": ["box"]}}}),
    ];
    {
        let mut stdin = child.stdin.take().unwrap();
        for request in &requests {
            writeln!(stdin, "{request}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let render = &replies[1]["result"]["content"];
    assert_eq!(render[0]["type"], "image");
    assert_eq!(render[1]["type"], "image", "the differences");
    let text = render[2]["text"].as_str().unwrap();
    assert!(
        text.contains("Similarity to the reference at 40 × 40"),
        "{text}"
    );
    let check = replies[2]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(check.contains("- changed box: x"), "{check}");
    assert!(
        check.contains("Unexpected edits, not in allow: box"),
        "{check}"
    );
    let structured: Value =
        serde_json::from_str(replies[3]["result"]["content"][1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(structured["unexpected_edits"], json!(["dot"]));
    assert_eq!(
        structured["edits"]["changed"][1],
        json!(["dot", ["unnamed-descendants"]])
    );
    let unverified: Value =
        serde_json::from_str(replies[4]["result"]["content"][1]["text"].as_str().unwrap()).unwrap();
    assert!(unverified["unexpected_edits"].is_null());
    assert!(unverified["edits"]["comparison_issue"].is_string());
}
