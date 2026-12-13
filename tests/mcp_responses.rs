//! `docsvg mcp --transport responses` driven by a recorded Responses API
//! conversation: a fake client plays the answers back, the bridge runs the
//! function calls, and nothing reaches a network or needs an API key.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

fn repository() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// A running bridge, asked one line at a time.
struct Bridge {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Bridge {
    fn start(work: &Path, library: &Path, extra: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_docsvg"))
            .args(["mcp", "--transport", "responses", "--library"])
            .arg(library)
            .args(extra)
            .current_dir(work)
            .env_remove("OPENAI_API_KEY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
        }
    }

    fn ask(&mut self, request: &Value) -> Value {
        writeln!(self.stdin, "{request}").unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("not JSON: {line:?}"))
    }

    fn stop(self) {
        drop(self.stdin);
        let status = self.child.wait_with_output().unwrap().status;
        assert!(status.success());
    }
}

/// Plays recorded responses back in order, checking each request the way
/// the API would: every function call of the previous answer must have its
/// output in the next request.
struct FakeResponses {
    answers: VecDeque<Value>,
    requests: Vec<Value>,
    last: Vec<Value>,
}

impl FakeResponses {
    fn create(&mut self, request: Value) -> Value {
        let input = request["input"].as_array().unwrap();
        for call in self
            .last
            .iter()
            .filter(|item| item["type"] == "function_call")
        {
            assert!(
                input
                    .iter()
                    .any(|item| item["type"] == "function_call_output"
                        && item["call_id"] == call["call_id"]
                        && (item["output"].is_string() || item["output"].is_array())),
                "no output for {}",
                call["call_id"]
            );
        }
        self.requests.push(request);
        let answer = self
            .answers
            .pop_front()
            .expect("the recording has no more answers");
        self.last = answer["output"].as_array().unwrap().clone();
        answer
    }
}

fn conversation() -> Value {
    let text = std::fs::read_to_string(
        repository().join("tests/fixtures/responses-bridge/conversation.json"),
    )
    .unwrap();
    serde_json::from_str(&text).unwrap()
}

fn workspace() -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    let work = folder.path().join("work");
    std::fs::create_dir(&work).unwrap();
    std::fs::copy(
        repository().join("samples/source/sample.pptx"),
        work.join("deck.pptx"),
    )
    .unwrap();
    std::fs::write(
        work.join("pic.svg"),
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"20\"><rect width=\"40\" height=\"20\" fill=\"#36c\"/></svg>",
    )
    .unwrap();
    std::fs::write(folder.path().join("outside.svg"), "<svg/>").unwrap();
    folder
}

