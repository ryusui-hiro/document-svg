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
fn prompt_keeps_embedded_font_outline_labels_but_not_diagram_labels() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("inspection.svg");
    std::fs::write(&input, r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 140 80">
      <text x="5" y="15">Inspection</text>
      <g transform="translate(20 30)">
        <path d="M0 0L1 1" transform="matrix(10 0 0 -10 13 0)" data-content-kind="text-outline" data-semantic-role="text" aria-label="±"/>
        <path d="M0 0L1 1" transform="matrix(10 0 0 -10 0 0)" data-content-kind="text-outline" data-semantic-role="text" aria-label="公差 &amp; 検査"></path>
        <path d="M0 0L1 1" aria-label="Decorative diagram label"/>
      </g>
      <defs><path d="M0 0L1 1" data-content-kind="text-outline" data-semantic-role="text" aria-label="Definition only"/></defs>
    </svg>"#).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("prompt")
        .arg(&input)
        .args(["--mode", "text", "--format", "json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let text = json["pages"][0]["text"].as_array().unwrap();
    assert_eq!(text.len(), 3, "{text:?}");
    assert_eq!(text[0]["text"], "Inspection");
    assert_eq!(text[1]["text"], "公差 & 検査");
    assert_eq!(text[1]["x"], 20.0);
    assert_eq!(text[1]["y"], 30.0);
    assert_eq!(text[1]["size"], 10.0);
    assert_eq!(text[2]["text"], "±");
    assert_eq!(text[2]["x"], 33.0);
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
    assert!(bundle["pages"][0].get("page_label").is_none());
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
fn prompt_directory_rejects_missing_manifest_page_instead_of_relabeling() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path();
    for (name, text) in [
        ("cover.svg", "Cover"),
        ("maintenance.svg", "Maintenance checklist"),
        ("inspection.svg", "Inspection log"),
    ] {
        std::fs::write(
            path.join(name),
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"><text x="10" y="20">{text}</text></svg>"#
            ),
        )
        .unwrap();
    }
    let report = path.join("conversion.json");
    std::fs::write(
        &report,
        r#"{"page_count":3,"pages":[{"number":1,"svg":"cover.svg"},{"number":2,"svg":"maintenance.svg"},{"number":3,"svg":"inspection.svg"}]}"#,
    )
    .unwrap();
    let args = [
        "prompt", ".", "--pages", "2", "--mode", "text", "--format", "json",
    ];
    let complete = docsvg(&args, path);
    assert!(complete.status.success(), "{:?}", complete.stderr);
    let bundle: Value = serde_json::from_slice(&complete.stdout).unwrap();
    assert_eq!(bundle["page_count"], 3);
    assert_eq!(bundle["pages"][0]["number"], 2);
    assert_eq!(
        bundle["pages"][0]["text"][0]["text"],
        "Maintenance checklist"
    );

    std::fs::remove_file(path.join("maintenance.svg")).unwrap();
    let missing = docsvg(&args, path);
    assert!(!missing.status.success());
    assert!(missing.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("page 2 SVG file \"maintenance.svg\"")
    );

    std::fs::write(&report, "{").unwrap();
    let invalid = docsvg(&args, path);
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("conversion.json"));

    std::fs::remove_file(&report).unwrap();
    let plain = docsvg(&args, path);
    assert!(plain.status.success(), "{:?}", plain.stderr);
    let bundle: Value = serde_json::from_slice(&plain.stdout).unwrap();
    assert_eq!(bundle["page_count"], 2);
    assert_eq!(bundle["pages"][0]["text"][0]["text"], "Inspection log");
}

