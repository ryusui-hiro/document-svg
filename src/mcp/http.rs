//! `docsvg mcp --transport http`: the MCP tools over Streamable HTTP.
//!
//! One endpoint, `/mcp`, as the Streamable HTTP transport of the Model
//! Context Protocol describes it: a client POSTs one JSON-RPC message (or a
//! batch) and gets the answer back as `application/json`. The server never
//! starts a stream of its own, so GET is answered 405, which the transport
//! allows. `initialize` opens a session whose id comes back in
//! `Mcp-Session-Id`; every later request must carry it, and DELETE ends it.
//!
//! It is opt-in and guarded, because a port is reachable by more than the
//! agent that started the server:
//!
//! - it binds a loopback address unless `allow_non_loopback` is set;
//! - every request needs `Authorization: Bearer <token>` (no way around it);
//! - a request whose `Origin` is not a loopback origin or one named in
//!   `allowed_origins` is refused, and so is a `Host` that is not a loopback
//!   name while the server is bound to loopback (DNS rebinding);
//! - the request head, the body, the time to send them and the number of
//!   connections at once are limited, and tool calls run one at a time, as
//!   they do over standard input and output;
//! - the tools, the folders and the library are those of the stdio server:
//!   both answer through the same dispatch and [`super::ToolPolicy`].
//!
//! It speaks plain HTTP/1.1 with `Connection: close`; put TLS in front of it
//! (or a tunnel that brings its own) if it is reached from elsewhere.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{KNOWN_VERSIONS, McpOptions, Server};

/// The address `docsvg mcp --transport http` listens on unless told.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:8765";
/// The one path the server answers.
pub const ENDPOINT: &str = "/mcp";
/// The largest request body read by default.
pub const DEFAULT_MAX_BODY: usize = 16 * 1024 * 1024;
/// The largest request body that may be allowed, as over standard input.
pub const MAX_BODY_LIMIT: usize = super::MAX_LINE_BYTES;
/// Connections served at once by default; more are answered 503.
pub const DEFAULT_MAX_CONNECTIONS: usize = 4;
/// The shortest bearer token accepted.
pub const MIN_TOKEN_CHARS: usize = 16;

const MAX_HEAD_BYTES: usize = 16 * 1024;
const MAX_HEADERS: usize = 64;
/// The time a client has to send a whole request.
const REQUEST_DEADLINE: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// Sessions kept; the one used longest ago is dropped for a new one.
const MAX_SESSIONS: usize = 64;

/// How the HTTP server listens and whom it answers.
#[derive(Clone, Debug)]
pub struct HttpOptions {
    pub listen: SocketAddr,
    /// Allow an address other than loopback (`--allow-non-loopback`).
    pub allow_non_loopback: bool,
    /// The bearer token every request must carry.
    pub token: String,
    /// Origins allowed besides loopback ones, such as `https://app.example`.
    pub allowed_origins: Vec<String>,
    /// The largest request body, in bytes.
    pub max_body: usize,
    /// Connections served at once.
    pub max_connections: usize,
}

impl HttpOptions {
    /// Options with the default limits.
    pub fn new(listen: SocketAddr, token: impl Into<String>) -> Self {
        Self {
            listen,
            allow_non_loopback: false,
            token: token.into(),
            allowed_origins: Vec::new(),
            max_body: DEFAULT_MAX_BODY,
            max_connections: DEFAULT_MAX_CONNECTIONS,
        }
    }
}

/// A new random bearer token: 32 bytes from the operating system, as hex.
pub fn new_token() -> crate::Result<String> {
    random_hex(32)
}

