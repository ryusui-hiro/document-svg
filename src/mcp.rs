//! A Model Context Protocol server over standard input and output.
//!
//! `docsvg mcp` lets an agent (Claude Code, Codex, GitHub Copilot, or any
//! other MCP client) convert files, keep them in the library, read pages as
//! text or shrunk SVG within a token budget, check SVG it wrote, and look at
//! an SVG as a picture. It offers tools only, which is what every one of
//! those clients supports.
//!
//! The server reads and writes only inside the folders it is given
//! (`--root`, by default the folder it starts in) and the library. Agents
//! call tools without asking a person each time, so a path outside those
//! folders is refused rather than trusted.
//!
//! The same tools can also be served over Streamable HTTP on a loopback
//! address ([`http`]) or to an app that talks to the OpenAI Responses API as
//! function tools ([`responses`]). Both go through the dispatch below, so
//! the folders, the library and the [`ToolPolicy`] are the same everywhere.
//!
//! This file keeps the transport, the path checks every tool shares and the
//! dispatch: each tool's handler, schema and tests live in the file of its
//! group under `mcp/`, and `tools()` puts the schemas in their order.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::ConvertOptions;
use crate::library::Library;

/// The protocol version this server speaks unless the client asks for an
/// older one it also knows.
const PROTOCOL_VERSION: &str = "2025-06-18";
const KNOWN_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// The longest request line read, so a runaway client cannot exhaust memory.
const MAX_LINE_BYTES: usize = 64 * 1024 * 1024;

mod annotations;
mod capabilities;
mod documents;
mod generation;
pub mod http;
mod machines;
mod media;
mod policy;
mod recipes;
pub mod responses;
mod sessions;
mod svg;
mod visual;
mod workspace;

pub use policy::ToolPolicy;

/// Where the server may read and write.
#[derive(Clone, Debug)]
pub struct McpOptions {
    /// Folders inputs and outputs must be inside.
    pub roots: Vec<PathBuf>,
    pub library: Library,
    /// Conversion options for `convert_document`.
    pub convert: ConvertOptions,
    /// Which tools are offered, and whether results say how much they send.
    pub policy: ToolPolicy,
}