#[test]
fn a_recorded_conversation_runs_its_tool_calls_here_and_sends_only_outputs() {
    let folder = workspace();
    let work = folder.path().join("work");
    let library = folder.path().join("library");
    let log = folder.path().join("calls.jsonl");
    let mut bridge = Bridge::start(
        &work,
        &library,
        &[
            "--allow-tool",
            "convert_document",
            "--call-log",
            log.to_str().unwrap(),
        ],
    );

    let tools = bridge.ask(&json!({"op": "tools"}))["tools"].clone();
    let names: Vec<&str> = tools
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"convert_document"), "allowed: {names:?}");
    assert!(names.contains(&"read_pages"));
    assert!(!names.contains(&"compose_visual"), "writes: {names:?}");

    let recording = conversation();
    let mut client = FakeResponses {
        answers: recording["responses"]
            .as_array()
            .unwrap()
            .iter()
            .cloned()
            .collect(),
        requests: Vec::new(),
        last: Vec::new(),
    };
    let mut app_tools = tools.as_array().unwrap().clone();
    app_tools.push(json!({"type": "function", "name": "lookup_calendar",
                          "parameters": {"type": "object", "properties": {"day": {"type": "string"}}}}));
    let mut input = vec![json!({"role": "user", "content": recording["user"]})];
    let mut reports = Vec::new();
    let final_text = loop {
        let response = client.create(json!({
            "model": recording["model"],
            "tools": app_tools,
            "input": input,
        }));
        let output = response["output"].as_array().unwrap().clone();
        input.extend(output.iter().cloned());
        if !output.iter().any(|item| item["type"] == "function_call") {
            break output
                .iter()
                .find(|item| item["type"] == "message")
                .map(|message| message["content"][0]["text"].as_str().unwrap().to_owned())
                .unwrap();
        }
        let answer = bridge.ask(&json!({"op": "call", "response": response}));
        assert!(answer.get("error").is_none(), "{answer}");
        for call_id in answer["ignored"].as_array().unwrap() {
            // The app answers its own functions.
            input.push(json!({"type": "function_call_output", "call_id": call_id, "output": "{\"events\": []}"}));
        }
        input.extend(answer["input"].as_array().unwrap().iter().cloned());
        reports.extend(answer["report"].as_array().unwrap().iter().cloned());
    };
    assert!(final_text.starts_with("deck.pptx is converted"));
    assert_eq!(client.requests.len(), 4);
    assert!(client.answers.is_empty());

    let report = |call_id: &str| -> Vec<&Value> {
        reports
            .iter()
            .filter(|entry| entry["call_id"] == call_id)
            .collect()
    };
    let output = |call_id: &str| -> Vec<Value> {
        input
            .iter()
            .filter(|item| item["type"] == "function_call_output" && item["call_id"] == call_id)
            .map(|item| item["output"].clone())
            .collect()
    };

    // Converted once; the call sent again is answered from the log.
    let converts = output("call_convert");
    assert_eq!(converts.len(), 2);
    assert_eq!(converts[0], converts[1]);
    assert!(
        converts[0]
            .as_str()
            .unwrap()
            .starts_with("Converted into entry "),
        "{}",
        converts[0]
    );
    let statuses: Vec<&Value> = report("call_convert")
        .iter()
        .map(|entry| &entry["status"])
        .collect();
    assert_eq!(statuses, [&json!("ran"), &json!("replayed")]);

    let read = report("call_read")[0];
    assert_eq!(read["status"], "ran");
    assert_eq!(read["pages"], 1);
    assert!(read["estimated_tokens"].as_u64().unwrap() > 0);
    assert!(
        output("call_read")[0]
            .as_str()
            .unwrap()
            .contains("<page number=\"1\"")
    );

    // The picture stays here; the model is told it was kept back.
    let render = report("call_render")[0];
    assert_eq!(render["kept_back"], 1);
    assert_eq!(render["images_sent"], 0);
    assert!(
        output("call_render")[0]
            .as_str()
            .unwrap()
            .contains("kept back image/png")
    );

    // A writing tool that was not allowed, and a path outside the folders.
    assert_eq!(report("call_compose")[0]["status"], "error");
    assert!(
        output("call_compose")[0]
            .as_str()
            .unwrap()
            .contains("read-only")
    );
    assert_eq!(report("call_outside")[0]["status"], "error");
    assert!(
        output("call_outside")[0]
            .as_str()
            .unwrap()
            .contains("outside the folders")
    );
    assert!(report("call_calendar").is_empty());

    // What went to the "API" holds no picture data and no key.
    let sent = serde_json::to_string(&client.requests).unwrap();
    assert!(!sent.contains("data:image"));
    assert!(!sent.contains("base64"));
    bridge.stop();

    // Every call is in the log, the replay is not run again, and a new run
    // answers the same call id from the log.
    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(logged.len(), 5, "{logged:#?}");
    assert_eq!(
        logged
            .iter()
            .filter(|entry| entry["call_id"] == "call_convert")
            .count(),
        1
    );
    assert_eq!(logged[0]["writes"], true);

    let mut again = Bridge::start(
        &work,
        &library,
        &[
            "--allow-tool",
            "convert_document",
            "--call-log",
            log.to_str().unwrap(),
        ],
    );
    let resent =
        again.ask(&json!({"op": "call", "items": [recording["responses"][0]["output"][1]]}));
    assert_eq!(resent["report"][0]["status"], "replayed");
    assert_eq!(resent["input"][0]["output"], converts[0]);
    let mut changed = recording["responses"][0]["output"][1].clone();
    changed["arguments"] = json!("{\"input\":\"deck.pptx\",\"refresh\":true}");
    let refused = again.ask(&json!({"op": "call", "items": [changed]}));
    assert_eq!(refused["report"][0]["status"], "refused");
    again.stop();
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 5);
}

#[test]
fn writing_tools_need_a_call_log_and_unknown_flags_are_refused() {
    let folder = workspace();
    let work = folder.path().join("work");
    let refused = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args([
            "mcp",
            "--transport",
            "responses",
            "--allow-tool",
            "convert_document",
            "--library",
        ])
        .arg(folder.path().join("library"))
        .current_dir(&work)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("--call-log"));

    let unknown = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["mcp", "--transport", "responses", "--allow-tool", "rm_rf"])
        .current_dir(&work)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("rm_rf"));

    let misplaced = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["mcp", "--call-log", "x.jsonl"])
        .current_dir(&work)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!misplaced.status.success());
    assert!(String::from_utf8_lossy(&misplaced.stderr).contains("--transport responses"));
}