fn random_hex(bytes: usize) -> crate::Result<String> {
    let mut buffer = vec![0u8; bytes];
    getrandom::fill(&mut buffer).map_err(|problem| {
        crate::Error::Io(std::io::Error::other(format!(
            "the operating system gave no random bytes: {problem}"
        )))
    })?;
    Ok(buffer.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// A bound server, ready to [`run`](HttpServer::run).
pub struct HttpServer {
    listener: TcpListener,
    state: Arc<State>,
}

struct State {
    server: Server,
    /// Tool calls run one at a time: the library is not made for writers
    /// in parallel, and over standard input they run in turn too.
    dispatch: Mutex<()>,
    http: HttpOptions,
    sessions: Mutex<HashMap<String, u64>>,
    clock: AtomicU64,
    active: AtomicUsize,
    loopback: bool,
}

/// Bind the address in `http` for the tools of `mcp`.
pub fn bind(mcp: &McpOptions, http: HttpOptions) -> crate::Result<HttpServer> {
    let loopback = http.listen.ip().is_loopback();
    if !loopback && !http.allow_non_loopback {
        return Err(crate::Error::InvalidInput(format!(
            "{} is not a loopback address; docsvg mcp listens on 127.0.0.1 or ::1 unless --allow-non-loopback is given",
            http.listen
        )));
    }
    if http.token.trim().chars().count() < MIN_TOKEN_CHARS {
        return Err(crate::Error::InvalidInput(format!(
            "the bearer token must be at least {MIN_TOKEN_CHARS} characters"
        )));
    }
    if http.max_body == 0 || http.max_body > MAX_BODY_LIMIT {
        return Err(crate::Error::InvalidInput(format!(
            "the body limit must be between 1 and {MAX_BODY_LIMIT} bytes"
        )));
    }
    if http.max_connections == 0 || http.max_connections > 256 {
        return Err(crate::Error::InvalidInput(
            "the connection limit must be between 1 and 256".into(),
        ));
    }
    let listener = TcpListener::bind(http.listen)?;
    let mut http = http;
    http.token = http.token.trim().to_owned();
    Ok(HttpServer {
        listener,
        state: Arc::new(State {
            server: Server::new(mcp),
            dispatch: Mutex::new(()),
            http,
            sessions: Mutex::new(HashMap::new()),
            clock: AtomicU64::new(0),
            active: AtomicUsize::new(0),
            loopback,
        }),
    })
}

impl HttpServer {
    /// The address bound, with the port chosen when 0 was asked for.
    pub fn local_addr(&self) -> crate::Result<SocketAddr> {
        Ok(self.listener.local_addr()?)
    }

    /// The endpoint's URL.
    pub fn url(&self) -> crate::Result<String> {
        Ok(format!("http://{}{ENDPOINT}", self.local_addr()?))
    }

    /// Answer connections until the process ends.
    pub fn run(self) -> crate::Result<()> {
        for stream in self.listener.incoming() {
            let Ok(stream) = stream else { continue };
            let state = Arc::clone(&self.state);
            if state.active.fetch_add(1, Ordering::SeqCst) >= state.http.max_connections {
                state.active.fetch_sub(1, Ordering::SeqCst);
                busy(stream);
                continue;
            }
            std::thread::spawn(move || connection(&state, stream));
        }
        Ok(())
    }
}

/// Turn away a connection over the limit without reading it.
fn busy(mut stream: TcpStream) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let response =
        Response::error(503, "too many connections at once; try again").header("Retry-After", "1");
    let _ = stream.write_all(&response.bytes());
    close(&stream, Duration::from_millis(100));
}

/// End a connection after the response: stop writing, then read and drop
/// what the client still sends for a moment, so closing with unread bytes
/// does not reset the connection before the client has read the answer.
fn close(stream: &TcpStream, linger: Duration) {
    let _ = stream.shutdown(Shutdown::Write);
    let until = Instant::now() + linger;
    let mut sink = [0u8; 8192];
    let mut drained = 0usize;
    while drained < 1024 * 1024 {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || stream.set_read_timeout(Some(left)).is_err() {
            break;
        }
        match (&mut &*stream).read(&mut sink) {
            Ok(0) | Err(_) => break,
            Ok(read) => drained += read,
        }
    }
}

fn connection(state: &State, mut stream: TcpStream) {
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let response = match read_request(&stream, state.http.max_body) {
        Ok(request) => state.respond(&request),
        Err(response) => response,
    };
    let _ = stream.write_all(&response.bytes());
    let _ = stream.flush();
    // The slot is free before the client sees the connection close, so a
    // client that waits for the close can connect again at once.
    state.active.fetch_sub(1, Ordering::SeqCst);
    close(&stream, Duration::from_secs(1));
}

/// A request as read off the wire.
#[derive(Debug, Default)]
pub(super) struct Request {
    pub method: String,
    pub target: String,
    /// Header names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// A response to write.
#[derive(Debug)]
pub(super) struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    fn json(status: u16, body: &Value) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: serde_json::to_vec(body).unwrap_or_default(),
        }
    }

    /// A refusal with a JSON-RPC error body, as the transport's examples do.
    fn error(status: u16, message: &str) -> Self {
        Self::json(
            status,
            &json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32600, "message": message}}),
        )
    }

    fn empty(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    fn bytes(&self) -> Vec<u8> {
        let mut head = format!("HTTP/1.1 {} {}\r\n", self.status, reason(self.status));
        for (name, value) in &self.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str(&format!(
            "Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            self.body.len()
        ));
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(&self.body);
        bytes
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        431 => "Request Header Fields Too Large",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

/// Reads from a socket until a deadline for the whole request.
struct Deadline<'a> {
    stream: &'a TcpStream,
    until: Instant,
}

impl Read for Deadline<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        (&mut &*self.stream).read(buffer)
    }
}