#[test]
fn prompt_selection_preserves_manifest_identity_for_cli_sdk_and_mcp() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("reports");
    std::fs::create_dir(&path).unwrap();
    let svg = |label: &str| {
        format!(r#"<svg width="180" height="60"><text x="3" y="20">{label}</text></svg>"#)
    };
    std::fs::write(path.join("z.svg"), svg("First")).unwrap();
    std::fs::write(path.join("b.svg"), svg("Skipped")).unwrap();
    std::fs::write(path.join("a.svg"), svg("Third")).unwrap();
    std::fs::write(path.join("entry.json"), r#"{"title":"Maintenance"}"#).unwrap();
    std::fs::write(path.join("conversion.json"), json!({
        "source_format":"pdf", "page_count":3, "warnings":["Approximate"],
        "pages":[{"number":1,"svg":"z.svg"},{"number":2,"svg":"b.svg"},{"number":3,"svg":"a.svg"}]
    }).to_string()).unwrap();
    let arguments = [
        "prompt", "reports", "--pages", "3,1,3", "--mode", "text", "--format", "json",
    ];
    let output = docsvg(&arguments, folder.path());
    assert!(output.status.success(), "{:?}", output.stderr);
    let bundle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(bundle["source"], "Maintenance");
    assert_eq!(bundle["source_format"], "pdf");
    assert_eq!(bundle["page_count"], 3);
    assert_eq!(bundle["warnings"], json!(["Approximate"]));
    assert_eq!(bundle["pages"].as_array().unwrap().len(), 2);
    for (i, number, label) in [(0, 3, "Third"), (1, 1, "First")] {
        assert_eq!(bundle["pages"][i]["number"], number);
        assert_eq!(bundle["pages"][i]["text"][0]["text"], label);
    }
    let sdk = document_svg::review::prompt(
        &path,
        &Default::default(),
        &document_svg::prompt::PromptOptions {
            mode: document_svg::prompt::PromptMode::Text,
            pages: Some(vec![3, 1]),
            ..Default::default()
        },
        Some(document_svg::prompt::PromptFormat::Xml),
    )
    .unwrap();
    assert_eq!(serde_json::to_value(sdk.bundle).unwrap(), bundle);
    let read = json!({"jsonrpc":"2.0", "id":1, "method":"tools/call",
        "params":{"name":"read_pages", "arguments":{"input":"reports","pages":"3,1,3"}}});
    let replies = mcp_replies(folder.path(), std::slice::from_ref(&read));
    assert_eq!(
        replies[0]["result"]["content"][0]["text"],
        sdk.text.unwrap()
    );

    // A missing unselected page still invalidates the entire manifest.
    std::fs::remove_file(path.join("b.svg")).unwrap();
    let error = docsvg(&arguments, folder.path());
    assert!(!error.status.success());
    assert!(error.stdout.is_empty());
    assert!(String::from_utf8_lossy(&error.stderr).contains("page 2 SVG file"));
    let replies = mcp_replies(folder.path(), &[read]);
    assert_eq!(replies[0]["result"]["isError"], true);
}

/// The `Page N: …` lines a prompt should carry for `numbers`, from the
/// per-page warnings of a conversion manifest.
fn page_warnings(manifest: &Value, numbers: &[usize]) -> Vec<String> {
    numbers
        .iter()
        .flat_map(|number| {
            manifest["pages"][number - 1]["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .map(move |warning| format!("Page {number}: {}", warning.as_str().unwrap()))
        })
        .collect()
}

fn prompt_formats(arguments: &[&str], directory: &Path) -> (Value, String, String) {
    let run = |format: &str| {
        let mut all = arguments.to_vec();
        all.extend(["--format", format]);
        let output = docsvg(&all, directory);
        assert!(
            output.status.success(),
            "{arguments:?} {format}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    (
        serde_json::from_str(&run("json")).unwrap(),
        run("xml"),
        run("markdown"),
    )
}

#[test]
fn prompt_keeps_the_page_warnings_of_a_partial_drawing_everywhere() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path();
    std::fs::copy(
        repository().join("tests/fixtures/sxf/partial.p21"),
        path.join("partial.p21"),
    )
    .unwrap();
    for (output, extra) in [("out", None), ("bare", Some("--no-metadata"))] {
        let mut arguments = vec!["partial.p21", "--output", output, "--json"];
        arguments.extend(extra);
        let converted = docsvg(&arguments, path);
        assert!(converted.status.success(), "{:?}", converted.stderr);
    }
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(path.join("out/conversion.json")).unwrap()).unwrap();
    assert_eq!(manifest["warnings"], json!([]));
    let expected = page_warnings(&manifest, &[1]);
    assert_eq!(expected.len(), 6, "{expected:?}");
    assert!(
        expected
            .iter()
            .any(|warning| warning.contains("ELLIPSE x1"))
    );
    assert!(expected.iter().any(|warning| warning.contains("#999")));
    let ellipse = expected
        .iter()
        .find(|warning| warning.contains("ELLIPSE x1"))
        .unwrap();
    let font = expected
        .iter()
        .find(|warning| warning.contains("external MS Gothic"))
        .unwrap();

    let cases: [(&str, &[&str]); 4] = [
        ("partial.p21", &[]),
        ("partial.p21", &["--no-metadata"]),
        ("out", &[]),
        ("bare", &[]),
    ];
    for (input, extra) in cases {
        let mut arguments = vec!["prompt", input, "--pages", "1", "--mode", "text"];
        arguments.extend(extra);
        let (json, xml, markdown) = prompt_formats(&arguments, path);
        assert_eq!(json["warnings"], json!(expected), "{input} {extra:?}");
        assert_eq!(json["pages"][0]["number"], 1);
        assert!(
            xml.contains(&format!(
                "<warnings>\n{}\n",
                expected
                    .iter()
                    .map(|warning| warning
                        .replace('&', "&amp;")
                        .replace('<', "&lt;")
                        .replace('>', "&gt;")
                        .replace('"', "&quot;"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )),
            "{input} {extra:?}:\n{xml}"
        );
        assert!(xml.contains("&quot;external MS Gothic&quot;"), "{xml}");
        assert!(
            !xml.contains(font.as_str()),
            "the quotes are escaped: {xml}"
        );
        assert!(
            markdown.contains(&format!("- {ellipse}\n")),
            "{input} {extra:?}:\n{markdown}"
        );

        let sdk = document_svg::review::prompt(
            &path.join(input),
            &document_svg::ConvertOptions {
                include_metadata: extra.is_empty(),
                ..Default::default()
            },
            &document_svg::prompt::PromptOptions {
                mode: document_svg::prompt::PromptMode::Text,
                pages: Some(vec![1]),
                ..Default::default()
            },
            Some(document_svg::prompt::PromptFormat::Xml),
        )
        .unwrap();
        assert_eq!(serde_json::to_value(&sdk.bundle).unwrap(), json, "{input}");
        assert_eq!(sdk.text.as_deref(), Some(xml.as_str()), "{input}");
        if extra.is_empty() {
            let read = json!({"jsonrpc":"2.0", "id":1, "method":"tools/call",
                "params":{"name":"read_pages",
                          "arguments":{"input":input, "mode":"text", "pages":"1"}}});
            let replies = mcp_replies(path, &[read]);
            let text = replies[0]["result"]["content"][0]["text"].as_str().unwrap();
            assert!(text.contains(&ellipse.replace('"', "&quot;")), "{text}");
            assert!(
                text.contains("Page 1: SXF sheet #150: 2 reference(s)"),
                "{text}"
            );
        }
    }
}

#[test]
fn prompt_page_warnings_follow_the_selection_and_the_budget() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("reports");
    std::fs::create_dir(&path).unwrap();
    let svg = |label: &str| {
        format!(r#"<svg width="180" height="60"><text x="3" y="20">{label}</text></svg>"#)
    };
    std::fs::write(path.join("z.svg"), svg("First")).unwrap();
    std::fs::write(path.join("b.svg"), svg("Skipped")).unwrap();
    std::fs::write(path.join("a.svg"), svg("Third")).unwrap();
    // A warning-heavy third page: its warnings cost far more than its text.
    let long = "partly drawn ".repeat(60);
    let manifest = json!({
        "source_format":"pdf", "page_count":3, "warnings":["Approximate"],
        "pages":[
            {"number":1,"svg":"z.svg","warnings":["First <odd> & \"quoted\""]},
            {"number":2,"svg":"b.svg","warnings":["Skipped secret"]},
            {"number":3,"svg":"a.svg","warnings":["Third A", "Third\nB", long.trim()]}
        ]
    });
    std::fs::write(path.join("conversion.json"), manifest.to_string()).unwrap();
    let third = [
        "Page 3: Third A".to_string(),
        "Page 3: Third B".to_string(),
        format!("Page 3: {}", long.trim()),
    ];
    let first = "Page 1: First <odd> & \"quoted\"".to_string();
    let all: Vec<String> = std::iter::once("Approximate".to_string())
        .chain(third.iter().cloned())
        .chain(std::iter::once(first.clone()))
        .collect();

    let base = ["prompt", "reports", "--pages", "3,1,3", "--mode", "text"];
    let (json, xml, markdown) = prompt_formats(&base, folder.path());
    assert_eq!(json["warnings"], json!(all));
    assert_eq!(json["omitted"], json!([]));
    let numbers: Vec<_> = json["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|page| page["number"].as_u64().unwrap())
        .collect();
    assert_eq!(numbers, [3, 1]);
    // The warnings are part of what the selected pages cost.
    let page_three = json["pages"][0]["approx_tokens"].as_u64().unwrap() as usize;
    assert!(page_three > long.len() / 3, "{page_three}");
    assert_eq!(
        json["approx_tokens"].as_u64().unwrap() as usize,
        page_three + json["pages"][1]["approx_tokens"].as_u64().unwrap() as usize
    );
    assert!(xml.contains("<warnings>\nApproximate\nPage 3: Third A\nPage 3: Third B\n"));
    assert!(xml.contains("Page 1: First &lt;odd&gt; &amp; &quot;quoted&quot;\n</warnings>"));
    assert!(markdown.contains("- Page 3: Third B\n"), "{markdown}");
    assert!(markdown.contains("- Page 1: First <odd> & \"quoted\"\n"));
    for text in [json.to_string(), xml.clone(), markdown.clone()] {
        assert!(!text.contains("Skipped"), "{text}");
        assert_eq!(text.matches("Third A").count(), 1, "{text}");
    }

    // A budget of exactly the third page keeps its warnings only.
    let budget = page_three.to_string();
    let mut arguments = base.to_vec();
    arguments.extend(["--max-tokens", &budget]);
    let (json, xml, markdown) = prompt_formats(&arguments, folder.path());
    let mut expected = vec!["Approximate".to_string()];
    expected.extend(third.iter().cloned());
    assert_eq!(json["warnings"], json!(expected));
    assert_eq!(json["omitted"], json!([1]));
    for text in [json.to_string(), xml.clone(), markdown.clone()] {
        assert!(!text.contains("First"), "{text}");
        assert!(!text.contains("Skipped"), "{text}");
    }
    let read = json!({"jsonrpc":"2.0", "id":1, "method":"tools/call",
        "params":{"name":"read_pages", "arguments":{
            "input":"reports", "mode":"text", "pages":"3,1,3", "max_tokens": page_three}}});
    let replies = mcp_replies(folder.path(), &[read]);
    assert_eq!(replies[0]["result"]["content"][0]["text"], xml);

    // One token less leaves out the third page and its warnings too.
    for budget in [page_three - 1, 0] {
        let budget = budget.to_string();
        let mut arguments = base.to_vec();
        arguments.extend(["--max-tokens", &budget]);
        let (json, xml, markdown) = prompt_formats(&arguments, folder.path());
        assert_eq!(json["warnings"], json!(["Approximate"]), "{budget}");
        assert_eq!(json["omitted"], json!([3, 1]));
        assert_eq!(json["pages"], json!([]));
        for text in [json.to_string(), xml, markdown] {
            assert!(
                !text.contains("Page 3:") && !text.contains("Page 1:"),
                "{text}"
            );
        }
    }

    // The Rust API keeps an explicit repeat, but not its warnings twice.
    let sdk = document_svg::review::prompt(
        &path,
        &Default::default(),
        &document_svg::prompt::PromptOptions {
            mode: document_svg::prompt::PromptMode::Text,
            pages: Some(vec![3, 1, 3]),
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(sdk.bundle.pages.len(), 3);
    assert_eq!(sdk.bundle.warnings, all);
    assert_eq!(sdk.bundle.pages[0].approx_tokens, page_three);
    assert!(sdk.bundle.pages[2].approx_tokens < page_three);

    // Compressed pages carry their warnings the same way.
    let compressed = document_svg::svgz::compress(svg("Third").as_bytes()).unwrap();
    std::fs::write(path.join("a.svgz"), compressed).unwrap();
    std::fs::remove_file(path.join("a.svg")).unwrap();
    let mut manifest = manifest;
    manifest["pages"][2]["svg"] = json!("a.svgz");
    std::fs::write(path.join("conversion.json"), manifest.to_string()).unwrap();
    let (json, _, _) = prompt_formats(&base, folder.path());
    assert_eq!(json["warnings"], json!(all));

    // A page folder without a manifest has no page warnings to give.
    std::fs::remove_file(path.join("conversion.json")).unwrap();
    let (json, _, _) = prompt_formats(&base, folder.path());
    assert_eq!(json["warnings"], json!([]));
}

#[test]
fn prompt_adds_no_page_warnings_for_a_clean_document() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path();
    let converted = docsvg(
        &[
            "samples/source/sample.pdf",
            "--output",
            path.join("out").to_str().unwrap(),
            "--json",
        ],
        repository(),
    );
    assert!(converted.status.success(), "{:?}", converted.stderr);
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(path.join("out/conversion.json")).unwrap()).unwrap();
    assert!(page_warnings(&manifest, &[1, 2]).is_empty());
    let (json, xml, _) = prompt_formats(
        &[
            "prompt",
            "samples/source/sample.pdf",
            "--pages",
            "2,1",
            "--mode",
            "text",
        ],
        repository(),
    );
    assert_eq!(json["warnings"], manifest["warnings"]);
    assert!(!xml.contains("Page 1:") && !xml.contains("Page 2:"));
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
    assert!(text.contains("as the frame at 0 s"), "{text}");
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
                &json!([["art", ["content"]], ["balloon", ["content"]]])
            );
        } else {
            assert_eq!(edits, &json!([["balloon", ["content"]]]));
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

/// A 512 × 512 page with an 8 × 8 prop and a balloon, as in issue #121.
const PROTECTED_SCENE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 512 512"><g id="art"><g><rect x="20" y="80" width="8" height="8"/></g></g><g id="balloon"><rect x="200" y="200" width="80" height="35" fill="#e63946"/></g></svg>"##;

#[test]
fn check_protect_reports_pixels_changed_outside_the_approved_region() {
    let folder = tempfile::tempdir().unwrap();
    let resized = PROTECTED_SCENE.replace("width=\"80\"", "width=\"84\"");
    let spill = resized.replace("x=\"20\" y=", "x=\"52\" y=");
    std::fs::write(folder.path().join("before.svg"), PROTECTED_SCENE).unwrap();
    let run = |after: &str, extra: &[&str]| {
        std::fs::write(folder.path().join("after.svg"), after).unwrap();
        let mut arguments = vec![
            "check",
            "after.svg",
            "--before",
            "before.svg",
            "--protect",
            "--approve",
            "190,190,110,60",
        ];
        arguments.extend_from_slice(extra);
        docsvg(&arguments, folder.path())
    };

    let output = run(&resized, &["--json"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let protected = &report[0]["protected"];
    assert_eq!(protected["status"], "preserved");
    assert_eq!(protected["preservation"]["changed_pixels"], 0);
    assert_eq!(protected["requested_change"]["changed_pixels"], 4 * 35);
    assert_eq!(
        protected["requested_change"]["damage"],
        json!({"x": 280.0, "y": 200.0, "width": 4.0, "height": 35.0})
    );
    assert_eq!(
        protected["approved"],
        json!([{"x": 190.0, "y": 190.0, "width": 110.0, "height": 60.0}])
    );

    let output = run(&spill, &["--json"]);
    assert_eq!(output.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let protected = &report[0]["protected"];
    assert_eq!(protected["status"], "changed");
    assert_eq!(protected["preservation"]["changed_pixels"], 128);
    assert_eq!(
        protected["preservation"]["damage_pixels"],
        json!([20, 80, 40, 8])
    );
    assert_eq!(protected["tolerance"], 0);
    assert!(
        report[0]["report"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["kind"] == "protected-change")
    );

    let output = run(&spill, &[]);
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.contains("after.svg: protected render check against before.svg: changed: 128 of "),
        "{text}"
    );
    assert!(text.contains("within 20,80,40,8"), "{text}");
    assert!(
        text.contains("after.svg: requested change: 140 of "),
        "{text}"
    );
}

#[test]
fn check_protect_never_passes_what_it_could_not_compare() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("before.svg"), PROTECTED_SCENE).unwrap();
    let bigger = PROTECTED_SCENE.replace(
        "width=\"512\" height=\"512\"",
        "width=\"600\" height=\"600\"",
    );
    let moving = PROTECTED_SCENE.replace(
        "</svg>",
        "<style>@keyframes s { to { opacity: 0 } } #art { animation: s 1s }</style></svg>",
    );
    let external = PROTECTED_SCENE.replace(
        "</svg>",
        r#"<image href="https://example.com/a.png" width="5" height="5"/></svg>"#,
    );
    for (after, reason) in [
        (PROTECTED_SCENE.to_string(), None),
        (bigger, Some("page size or coordinates differ")),
        (moving, Some("not still")),
        (external, Some("could not be drawn")),
    ] {
        std::fs::write(folder.path().join("after.svg"), &after).unwrap();
        let output = docsvg(
            &[
                "check",
                "after.svg",
                "--before",
                "before.svg",
                "--protect",
                "--json",
            ],
            folder.path(),
        );
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let protected = &report[0]["protected"];
        let Some(reason) = reason else {
            assert_eq!(protected["status"], "preserved", "{protected}");
            assert_eq!(output.status.code(), Some(0));
            continue;
        };
        assert_ne!(output.status.code(), Some(0), "{protected}");
        assert_eq!(protected["status"], "unverified");
        assert!(protected["preservation"].is_null());
        assert!(
            protected["unverified"].as_str().unwrap().contains(reason),
            "{protected}"
        );
        assert!(
            report[0]["report"]["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|issue| issue["kind"] == "protection-unverified")
        );
    }
    let refused = docsvg(
        &["check", "before.svg", "--approve", "1,2,3,4"],
        folder.path(),
    );
    assert_eq!(refused.status.code(), Some(2));
    let refused = docsvg(
        &[
            "check",
            "before.svg",
            "--before",
            "before.svg",
            "--protect",
            "--approve",
            "1,2,0,4",
        ],
        folder.path(),
    );
    assert_eq!(refused.status.code(), Some(2));
}

#[test]
fn mcp_check_svg_protects_pixels_outside_the_approved_regions() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("before.svg"), PROTECTED_SCENE).unwrap();
    let resized = PROTECTED_SCENE.replace("width=\"80\"", "width=\"84\"");
    let spill = resized.replace("x=\"20\" y=", "x=\"52\" y=");
    let balloon = json!([{"x": 190, "y": 190, "width": 110, "height": 60}]);
    let call = |id: u64, arguments: Value| {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": "check_svg", "arguments": arguments}})
    };
    let replies = mcp_replies(
        folder.path(),
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                   "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                              "clientInfo": {"name": "test", "version": "1"}}}),
            call(
                2,
                json!({"svg": resized, "before_path": "before.svg", "protect": true, "approve": balloon}),
            ),
            call(
                3,
                json!({"svg": spill, "before_path": "before.svg", "protect": true, "approve": [[190, 190, 110, 60]]}),
            ),
            call(
                4,
                json!({"svg": PROTECTED_SCENE.replace("512", "600"), "before_path": "before.svg", "protect": true}),
            ),
            call(5, json!({"svg": resized, "protect": true})),
            call(
                6,
                json!({"svg": resized, "before_path": "before.svg", "protect": true, "approve": [{"x": 1, "y": 2, "width": -3, "height": 4}]}),
            ),
            call(
                7,
                json!({"svg": resized, "before_path": "before.svg", "approve": [[190, 190, 110, 60]]}),
            ),
        ],
    );
    let content = |index: usize| replies[index]["result"]["content"].clone();
    let structured = |index: usize| -> Value {
        serde_json::from_str(content(index)[1]["text"].as_str().unwrap()).unwrap()
    };

    let text = content(1)[0]["text"].as_str().unwrap().to_string();
    assert!(text.contains("preserved: 0 of "), "{text}");
    assert!(text.contains("Requested change: 140 of "), "{text}");
    assert!(
        text.find("Edits by id").unwrap() < text.find("Preservation").unwrap(),
        "{text}"
    );
    assert_eq!(structured(1)["protected"]["status"], "preserved");

    let text = content(2)[0]["text"].as_str().unwrap().to_string();
    assert!(text.contains("changed: 128 of "), "{text}");
    assert!(
        text.contains("within x 20, y 80, width 40, height 8"),
        "{text}"
    );
    assert_eq!(
        structured(2)["protected"]["preservation"]["changed_pixels"],
        128
    );

    let text = content(3)[0]["text"].as_str().unwrap().to_string();
    assert!(
        text.contains("Preservation UNVERIFIED (this is not a pass)"),
        "{text}"
    );
    assert_eq!(structured(3)["protected"]["status"], "unverified");

    assert_eq!(replies[4]["result"]["isError"], true);
    assert_eq!(replies[5]["result"]["isError"], true);
    let text = content(5)[0]["text"].as_str().unwrap().to_string();
    assert!(text.contains("approve[0]"), "{text}");
    assert_eq!(replies[6]["result"]["isError"], true);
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
fn reference_compares_opacity_in_cli_and_mcp() {
    let folder = tempfile::tempdir().unwrap();
    let white = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect width="16" height="16" fill="white"/></svg>"#;
    let clear = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"/>"#;
    std::fs::write(folder.path().join("white.svg"), white).unwrap();
    std::fs::write(folder.path().join("clear.svg"), clear).unwrap();
    assert!(
        docsvg(&["check", "white.svg", "--png", "white.png"], folder.path())
            .status
            .success()
    );
    let output = docsvg(
        &[
            "check",
            "clear.svg",
            "--reference",
            "white.png",
            "--diff",
            "diff.png",
            "--json",
        ],
        folder.path(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let score = &report[0]["similarity"];
    assert_eq!(score["pixels"], 1.0);
    assert_eq!(score["structure"], 1.0);
    assert_eq!(score["edges"], 1.0);
    assert_eq!(score["alpha"], 0.0);
    let diff = image::open(folder.path().join("diff.png"))
        .unwrap()
        .to_rgba8();
    assert_eq!(diff.get_pixel(8, 8).0, [220, 30, 30, 255]);

    let mut child = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["mcp", "--library"])
        .arg(folder.path().join("library"))
        .current_dir(folder.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        for request in [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize",
                "params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call",
                "params":{"name":"render_svg","arguments":{"svg":clear,"reference":"white.png"}}}),
        ] {
            writeln!(stdin, "{request}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let response: Value = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
    let summary = response["result"]["content"][2]["text"].as_str().unwrap();
    assert!(
        summary.contains("alpha 0.000 before compositing"),
        "{summary}"
    );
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
        json!(["dot", ["content"]])
    );
    let unverified: Value =
        serde_json::from_str(replies[4]["result"]["content"][1]["text"].as_str().unwrap()).unwrap();
    assert!(unverified["unexpected_edits"].is_null());
    assert!(unverified["edits"]["comparison_issue"].is_string());
}

fn mcp_replies(folder: &Path, requests: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["mcp", "--library"])
        .arg(folder.join("library"))
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        for request in requests {
            writeln!(stdin, "{request}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn media_plays_back_captions_sound_and_frames_without_a_browser() {
    let folder = tempfile::tempdir().unwrap();
    let scene = repository().join("tests/fixtures/code-media-lighthouse.svg");
    let output = docsvg(
        &[
            "media",
            scene.to_str().unwrap(),
            "--wav",
            "scene.wav",
            "--frames",
            "frames",
            "--at",
            "1,3.5",
            "--json",
        ],
        folder.path(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let captions = report["layers"]["captions"].as_array().unwrap();
    assert_eq!(captions.len(), 2, "{captions:?}");
    assert_eq!(captions[0]["text"], "The lamp is lit.");
    assert!((captions[0]["start"].as_f64().unwrap() - 0.2).abs() < 0.05);
    assert!((captions[1]["start"].as_f64().unwrap() - 2.5).abs() < 0.05);
    let heard = report["sound"]["sounding"].as_array().unwrap();
    assert_eq!(heard.len(), 1, "one stretch of sound: {heard:?}");
    assert!(heard[0][1].as_f64().unwrap() < 2.4);
    // 5 s at 16 kHz, 16-bit mono, after a 44-byte header.
    let wav = std::fs::read(folder.path().join("scene.wav")).unwrap();
    assert_eq!(&wav[..4], b"RIFF");
    assert_eq!(wav.len(), 44 + 80_000 * 2);
    let frames: Vec<_> = std::fs::read_dir(folder.path().join("frames"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(frames.len(), 2, "{frames:?}");
    // The frame at 3.5 s shows the second caption, not the first.
    let text = docsvg(&["media", scene.to_str().unwrap()], folder.path());
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(
        text.contains("caption 2.52-4.82 s: Ships can find the harbour now."),
        "{text}"
    );
    assert!(text.contains("heard at 0.20-2.25 s"), "{text}");
}

#[test]
fn check_hears_which_caption_has_no_sound_and_draws_any_moment() {
    let folder = tempfile::tempdir().unwrap();
    let scene = repository().join("tests/fixtures/code-media-lighthouse.svg");
    let output = docsvg(
        &[
            "check",
            scene.to_str().unwrap(),
            "--at",
            "3.5",
            "--png",
            "late.png",
        ],
        folder.path(),
    );
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8(output.stdout).unwrap();
    let silent: Vec<&str> = text
        .lines()
        .filter(|line| line.contains("caption-audio"))
        .collect();
    assert_eq!(silent.len(), 1, "{text}");
    assert!(silent[0].contains("Ships can find the harbour now."));
    assert!(text.contains("the frame at 3.5 s"), "{text}");
    assert!(folder.path().join("late.png").exists());
}

#[test]
fn check_finds_unsafe_content_and_cut_off_files() {
    let folder = tempfile::tempdir().unwrap();
    let unsafe_svg = r#"<?xml-stylesheet href="https://example.invalid/a.css"?>
<!DOCTYPE svg [<!ENTITY s "x">]>
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><style>@import url(https://example.invalid/b.css); rect { fill: url(https://example.invalid/p.svg#p) }</style>
<object data="x.html"/><a><animate attributeName="href" to="javascript:alert(1)"/></a>
<image href="data:image/png;base64,R0lGODlhAQABAAAAACw=" width="1" height="1"/></svg>"#;
    std::fs::write(folder.path().join("unsafe.svg"), unsafe_svg).unwrap();
    let output = docsvg(&["check", "unsafe.svg", "--json"], folder.path());
    assert_eq!(output.status.code(), Some(1));
    let reports: Value = serde_json::from_slice(&output.stdout).unwrap();
    let messages: Vec<String> = reports[0]["report"]["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| {
            format!(
                "{}: {}",
                issue["kind"].as_str().unwrap(),
                issue["message"].as_str().unwrap()
            )
        })
        .collect();
    let all = messages.join("\n");
    for expected in [
        "active-content: the DOCTYPE declares entities",
        "external-reference: <?xml-stylesheet",
        "external-reference: a style sheet @imports",
        "external-reference: url(https://example.invalid/p.svg#p)",
        "active-content: <object>",
        "active-content: a link runs code",
        "embedded-image: an embedded image says it is image/png but is image/gif",
    ] {
        assert!(all.contains(expected), "{expected}\n{all}");
    }
    std::fs::write(
        folder.path().join("cut.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect width="5" height="5"/><text x="5" y="50">Hello"#,
    )
    .unwrap();
    let cut = docsvg(&["check", "cut.svg"], folder.path());
    assert_eq!(cut.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&cut.stdout).contains("still open"));
}

#[test]
fn edits_inside_parts_without_ids_are_charged_to_their_owner() {
    let folder = tempfile::tempdir().unwrap();
    let before = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 50 50"><g id="sail"><path d="M0 0 L5 5"/></g><text id="t">Tom &amp; <tspan>Jerry</tspan></text><rect width="1" height="1"/></svg>"#;
    let after = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 50 50"><g id="sail"><path d="M0 0 L9 9"/></g><text id="t">Tom &lt; <tspan>Spike</tspan></text><rect width="1" height="1"/><script>1</script><g id="sail"/></svg>"#;
    std::fs::write(folder.path().join("before.svg"), before).unwrap();
    std::fs::write(folder.path().join("after.svg"), after).unwrap();
    let output = docsvg(
        &[
            "check",
            "after.svg",
            "--before",
            "before.svg",
            "--allow",
            "sail",
            "--json",
        ],
        folder.path(),
    );
    assert_eq!(output.status.code(), Some(1));
    let reports: Value = serde_json::from_slice(&output.stdout).unwrap();
    let edits = &reports[0]["edits"];
    let changed: Vec<String> = edits["changed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| format!("{} {}", pair[0].as_str().unwrap(), pair[1]))
        .collect();
    assert!(
        changed
            .iter()
            .any(|c| c.starts_with("sail") && c.contains("content")),
        "{changed:?}"
    );
    assert!(
        changed
            .iter()
            .any(|c| c.starts_with("t ") && c.contains("text") && c.contains("content")),
        "{changed:?}"
    );
    assert!(
        changed.iter().any(|c| c.starts_with("(document)")),
        "the added script: {changed:?}"
    );
    assert_eq!(edits["duplicates"], json!(["sail"]));
    let kinds: Vec<&str> = reports[0]["report"]["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| issue["kind"].as_str().unwrap())
        .collect();
    assert!(
        kinds.contains(&"unexpected-edit") && kinds.contains(&"duplicate-id"),
        "{kinds:?}"
    );
}

#[test]
fn compressed_pages_are_checked_drawn_and_compared_as_text() {
    let folder = tempfile::tempdir().unwrap();
    let scene = repository().join("tests/fixtures/code-media-kite.svg");
    let svgz = folder.path().join("kite.svgz");
    let transformed = docsvg(
        &[
            "transform",
            scene.to_str().unwrap(),
            "--output",
            svgz.to_str().unwrap(),
        ],
        folder.path(),
    );
    assert!(
        transformed.status.success(),
        "{}",
        String::from_utf8_lossy(&transformed.stderr)
    );
    std::fs::copy(&scene, folder.path().join("kite.svg")).unwrap();
    let output = docsvg(
        &[
            "check",
            "kite.svgz",
            "--png",
            "kite.png",
            "--before",
            "kite.svg",
            "--json",
        ],
        folder.path(),
    );
    assert!(
        folder.path().join("kite.png").exists(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let reports: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reports[0]["edits"]["removed"], json!([]));
}

#[test]
fn mcp_plays_media_and_draws_a_moment() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::copy(
        repository().join("tests/fixtures/code-media-lighthouse.svg"),
        folder.path().join("scene.svg"),
    )
    .unwrap();
    let replies = mcp_replies(
        folder.path(),
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                   "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                              "clientInfo": {"name": "test", "version": "1"}}}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                   "params": {"name": "play_media", "arguments": {"path": "scene.svg", "at": [1.0, 3.5], "audio": true}}}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                   "params": {"name": "render_svg", "arguments": {"path": "scene.svg", "at": 3.5}}}),
        ],
    );
    let content = replies[1]["result"]["content"].as_array().unwrap();
    let text = content[0]["text"].as_str().unwrap();
    assert!(
        text.contains("Caption 2.52-4.82 s: Ships can find the harbour now."),
        "{text}"
    );
    assert!(text.contains("heard at 0.20-2.25 s"), "{text}");
    let kinds: Vec<&str> = content
        .iter()
        .map(|item| item["type"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["text", "audio", "text", "image", "text", "image"]);
    assert_eq!(content[1]["mimeType"], "audio/wav");
    let render = replies[2]["result"]["content"].as_array().unwrap();
    assert_eq!(render[0]["type"], "image");
    assert!(
        render[1]["text"]
            .as_str()
            .unwrap()
            .contains("the frame at 3.5 s")
    );
}

#[test]
fn reference_comparison_discloses_frame_approximations() {
    let folder = tempfile::tempdir().unwrap();
    let base = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 40"><circle cx="8" cy="20" r="4"/></svg>"#;
    let path_motion = base.replace(
        r#"r="4"/>"#,
        r#"r="4"><animateMotion path="M 0 0 L 40 0" dur="2s"/></circle>"#,
    );
    let supported = path_motion.replace(
        r#"<animateMotion path="M 0 0 L 40 0" dur="2s"/>"#,
        r#"<animate attributeName="cx" from="8" to="48" dur="2s"/>"#,
    );
    for (name, svg) in [
        ("base.svg", base),
        ("moving.svg", &path_motion),
        ("supported.svg", &supported),
    ] {
        std::fs::write(folder.path().join(name), svg).unwrap();
    }
    assert!(
        docsvg(&["check", "base.svg", "--png", "base.png"], folder.path())
            .status
            .success()
    );
    let compare = |name, at| {
        let mut args = vec!["check", name, "--reference", "base.png", "--json"];
        if at {
            args.extend(["--at", "1"]);
        }
        let output = docsvg(&args, folder.path());
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        report[0]["similarity"].clone()
    };

    let result = compare("moving.svg", true);
    assert_eq!(
        result["pixels"], 1.0,
        "the ignored motion leaves the base pose"
    );
    assert_eq!(result["frame"]["at_seconds"], 1.0);
    assert!(
        result["frame"]["notes"][0]
            .as_str()
            .unwrap()
            .contains("frames do not follow")
    );
    let supported_result = compare("supported.svg", true);
    assert!(supported_result["pixels"].as_f64().unwrap() < 1.0);
    assert_eq!(supported_result["frame"]["notes"], json!([]));
    assert!(compare("base.svg", false).get("frame").is_none());

    let plain = docsvg(
        &[
            "check",
            "moving.svg",
            "--at",
            "1",
            "--reference",
            "base.png",
        ],
        folder.path(),
    );
    let plain = String::from_utf8(plain.stdout).unwrap();
    assert!(plain.contains("drawn frame at 1 s"), "{plain}");
    assert!(plain.contains("frames do not follow"), "{plain}");

    let calls = mcp_replies(
        folder.path(),
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"render_svg","arguments":{"path":"moving.svg","at":1,"reference":"base.png"}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"render_svg","arguments":{"path":"moving.svg","at":1}}}),
        ],
    );
    for (reply, item) in [(1, 2), (2, 1)] {
        let text = calls[reply]["result"]["content"][item]["text"]
            .as_str()
            .unwrap();
        assert!(text.contains("frame at 1 s"), "{text}");
        assert!(text.contains("frames do not follow"), "{text}");
    }
}

#[test]
fn page_edges_follow_the_text_transform_and_anchor() {
    let folder = tempfile::tempdir().unwrap();
    let fixture = |body| {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 60 100">{body}</svg>"#)
    };
    let cases = [
        (
            "inside",
            r#"<text x="0" y="0" transform="translate(45 10) rotate(90)" font-size="10">ABCDE</text>"#,
            false,
        ),
        (
            "clipped",
            r#"<text x="0" y="0" transform="translate(10 92) rotate(90)" font-size="10">ABCDE</text>"#,
            true,
        ),
        (
            "opposite",
            r#"<g transform="translate(15 50)"><g transform="rotate(-90)"><text text-anchor="middle" font-size="10">ABCDE</text></g></g>"#,
            false,
        ),
        (
            "centered-clipped",
            r#"<g transform="translate(15 10) rotate(-90)"><text text-anchor="middle" font-size="10">ABCDE</text></g>"#,
            true,
        ),
        (
            "diagonal",
            r#"<g transform="translate(30 20) rotate(45)"><text text-anchor="middle" font-size="10">ABCDE</text></g>"#,
            false,
        ),
        (
            "horizontal",
            r#"<text x="45" y="20" font-size="10">ABCDE</text>"#,
            true,
        ),
    ];
    for (name, text, clipped) in cases {
        let file = format!("{name}.svg");
        std::fs::write(folder.path().join(&file), fixture(text)).unwrap();
        let output = docsvg(&["check", &file, "--json"], folder.path());
        assert_eq!(
            output.status.code(),
            Some(i32::from(clipped)),
            "{name}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            report[0]["report"]["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|issue| issue["kind"] == "text-outside-page"),
            clipped,
            "{name}"
        );
    }
    let calls = mcp_replies(
        folder.path(),
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"check_svg","arguments":{"path":"clipped.svg"}}}),
        ],
    );
    let reply: Value =
        serde_json::from_str(calls[1]["result"]["content"][1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(reply["report"]["issues"][0]["kind"], "text-outside-page");
}

#[test]
fn check_and_prompt_agree_on_wrapped_viewbox_dimensions() {
    let folder = tempfile::tempdir().unwrap();
    let svg = |viewbox, x| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{viewbox}"><rect x="{x}" y="205" width="20" height="15"/></svg>"#
        )
    };
    for value in [
        "100 200 60 50",
        "100,200,60,50",
        "100	200
60 50",
        "100&#x9;200&#xA;60 50",
    ] {
        std::fs::write(folder.path().join("page.svg"), svg(value, 105)).unwrap();
        let checked = docsvg(&["check", "page.svg", "--json"], folder.path());
        assert!(
            checked.status.success(),
            "{value:?}: {}",
            String::from_utf8_lossy(&checked.stdout)
        );
        let report: Value = serde_json::from_slice(&checked.stdout).unwrap();
        assert_eq!(report[0]["report"]["width"], 60.0);
        assert_eq!(report[0]["report"]["height"], 50.0);
        let extracted = docsvg(
            &["prompt", "page.svg", "--mode", "text", "--format", "json"],
            folder.path(),
        );
        let bundle: Value = serde_json::from_slice(&extracted.stdout).unwrap();
        assert_eq!(bundle["pages"][0]["width"], 60.0);
        assert_eq!(bundle["pages"][0]["height"], 50.0);
    }
    std::fs::write(
        folder.path().join("page.svg"),
        svg(
            "100	200
60 50",
            5,
        ),
    )
    .unwrap();
    let clipped = docsvg(&["check", "page.svg", "--json"], folder.path());
    let report: Value = serde_json::from_slice(&clipped.stdout).unwrap();
    assert_eq!(report[0]["report"]["issues"][0]["kind"], "outside-page");
    for invalid in ["100 200 60 extra 50", "100 200 60 50 50", "100 200 60 0"] {
        std::fs::write(folder.path().join("page.svg"), svg(invalid, 105)).unwrap();
        let checked = docsvg(&["check", "page.svg", "--json"], folder.path());
        let report: Value = serde_json::from_slice(&checked.stdout).unwrap();
        assert_eq!(
            report[0]["report"]["issues"][0]["kind"], "no-size",
            "{invalid:?}"
        );
    }
}

#[test]
fn check_rejects_a_reordered_caption_even_when_the_balloon_edit_is_allowed() {
    let folder = tempfile::tempdir().unwrap();
    let before = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 160 90"><rect id="balloon" x="5" y="5" width="140" height="40" fill="white"/><text id="caption" x="10" y="25">上<tspan fill="blue">下</tspan>左</text></svg>"#;
    let allowed = before.replace("white", "yellow");
    let after = allowed.replace(
        r#"上<tspan fill="blue">下</tspan>左"#,
        r#"上左<tspan fill="blue">下</tspan>"#,
    );
    for (name, svg) in [
        ("before.svg", before),
        ("allowed.svg", &allowed),
        ("after.svg", &after),
    ] {
        std::fs::write(folder.path().join(name), svg).unwrap();
    }
    let check = |file| {
        docsvg(
            &[
                "check",
                file,
                "--before",
                "before.svg",
                "--allow",
                "balloon",
                "--json",
            ],
            folder.path(),
        )
    };
    assert_eq!(check("allowed.svg").status.code(), Some(0));
    let result = check("after.svg");
    assert_eq!(
        result.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    let json: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        json[0]["edits"]["changed"],
        json!([["balloon", ["fill"]], ["caption", ["content"]]])
    );
    let findings = json[0]["report"]["issues"].as_array().unwrap();
    assert!(
        findings
            .iter()
            .any(|item| item["kind"] == "unexpected-edit" && item["subject"] == "caption")
    );

    let response = mcp_replies(
        folder.path(),
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"check_svg","arguments":{"path":"after.svg","before_path":"before.svg","allow":["balloon"]}}}),
        ],
    );
    let result: Value = serde_json::from_str(
        response[1]["result"]["content"][1]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(result["unexpected_edits"], json!(["caption"]));
}