/// Serve requests from `input` until it closes, writing replies to `output`.
pub fn serve(
    options: &McpOptions,
    mut input: impl BufRead,
    mut output: impl Write,
) -> crate::Result<()> {
    let server = Server::new(options);
    let mut line = String::new();
    loop {
        line.clear();
        let read =
            std::io::Read::take(&mut input, MAX_LINE_BYTES as u64 + 1).read_line(&mut line)?;
        if read == 0 {
            return Ok(());
        }
        if line.len() > MAX_LINE_BYTES {
            reply(
                &mut output,
                &error(Value::Null, -32600, "request is too long"),
            )?;
            // Skip the rest of the oversized line.
            let mut rest = Vec::new();
            input.read_until(b'\n', &mut rest)?;
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(&line) {
            Ok(message) => message,
            Err(problem) => {
                reply(
                    &mut output,
                    &error(Value::Null, -32700, &format!("parse error: {problem}")),
                )?;
                continue;
            }
        };
        let replies: Vec<Value> = match message {
            Value::Array(batch) => batch
                .into_iter()
                .filter_map(|item| server.handle(item))
                .collect(),
            single => server.handle(single).into_iter().collect(),
        };
        for answer in replies {
            reply(&mut output, &answer)?;
        }
    }
}

fn reply(output: &mut impl Write, message: &Value) -> crate::Result<()> {
    let mut text = serde_json::to_string(message)?;
    text.push('\n');
    output.write_all(text.as_bytes())?;
    output.flush()?;
    Ok(())
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

struct Server {
    roots: Vec<PathBuf>,
    options: McpOptions,
}

impl Server {
    fn new(options: &McpOptions) -> Self {
        let roots = options
            .roots
            .iter()
            .filter_map(|root| root.canonicalize().ok())
            .collect();
        Server {
            roots,
            options: options.clone(),
        }
    }

    /// Answer one message; notifications get no answer.
    fn handle(&self, message: Value) -> Option<Value> {
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let id = id?;
        let result = match method {
            "initialize" => {
                let asked = params["protocolVersion"]
                    .as_str()
                    .unwrap_or(PROTOCOL_VERSION);
                let version = if KNOWN_VERSIONS.contains(&asked) {
                    asked
                } else {
                    PROTOCOL_VERSION
                };
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "docsvg", "title": "document-svg", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": INSTRUCTIONS,
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": self.options.policy.offered(tools())})),
            "tools/call" => Ok(self
                .options
                .policy
                .call(&params, |params| self.call(params))),
            _ => Err((-32601, format!("method not found: {method}"))),
        };
        Some(match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => error(id, code, &message),
        })
    }

    /// Run a tool. Failures are tool results with `isError`, so the model
    /// sees them and can try again, rather than protocol errors.
    fn call(&self, params: &Value) -> Value {
        let name = params["name"].as_str().unwrap_or("");
        let arguments = &params["arguments"];
        let outcome = match name {
            "convert_document" => self.convert_document(arguments),
            "read_pages" => self.read_pages(arguments),
            "check_svg" => self.check(arguments),
            "render_svg" => self.render(arguments),
            "play_media" => self.play_media(arguments),
            "animate_svg" => self.animate_svg(arguments),
            "read_motion_video" => self.read_motion_video(arguments),
            "layered_asset" => self.layered_asset(arguments),
            "library_search" => self.library_search(arguments),
            "web_page" => self.web_page(arguments),
            "index_document" => self.index_document(arguments),
            "validate_annotations" => self.validate_annotations(arguments),
            "resolve_annotations" => self.resolve_annotations(arguments),
            "hit_test" => self.hit_test(arguments),
            "draw_annotations" => self.draw_annotations(arguments),
            "reanchor_annotations" => self.reanchor_annotations(arguments),
            "verify_answer" => self.verify_answer(arguments),
            "compare_annotations" => self.compare_annotations(arguments),
            "evaluate_bindings" => self.evaluate_bindings(arguments),
            "read_session" => self.read_session(arguments),
            "validate_session" => self.validate_session(arguments),
            "compose_visual" => self.compose_visual(arguments),
            "workspace_render" => self.workspace_render(arguments),
            "workspace_query" => self.workspace_query(arguments),
            "workspace_apply" => self.workspace_apply(arguments),
            "render_template" => self.render_template(arguments),
            "validate_recipe" => self.validate_recipe(arguments),
            "plan_recipe" => self.plan_recipe(arguments),
            "validate_work_card" => self.validate_work_card(arguments),
            "fabricate_profile" => self.fabricate(arguments),
            "simtest" => self.simtest(arguments),
            "counterexample" => self.counterexample(arguments),
            "firmware_trace" => self.firmware_trace(arguments),
            "kernel_eval" => self.kernel_eval(arguments),
            "spatial_map" => self.spatial_map(arguments),
            "plan_work" => self.plan_work(arguments),
            "validate_action_sketch" => self.validate_action_sketch(arguments),
            "capabilities" => capabilities::capabilities(arguments),
            "condition_export" => self.condition_export(arguments),
            "condition_composite" => self.condition_composite(arguments),
            _ => Err(format!("unknown tool {name:?}")),
        };
        match outcome {
            Ok(content) => json!({"content": content, "isError": false}),
            Err(message) => {
                json!({"content": [{"type": "text", "text": message}], "isError": true})
            }
        }
    }

    /// `path` made absolute and checked to be inside a root or the library.
    fn allowed(&self, path: &str) -> Result<PathBuf, String> {
        if path.trim().is_empty() {
            return Err("a path is required".into());
        }
        let path = Path::new(path);
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            match self.roots.first() {
                Some(root) => root.join(path),
                None => return Err("the server has no folder to resolve relative paths in".into()),
            }
        };
        // A path that does not exist yet is checked through its parent.
        let resolved = absolute.canonicalize().or_else(|_| {
            let parent = absolute
                .parent()
                .ok_or(())?
                .canonicalize()
                .map_err(|_| ())?;
            Ok::<_, ()>(parent.join(absolute.file_name().ok_or(())?))
        });
        let resolved = resolved.map_err(|_| format!("{} does not exist", absolute.display()))?;
        let library = self.options.library.root().canonicalize().ok();
        let inside = self
            .roots
            .iter()
            .chain(library.as_ref())
            .any(|root| resolved.starts_with(root));
        if !inside {
            return Err(format!(
                "{} is outside the folders this server may use; start it with --root to allow more",
                resolved.display()
            ));
        }
        Ok(resolved)
    }

    /// A path, or a library entry id, as a folder or file to read.
    fn input(&self, value: &Value) -> Result<PathBuf, String> {
        let text = value.as_str().ok_or("input is required")?;
        let looks_like_id =
            (4..=16).contains(&text.len()) && text.chars().all(|c| c.is_ascii_hexdigit());
        if looks_like_id && let Ok(entry) = self.options.library.get(text) {
            return Ok(self.options.library.entry_dir(&entry.id));
        }
        self.allowed(text)
    }
}

/// Arguments shared by several tool groups.
impl Server {
    /// JSON given as `key` (an object, an array or JSON text) or as a file
    /// at `path_key` inside the roots.
    fn json_argument(&self, arguments: &Value, key: &str, path_key: &str) -> Result<Value, String> {
        match (&arguments[key], arguments[path_key].as_str()) {
            (Value::String(text), _) => serde_json::from_str(text)
                .map_err(|problem| format!("{key} is not JSON: {problem}")),
            (Value::Null, Some(path)) => {
                let path = self.allowed(path)?;
                let bytes = crate::convert::read_limited_file(&path, MAX_LINE_BYTES as u64, key)
                    .map_err(|problem| problem.to_string())?;
                serde_json::from_slice(&bytes)
                    .map_err(|problem| format!("{}: {problem}", path.display()))
            }
            (Value::Null, None) => Err(format!("give {key} or {path_key}")),
            (value, _) => Ok(value.clone()),
        }
    }
}

fn number_list(value: &Value) -> Vec<f64> {
    match value {
        Value::Array(list) => list.iter().filter_map(Value::as_f64).collect(),
        value => value.as_f64().into_iter().collect(),
    }
}

fn string_list(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
        Value::String(text) => text
            .split(',')
            .map(|tag| tag.trim().to_string())
            .filter(|tag| !tag.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

const INSTRUCTIONS: &str = "docsvg turns PDF, Office, drawing and diagram files into SVG pages. \
To read a document: convert_document, then read_pages with the id it returns (mode text is cheapest; \
mode both adds the drawing). Before converting, library_search may already have it. After writing \
SVG yourself, run check_svg and render_svg and fix what they show; to make a diagram for SVG, PNG, \
PDF and PPTX at once, write a visual spec and call compose_visual; to fill one design from rows of data at several sizes, render_template. To reason with a layout, \
keep a workspace: workspace_render to look, workspace_query to measure exactly, workspace_apply to change it on the revision you read. \
For SVG that moves or speaks, \
play_media shows frames at given seconds and when captions and sound happen. To make a still SVG move, write a motion document and use animate_svg to validate, draw frames and export it. \
read_motion_video answers a video reader from such an SVG without encoding a video: metadata, then frames of [start, end) at a chosen fps, size and crop with the interval's sound, \
and a model's timed findings as annotations for review, refused on another revision. \
For a picture split into layers (a layer document), layered_asset checks, previews, edits, extracts and exports it and says which layers stay pictures. \
To annotate a document: index_document gives page sizes, coordinate matrices and element ids; validate_annotations, \
resolve_annotations, hit_test, draw_annotations and reanchor_annotations check annotations without any model. \
verify_answer checks a grounded answer (claims with cited pages, quotes, element ids and boxes) on the document and \
drops evidence that is not where it is cited; supported means the text exists, not that the claim is true. \
compare_annotations matches several models' sidecars or grounded answers by place and returns agree, disagree, only_in, \
unresolved and set apart (another revision); nothing is decided by majority, and only disagree and only_in are queued for a person. \
evaluate_bindings shows recorded field observations on the equipment drawing elements a binding document names, \
with stale, missing, unreadable, unit-mismatched and unresolved points told apart from values, and lists re-observation requests. \
read_session and validate_session read and check an annotation session a host keeps, and dry-run commands on it without writing. \
An inspection recipe repeats a demonstrated check on documents of the same family: validate_recipe checks it, \
plan_recipe resolves its targets, compares and proposes annotations as a dry run; applying is left to docsvg recipe apply. \
validate_work_card checks a robot work card and says whether the evidence each step rests on still resolves on the documents as they are now; \
a stale card is blocked, never re-pointed, and nothing is sent to a robot. \
To turn an SVG layout into conditions for an image generation model, condition_export writes outline, mask and ID mask \
pictures with a manifest, and condition_composite puts protected text and logos back on a generated picture; \
whether the model follows the layout is not guaranteed. \
Conversion warnings mean the pages are approximate. \
fabricate_profile turns the closed outlines of an SVG or DXF drawing into a plate with \
through holes in real units (operation history, STL/OBJ mesh, DXF cutting profile, preview), each read back and \
checked; it refuses open or crossing outlines and an unknown scale instead of guessing. \
simtest checks a simulation test contract whose conditions come from SVG elements, runs it on a built-in fake \
kinematic adapter or judges a recorded trace, with pass, fail or unknown per expectation in virtual time. \
counterexample checks a specification that varies a simtest scene (shelf spacing, object placement, start, \
sensor dropout, noise, delay, speed) or generates its cases in memory, runs them on the fake adapter, counts pass, fail, \
invalid, excluded and incomplete, and shrinks each failure to a boundary; nothing is written. \
firmware_trace links SVG elements, an action log and firmware instruction traces of one run (exact operation ids \
first, then bounded time windows; ambiguous matches are not chosen) and answers element, operation, time and \
address/function/line queries; it refuses logs of another drawing revision or firmware build and runs nothing. \
spatial_map turns a calibrated SVG or DXF floor plan into a Nav2 occupancy map (PGM and YAML), a keepout mask and \
zones.json, with elements chosen by id, group or layer; it refuses a missing, stale or inaccurate calibration and \
never takes px as metres. No ROS is run. \
plan_work turns an SVG's lines and points into a checked work plan for a calibrated two-axis machine (trace, move, capture), \
with every operation tied to its element and segment; simulating, G-code and resuming runs are docsvg work. \
kernel_eval runs a plan that sweeps geometry kernels (curve flattening, simplification, path compaction, rendering) over \
SVG cases and returns quality against counted cost with Pareto fronts, compares a candidate kernel with a baseline \
(quality first) or attaches an external measurement trace; no CPU is measured and nothing is written. \
validate_action_sketch checks points, boxes and arrows drawn on a camera frame for a robot policy, reads an edited \
overlay SVG back as a patch and shows what a policy would be given; no model is run and nothing reaches a robot. \
capabilities says what each tool and runtime supports.";

fn tools() -> Value {
    let read_only = json!({"readOnlyHint": true, "openWorldHint": false});
    // Built on its own so the tool list stays within the macro recursion limit.
    let mut tools = json!([
        documents::convert_document_tool(),
        documents::read_pages_tool(&read_only),
        svg::check_svg_tool(&read_only),
        svg::render_svg_tool(&read_only),
        generation::layered_asset_tool(),
        recipes::work_card_tool(&read_only),
        documents::web_page_tool(),
        documents::library_search_tool(&read_only),
        capabilities::capabilities_tool(&read_only)
    ]);
    let list = tools.as_array_mut().expect("the tools are a list");
    let after_work_card = list
        .iter()
        .position(|tool| tool["name"] == "validate_work_card")
        .map_or(list.len(), |index| index + 1);
    for (offset, tool) in visual::tools().into_iter().enumerate() {
        list.insert(after_work_card + offset, tool);
    }
    list.extend(generation::tools());
    let after_render = list
        .iter()
        .position(|tool| tool["name"] == "render_svg")
        .map_or(list.len(), |index| index + 1);
    for (offset, tool) in media::tools(&read_only).into_iter().enumerate() {
        list.insert(after_render + offset, tool);
    }
    let after_library = list
        .iter()
        .position(|tool| tool["name"] == "library_search")
        .map_or(list.len(), |index| index + 1);
    for (offset, tool) in annotations::tools(&read_only).into_iter().enumerate() {
        list.insert(after_library + offset, tool);
    }
    let after_reanchor = list
        .iter()
        .position(|tool| tool["name"] == "reanchor_annotations")
        .map_or(list.len(), |index| index + 1);
    list.insert(after_reanchor, recipes::verify_answer_tool(&read_only));
    list.insert(
        after_reanchor + 1,
        recipes::compare_annotations_tool(&read_only),
    );
    let after_compare = list
        .iter()
        .position(|tool| tool["name"] == "compare_annotations")
        .map_or(list.len(), |index| index + 1);
    for (offset, tool) in sessions::tools(&read_only).into_iter().enumerate() {
        list.insert(after_compare + offset, tool);
    }
    let after_session = list
        .iter()
        .position(|tool| tool["name"] == "validate_session")
        .map_or(list.len(), |index| index + 1);
    for (offset, tool) in recipes::tools(&read_only).into_iter().enumerate() {
        list.insert(after_session + offset, tool);
    }
    let after_plan_recipe = list
        .iter()
        .position(|tool| tool["name"] == "plan_recipe")
        .map_or(list.len(), |index| index + 1);
    for (offset, tool) in machines::tools(&read_only).into_iter().enumerate() {
        list.insert(after_plan_recipe + offset, tool);
    }
    let after_spatial = list
        .iter()
        .position(|tool| tool["name"] == "spatial_map")
        .map_or(list.len(), |index| index + 1);
    list.insert(after_spatial, machines::plan_work_tool(&read_only));
    list.insert(after_spatial + 1, recipes::action_sketch_tool(&read_only));
    let after = list
        .iter()
        .position(|tool| tool["name"] == "compose_visual")
        .map_or(list.len(), |index| index + 1);
    for (offset, tool) in workspace::tools(&read_only).into_iter().enumerate() {
        list.insert(after + offset, tool);
    }
    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn session(root: &Path, library: &Path, requests: &[Value]) -> Vec<Value> {
        let input: String = requests
            .iter()
            .map(|request| format!("{request}\n"))
            .collect();
        let mut output = Vec::new();
        serve(
            &McpOptions {
                roots: vec![root.to_path_buf()],
                library: Library::open(library),
                convert: ConvertOptions::default(),
                policy: ToolPolicy::default(),
            },
            input.as_bytes(),
            &mut output,
        )
        .unwrap();
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    pub(super) fn call(id: u64, name: &str, arguments: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": name, "arguments": arguments}})
    }

    /// The tool list is what every client is shown, so moving a tool to
    /// another file must not change one byte of it. When a tool or a schema
    /// is changed on purpose, update the length and the digest here.
    #[test]
    fn the_tool_list_is_byte_for_byte_the_pinned_one() {
        use sha2::{Digest, Sha256};
        let text = serde_json::to_string(&tools()).unwrap();
        let digest: String = Sha256::digest(text.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(
            (text.len(), digest.as_str()),
            (
                63248,
                "424470b8915bcb041de36fe590ff978f5b3601a7a2efcb6ba24b56f264192c4d"
            ),
            "tools/list changed; if that was intended, pin the new length and SHA-256"
        );
    }

    #[test]
    fn handshake_lists_tools_and_ignores_notifications() {
        let folder = tempfile::tempdir().unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                       "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}}),
                json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
                json!({"jsonrpc": "2.0", "id": 3, "method": "nope"}),
            ],
        );
        assert_eq!(replies.len(), 3);
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-03-26");
        let names: Vec<_> = replies[1]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            [
                "convert_document",
                "read_pages",
                "check_svg",
                "render_svg",
                "play_media",
                "animate_svg",
                "read_motion_video",
                "layered_asset",
                "validate_work_card",
                "compose_visual",
                "workspace_render",
                "workspace_query",
                "workspace_apply",
                "render_template",
                "web_page",
                "library_search",
                "index_document",
                "validate_annotations",
                "resolve_annotations",
                "hit_test",
                "draw_annotations",
                "reanchor_annotations",
                "verify_answer",
                "compare_annotations",
                "evaluate_bindings",
                "read_session",
                "validate_session",
                "validate_recipe",
                "plan_recipe",
                "fabricate_profile",
                "simtest",
                "counterexample",
                "firmware_trace",
                "kernel_eval",
                "spatial_map",
                "plan_work",
                "validate_action_sketch",
                "capabilities",
                "condition_export",
                "condition_composite"
            ]
        );
        assert_eq!(replies[2]["error"]["code"], -32601);
    }

    #[test]
    fn paths_outside_the_roots_are_refused() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("work");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(folder.path().join("secret.svg"), "<svg/>").unwrap();
        let replies = session(
            &root,
            &folder.path().join("library"),
            &[
                call(1, "check_svg", json!({"path": "../secret.svg"})),
                call(
                    2,
                    "convert_document",
                    json!({"input": folder.path().join("secret.svg")}),
                ),
                call(3, "no_such_tool", json!({})),
            ],
        );
        for reply in &replies {
            assert_eq!(reply["result"]["isError"], true, "{reply}");
        }
        assert!(
            replies[0]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("outside the folders")
        );
    }

    pub(super) fn session_replies(root: &Path, requests: &[Value]) -> Vec<Value> {
        session(root, &root.join("library"), requests)
    }

    #[test]
    fn bad_json_gets_a_parse_error() {
        let mut output = Vec::new();
        serve(
            &McpOptions {
                roots: Vec::new(),
                library: Library::open("unused"),
                convert: ConvertOptions::default(),
                policy: ToolPolicy::default(),
            },
            "{not json\n".as_bytes(),
            &mut output,
        )
        .unwrap();
        let reply: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(reply["error"]["code"], -32700);
    }
}