fn timed_out(problem: &std::io::Error) -> bool {
    matches!(
        problem.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    )
}

fn read_request(stream: &TcpStream, max_body: usize) -> Result<Request, Response> {
    let deadline = Deadline {
        stream,
        until: Instant::now() + REQUEST_DEADLINE,
    };
    let mut reader = BufReader::new(deadline);
    let mut head_bytes = 0;
    let mut lines = Vec::new();
    loop {
        let mut line = Vec::new();
        let read = (&mut reader)
            .take((MAX_HEAD_BYTES - head_bytes + 1) as u64)
            .read_until(b'\n', &mut line)
            .map_err(|problem| {
                if timed_out(&problem) {
                    Response::error(408, "the request took too long to arrive")
                } else {
                    Response::error(400, "the request could not be read")
                }
            })?;
        head_bytes += read;
        if head_bytes > MAX_HEAD_BYTES {
            return Err(Response::error(431, "the request head is too large"));
        }
        if read == 0 || !line.ends_with(b"\n") {
            return Err(Response::error(400, "the request ended early"));
        }
        let line = String::from_utf8(line)
            .map_err(|_| Response::error(400, "the request head is not UTF-8"))?;
        let line = line.trim_end_matches(['\r', '\n']).to_owned();
        if line.is_empty() {
            if lines.is_empty() {
                continue;
            }
            break;
        }
        if lines.len() > MAX_HEADERS {
            return Err(Response::error(431, "the request has too many headers"));
        }
        lines.push(line);
    }
    let mut request = parse_head(&lines)?;
    if request.header("transfer-encoding").is_some() {
        return Err(Response::error(
            501,
            "chunked request bodies are not supported; send Content-Length",
        ));
    }
    let lengths: Vec<&str> = request
        .headers
        .iter()
        .filter(|(name, _)| name == "content-length")
        .map(|(_, value)| value.as_str())
        .collect();
    let length = match lengths.as_slice() {
        [] => 0,
        [one] => one
            .parse::<usize>()
            .map_err(|_| Response::error(400, "Content-Length is not a number"))?,
        _ => return Err(Response::error(400, "Content-Length is given twice")),
    };
    if request.method == "POST" && lengths.is_empty() {
        return Err(Response::error(411, "a POST needs Content-Length"));
    }
    if length > max_body {
        return Err(Response::error(
            413,
            &format!("the body is {length} bytes; this server reads at most {max_body}"),
        ));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).map_err(|problem| {
        if timed_out(&problem) {
            Response::error(408, "the request took too long to arrive")
        } else {
            Response::error(400, "the body is shorter than Content-Length")
        }
    })?;
    request.body = body;
    Ok(request)
}

