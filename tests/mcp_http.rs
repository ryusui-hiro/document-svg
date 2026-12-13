//! `docsvg mcp --transport http`: the same answers as over standard input
//! and output, behind a loopback address, a bearer token and limits.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

const TOKEN: &str = "test-token-0123456789abcdef";

fn repository() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// A server on a port of its own choosing, stopped when dropped.
struct Server {
    child: Child,
    address: String,
}

impl Server {
    fn start(work: &Path, library: &Path, extra: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_docsvg"))
            .args([
                "mcp",
                "--transport",
                "http",
                "--listen",
                "127.0.0.1:0",
                "--library",
            ])
            .arg(library)
            .args(extra)
            .current_dir(work)
            .env("DOCSVG_MCP_TOKEN", TOKEN)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stderr = BufReader::new(child.stderr.take().unwrap());
        let mut line = String::new();
        stderr.read_line(&mut line).unwrap();
        let url = line
            .trim()
            .strip_prefix("docsvg mcp: Streamable HTTP at ")
            .unwrap_or_else(|| panic!("{line:?}"));
        assert!(!line.contains(TOKEN), "a given token is not printed");
        let address = url
            .strip_prefix("http://")
            .unwrap()
            .strip_suffix("/mcp")
            .unwrap()
            .to_owned();
        assert!(address.starts_with("127.0.0.1:"));
        Self { child, address }
    }

    /// Send raw request bytes and read the whole answer.
    fn raw(&self, request: &[u8]) -> (u16, Vec<(String, String)>, Vec<u8>) {
        let mut stream = TcpStream::connect(&self.address).unwrap();
        stream.write_all(request).unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).unwrap();
        let split = answer
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .unwrap_or_else(|| panic!("{}", String::from_utf8_lossy(&answer)));
        let head = String::from_utf8(answer[..split].to_vec()).unwrap();
        let mut lines = head.lines();
        let status = lines
            .next()
            .unwrap()
            .split(' ')
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let headers = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
            .collect();
        (status, headers, answer[split + 4..].to_vec())
    }

    fn request(
        &self,
        method: &str,
        body: Option<&Value>,
        headers: &[(&str, &str)],
    ) -> (u16, Vec<(String, String)>, Vec<u8>) {
        let body = body.map(|body| body.to_string()).unwrap_or_default();
        let mut text = format!(
            "{method} /mcp HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n",
            self.address,
            body.len()
        );
        for (name, value) in headers {
            text.push_str(&format!("{name}: {value}\r\n"));
        }
        text.push_str("\r\n");
        text.push_str(&body);
        self.raw(text.as_bytes())
    }

    fn post(&self, body: &Value, session: Option<&str>) -> (u16, Vec<(String, String)>, Vec<u8>) {
        let bearer = format!("Bearer {TOKEN}");
        let mut headers = vec![("Authorization", bearer.as_str())];
        if let Some(session) = session {
            headers.push(("Mcp-Session-Id", session));
            headers.push(("MCP-Protocol-Version", "2025-06-18"));
        }
        self.request("POST", Some(body), &headers)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// The requests of the stdio session test, plus reads, pictures and escapes.
fn requests() -> Vec<Value> {
    let call = |id: u64, name: &str, arguments: Value| {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": name, "arguments": arguments}})
    };
    vec![
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
               "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                          "clientInfo": {"name": "test", "version": "1"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        call(
            3,
            "convert_document",
            json!({"input": "deck.pptx", "tags": ["q3"]}),
        ),
        call(4, "library_search", json!({"query": "q3"})),
        call(
            5,
            "read_pages",
            json!({"input": "deck.pptx", "pages": "2", "mode": "text"}),
        ),
        call(6, "check_svg", json!({"path": "pic.svg"})),
        call(7, "render_svg", json!({"path": "pic.svg"})),
        call(8, "check_svg", json!({"path": "../outside.svg"})),
        call(9, "check_svg", json!({"path": "sub/../../outside.svg"})),
        call(10, "check_svg", json!({"path": "link.svg"})),
        call(11, "no_such_tool", json!({})),
        json!({"jsonrpc": "2.0", "id": 12, "method": "nope"}),
    ]
}

