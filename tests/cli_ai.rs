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
        ["active-content"],
        "captions taking turns do not overlap"
    );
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
        text.contains("audio-code: <cosine> bins should be bin:coefficient pairs"),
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