pub(super) fn parse_head(lines: &[String]) -> Result<Request, Response> {
    let (first, rest) = lines
        .split_first()
        .ok_or_else(|| Response::error(400, "the request is empty"))?;
    let mut parts = first.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Response::error(400, "the request line is malformed"));
    };
    if !version.starts_with("HTTP/1.") {
        return Err(Response::error(400, "only HTTP/1.x is spoken here"));
    }
    let mut headers = Vec::with_capacity(rest.len());
    for line in rest {
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| Response::error(400, "a header has no colon"))?;
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Err(Response::error(400, "a header name is malformed"));
        }
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
    Ok(Request {
        method: method.to_owned(),
        target: target.to_owned(),
        headers,
        body: Vec::new(),
    })
}

/// Whether two strings are equal, taking as long whatever their content.
fn same_secret(left: &[u8], right: &[u8]) -> bool {
    let mut difference = left.len() ^ right.len();
    for (index, byte) in left.iter().enumerate() {
        let other = right.get(index % right.len().max(1)).copied().unwrap_or(0);
        difference |= usize::from(byte ^ other);
    }
    difference == 0
}

/// `host` (a Host header, or the authority of an Origin) without its port.
fn host_name(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("");
    }
    match host.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => host,
    }
}

fn is_loopback_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("localhost")
        || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

impl State {
    pub(super) fn respond(&self, request: &Request) -> Response {
        if let Some(refusal) = self.guard(request) {
            return refusal;
        }
        let path = request.target.split('?').next().unwrap_or("");
        if path != ENDPOINT {
            return Response::error(404, &format!("the MCP endpoint is {ENDPOINT}"));
        }
        if let Some(version) = request.header("mcp-protocol-version")
            && !KNOWN_VERSIONS.contains(&version)
        {
            return Response::error(
                400,
                &format!("MCP-Protocol-Version {version} is not one this server speaks"),
            );
        }
        match request.method.as_str() {
            "POST" => self.post(request),
            "DELETE" => match request.header("mcp-session-id") {
                None => Response::error(400, "DELETE needs Mcp-Session-Id"),
                Some(id) => {
                    let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
                    match sessions.remove(id) {
                        Some(_) => Response::empty(204),
                        None => Response::error(404, "no such session"),
                    }
                }
            },
            // The server never starts a stream, which the transport allows.
            _ => Response::error(405, "this endpoint takes POST and DELETE")
                .header("Allow", "POST, DELETE"),
        }
    }

    /// Origin, Host and the bearer token, before anything else is read.
    fn guard(&self, request: &Request) -> Option<Response> {
        if let Some(origin) = request.header("origin") {
            let named = self
                .http
                .allowed_origins
                .iter()
                .any(|allowed| allowed.trim_end_matches('/') == origin);
            let local = ["http://", "https://"]
                .iter()
                .filter_map(|scheme| origin.strip_prefix(scheme))
                .any(|authority| {
                    !authority.contains('/') && is_loopback_name(host_name(authority))
                });
            if !named && !local {
                return Some(Response::error(
                    403,
                    &format!(
                        "requests from {origin} are refused; start the server with --allow-origin to allow it"
                    ),
                ));
            }
        }
        if self.loopback {
            let host = request.header("host").unwrap_or("");
            if !is_loopback_name(host_name(host)) {
                return Some(Response::error(
                    403,
                    "the Host header must name this computer (localhost, 127.0.0.1 or ::1)",
                ));
            }
        }
        let token = request
            .header("authorization")
            .and_then(|value| {
                let (scheme, token) = value.split_once(' ')?;
                scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
            })
            .unwrap_or("");
        if token.is_empty() || !same_secret(token.as_bytes(), self.http.token.as_bytes()) {
            return Some(
                Response::error(401, "a valid bearer token is required")
                    .header("WWW-Authenticate", "Bearer realm=\"docsvg\""),
            );
        }
        None
    }