/// Checks `svg` with `--png --json` in `folder`: the exit code, the issue
/// kinds, and the box (in page units of a `page_width` wide page) of the dark
/// pixels drawn, if any.
fn check_with_png(
    folder: &Path,
    svg: &str,
    page_width: f64,
) -> (Option<i32>, Vec<String>, Option<[f64; 4]>) {
    std::fs::write(folder.join("input.svg"), svg).unwrap();
    // check does not draw over a picture that is already there.
    let _ = std::fs::remove_file(folder.join("output.png"));
    let output = docsvg(
        &["check", "input.svg", "--png", "output.png", "--json"],
        folder,
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let kinds = report[0]["report"]["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| issue["kind"].as_str().unwrap().to_string())
        .collect();
    let picture = image::open(folder.join("output.png")).unwrap().to_rgba8();
    let scale = f64::from(picture.width()) / page_width;
    let mut drawn: Option<[f64; 4]> = None;
    for (x, y, pixel) in picture.enumerate_pixels() {
        if pixel[3] > 128 && pixel[0] < 128 {
            let (x, y) = (f64::from(x) / scale, f64::from(y) / scale);
            drawn = Some(match drawn {
                None => [x, y, x, y],
                Some([l, t, r, b]) => [l.min(x), t.min(y), r.max(x), b.max(y)],
            });
        }
    }
    (output.status.code(), kinds, drawn)
}

#[test]
fn check_places_a_use_where_its_referenced_shape_is_drawn() {
    let folder = tempfile::tempdir().unwrap();
    let page = |body: &str| {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 60 50">{body}</svg>"#)
    };
    let tile = r#"<defs><rect id="tile" width="20" height="10"/></defs>"#;

    // Nothing reaches the picture: the tile is drawn at 80..100.
    let (code, kinds, drawn) = check_with_png(
        folder.path(),
        &page(&format!(
            r##"{tile}<use id="instance" href="#tile" x="80" y="5"/>"##
        )),
        60.0,
    );
    assert_eq!(drawn, None);
    assert_eq!((code, kinds), (Some(1), vec!["outside-page".to_string()]));

    // The control: a 20 × 10 tile at (10, 5), and no finding.
    let (code, kinds, drawn) = check_with_png(
        folder.path(),
        &page(&format!(
            r##"{tile}<use id="instance" href="#tile" x="10" y="5"/>"##
        )),
        60.0,
    );
    let [left, top, right, bottom] = drawn.expect("the tile is drawn");
    assert!(
        (left - 10.0).abs() < 1.0 && (top - 5.0).abs() < 1.0,
        "{drawn:?}"
    );
    assert!(
        (right - 30.0).abs() < 1.5 && (bottom - 15.0).abs() < 1.5,
        "{drawn:?}"
    );
    assert_eq!((code, kinds), (Some(0), Vec::<String>::new()));

    // The rect's own x of -90 and the use's x of 100 put the whole tile at
    // (10, 5): drawn, and not off the page.
    let (code, kinds, drawn) = check_with_png(
        folder.path(),
        &page(
            r##"<defs><rect id="tile" x="-90" width="20" height="10"/></defs>
            <use id="instance" href="#tile" x="100" y="5" width="20" height="10"/>"##,
        ),
        60.0,
    );
    let [left, top, ..] = drawn.expect("the tile is drawn");
    assert!(
        (left - 10.0).abs() < 1.0 && (top - 5.0).abs() < 1.0,
        "{drawn:?}"
    );
    assert_eq!((code, kinds), (Some(0), Vec::<String>::new()));

    // The MCP tool says the same as the command line.
    std::fs::write(
        folder.path().join("lost.svg"),
        page(&format!(
            r##"{tile}<use id="instance" href="#tile" x="80" y="5"/>"##
        )),
    )
    .unwrap();
    let calls = mcp_replies(
        folder.path(),
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"check_svg","arguments":{"path":"lost.svg"}}}),
        ],
    );
    let reply: Value =
        serde_json::from_str(calls[1]["result"]["content"][1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(reply["report"]["issues"][0]["kind"], "outside-page");
    assert_eq!(reply["report"]["issues"][0]["subject"], "instance");
}

#[test]
fn check_leaves_out_a_layer_hidden_with_display_none() {
    let folder = tempfile::tempdir().unwrap();
    let page = |layer: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 60 50"><text x="10" y="18" font-family="DejaVu Sans" font-size="8">Stay</text>{layer}</svg>"#
        )
    };
    let layer = |tag: &str| {
        format!(
            r#"{tag}<text x="10" y="18" font-family="DejaVu Sans" font-size="8">Hidden</text><rect id="shape" x="80" y="30" width="10" height="10"/></g>"#
        )
    };
    let draw = |svg: &str| {
        let result = check_with_png(folder.path(), svg, 60.0);
        let png = std::fs::read(folder.path().join("output.png")).unwrap();
        (result.0, result.1, png)
    };

    let (code, kinds, hidden_png) = draw(&page(&layer(r#"<g display="none">"#)));
    assert_eq!((code, kinds), (Some(0), Vec::<String>::new()));
    // The control without the layer draws the same picture and passes too.
    let (code, kinds, removed_png) = draw(&page(""));
    assert_eq!((code, kinds), (Some(0), Vec::<String>::new()));
    assert_eq!(hidden_png, removed_png);
    // Shown, the lines really overlap and the shape is off the page.
    let (code, kinds, _) = draw(&page(&layer("<g>")));
    assert_eq!(code, Some(1));
    assert!(kinds.contains(&"text-overlap".to_string()), "{kinds:?}");
    assert!(kinds.contains(&"outside-page".to_string()), "{kinds:?}");

    // The MCP tool agrees.
    std::fs::write(
        folder.path().join("hidden.svg"),
        page(&layer(r#"<g display="none">"#)),
    )
    .unwrap();
    let calls = mcp_replies(
        folder.path(),
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"check_svg","arguments":{"path":"hidden.svg"}}}),
        ],
    );
    let reply: Value =
        serde_json::from_str(calls[1]["result"]["content"][1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(reply["report"]["issues"], json!([]));
}

#[test]
fn check_and_mcp_agree_on_captions_that_motion_does_not_time() {
    let folder = tempfile::tempdir().unwrap();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512">
  <circle cx="20" cy="30" r="4">
    <animate attributeName="cx" from="20" to="60" dur="1s" repeatCount="indefinite"/>
  </circle>
  <text x="100" y="150">待って</text>
  <text x="100" y="150">行こう</text>
</svg>"#;
    std::fs::write(folder.path().join("moving.svg"), svg).unwrap();
    // The two code-media fixtures time their captions to take turns.
    for fixture in ["code-media-kite.svg", "code-media-lighthouse.svg"] {
        std::fs::copy(
            repository().join("tests/fixtures").join(fixture),
            folder.path().join(fixture),
        )
        .unwrap();
    }
    let files = [
        "moving.svg",
        "code-media-kite.svg",
        "code-media-lighthouse.svg",
    ];
    let mut requests = vec![
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
    ];
    for (id, file) in files.iter().enumerate() {
        requests.push(json!({"jsonrpc":"2.0","id":id + 1,"method":"tools/call","params":{"name":"check_svg","arguments":{"path":file}}}));
    }
    let replies = mcp_replies(folder.path(), &requests);
    for (id, file) in files.iter().enumerate() {
        let output = docsvg(&["check", file, "--json"], folder.path());
        let cli: Value = serde_json::from_slice(&output.stdout).unwrap();
        let cli = &cli[0]["report"]["issues"];
        let mcp: Value = serde_json::from_str(
            replies[id + 1]["result"]["content"][1]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(cli, &mcp["report"]["issues"], "{file}");
        let overlap = cli
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["kind"] == "text-overlap");
        assert_eq!(overlap, *file == "moving.svg", "{file}: {cli}");
        if *file == "moving.svg" {
            assert_eq!(output.status.code(), Some(1));
        }
    }
}

// Synthetic PDF: indirect number-tree leaves, one repeated label, and
// a prefix-only Arabic digit. No page has any footer to infer a label from.
fn label_pdf(path: &Path, kind: &str) {
    use lopdf::{Document, Object, dictionary};
    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    let mut ids = Vec::<Object>::new();
    for _ in 0..8 {
        ids.push(
            doc.add_object(dictionary! {
                "Type"=>"Page", "Parent"=>pages,
                "MediaBox"=>vec![0.into(),0.into(),100.into(),80.into()],
                "Resources"=>dictionary!{}
            })
            .into(),
        );
    }
    doc.objects.insert(
        pages,
        dictionary! {"Type"=>"Pages", "Kids"=>ids, "Count"=>8}.into(),
    );
    let root = doc.new_object_id();
    let arabic = doc.add_object(lopdf::text_string("٤"));
    let second = doc.add_object(dictionary! {"P"=>arabic});
    let first = doc.add_object(dictionary! {
        "Limits" => vec![0.into(), 2.into()],
        "Nums" => vec![
            0.into(), dictionary! { "S" => "r", "St" => 4 }.into(),
            2.into(), second.into(),
        ]
    });
    let last = doc.add_object(dictionary! {
        "Limits" => vec![4.into(), 6.into()],
        "Nums" => vec![
            4.into(), dictionary! { "S" => "D", "P" => lopdf::text_string(" <&> "), "St" => 11 }.into(),
            6.into(), dictionary! { "S" => "A", "St" => 27 }.into(),
        ]
    });
    let labels = match kind {
        "cycle" => dictionary! {"Kids"=>vec![root.into()]},
        "huge" => {
            dictionary! {"Nums"=>vec![0.into(), dictionary!{"S"=>"a", "St"=>i64::MAX}.into()]}
        }
        "duplicate" => {
            dictionary! {"Nums"=>vec![0.into(),dictionary!{"S"=>"D"}.into(),0.into(),dictionary!{"S"=>"r"}.into()]}
        }
        "valid" => dictionary! {"Kids"=>vec![first.into(),last.into()]},
        _ => unreachable!(),
    };
    doc.objects.insert(root, labels.into());
    let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages,"PageLabels"=>root});
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

#[test]
fn pdf_display_labels_follow_physical_pages_not_the_other_way_round() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    label_pdf(&path.join("labels.pdf"), "valid");
    let out = docsvg(
        &[
            "labels.pdf",
            "--output",
            "out",
            "--jobs",
            "2",
            "--svgz",
            "--json",
        ],
        path,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    for (i, label) in ["iv", "v", "٤", "٤", " <&> 11", " <&> 12", "AA", "BB"]
        .iter()
        .enumerate()
    {
        assert_eq!(report["pages"][i]["number"], i + 1);
        assert_eq!(report["pages"][i]["source_report"]["page_label"], *label);
    }
    let sdk = document_svg::review::prompt(
        &path.join("out"),
        &Default::default(),
        &document_svg::prompt::PromptOptions {
            mode: document_svg::prompt::PromptMode::Text,
            pages: Some(vec![3, 1, 3]),
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(
        sdk.bundle
            .pages
            .iter()
            .map(|p| (p.number, p.page_label.as_deref()))
            .collect::<Vec<_>>(),
        [(3, Some("٤")), (1, Some("iv")), (3, Some("٤"))]
    );
    for input in ["labels.pdf", "out"] {
        let base = ["prompt", input, "--pages", "5,3,1,4", "--mode", "text"];
        let (bundle, xml, md) = prompt_formats(&base, path);
        assert_eq!(bundle["page_count"], 8);
        assert_eq!(bundle["pages"].as_array().unwrap().len(), 4);
        for (i, (number, label)) in [(5, " <&> 11"), (3, "٤"), (1, "iv"), (4, "٤")]
            .iter()
            .enumerate()
        {
            assert_eq!(bundle["pages"][i]["number"], *number);
            assert_eq!(bundle["pages"][i]["page_label"], *label);
        }
        assert!(xml.contains("<page_label> &lt;&amp;&gt; 11</page_label>"));
        assert!(md.contains("PDF page label:\n\n     <&> 11\n"));
        let read = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_pages","arguments":{"input":input,"mode":"text","pages":"5,3,1,4"}}});
        assert_eq!(
            mcp_replies(path, &[read])[0]["result"]["content"][0]["text"],
            xml
        );
        let budget = (bundle["pages"][0]["approx_tokens"].as_u64().unwrap() - 1).to_string();
        let mut args = base.to_vec();
        args.extend(["--max-tokens", &budget]);
        let (small, xml, _) = prompt_formats(&args, path);
        assert_eq!(small["omitted"], json!([5, 3, 1, 4]));
        assert!(!xml.contains("<page_label>"));
    }
}

#[test]
fn invalid_pdf_labels_are_not_extended_onto_other_pages() {
    let dir = tempfile::tempdir().unwrap();
    for kind in ["cycle", "huge", "duplicate"] {
        label_pdf(&dir.path().join("bad.pdf"), kind);
        let out = docsvg(&["bad.pdf", "--output", kind, "--json"], dir.path());
        assert!(
            out.status.success(),
            "{kind}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(
            report["warnings"].to_string().contains("PageLabels"),
            "{kind}: {report}"
        );
        assert_eq!(report["page_count"], 8);
        assert!(
            report["pages"]
                .as_array()
                .unwrap()
                .iter()
                .all(|p| p.get("source_report").is_none())
        );
    }
}