/// A folder laid out for `requests`, and its paths as written and canonical.
fn workspace() -> (tempfile::TempDir, [String; 2]) {
    let folder = tempfile::tempdir().unwrap();
    let work = folder.path().join("work");
    std::fs::create_dir_all(work.join("sub")).unwrap();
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
    #[cfg(unix)]
    std::os::unix::fs::symlink(folder.path().join("outside.svg"), work.join("link.svg")).unwrap();
    #[cfg(not(unix))]
    std::fs::write(
        work.join("link.svg"),
        "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
    )
    .unwrap();
    let canonical = folder.path().canonicalize().unwrap().display().to_string();
    let written = folder.path().display().to_string();
    (folder, [canonical, written])
}

/// The two servers convert the same file a moment apart, so a library
/// entry's `converted_at` (whole seconds) can differ between them. The
/// value sits inside a tool's text, where its quotes are escaped once.
fn without_conversion_times(text: &str) -> String {
    const KEY: &str = r#"converted_at\": \""#;
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(KEY) {
        let start = at + KEY.len();
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find('\\').unwrap_or(rest.len());
        out.push_str("<TIME>");
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

fn normalized(replies: &[Value], folder: &[String; 2]) -> Vec<Value> {
    replies
        .iter()
        .map(|reply| {
            let text = folder.iter().fold(reply.to_string(), |text, path| {
                text.replace(path.as_str(), "<FOLDER>")
            });
            serde_json::from_str(&without_conversion_times(&text)).unwrap()
        })
        .collect()
}

#[test]
fn http_answers_as_stdio_does() {
    let requests = requests();

    let (stdio_folder, stdio_root) = workspace();
    let mut child = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["mcp", "--library"])
        .arg(stdio_folder.path().join("library"))
        .current_dir(stdio_folder.path().join("work"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        for request in &requests {
            writeln!(stdin, "{request}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    let stdio: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();

    let (http_folder, http_root) = workspace();
    let server = Server::start(
        &http_folder.path().join("work"),
        &http_folder.path().join("library"),
        &[],
    );
    let mut session = None;
    let mut http = Vec::new();
    for request in &requests {
        let (status, headers, body) = server.post(request, session.as_deref());
        if request.get("id").is_none() {
            assert_eq!(status, 202, "a notification is accepted");
            assert!(body.is_empty());
            continue;
        }
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        assert_eq!(header(&headers, "content-type"), Some("application/json"));
        if session.is_none() {
            session = header(&headers, "mcp-session-id").map(str::to_owned);
            assert!(session.is_some(), "initialize opens a session");
        }
        http.push(serde_json::from_slice::<Value>(&body).unwrap());
    }

    assert_eq!(stdio.len(), http.len());
    let stdio = normalized(&stdio, &stdio_root);
    let http = normalized(&http, &http_root);
    for (left, right) in stdio.iter().zip(&http) {
        assert_eq!(left, right, "request {}", left["id"]);
    }
    // What the answers say, so equal failures would not pass.
    let text = |reply: &Value| {
        reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert!(text(&http[2]).starts_with("Converted into entry "));
    assert!(text(&http[4]).contains("<page number=\"2\""));
    assert!(
        http[6]["result"]["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|part| part["type"] == "image")
    );
    // `..` out of the folder, and (on Unix) a symbolic link out of it.
    let escapes = if cfg!(unix) { 7..10 } else { 7..9 };
    for escape in &http[escapes] {
        assert_eq!(escape["result"]["isError"], true, "{escape}");
        assert!(text(escape).contains("outside the folders"), "{escape}");
    }
    assert_eq!(http[10]["result"]["isError"], true);
    assert_eq!(http[11]["error"]["code"], -32601);

    let session = session.unwrap();
    let (status, _, _) = server.request(
        "DELETE",
        None,
        &[
            ("Authorization", &format!("Bearer {TOKEN}")),
            ("Mcp-Session-Id", &session),
        ],
    );
    assert_eq!(status, 204);
    let (status, _, _) = server.post(&requests[2], Some(&session));
    assert_eq!(status, 404, "an ended session is gone");
}

#[test]
fn http_refuses_without_the_token_from_elsewhere_and_over_its_limits() {
    let (folder, _) = workspace();
    let work = folder.path().join("work");
    let library = folder.path().join("library");
    let server = Server::start(
        &work,
        &library,
        &[
            "--max-body",
            "4096",
            "--max-connections",
            "1",
            "--read-only",
        ],
    );
    let initialize = &requests()[0];

    let (status, headers, _) = server.request("POST", Some(initialize), &[]);
    assert_eq!(status, 401);
    assert!(header(&headers, "www-authenticate").is_some());
    let (status, _, _) = server.request(
        "POST",
        Some(initialize),
        &[("Authorization", "Bearer test-token-0123456789abcdeX")],
    );
    assert_eq!(status, 401);

    let bearer = format!("Bearer {TOKEN}");
    let (status, _, _) = server.request(
        "POST",
        Some(initialize),
        &[
            ("Authorization", &bearer),
            ("Origin", "https://evil.example"),
        ],
    );
    assert_eq!(status, 403);
    let rebinding = format!(
        "POST /mcp HTTP/1.1\r\nHost: evil.example\r\nAuthorization: {bearer}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{initialize}",
        initialize.to_string().len()
    );
    assert_eq!(server.raw(rebinding.as_bytes()).0, 403);

    let (status, headers, _) = server.request("GET", None, &[("Authorization", &bearer)]);
    assert_eq!(status, 405);
    assert_eq!(header(&headers, "allow"), Some("POST, DELETE"));

    let large =
        json!({"jsonrpc": "2.0", "id": 1, "method": "ping", "params": {"pad": "x".repeat(5000)}});
    assert_eq!(
        server
            .request("POST", Some(&large), &[("Authorization", &bearer)])
            .0,
        413
    );
    let chunked = format!(
        "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: {bearer}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"
    );
    assert_eq!(server.raw(chunked.as_bytes()).0, 501);

    // Read-only: a writing tool is not listed and not run.
    let (status, headers, body) = server.post(initialize, None);
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let session = header(&headers, "mcp-session-id").unwrap().to_owned();
    let (_, _, body) = server.post(&requests()[2], Some(&session));
    let listed: Value = serde_json::from_slice(&body).unwrap();
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"read_pages") && !names.contains(&"convert_document"));
    let (_, _, body) = server.post(&requests()[3], Some(&session));
    let refused: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(refused["result"]["isError"], true);
    assert!(!library.exists(), "nothing was converted");

    // One connection at a time: a second one is turned away while the
    // first is open.
    let idle = TcpStream::connect(&server.address).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(200));
    let (status, headers, _) = server.post(initialize, None);
    assert_eq!(status, 503);
    assert_eq!(header(&headers, "retry-after"), Some("1"));
    drop(idle);
}

#[test]
fn http_listens_on_loopback_only_unless_told() {
    let folder = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["mcp", "--transport", "http", "--listen", "0.0.0.0:0"])
        .current_dir(folder.path())
        .env("DOCSVG_MCP_TOKEN", TOKEN)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("--allow-non-loopback"), "{message}");

    let short = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["mcp", "--transport", "http", "--listen", "127.0.0.1:0"])
        .current_dir(folder.path())
        .env("DOCSVG_MCP_TOKEN", "short")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!short.status.success());

    let stdio_only = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["mcp", "--listen", "127.0.0.1:9"])
        .current_dir(folder.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        !stdio_only.status.success(),
        "--listen needs --transport http"
    );
}