    fn post(&self, request: &Request) -> Response {
        let content_type = request.header("content-type").unwrap_or("");
        let media = content_type.split(';').next().unwrap_or("").trim();
        if !media.eq_ignore_ascii_case("application/json") {
            return Response::error(415, "the body must be application/json");
        }
        if let Some(accept) = request.header("accept") {
            let takes_json = accept.split(',').any(|item| {
                let media = item.split(';').next().unwrap_or("").trim();
                ["application/json", "application/*", "*/*"]
                    .iter()
                    .any(|wanted| media.eq_ignore_ascii_case(wanted))
            });
            if !takes_json {
                return Response::error(406, "this server answers with application/json");
            }
        }
        let message: Value = match serde_json::from_slice(&request.body) {
            Ok(message) => message,
            Err(problem) => {
                return Response::json(
                    400,
                    &super::error(Value::Null, -32700, &format!("parse error: {problem}")),
                );
            }
        };
        let initializes = |item: &Value| item["method"] == "initialize";
        let session = match &message {
            Value::Array(batch) if batch.iter().any(initializes) => {
                return Response::error(400, "initialize cannot be part of a batch");
            }
            Value::Array(batch) if batch.is_empty() => {
                return Response::json(400, &super::error(Value::Null, -32600, "empty batch"));
            }
            single if initializes(single) => None,
            _ => match request.header("mcp-session-id") {
                None => {
                    return Response::error(
                        400,
                        "Mcp-Session-Id is required; send initialize first",
                    );
                }
                Some(id) if !self.touch(id) => {
                    return Response::error(404, "no such session; send initialize again");
                }
                Some(id) => Some(id.to_owned()),
            },
        };
        let batch = message.is_array();
        let replies: Vec<Value> = {
            let _turn = self.dispatch.lock().unwrap_or_else(|e| e.into_inner());
            match message {
                Value::Array(batch) => batch
                    .into_iter()
                    .filter_map(|item| self.server.handle(item))
                    .collect(),
                single => self.server.handle(single).into_iter().collect(),
            }
        };
        let mut response = if replies.is_empty() {
            // Only notifications or responses: accepted, nothing to say.
            Response::empty(202)
        } else if batch {
            Response::json(200, &Value::Array(replies))
        } else {
            Response::json(200, &replies[0])
        };
        if session.is_none() {
            let initialized = response.status == 200
                && serde_json::from_slice::<Value>(&response.body)
                    .is_ok_and(|reply| reply.get("result").is_some());
            if initialized {
                match self.open_session() {
                    Ok(id) => response = response.header("Mcp-Session-Id", &id),
                    Err(problem) => {
                        return Response::error(503, &format!("no session id: {problem}"));
                    }
                }
            }
        }
        response
    }

    fn open_session(&self) -> crate::Result<String> {
        let id = random_hex(16)?;
        let now = self.clock.fetch_add(1, Ordering::SeqCst);
        let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if sessions.len() >= MAX_SESSIONS
            && let Some(oldest) = sessions
                .iter()
                .min_by_key(|(_, used)| **used)
                .map(|(id, _)| id.clone())
        {
            sessions.remove(&oldest);
        }
        sessions.insert(id.clone(), now);
        Ok(id)
    }

    /// Whether session `id` is open, marking it used.
    fn touch(&self, id: &str) -> bool {
        let now = self.clock.fetch_add(1, Ordering::SeqCst);
        let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        match sessions.get_mut(id) {
            Some(used) => {
                *used = now;
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ConvertOptions;
    use crate::library::Library;

    const TOKEN: &str = "0123456789abcdef0123";

    fn state(folder: &std::path::Path) -> State {
        State {
            server: Server::new(&McpOptions {
                roots: vec![folder.to_path_buf()],
                library: Library::open(folder.join("library")),
                convert: ConvertOptions::default(),
                policy: super::super::ToolPolicy::default(),
            }),
            dispatch: Mutex::new(()),
            http: HttpOptions::new("127.0.0.1:0".parse().unwrap(), TOKEN),
            sessions: Mutex::new(HashMap::new()),
            clock: AtomicU64::new(0),
            active: AtomicUsize::new(0),
            loopback: true,
        }
    }

    fn post(body: &Value, extra: &[(&str, &str)]) -> Request {
        let mut headers = vec![
            ("host".to_owned(), "127.0.0.1:8765".to_owned()),
            ("authorization".to_owned(), format!("Bearer {TOKEN}")),
            ("content-type".to_owned(), "application/json".to_owned()),
            (
                "accept".to_owned(),
                "application/json, text/event-stream".to_owned(),
            ),
        ];
        for (name, value) in extra {
            headers.retain(|(key, _)| key != name);
            headers.push(((*name).to_owned(), (*value).to_owned()));
        }
        Request {
            method: "POST".into(),
            target: ENDPOINT.into(),
            headers,
            body: serde_json::to_vec(body).unwrap(),
        }
    }

    fn header<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
        response
            .headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn initialize() -> Value {
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
               "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                          "clientInfo": {"name": "t", "version": "1"}}})
    }

    #[test]
    fn sessions_open_with_initialize_and_end_with_delete() {
        let folder = tempfile::tempdir().unwrap();
        let state = state(folder.path());
        let opened = state.respond(&post(&initialize(), &[]));
        assert_eq!(opened.status, 200);
        let id = header(&opened, "Mcp-Session-Id").unwrap().to_owned();
        assert_eq!(id.len(), 32);

        let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
        assert_eq!(state.respond(&post(&list, &[])).status, 400);
        assert_eq!(
            state
                .respond(&post(&list, &[("mcp-session-id", "nope")]))
                .status,
            404
        );
        let listed = state.respond(&post(&list, &[("mcp-session-id", &id)]));
        assert_eq!(listed.status, 200);
        let reply: Value = serde_json::from_slice(&listed.body).unwrap();
        assert!(reply["result"]["tools"].as_array().unwrap().len() > 10);

        let notification = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        let accepted = state.respond(&post(&notification, &[("mcp-session-id", &id)]));
        assert_eq!(accepted.status, 202);
        assert!(accepted.body.is_empty());

        let batch = json!([list, {"jsonrpc": "2.0", "id": 3, "method": "ping"}]);
        let answered = state.respond(&post(&batch, &[("mcp-session-id", &id)]));
        let replies: Value = serde_json::from_slice(&answered.body).unwrap();
        assert_eq!(replies.as_array().unwrap().len(), 2);
        assert_eq!(
            state
                .respond(&post(&json!([initialize()]), &[("mcp-session-id", &id)]))
                .status,
            400
        );

        let mut delete = post(&Value::Null, &[("mcp-session-id", &id)]);
        delete.method = "DELETE".into();
        delete.body.clear();
        assert_eq!(state.respond(&delete).status, 204);
        assert_eq!(state.respond(&delete).status, 404);
        assert_eq!(
            state
                .respond(&post(&list, &[("mcp-session-id", &id)]))
                .status,
            404
        );
    }

    #[test]
    fn the_token_origin_and_host_are_checked_first() {
        let folder = tempfile::tempdir().unwrap();
        let state = state(folder.path());
        let mut anonymous = post(&initialize(), &[]);
        anonymous
            .headers
            .retain(|(name, _)| name != "authorization");
        let refused = state.respond(&anonymous);
        assert_eq!(refused.status, 401);
        assert!(header(&refused, "WWW-Authenticate").is_some());
        for wrong in [
            "Bearer 0123456789abcdef012",
            "Bearer 0123456789abcdef01234",
            "Basic 0123456789abcdef0123",
            "Bearer",
        ] {
            assert_eq!(
                state
                    .respond(&post(&initialize(), &[("authorization", wrong)]))
                    .status,
                401,
                "{wrong}"
            );
        }
        for origin in [
            "https://evil.example",
            "null",
            "http://localhost.evil.example",
        ] {
            assert_eq!(
                state
                    .respond(&post(&initialize(), &[("origin", origin)]))
                    .status,
                403,
                "{origin}"
            );
        }
        for origin in [
            "http://localhost:6274",
            "http://127.0.0.1",
            "http://[::1]:3000",
        ] {
            assert_eq!(
                state
                    .respond(&post(&initialize(), &[("origin", origin)]))
                    .status,
                200,
                "{origin}"
            );
        }
        assert_eq!(
            state
                .respond(&post(&initialize(), &[("host", "evil.example:8765")]))
                .status,
            403
        );
        assert_eq!(
            state
                .respond(&post(
                    &initialize(),
                    &[("mcp-protocol-version", "1999-01-01")]
                ))
                .status,
            400
        );
        assert_eq!(
            state
                .respond(&post(&initialize(), &[("content-type", "text/plain")]))
                .status,
            415
        );
        assert_eq!(
            state
                .respond(&post(&initialize(), &[("accept", "text/html")]))
                .status,
            406
        );
        let mut get = post(&initialize(), &[]);
        get.method = "GET".into();
        let refused = state.respond(&get);
        assert_eq!(refused.status, 405);
        assert_eq!(header(&refused, "Allow"), Some("POST, DELETE"));
        let mut elsewhere = post(&initialize(), &[]);
        elsewhere.target = "/other".into();
        assert_eq!(state.respond(&elsewhere).status, 404);
    }

    #[test]
    fn secrets_compare_whole() {
        assert!(same_secret(b"abc", b"abc"));
        assert!(!same_secret(b"abc", b"abd"));
        assert!(!same_secret(b"abc", b"abcd"));
        assert!(!same_secret(b"", b"abc"));
        assert!(!same_secret(b"abc", b""));
    }

    #[test]
    fn heads_are_parsed_strictly() {
        let lines = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
        let request = parse_head(&lines("POST /mcp HTTP/1.1\nHost: localhost\nX-A:  b ")).unwrap();
        assert_eq!(request.header("host"), Some("localhost"));
        assert_eq!(request.header("x-a"), Some("b"));
        assert!(parse_head(&lines("POST /mcp\nHost: x")).is_err());
        assert!(parse_head(&lines("POST /mcp HTTP/2\nHost: x")).is_err());
        assert!(parse_head(&lines("POST /mcp HTTP/1.1\nBad header")).is_err());
        assert_eq!(host_name("[::1]:80"), "::1");
        assert_eq!(host_name("localhost:8765"), "localhost");
        assert_eq!(host_name("127.0.0.1"), "127.0.0.1");
    }

    #[test]
    fn binding_elsewhere_than_loopback_needs_the_flag() {
        let folder = tempfile::tempdir().unwrap();
        let mcp = McpOptions {
            roots: vec![folder.path().to_path_buf()],
            library: Library::open(folder.path().join("library")),
            convert: ConvertOptions::default(),
            policy: super::super::ToolPolicy::default(),
        };
        let open = HttpOptions::new("0.0.0.0:0".parse().unwrap(), TOKEN);
        let refused = bind(&mcp, open).err().unwrap().to_string();
        assert!(refused.contains("--allow-non-loopback"), "{refused}");
        let short = HttpOptions::new("127.0.0.1:0".parse().unwrap(), "short");
        assert!(bind(&mcp, short).is_err());
        let fine = bind(
            &mcp,
            HttpOptions::new("127.0.0.1:0".parse().unwrap(), TOKEN),
        )
        .unwrap();
        assert!(fine.url().unwrap().ends_with("/mcp"));
        assert_ne!(new_token().unwrap(), new_token().unwrap());
    }
}
