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

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::{Value, json};

use crate::ConvertOptions;
use crate::check::check_svg;
use crate::library::{AddOptions, EntryLabels, Library};
use crate::prompt::{PreparedPrompt, PromptFormat, PromptMode, PromptOptions, parse_pages, render};

/// The protocol version this server speaks unless the client asks for an
/// older one it also knows.
const PROTOCOL_VERSION: &str = "2025-06-18";
const KNOWN_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// The longest request line read, so a runaway client cannot exhaust memory.
const MAX_LINE_BYTES: usize = 64 * 1024 * 1024;

pub mod http;
mod policy;
pub mod responses;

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
            "capabilities" => capabilities(arguments),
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

    fn convert_document(&self, arguments: &Value) -> Result<Value, String> {
        let input = self.allowed(arguments["input"].as_str().unwrap_or(""))?;
        if !input.is_file() {
            return Err(format!("{} is not a file", input.display()));
        }
        let labels = EntryLabels {
            title: arguments["title"].as_str().map(str::to_string),
            add_tags: string_list(&arguments["tags"]),
            remove_tags: Vec::new(),
        };
        let outcome = self
            .options
            .library
            .add(
                &input,
                &self.options.convert,
                &AddOptions {
                    labels,
                    keep_source: false,
                    refresh: arguments["refresh"].as_bool().unwrap_or(false),
                },
            )
            .map_err(|problem| format!("could not convert {}: {problem}", input.display()))?;
        let entry = &outcome.entry;
        let warnings = outcome
            .report
            .as_ref()
            .map(|report| report.warnings.clone())
            .unwrap_or_default();
        let summary = json!({
            "id": entry.id,
            "title": entry.title,
            "format": entry.source_format,
            "pages": entry.page_count,
            "warnings": entry.warning_count,
            "reused": outcome.reused,
            "folder": outcome.directory,
            "first_warnings": warnings.iter().take(5).collect::<Vec<_>>(),
        });
        Ok(json!([{"type": "text", "text": format!(
            "{} entry {} ({} page(s), {} warning(s)){}. Read it with read_pages and input {:?}.\n{}",
            if outcome.reused { "Reused" } else { "Converted into" },
            entry.id,
            entry.page_count,
            entry.warning_count,
            if entry.warning_count > 0 { "; the pages are approximate where the warnings say so" } else { "" },
            entry.id,
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        )}]))
    }

    fn web_page(&self, arguments: &Value) -> Result<Value, String> {
        let input = self.allowed(arguments["input"].as_str().unwrap_or(""))?;
        if !input.is_file() {
            return Err(format!("{} is not a file", input.display()));
        }
        let output = self.allowed(arguments["output"].as_str().ok_or("output is required")?)?;
        let mut options = crate::web::WebOptions {
            convert: self.options.convert.clone(),
            ..crate::web::WebOptions::default()
        };
        if let Some(widths) = arguments["widths"].as_array() {
            options.widths = widths
                .iter()
                .map(|width| {
                    width
                        .as_u64()
                        .and_then(|width| u32::try_from(width).ok())
                        .ok_or_else(|| "widths are whole numbers of CSS pixels".to_owned())
                })
                .collect::<Result<_, _>>()?;
        }
        if let Some(page) = arguments["page"].as_u64() {
            options.page = usize::try_from(page).map_err(|_| "page is too large".to_owned())?;
        }
        options.lang = arguments["lang"].as_str().map(str::to_owned);
        options.title = arguments["title"].as_str().map(str::to_owned);
        if !arguments["behavior"].is_null() {
            options.behavior =
                serde_json::from_value(arguments["behavior"].clone()).map_err(|problem| {
                    format!("behavior is not a behaviour specification: {problem}")
                })?;
        }
        let project = crate::web::generate(&input, &output, &options).map_err(|problem| {
            format!(
                "could not build a web page from {}: {problem}",
                input.display()
            )
        })?;
        let layouts = project
            .project
            .layouts
            .iter()
            .map(|layout| {
                json!({
                    "width": layout.width,
                    "columns": layout.rows.iter().map(|row| row.columns).collect::<Vec<_>>(),
                    "horizontal_overflow": layout.horizontal_overflow,
                    "overlaps": layout.overlaps.len(),
                })
            })
            .collect::<Vec<_>>();
        let summary = json!({
            "folder": output,
            "files": project.project.files,
            "components": project.project.components,
            "unimplemented": project.page.unimplemented.iter().map(|item| &item.label).collect::<Vec<_>>(),
            "unresolved": project.project.unresolved.iter().map(|item| format!("{}: {}", item.kind, item.message)).collect::<Vec<_>>(),
            "layouts": layouts,
            "validation": project.validation,
            "warnings": project.warnings,
        });
        Ok(json!([{"type": "text", "text": format!(
            "Wrote index.html, styles.css, assets and web.json into {}. Buttons listed as unimplemented are shown as text until a behavior gives what they do. web.json has the scene manifest, the page structure and what is left open.\n{}",
            output.display(),
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        )}]))
    }

    fn read_pages(&self, arguments: &Value) -> Result<Value, String> {
        let input = self.input(&arguments["input"])?;
        let mode = match arguments["mode"].as_str() {
            Some(name) => PromptMode::from_name(name)
                .ok_or_else(|| format!("mode is one of {}", PromptMode::NAMES.join(", ")))?,
            None => PromptMode::Text,
        };
        let pages = match &arguments["pages"] {
            Value::String(spec) => Some(parse_pages(spec).map_err(|problem| problem.to_string())?),
            Value::Number(number) => Some(vec![number.as_u64().unwrap_or(0) as usize]),
            _ => None,
        };
        let max_tokens = arguments["max_tokens"]
            .as_u64()
            .map(|value| value as usize)
            .or(Some(20_000));
        let options = PromptOptions {
            mode,
            precision: arguments["precision"].as_u64().unwrap_or(1).min(6) as usize,
            pages,
            max_tokens,
            keep_audio: arguments["keep_audio"].as_bool().unwrap_or(false),
        };
        let bundle = PreparedPrompt::load(&input, &self.options.convert, &options)
            .and_then(PreparedPrompt::build)
            .map_err(|problem| problem.to_string())?;
        let text = render(&bundle, PromptFormat::Xml).map_err(|problem| problem.to_string())?;
        Ok(json!([{"type": "text", "text": text}]))
    }

    fn svg_bytes(&self, arguments: &Value) -> Result<(Vec<u8>, Option<PathBuf>), String> {
        if let Some(svg) = arguments["svg"].as_str() {
            if svg.len() > MAX_LINE_BYTES {
                return Err("the SVG is too large".into());
            }
            return Ok((svg.as_bytes().to_vec(), None));
        }
        let path = self.allowed(
            arguments["path"]
                .as_str()
                .ok_or("give svg (markup) or path")?,
        )?;
        let bytes =
            std::fs::read(&path).map_err(|problem| format!("{}: {problem}", path.display()))?;
        let bytes = if crate::svgz::is_compressed(&bytes) {
            crate::svgz::decompress(&bytes, crate::prompt::MAX_EXPANDED_PAGE)
                .map_err(|problem| problem.to_string())?
        } else {
            bytes
        };
        Ok((bytes, Some(path)))
    }

    fn check(&self, arguments: &Value) -> Result<Value, String> {
        let (bytes, _) = self.svg_bytes(arguments)?;
        let report = check_svg(&bytes);
        let mut summary = if report.ok() {
            format!(
                "No issues found ({} elements, {} lines of text). Text widths are estimated; render_svg shows the result.",
                report.elements, report.text_lines
            )
        } else {
            let mut text = format!("{} issue(s):\n", report.issues.len());
            for issue in &report.issues {
                text.push_str(&format!("- {}: {}", issue.kind, issue.message));
                if let Some(subject) = &issue.subject {
                    text.push_str(&format!(" [{subject}]"));
                }
                text.push('\n');
            }
            text
        };
        if report.layers.is_media() {
            summary.push_str(&format!(
                "\nMedia: {}. render_svg and every PNG, PDF or Office copy show one still frame with no sound.",
                report.layers.summary()
            ));
        }
        let before = match (
            arguments["before_svg"].as_str(),
            arguments["before_path"].as_str(),
        ) {
            (Some(svg), _) => Some(svg.to_string()),
            (None, Some(path)) => {
                let path = self.allowed(path)?;
                Some(
                    std::fs::read_to_string(&path)
                        .map_err(|problem| format!("{}: {problem}", path.display()))?,
                )
            }
            (None, None) => None,
        };
        let protect = arguments["protect"].as_bool().unwrap_or(false);
        let protect_options = if protect {
            if before.is_none() {
                return Err("protect needs before_svg or before_path".into());
            }
            Some(crate::check::ProtectOptions {
                approved: approved_regions(&arguments["approve"])?,
                tolerance: match &arguments["protect_tolerance"] {
                    Value::Null => 0,
                    value => value
                        .as_u64()
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or("protect_tolerance is a whole number from 0 to 255")?,
                },
            })
        } else if !arguments["approve"].is_null() || !arguments["protect_tolerance"].is_null() {
            return Err("approve and protect_tolerance need protect: true".into());
        } else {
            None
        };
        let mut edits_value = Value::Null;
        let mut unexpected_edits = Value::Null;
        let mut protected_value = Value::Null;
        if let Some(before) = &before {
            let edits = crate::check::compare_edits(before, &String::from_utf8_lossy(&bytes));
            let allowed: Vec<&str> = arguments["allow"]
                .as_array()
                .map(|list| list.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            summary.push_str(&format!(
                "\nEdits by id: {} changed, {} added, {} removed, {} unchanged.",
                edits.changed.len(),
                edits.added.len(),
                edits.removed.len(),
                edits.unchanged
            ));
            for (id, what) in &edits.changed {
                summary.push_str(&format!("\n- changed {id}: {}", what.join(", ")));
            }
            for id in &edits.added {
                summary.push_str(&format!("\n- added {id}"));
            }
            for id in &edits.removed {
                summary.push_str(&format!("\n- removed {id}"));
            }
            for id in &edits.duplicates {
                summary.push_str(&format!(
                    "\n- the id {id} is used more than once; only the first was compared"
                ));
            }
            if let Some(message) = &edits.comparison_issue {
                summary.push_str(&format!(
                    "\nEdit comparison could not be verified: {message}"
                ));
            } else if !allowed.is_empty() {
                let unexpected: Vec<&String> = edits
                    .changed
                    .iter()
                    .map(|(id, _)| id)
                    .chain(&edits.added)
                    .chain(&edits.removed)
                    .filter(|id| !allowed.contains(&id.as_str()))
                    .collect();
                if unexpected.is_empty() {
                    summary.push_str("\nNo changes outside allowed named scopes were detected by the source comparison. Use render_svg to check visual preservation.");
                } else {
                    summary.push_str(&format!(
                        "\nUnexpected edits, not in allow: {}. Undo them unless the user asked for them.",
                        unexpected
                            .iter()
                            .map(|id| id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                unexpected_edits = json!(unexpected);
            }
            edits_value = serde_json::to_value(&edits).unwrap_or_default();
        }
        if let (Some(before), Some(options)) = (&before, &protect_options) {
            let protected =
                crate::check::compare_protected(before, &String::from_utf8_lossy(&bytes), options);
            summary.push_str(&protected_summary(&protected));
            protected_value = serde_json::to_value(&protected).unwrap_or_default();
        }
        Ok(json!([
            {"type": "text", "text": summary},
            {"type": "text", "text": serde_json::to_string(&json!({"report": report, "edits": edits_value, "unexpected_edits": unexpected_edits, "protected": protected_value})).unwrap_or_default()}
        ]))
    }

    fn render(&self, arguments: &Value) -> Result<Value, String> {
        let (bytes, _) = self.svg_bytes(arguments)?;
        let report = check_svg(&bytes);
        if report.issues.iter().any(|issue| issue.kind == "malformed") {
            return Err("the SVG does not parse; check_svg says where".into());
        }
        let folder = tempfile::tempdir().map_err(|problem| problem.to_string())?;
        let svg = folder.path().join("page.svg");
        let png = folder.path().join("page.png");
        // A file that moves or plays sound is drawn as the frame a browser
        // shows at `at` seconds: the renderer refuses scripts and animation.
        let at = match &arguments["at"] {
            Value::Null => None,
            value => Some(
                value
                    .as_f64()
                    .filter(|t| t.is_finite() && *t >= 0.0)
                    .ok_or("at is a number of seconds from 0")?,
            ),
        };
        let still = report.layers.is_media() || report.layers.scripts > 0 || at.is_some();
        let mut frame_notes = Vec::new();
        let bytes = if still {
            let (svg, notes) =
                crate::timeline::drawable(&String::from_utf8_lossy(&bytes), at.unwrap_or(0.0));
            frame_notes = notes;
            svg.into_bytes()
        } else {
            bytes
        };
        std::fs::write(&svg, &bytes).map_err(|problem| problem.to_string())?;
        crate::svg_to_document(&svg, &png, &crate::ReverseOptions::default())
            .map_err(|problem| format!("could not draw the SVG: {problem}"))?;
        let image = std::fs::read(&png).map_err(|problem| problem.to_string())?;
        if let Some(reference) = arguments["reference"].as_str() {
            let reference = self.allowed(reference)?;
            let target = crate::similarity::open_reference(&reference)?;
            let drawing = image::load_from_memory(&image)
                .map_err(|problem| problem.to_string())?
                .to_rgba8();
            let (score, alpha) = crate::similarity::compare_with_alpha(&drawing, &target)
                .ok_or("one of the pictures is empty")?;
            let mut diff = Vec::new();
            crate::similarity::difference_image(&drawing, &target)
                .write_to(
                    &mut std::io::Cursor::new(&mut diff),
                    image::ImageFormat::Png,
                )
                .map_err(|problem| problem.to_string())?;
            let mut text = format!(
                "Similarity to the reference at {} × {}: pixels {:.3}, structure {:.3}, edges {:.3} over white; alpha {:.3} before compositing (1 is identical). The SVG is about {} tokens. The second image shows the differences in red.",
                score.width,
                score.height,
                score.pixels,
                score.structure,
                score.edges,
                alpha,
                crate::prompt::approx_tokens(&String::from_utf8_lossy(&bytes))
            );
            if still {
                text.push_str(&format!(
                    " The comparison uses the drawn frame at {} s, without scripts or audio.",
                    at.unwrap_or(0.0)
                ));
                for note in &frame_notes {
                    text.push_str(&format!(" Frame note: {note}."));
                }
            }
            for note in &score.notes {
                text.push_str(&format!(" Note: {note}."));
            }
            return Ok(json!([
                {"type": "image", "mimeType": "image/png",
                 "data": base64::engine::general_purpose::STANDARD.encode(image)},
                {"type": "image", "mimeType": "image/png",
                 "data": base64::engine::general_purpose::STANDARD.encode(diff)},
                {"type": "text", "text": text}
            ]));
        }
        Ok(json!([
            {"type": "image", "mimeType": "image/png",
             "data": base64::engine::general_purpose::STANDARD.encode(image)},
            {"type": "text", "text": if still {
                let mut text = format!(
                    "{} × {} drawn as PNG: the frame at {} s, without its scripts and audio. play_media lists captions and sound and draws other moments.",
                    report.width, report.height, at.unwrap_or(0.0)
                );
                for note in &frame_notes {
                    text.push_str(&format!(" Note: {note}."));
                }
                text
            } else {
                format!("{} × {} drawn as PNG.", report.width, report.height)
            }}
        ]))
    }

    /// Play back an SVG that moves and speaks as code without a browser:
    /// what it does and when, frames at given seconds, and its sound.
    fn play_media(&self, arguments: &Value) -> Result<Value, String> {
        let (bytes, _) = self.svg_bytes(arguments)?;
        let svg = String::from_utf8_lossy(&bytes).into_owned();
        let (layers, problems) = crate::layers::inspect(&svg);
        let scene = crate::timeline::Scene::parse(&svg).map_err(|problem| problem.to_string())?;
        let mut text = if layers.is_media() {
            format!("Media: {}.", layers.summary())
        } else {
            "A still picture: nothing moves and nothing plays.".to_string()
        };
        for caption in &layers.captions {
            text.push_str(&format!(
                "\nCaption {:.2}-{:.2} s: {}",
                caption.start, caption.end, caption.text
            ));
        }
        let mut content = Vec::new();
        let mut notes: Vec<String> = scene.notes().to_vec();
        if layers.has_audio() {
            let main = crate::codeaudio::decode(
                &svg,
                crate::codeaudio::DecodeOptions {
                    background: false,
                    limit_peaks: false,
                },
            );
            match main {
                Ok(decoded) => {
                    let heard = decoded.sounding(-45.0, 0.15);
                    text.push_str(&format!(
                        "\nSound: {:.2} s at {} Hz, heard at {}.",
                        decoded.seconds(),
                        decoded.rate,
                        if heard.is_empty() {
                            "no time above -45 dBFS".to_string()
                        } else {
                            heard
                                .iter()
                                .map(|(a, b)| format!("{a:.2}-{b:.2} s"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        }
                    ));
                }
                Err(problem) => {
                    text.push_str(&format!("\nThe audio cannot be decoded: {problem}."))
                }
            }
            for problem in &problems {
                text.push_str(&format!("\n- audio-code: {}", problem.message));
            }
            if arguments["audio"].as_bool().unwrap_or(false) {
                let decoded =
                    crate::codeaudio::decode(&svg, crate::codeaudio::DecodeOptions::default())
                        .map_err(|problem| problem.to_string())?;
                if decoded.seconds() > MAX_AUDIO_SECONDS {
                    return Err(format!(
                        "the sound runs {:.0} s; at most {MAX_AUDIO_SECONDS:.0} s is returned (docsvg media --wav writes any length)",
                        decoded.seconds()
                    ));
                }
                notes.extend(decoded.notes.iter().cloned());
                content.push(json!({
                    "type": "audio", "mimeType": "audio/wav",
                    "data": base64::engine::general_purpose::STANDARD.encode(crate::codeaudio::wav(&decoded))
                }));
            }
        }
        let times: Vec<f64> = match &arguments["at"] {
            Value::Null => Vec::new(),
            Value::Array(list) => list.iter().filter_map(Value::as_f64).collect(),
            value => value.as_f64().into_iter().collect(),
        };
        if times.len() > MAX_FRAMES || times.iter().any(|t| !t.is_finite() || *t < 0.0) {
            return Err(format!("at is up to {MAX_FRAMES} times in seconds from 0"));
        }
        let folder = tempfile::tempdir().map_err(|problem| problem.to_string())?;
        for t in &times {
            let frame = scene.frame(*t);
            for note in frame.notes {
                if !notes.contains(&note) {
                    notes.push(note);
                }
            }
            let path = folder.path().join(format!("frame-{}.svg", content.len()));
            let png = folder.path().join(format!("frame-{}.png", content.len()));
            std::fs::write(&path, crate::layers::still_frame(&frame.svg).0)
                .map_err(|problem| problem.to_string())?;
            crate::svg_to_document(&path, &png, &crate::ReverseOptions::default())
                .map_err(|problem| format!("could not draw the frame at {t} s: {problem}"))?;
            let image = std::fs::read(&png).map_err(|problem| problem.to_string())?;
            content.push(json!({"type": "text", "text": format!("Frame at {t} s:")}));
            content.push(json!({"type": "image", "mimeType": "image/png",
                "data": base64::engine::general_purpose::STANDARD.encode(image)}));
        }
        for note in &notes {
            text.push_str(&format!("\nNote: {note}."));
        }
        content.insert(0, json!({"type": "text", "text": text}));
        Ok(Value::Array(content))
    }

    /// Builds an index between SVG elements, an action log and firmware
    /// instruction traces in memory, or reads one, and answers a query of
    /// it. Nothing is written and nothing is run.
    fn firmware_trace(&self, arguments: &Value) -> Result<Value, String> {
        use crate::fwtrace::{
            IndexSources, MAX_DOCUMENT_BYTES, Query, QueryOptions, TraceInput, build_index,
            check_index, parse_index, query,
        };
        let read = |path: &str| -> Result<Vec<u8>, String> {
            let path = self.allowed(path)?;
            let size = std::fs::metadata(&path)
                .map_err(|problem| format!("{}: {problem}", path.display()))?
                .len();
            if size > MAX_DOCUMENT_BYTES as u64 {
                return Err(format!("{} is too large to read", path.display()));
            }
            std::fs::read(&path).map_err(|problem| format!("{}: {problem}", path.display()))
        };
        let svg = arguments["svg"].as_str().map(read).transpose()?;
        let index = if let Some(path) = arguments["index"].as_str() {
            let text = String::from_utf8(read(path)?).map_err(|_| "the index is not UTF-8")?;
            let index = parse_index(&text).map_err(|refusal| refusal.to_string())?;
            let refusals = check_index(&index, svg.as_deref(), None);
            if !refusals.is_empty() {
                return Ok(json!([{"type": "text", "text": format!(
                    "Refused: the index is not of this drawing:\n{}",
                    json!({"ok": false, "refusals": refusals})
                )}]));
            }
            index
        } else {
            let session = read(
                arguments["session"]
                    .as_str()
                    .ok_or("give index (an index file) or session, actions and instructions")?,
            )?;
            let actions = read(arguments["actions"].as_str().ok_or("actions is required")?)?;
            let symbols = arguments["symbols"].as_str().map(read).transpose()?;
            let given: Vec<String> = match &arguments["instructions"] {
                Value::String(one) => vec![one.clone()],
                Value::Array(many) => many
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .map(str::to_string)
                            .ok_or("instructions are paths")
                    })
                    .collect::<Result<_, _>>()?,
                _ => {
                    return Err(
                        "instructions is required: a path or a list of [STREAM=]paths".into(),
                    );
                }
            };
            let mut traces = Vec::new();
            for item in &given {
                let (stream, path) = match item.split_once('=') {
                    Some((stream, path)) if !stream.is_empty() && !stream.contains('/') => {
                        (Some(stream.to_string()), path)
                    }
                    _ => (None, item.as_str()),
                };
                traces.push((stream, read(path)?));
            }
            match build_index(&IndexSources {
                session: &session,
                actions: &actions,
                instructions: traces
                    .iter()
                    .map(|(stream, bytes)| TraceInput {
                        stream: stream.as_deref(),
                        bytes,
                    })
                    .collect(),
                symbols: symbols.as_deref(),
                svg: svg.as_deref(),
                cancel: None,
            }) {
                Ok(index) => index,
                Err(refusals) => {
                    return Ok(json!([{"type": "text", "text": format!(
                        "Refused: the logs are not joined (another run, revision, calibration, frame or build):\n{}",
                        json!({"ok": false, "refusals": refusals})
                    )}]));
                }
            }
        };
        if arguments["query"].is_null() {
            let count = |status: crate::fwtrace::LinkStatus| {
                index.links.iter().filter(|l| l.status == status).count()
            };
            let summary = json!({
                "run_id": index.run_id,
                "status": index.status,
                "source_check": index.source_check,
                "build_id": index.firmware.build_id,
                "elements": index.elements,
                "operations": index.operations.len(),
                "spans": index.spans.len(),
                "links": {
                    "confirmed": count(crate::fwtrace::LinkStatus::Confirmed),
                    "probable": count(crate::fwtrace::LinkStatus::Probable),
                    "ambiguous": count(crate::fwtrace::LinkStatus::Ambiguous),
                },
                "unresolved": index.unresolved,
                "flags": index.flags,
                "streams": index.streams,
            });
            return Ok(json!([{"type": "text", "text": format!(
                "The index of the run (links are correspondences with evidence, not causes); give query to ask it:\n{summary}"
            )}]));
        }
        let question: Query = serde_json::from_value(arguments["query"].clone())
            .map_err(|problem| format!("query: {problem}"))?;
        let options = QueryOptions {
            limit: arguments["limit"].as_u64().map(|n| n as usize),
            cursor: arguments["cursor"].as_u64().unwrap_or(0) as usize,
        };
        let result = query(&index, &question, &options);
        let body = serde_json::to_value(&result).map_err(|problem| problem.to_string())?;
        Ok(json!([{"type": "text", "text": format!(
            "Related records with each link's method, status, confidence and evidence; an empty answer says why:\n{body}"
        )}]))
    }

    /// Checks a simulation test contract before running, runs it on the
    /// built-in kinematic adapter, or judges a recorded trace against it.
    /// Nothing is written; the result comes back as JSON.
    fn simtest(&self, arguments: &Value) -> Result<Value, String> {
        use crate::simtest::{
            Calibration, KinematicAdapter, MAX_DOCUMENT_BYTES, SimAdapter, check_source, evaluate,
            parse_contract, preflight, simulate,
        };
        let read = |key: &str, limit: u64| -> Result<Option<Vec<u8>>, String> {
            let Some(path) = arguments[key].as_str() else {
                return Ok(None);
            };
            let path = self.allowed(path)?;
            let size = std::fs::metadata(&path)
                .map_err(|problem| format!("{}: {problem}", path.display()))?
                .len();
            if size > limit {
                return Err(format!("{} is too large to read", path.display()));
            }
            std::fs::read(&path)
                .map(Some)
                .map_err(|problem| format!("{}: {problem}", path.display()))
        };
        let text = match (&arguments["contract"], arguments["path"].as_str()) {
            (Value::Object(_), _) => arguments["contract"].to_string(),
            (Value::String(text), _) => text.clone(),
            (Value::Null, Some(_)) => {
                let bytes = read("path", MAX_DOCUMENT_BYTES as u64)?.unwrap_or_default();
                String::from_utf8(bytes).map_err(|_| "the contract is not UTF-8".to_string())?
            }
            _ => {
                return Err("give path (a contract file) or contract (the contract itself)".into());
            }
        };
        let contract = parse_contract(&text).map_err(|refusal| refusal.to_string())?;
        let svg = read("svg", crate::fabrication::MAX_SOURCE_BYTES)?;
        let adapter = match arguments["calibration"].as_str() {
            None => KinematicAdapter::new(),
            Some(text) => {
                let (id, version) = text
                    .split_once('@')
                    .filter(|(id, version)| !id.is_empty() && !version.is_empty())
                    .ok_or("calibration is ID@VERSION")?;
                KinematicAdapter::with_calibration(Calibration {
                    id: id.into(),
                    version: version.into(),
                })
            }
        };
        let action = arguments["action"].as_str().unwrap_or("check");
        let (preface, body) = match action {
            "check" => {
                let mut refusals = preflight(&contract, &adapter.capabilities());
                if let Some(svg) = &svg {
                    refusals.extend(check_source(&contract, svg));
                }
                (
                    if refusals.is_empty() {
                        "The contract can run on the kinematic adapter; nothing was run."
                    } else {
                        "Refused before running; nothing was run:"
                    },
                    json!({"ok": refusals.is_empty(), "source_check": if svg.is_some() { "checked" } else { "not_checked" }, "refusals": refusals}),
                )
            }
            "run" => {
                let (_, result) = simulate(&contract, &adapter, svg.as_deref());
                (
                    "Run on the built-in kinematic adapter, a fake (not a virtual MCU or physics engine), in virtual time:",
                    serde_json::to_value(&result).map_err(|problem| problem.to_string())?,
                )
            }
            "evaluate" => {
                let trace = read("trace", MAX_DOCUMENT_BYTES as u64)?
                    .ok_or("evaluate needs trace, a JSON Lines trace file")?;
                let trace =
                    String::from_utf8(trace).map_err(|_| "the trace is not UTF-8".to_string())?;
                let mut result = evaluate(&contract, &trace);
                if let Some(svg) = &svg {
                    let stale = check_source(&contract, svg);
                    if !stale.is_empty() {
                        result.refusals.extend(stale);
                        result.run.status = crate::simtest::RunStatus::Refused;
                        result.assertions.clear();
                        result.summary = Default::default();
                    }
                    result.source_check = "checked".into();
                }
                (
                    "The recorded trace judged against the contract, in virtual time:",
                    serde_json::to_value(&result).map_err(|problem| problem.to_string())?,
                )
            }
            other => return Err(format!("action is check, run or evaluate, not {other:?}")),
        };
        Ok(json!([{"type": "text", "text": format!("{preface}\n{body}")}]))
    }

    /// Checks a counterexample specification against its scene, or
    /// generates and judges its cases in memory and returns the manifest
    /// and the cases. Nothing is written.
    fn counterexample(&self, arguments: &Value) -> Result<Value, String> {
        use crate::counterexample::{Inputs, MAX_SPEC_BYTES, check, generate, parse_spec};
        use crate::simtest::KinematicAdapter;
        let read = |path: &Path, limit: u64| -> Result<Vec<u8>, String> {
            let size = std::fs::metadata(path)
                .map_err(|problem| format!("{}: {problem}", path.display()))?
                .len();
            if size > limit {
                return Err(format!("{} is too large to read", path.display()));
            }
            std::fs::read(path).map_err(|problem| format!("{}: {problem}", path.display()))
        };
        let spec_path = self.allowed(
            arguments["path"]
                .as_str()
                .ok_or("give path, a counterexample specification file")?,
        )?;
        let text = String::from_utf8(read(&spec_path, MAX_SPEC_BYTES as u64)?)
            .map_err(|_| "the specification is not UTF-8".to_string())?;
        let spec = parse_spec(&text).map_err(|refusal| refusal.to_string())?;
        let folder = spec_path.parent().unwrap_or(Path::new("."));
        let beside = |relative: &str| -> Result<PathBuf, String> {
            self.allowed(&folder.join(relative).to_string_lossy())
        };
        let limit = crate::fabrication::MAX_SOURCE_BYTES;
        let mut inputs = Inputs {
            drawing: read(&beside(&spec.scene.drawing.path)?, limit)?,
            contract: read(
                &beside(&spec.scene.contract.path)?,
                crate::simtest::MAX_DOCUMENT_BYTES as u64,
            )?,
            assets: std::collections::BTreeMap::new(),
        };
        for asset in &spec.scene.assets {
            if let Ok(path) = beside(&asset.path)
                && let Ok(bytes) = read(&path, limit)
            {
                inputs.assets.insert(asset.id.clone(), bytes);
            }
        }
        let adapter = KinematicAdapter::new();
        match arguments["action"].as_str().unwrap_or("check") {
            "check" => {
                let body = match check(&spec, &inputs, &adapter) {
                    Ok(prepared) => {
                        json!({"ok": true, "scene": prepared.scene, "omitted": prepared.omitted, "refusals": []})
                    }
                    Err(refusals) => json!({"ok": false, "refusals": refusals}),
                };
                Ok(
                    json!([{"type": "text", "text": format!("Checked against the scene; nothing was generated or run.\n{body}")}]),
                )
            }
            "generate" => {
                let body = match generate(&spec, &inputs, &adapter) {
                    Ok(dataset) => {
                        json!({"ok": true, "manifest": dataset.manifest, "cases": dataset.cases})
                    }
                    Err(refusals) => json!({"ok": false, "refusals": refusals}),
                };
                Ok(
                    json!([{"type": "text", "text": format!("Cases generated and run in memory on the built-in kinematic adapter, a fake in virtual time; nothing was written (docsvg counterexample generate writes the dataset).\n{body}")}]),
                )
            }
            other => Err(format!("action is check or generate, not {other:?}")),
        }
    }

    /// Runs a kernel evaluation plan, compares two kernels or attaches an
    /// external measurement trace, returning the result without writing.
    fn kernel_eval(&self, arguments: &Value) -> Result<Value, String> {
        use crate::kernel_eval::{
            ImportOptions, MAX_DOCUMENT_BYTES, builtin_kernels, compare, evaluate_with,
            import_trace, parse_report, to_json,
        };
        let read = |path: &Path, limit: u64| -> Result<Vec<u8>, String> {
            let size = std::fs::metadata(path)
                .map_err(|problem| format!("{}: {problem}", path.display()))?
                .len();
            if size > limit {
                return Err(format!("{} is too large to read", path.display()));
            }
            std::fs::read(path).map_err(|problem| format!("{}: {problem}", path.display()))
        };
        let text_of = |key: &str| -> Result<String, String> {
            let path = self.allowed(
                arguments[key]
                    .as_str()
                    .ok_or(format!("give {key}, a file"))?,
            )?;
            String::from_utf8(read(&path, MAX_DOCUMENT_BYTES as u64)?)
                .map_err(|_| format!("{key} is not UTF-8"))
        };
        let report_of = |key: &str| -> Result<crate::kernel_eval::Report, String> {
            parse_report(&text_of(key)?).map_err(|refusal| refusal.to_string())
        };
        let refused = |refusals: &[crate::kernel_eval::Refusal]| json!([{"type": "text", "text": format!("Refused; nothing was run, imported or ranked:\n{}", json!({"ok": false, "refusals": refusals}))}]);
        match arguments["action"].as_str().unwrap_or("run") {
            "run" => {
                let plan_path = self.allowed(
                    arguments["path"]
                        .as_str()
                        .ok_or("give path, a kernel evaluation plan file")?,
                )?;
                let text = String::from_utf8(read(&plan_path, MAX_DOCUMENT_BYTES as u64)?)
                    .map_err(|_| "the plan is not UTF-8".to_string())?;
                let folder = plan_path.parent().unwrap_or(Path::new(".")).to_path_buf();
                let case = |relative: &str| -> Result<Vec<u8>, String> {
                    let path = self.allowed(&folder.join(relative).to_string_lossy())?;
                    read(&path, crate::fabrication::MAX_SOURCE_BYTES)
                };
                Ok(match evaluate_with(&text, &case, &builtin_kernels()) {
                    Ok(report) => {
                        json!([{"type": "text", "text": format!("Evaluated in memory; costs are counted by docsvg (abstract instructions, points, bytes, pixels), not measured on a CPU. Nothing was written (docsvg kernel-eval run writes report.json and pareto.svg).\n{}", to_json(&report))}])
                    }
                    Err(refusals) => refused(&refusals),
                })
            }
            "compare" => {
                let base = report_of("report")?;
                let candidate = if arguments["candidate"].is_string() {
                    report_of("candidate")?
                } else {
                    base.clone()
                };
                Ok(
                    match compare(
                        &base,
                        &candidate,
                        arguments["base_kernel"].as_str(),
                        arguments["candidate_kernel"].as_str(),
                    ) {
                        Ok(comparison) => {
                            json!([{"type": "text", "text": format!("Quality is judged first: a candidate that is cheaper only by losing quality is rejected.\n{}", to_json(&comparison))}])
                        }
                        Err(refusals) => refused(&refusals),
                    },
                )
            }
            "import" => {
                let report = report_of("report")?;
                let trace = text_of("trace")?;
                let options = ImportOptions {
                    expected_build: arguments["expect_build"].as_str().map(str::to_string),
                };
                Ok(match import_trace(&report, &trace, &options) {
                    Ok(updated) => {
                        json!([{"type": "text", "text": format!("Imported in memory; the numbers are the trace's own, not verified by docsvg. Nothing was written.\n{}", to_json(&updated))}])
                    }
                    Err(refusals) => refused(&refusals),
                })
            }
            other => Err(format!("action is run, compare or import, not {other:?}")),
        }
    }

    /// A JSON object given inline under `key`, or read from `key_path`.
    fn object_argument(&self, arguments: &Value, key: &str) -> Result<Value, String> {
        match (&arguments[key], arguments[format!("{key}_path")].as_str()) {
            (Value::Object(_), _) => Ok(arguments[key].clone()),
            (Value::String(text), _) => serde_json::from_str(text)
                .map_err(|problem| format!("{key} is not JSON: {problem}")),
            (_, Some(path)) => {
                let path = self.allowed(path)?;
                let bytes = crate::convert::read_limited_file(&path, MAX_LINE_BYTES as u64, key)
                    .map_err(|problem| problem.to_string())?;
                serde_json::from_slice(&bytes)
                    .map_err(|problem| format!("{} is not JSON: {problem}", path.display()))
            }
            _ => Err(format!("give {key} (the JSON) or {key}_path")),
        }
    }

    /// Plans physical work from an SVG and checks it against the machine;
    /// sends nothing and writes nothing.
    fn plan_work(&self, arguments: &Value) -> Result<Value, String> {
        use crate::work_ir::{self, MachineProfile, WorkDocument, WorkJob};
        let input = self.allowed(
            arguments["input"]
                .as_str()
                .ok_or("input is required: the SVG drawing")?,
        )?;
        let job: WorkJob = serde_json::from_value(self.object_argument(arguments, "job")?)
            .map_err(|problem| format!("job is not a work job: {problem}"))?;
        let profile: MachineProfile =
            serde_json::from_value(self.object_argument(arguments, "profile")?)
                .map_err(|problem| format!("profile is not a machine profile: {problem}"))?;
        let document = WorkDocument::open(
            &input,
            arguments["document_id"].as_str().map(str::to_string),
        )
        .map_err(|problem| problem.to_string())?;
        let plan = work_ir::plan(&document, &job, &profile);
        let adapter = arguments["adapter"].as_str().unwrap_or("simulation");
        let options = work_ir::ExecuteOptions {
            display_revision: arguments["display_revision"].as_str().map(str::to_string),
            allow_draft: adapter == "simulation",
            ..work_ir::ExecuteOptions::default()
        };
        let check = if plan.status == crate::sdk::recipe::RunStatus::Planned {
            let result = match adapter {
                "gcode" => work_ir::preflight(
                    &plan,
                    &profile,
                    &work_ir::gcode::GcodeCapabilities,
                    &options,
                ),
                "simulation" => {
                    let simulation = work_ir::SimulationAdapter::new(&profile, &plan, None);
                    work_ir::preflight(&plan, &profile, &simulation, &options)
                }
                other => return Err(format!("adapter is simulation or gcode, not {other:?}")),
            };
            match result {
                Ok(()) => format!("ready for {adapter}"),
                Err(refusal) => format!("refused for {adapter}: {refusal}"),
            }
        } else {
            format!("{}: {}", plan.status.name(), plan.reasons.join("; "))
        };
        let summary = &plan.summary;
        Ok(json!([{"type": "text", "text": format!(
            "{} {}; {check}. {} operation(s): {} trace(s) ({} closed), {} move(s), {} capture(s), {} skipped; largest flattening deviation {} {}. Simulate, write G-code and resume runs with docsvg work.\n{}",
            plan.plan_id,
            plan.status.name(),
            summary.operations,
            summary.traces,
            summary.closed_contours,
            summary.moves,
            summary.captures,
            summary.skipped,
            summary.max_deviation,
            plan.units.length,
            serde_json::to_string_pretty(&plan).unwrap_or_default()
        )}]))
    }

    /// Make a plate with through holes from the closed outlines of an SVG
    /// or DXF drawing, or again from a fabrication.json with changed
    /// parameters. A proposal is recorded, and applied only on request; code
    /// in it is never run.
    fn fabricate(&self, arguments: &Value) -> Result<Value, String> {
        use crate::fabrication::{self, ExportFormat, HoleSpec, Origin, PlanOptions, Status, Unit};
        let output = self.allowed(
            arguments["output"]
                .as_str()
                .ok_or("output is required: the folder for fabrication.json and the files")?,
        )?;
        let formats = match &arguments["formats"] {
            Value::Null => None,
            Value::Array(list) => Some(
                list.iter()
                    .map(|item| {
                        item.as_str()
                            .and_then(ExportFormat::from_name)
                            .ok_or_else(|| {
                                format!("formats are among {}", ExportFormat::NAMES.join(", "))
                            })
                    })
                    .collect::<Result<Vec<_>, String>>()?,
            ),
            _ => return Err("formats is a list such as [\"stl\", \"dxf\"]".into()),
        };
        let number = |key: &str| -> Result<Option<f64>, String> {
            match &arguments[key] {
                Value::Null => Ok(None),
                value => value
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .map(Some)
                    .ok_or_else(|| format!("{key} is a number")),
            }
        };
        let mut document = if let Some(plan) = arguments["plan"].as_str() {
            let plan = self.allowed(plan)?;
            let mut document = fabrication::load(&fabrication::document_path(&plan))
                .map_err(|problem| format!("could not read the plan: {problem}"))?;
            if let Some(formats) = formats {
                document.exports = formats;
            }
            document
        } else {
            let input = self.allowed(
                arguments["input"]
                    .as_str()
                    .ok_or("give input (an SVG or DXF drawing) or plan (a fabrication.json)")?,
            )?;
            let mut options = PlanOptions::default();
            if let Some(unit) = arguments["unit"].as_str() {
                options.unit = Unit::from_name(unit)
                    .ok_or_else(|| format!("unit is one of {}", Unit::NAMES.join(", ")))?;
            }
            if let Some(origin) = arguments["origin"].as_str() {
                options.origin = Origin::from_name(origin)
                    .ok_or_else(|| format!("origin is one of {}", Origin::NAMES.join(", ")))?;
            }
            options.scale = number("scale")?;
            options.width = number("width")?;
            options.tolerance = number("tolerance")?;
            options.min_feature = number("min_feature")?;
            options.rotate_deg = number("rotate_deg")?;
            if let Some(thickness) = number("thickness")? {
                options.thickness = thickness;
            }
            options.assume_css_units = arguments["assume_css_units"].as_bool().unwrap_or(false);
            options.skip_unusable = arguments["skip_unusable"].as_bool().unwrap_or(false);
            if let Some(list) = arguments["holes"].as_array() {
                for (index, hole) in list.iter().enumerate() {
                    let field = |key: &str| hole[key].as_f64().filter(|v| v.is_finite());
                    let (Some(x), Some(y), Some(diameter)) =
                        (field("x"), field("y"), field("diameter"))
                    else {
                        return Err(format!("holes[{index}] is not {{x, y, diameter}}"));
                    };
                    options.holes.push(HoleSpec { x, y, diameter });
                }
            }
            if let Some(formats) = formats {
                options.exports = formats;
            }
            fabrication::plan(&input, &options).map_err(|problem| {
                format!(
                    "could not read the outline of {}: {problem}",
                    input.display()
                )
            })?
        };
        if let Some(proposal) = arguments.get("proposal").filter(|value| !value.is_null()) {
            let apply = arguments["accept_proposal"].as_bool().unwrap_or(false);
            fabrication::attach_proposal(&mut document, proposal, apply)
                .map_err(|problem| problem.to_string())?;
        }
        if let Some(changes) = arguments["set"].as_object() {
            for (name, value) in changes {
                let value = value
                    .as_f64()
                    .ok_or_else(|| format!("set.{name} is not a number"))?;
                fabrication::set_parameter(&mut document, name, value)
                    .map_err(|problem| problem.to_string())?;
            }
        }
        let document = fabrication::execute(&document, &output)
            .map_err(|problem| format!("could not write into {}: {problem}", output.display()))?;
        let result = document.result.as_ref().ok_or("no result")?;
        let summary = json!({
            "status": result.status,
            "reasons": result.reasons,
            "folder": output,
            "frame": {"unit": document.frame.unit, "scale_status": document.frame.scale_status, "scale_basis": document.frame.scale_basis},
            "model": result.model,
            "outputs": result.outputs.iter().map(|out| json!({
                "path": out.path, "capability": out.capability, "editable": out.editable,
                "readback_passed": out.readback.as_ref().map(|r| r.passed),
            })).collect::<Vec<_>>(),
            "parameters": document.parameters,
            "proposal": document.proposal.as_ref().map(|p| json!({"status": p.status, "reasons": p.reasons})),
        });
        let text = format!(
            "{}\nChange a parameter and make the part again with plan {:?} and set.\n{}",
            fabrication::describe(&document),
            output.join("fabrication.json"),
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        );
        if result.status == Status::Ok {
            Ok(json!([{"type": "text", "text": text}]))
        } else {
            Err(text)
        }
    }

    /// Turn a calibrated SVG or DXF floor plan into a Nav2 map, keepout mask
    /// and zones, read back; refusals come back as errors with reasons.
    fn spatial_map(&self, arguments: &Value) -> Result<Value, String> {
        use crate::spatial::{self, Status};
        let input = self.allowed(
            arguments["input"]
                .as_str()
                .ok_or("input is required: an SVG or DXF floor plan")?,
        )?;
        let output = self.allowed(
            arguments["output"]
                .as_str()
                .ok_or("output is required: the folder for the map files")?,
        )?;
        let spec = match &arguments["spec"] {
            Value::String(path) => spatial::load_spec(&self.allowed(path)?)
                .map_err(|problem| format!("could not read the specification: {problem}"))?,
            value @ Value::Object(_) => {
                spatial::parse_spec(&value.to_string()).map_err(|problem| problem.to_string())?
            }
            _ => {
                return Err(
                    "spec is required: a specification JSON file or object (schema document-svg/spatial-spec)"
                        .into(),
                );
            }
        };
        let manifest = spatial::build(&input, &spec, &output)
            .map_err(|problem| format!("could not read {}: {problem}", input.display()))?;
        let summary = json!({
            "status": manifest.status,
            "reasons": manifest.reasons,
            "folder": output,
            "revision": manifest.revision,
            "calibration": {
                "status": manifest.calibration.status,
                "scale_m_per_unit": manifest.calibration.scale_m_per_unit,
                "max_residual_m": manifest.calibration.max_residual_m,
            },
            "raster": manifest.raster.as_ref().map(|r| json!({
                "resolution": r.resolution, "origin": r.origin, "width": r.width, "height": r.height,
                "counts": r.counts, "keepout_cells": r.keepout_cells,
            })),
            "files": manifest.files.iter().map(|f| &f.path).collect::<Vec<_>>(),
            "checks": manifest.checks.iter().filter(|c| c.severity != spatial::Severity::Info).collect::<Vec<_>>(),
        });
        let text = format!(
            "{}\n{}",
            spatial::describe(&manifest),
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        );
        if manifest.status == Status::Ok {
            Ok(json!([{"type": "text", "text": text}]))
        } else {
            Err(text)
        }
    }

    /// Draw an SVG layout's conditions for image generation into a folder.
    fn condition_export(&self, arguments: &Value) -> Result<Value, String> {
        use crate::condition::{ConditionOptions, Fit, RectRegion, export};
        let (bytes, path) = self.svg_bytes(arguments)?;
        let output = self.allowed(
            arguments["output"]
                .as_str()
                .ok_or("output (a folder) is required")?,
        )?;
        let defaults = ConditionOptions::default();
        let size = |name: &str, default: u32| match &arguments[name] {
            Value::Null => Ok(default),
            value => value
                .as_u64()
                .filter(|value| (1..=u64::from(crate::condition::MAX_SIDE)).contains(value))
                .map(|value| value as u32)
                .ok_or(format!(
                    "{name} is a number of pixels from 1 to {}",
                    crate::condition::MAX_SIDE
                )),
        };
        let regions = match &arguments["regions"] {
            Value::Null => Vec::new(),
            Value::Array(items) => items
                .iter()
                .map(|item| {
                    let name = item["name"].as_str().ok_or("each region needs a name")?;
                    let rect = page_rect(item)?;
                    Ok(RectRegion {
                        name: name.to_string(),
                        rect,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?,
            _ => return Err("regions is a list of {name, x, y, width, height}".into()),
        };
        let fit = match arguments["fit"].as_str() {
            Some(name) => Fit::from_name(name)
                .ok_or_else(|| format!("fit is one of {}", Fit::NAMES.join(", ")))?,
            None => Fit::Contain,
        };
        let crop = match &arguments["crop"] {
            Value::Null => None,
            value => Some(page_rect(value)?),
        };
        let options = ConditionOptions {
            select: string_list(&arguments["select"]),
            regions,
            protect: string_list(&arguments["protect"]),
            width: size("width", defaults.width)?,
            height: size("height", defaults.height)?,
            fit,
            crop,
            padding: arguments["padding"].as_f64().unwrap_or(0.0),
            threshold: match &arguments["threshold"] {
                Value::Null => defaults.threshold,
                value => value
                    .as_u64()
                    .filter(|value| (1..=255).contains(value))
                    .ok_or("threshold is from 1 to 255")? as u8,
            },
        };
        let source = path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned());
        let set =
            export(&bytes, &options, source.as_deref()).map_err(|problem| problem.to_string())?;
        set.write(&output).map_err(|problem| problem.to_string())?;
        let manifest = &set.manifest;
        let mut text = format!(
            "Wrote outline.png, mask.png, id-mask.png{} and manifest.json ({} x {}) to {}. ID mask values: {}.",
            if manifest.foreground.is_some() {
                ", foreground.png"
            } else {
                ""
            },
            manifest.frame.width,
            manifest.frame.height,
            output.display(),
            manifest
                .regions
                .iter()
                .map(|region| format!(
                    "{} = {}",
                    region.value,
                    region.id.as_deref().unwrap_or("page")
                ))
                .collect::<Vec<_>>()
                .join(", ")
        );
        text.push_str(
            " These are conditions for a model, not a guarantee that its picture follows them.",
        );
        for warning in &manifest.warnings {
            text.push_str(&format!("\nWarning: {warning}"));
        }
        let outline =
            crate::condition::encode_png(&set.outline).map_err(|problem| problem.to_string())?;
        Ok(json!([
            {"type": "text", "text": text},
            {"type": "image", "mimeType": "image/png",
             "data": base64::engine::general_purpose::STANDARD.encode(outline)},
            {"type": "text", "text": serde_json::to_string(manifest).unwrap_or_default()}
        ]))
    }

    /// Lay the protected foreground over a generated picture.
    fn condition_composite(&self, arguments: &Value) -> Result<Value, String> {
        use crate::condition::{CompositeOptions, Fit, MANIFEST_FILE, Manifest, composite};
        let conditions = self.allowed(
            arguments["conditions"]
                .as_str()
                .ok_or("conditions (the exported folder or its manifest.json) is required")?,
        )?;
        let manifest_path = if conditions.is_dir() {
            conditions.join(MANIFEST_FILE)
        } else {
            conditions
        };
        let manifest = Manifest::from_json(
            &std::fs::read_to_string(&manifest_path)
                .map_err(|problem| format!("{}: {problem}", manifest_path.display()))?,
        )
        .map_err(|problem| problem.to_string())?;
        let svg_path = match arguments["svg"]
            .as_str()
            .or(manifest.source.path.as_deref())
        {
            Some(path) => self.allowed(path)?,
            None => return Err("the manifest records no SVG path; give svg".into()),
        };
        let svg = std::fs::read(&svg_path)
            .map_err(|problem| format!("{}: {problem}", svg_path.display()))?;
        let svg = if crate::svgz::is_compressed(&svg) {
            crate::svgz::decompress(&svg, crate::prompt::MAX_EXPANDED_PAGE)
                .map_err(|problem| problem.to_string())?
        } else {
            svg
        };
        let generated = self.allowed(
            arguments["generated"]
                .as_str()
                .ok_or("generated (a PNG or JPEG) is required")?,
        )?;
        let picture = crate::similarity::open_reference(&generated)?;
        let output = self.allowed(
            arguments["output"]
                .as_str()
                .ok_or("output (a PNG path) is required")?,
        )?;
        let fit = match arguments["fit"].as_str() {
            Some(name) => Some(
                Fit::from_name(name)
                    .ok_or_else(|| format!("fit is one of {}", Fit::NAMES.join(", ")))?,
            ),
            None => None,
        };
        let result = composite(&svg, &manifest, &picture, &CompositeOptions { fit })
            .map_err(|problem| problem.to_string())?;
        result
            .image
            .save_with_format(&output, image::ImageFormat::Png)
            .map_err(|problem| format!("{}: {problem}", output.display()))?;
        let mut text = format!(
            "Laid {} protected element(s) over the {} x {} picture ({:?}) into {}.",
            result.report.protected.len(),
            result.report.width,
            result.report.height,
            result.report.fit,
            output.display()
        );
        for warning in &result.report.warnings {
            text.push_str(&format!("\nWarning: {warning}"));
        }
        Ok(json!([
            {"type": "text", "text": text},
            {"type": "text", "text": serde_json::to_string(&result.report).unwrap_or_default()}
        ]))
    }

    /// Validate, sample, draw or export editable motion for an SVG asset.
    /// Nothing is written to disk: exports come back as text.
    /// An SVG that moves, read as a video: metadata, frames and sound of an
    /// interval, or a model's timed findings as annotations. Nothing is
    /// written and no model is called.
    fn read_motion_video(&self, arguments: &Value) -> Result<Value, String> {
        use crate::motion::video::{self, Findings, ReadRecord, ReadRequest, VideoLimits};
        use crate::motion::{Cancel, Limits};
        let (asset, _) = self.svg_bytes(arguments)?;
        let motion = match (&arguments["motion"], arguments["motion_path"].as_str()) {
            (Value::String(text), _) => Some(text.as_bytes().to_vec()),
            (Value::Object(_), _) => Some(arguments["motion"].to_string().into_bytes()),
            (Value::Null, Some(path)) => {
                let path = self.allowed(path)?;
                Some(
                    crate::convert::read_limited_file(
                        &path,
                        Limits::default().max_motion_bytes as u64,
                        "motion",
                    )
                    .map_err(|problem| problem.to_string())?,
                )
            }
            (Value::Null, None) => None,
            _ => return Err("motion is a motion document, as an object or JSON text".into()),
        };
        let source = video::VideoSource::open(
            &asset,
            motion.as_deref(),
            arguments["state"].as_str(),
            &Limits::default(),
        )
        .map_err(|problem| problem.to_string())?;
        let limits = VideoLimits::default();
        let metadata = source.metadata(&limits);
        let action = arguments["action"].as_str().unwrap_or(
            if arguments["start_seconds"].is_null() && arguments["end_seconds"].is_null() {
                "metadata"
            } else {
                "read"
            },
        );
        match action {
            "metadata" => Ok(json!([{"type": "text", "text": format!(
                "Video {}: {} s, {} × {} source pixels, {} fps ({}){}{}. Crops are in source pixels from the top left; intervals are [start, end).\n{}",
                metadata.video_id,
                metadata.duration_seconds,
                metadata.width,
                metadata.height,
                metadata.source_fps,
                metadata.timeline,
                if metadata.looping { ", one period of a loop" } else if metadata.loops_forever { ", the first cycle of animation that repeats forever" } else { "" },
                if metadata.has_audio { ", with sound" } else { ", no sound" },
                serde_json::to_string_pretty(&metadata).unwrap_or_default()
            )}])),
            "read" => {
                let (request, ignored) =
                    ReadRequest::from_value(arguments).map_err(|problem| problem.to_string())?;
                let ignored: Vec<String> = ignored
                    .into_iter()
                    .filter(|key| {
                        !["svg", "path", "motion", "motion_path", "state", "action"]
                            .contains(&key.as_str())
                    })
                    .collect();
                let read = source
                    .read(&request, &limits, &Cancel::new())
                    .map_err(|problem| problem.to_string())?;
                let mut text = format!(
                    "Video {}: {} frame(s) of [{}, {}) s{}.",
                    read.record.video_id,
                    read.frames.len(),
                    request.start_seconds,
                    request.end_seconds,
                    if read.wav.is_some() {
                        " and the interval's sound as WAV"
                    } else {
                        ""
                    }
                );
                if let Some(render) = &read.record.render {
                    text.push_str(&format!(
                        " Frames are {} × {}; the {} lands at {:?} in them.",
                        render.width,
                        render.height,
                        if render.crop.is_some() {
                            "crop"
                        } else {
                            "picture"
                        },
                        render.content_box
                    ));
                }
                for key in &ignored {
                    text.push_str(&format!(" {key} is not read."));
                }
                for note in &read.record.notes {
                    text.push_str(&format!(" Note: {note}."));
                }
                let mut content = vec![
                    json!({"type": "text", "text": text}),
                    json!({"type": "text", "text": serde_json::to_string(&read.record).unwrap_or_default()}),
                ];
                for frame in &read.frames {
                    content.push(json!({"type": "text", "text": format!(
                        "Frame {} at timestamp_seconds {}:", frame.sequence, frame.timestamp_seconds
                    )}));
                    content.push(json!({"type": "image", "mimeType": "image/png",
                        "data": base64::engine::general_purpose::STANDARD.encode(&frame.png)}));
                }
                if let Some(wav) = &read.wav {
                    content.push(json!({"type": "audio", "mimeType": "audio/wav",
                        "data": base64::engine::general_purpose::STANDARD.encode(wav)}));
                }
                Ok(Value::Array(content))
            }
            "findings" => {
                let given: Findings = serde_json::from_value(self.json_argument(
                    arguments,
                    "findings",
                    "findings_path",
                )?)
                .map_err(|problem| format!("findings: {problem}"))?;
                let mut reads: Vec<ReadRecord> = Vec::new();
                for value in arguments["reads"].as_array().into_iter().flatten() {
                    reads.push(
                        serde_json::from_value(value.clone())
                            .map_err(|problem| format!("reads: {problem}"))?,
                    );
                }
                for path in arguments["read_paths"].as_array().into_iter().flatten() {
                    let path = self.allowed(path.as_str().ok_or("read_paths are paths")?)?;
                    let path = if path.is_dir() {
                        path.join("read.json")
                    } else {
                        path
                    };
                    let bytes =
                        crate::convert::read_limited_file(&path, MAX_LINE_BYTES as u64, "read")
                            .map_err(|problem| problem.to_string())?;
                    reads.push(
                        serde_json::from_slice(&bytes)
                            .map_err(|problem| format!("{}: {problem}", path.display()))?,
                    );
                }
                let report = video::annotate_findings(&source, &given, &reads);
                Ok(json!([{"type": "text", "text": format!(
                    "{}: {} finding(s) kept as annotations for review, {} dropped{}. Nothing was written.\n{}",
                    report.status,
                    report.accepted.len(),
                    report.dropped.len(),
                    if report.status == "stale" { "; the findings are of another revision and were not applied" } else { "" },
                    serde_json::to_string_pretty(&report).unwrap_or_default()
                )}]))
            }
            other => Err(format!(
                "action {other:?}: read_motion_video does metadata, read or findings"
            )),
        }
    }

    fn animate_svg(&self, arguments: &Value) -> Result<Value, String> {
        use crate::motion::{self, Cancel, Edits, FrameOptions, Limits, Motion};
        let (bytes, _) = self.svg_bytes(arguments)?;
        let asset = String::from_utf8_lossy(&bytes).into_owned();
        let text = match (&arguments["motion"], arguments["motion_path"].as_str()) {
            (Value::String(text), _) => text.clone(),
            (Value::Object(_), _) => arguments["motion"].to_string(),
            (_, Some(path)) => {
                let path = self.allowed(path)?;
                std::fs::read_to_string(&path)
                    .map_err(|problem| format!("{}: {problem}", path.display()))?
            }
            _ => return Err("give motion (a motion document) or motion_path".into()),
        };
        let document = Motion::from_json(&text).map_err(|problem| problem.to_string())?;
        let pairs = |key: &str, a: &str, b: &str| -> Vec<(String, String)> {
            arguments[key]
                .as_array()
                .map(|list| {
                    list.iter()
                        .filter_map(|item| {
                            Some((item[a].as_str()?.to_string(), item[b].as_str()?.to_string()))
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let edits = Edits {
            speed: arguments["speed"].as_f64(),
            amplitude: arguments["amplitude"].as_f64(),
            recolor: pairs("recolor", "from", "to"),
            text: pairs("text", "id", "text"),
        };
        let (document, asset, applied) = edits
            .apply(&document, &asset)
            .map_err(|problem| problem.to_string())?;
        let limits = Limits::default();
        let state = arguments["state"].as_str();
        let action = arguments["action"].as_str().unwrap_or("validate");
        let mut lines: Vec<String> = applied;
        let mut content = Vec::new();
        match action {
            "validate" => {
                let report = motion::validate(&document, &asset, &limits);
                lines.insert(
                    0,
                    format!(
                        "{} of {} binding(s) resolve{}.",
                        report.resolved.len(),
                        document.bindings.len(),
                        if report.ok() {
                            "; valid"
                        } else {
                            "; not valid"
                        }
                    ),
                );
                for issue in &report.issues {
                    lines.push(format!(
                        "{:?} {} {}: {}",
                        issue.severity, issue.code, issue.path, issue.message
                    ));
                }
            }
            "sample" => {
                let times = number_list(&arguments["at"]);
                if times.is_empty() || times.len() > MAX_FRAMES * 8 {
                    return Err(format!("at is 1 to {} times in seconds", MAX_FRAMES * 8));
                }
                let mut out = Vec::new();
                for t in times {
                    let samples = motion::sample(&document, state, t)
                        .map_err(|problem| problem.to_string())?;
                    out.push(json!({"seconds": t, "elements": samples}));
                }
                lines.push(Value::Array(out).to_string());
            }
            "frames" => {
                let times = number_list(&arguments["at"]);
                if times.is_empty() || times.len() > MAX_FRAMES {
                    return Err(format!("at is 1 to {MAX_FRAMES} times in seconds from 0"));
                }
                let options = FrameOptions {
                    state: state.map(str::to_string),
                    times,
                    width: arguments["width"].as_u64().map(|w| w.min(4096) as u32),
                };
                let report = motion::render_frames(
                    &document,
                    &asset,
                    &options,
                    &limits,
                    &Cancel::new(),
                    |frame| {
                        content.push(json!({"type": "text", "text": format!("Frame at {} s:", frame.seconds)}));
                        content.push(json!({"type": "image", "mimeType": "image/png",
                            "data": base64::engine::general_purpose::STANDARD.encode(&frame.png)}));
                        Ok(())
                    },
                )
                .map_err(|problem| problem.to_string())?;
                lines.insert(
                    0,
                    format!(
                        "{} frame(s) of state {:?} at {} × {}, drawn from the animated SVG a browser plays.",
                        report.frames, report.state, report.width, report.height
                    ),
                );
                lines.extend(report.notes.into_iter().map(|n| format!("Note: {n}.")));
            }
            "export" => {
                let lottie = arguments["format"].as_str() == Some("lottie");
                let export = if lottie {
                    motion::export_lottie(&document, &asset, state, &limits)
                } else {
                    motion::export_svg(&document, &asset, state, &limits)
                }
                .map_err(|problem| problem.to_string())?;
                lines.insert(
                    0,
                    format!(
                        "{} of state {:?}, moving {}.",
                        if lottie {
                            "Lottie JSON"
                        } else {
                            "Animated SVG (SMIL)"
                        },
                        export.report.state,
                        export.report.moved.join(", ")
                    ),
                );
                lines.extend(
                    export
                        .report
                        .dropped
                        .iter()
                        .map(|d| format!("Dropped: {d}.")),
                );
                lines.extend(export.report.notes.iter().map(|n| format!("Note: {n}.")));
                content.push(json!({"type": "text", "text": export.text}));
            }
            other => {
                return Err(format!(
                    "action {other:?} is not one of validate, sample, frames, export"
                ));
            }
        }
        content.insert(0, json!({"type": "text", "text": lines.join("\n")}));
        Ok(Value::Array(content))
    }

    /// Validate, review, preview, extract or export a layered design asset.
    /// Nothing is written unless an export names an output inside the
    /// server's folders; the source picture is never written.
    fn layered_asset(&self, arguments: &Value) -> Result<Value, String> {
        use crate::layered::{
            self, DEFAULT_REVIEW_THRESHOLD, Edit, ExportFormat, Folder, LayerDocument,
            LayeredAsset, Limits,
        };
        let limits = Limits::default();
        let asset = match (&arguments["document"], arguments["path"].as_str()) {
            (Value::Null, Some(path)) => {
                let path = self.allowed(path)?;
                LayeredAsset::open(&path, &limits).map_err(|problem| problem.to_string())?
            }
            (Value::Null, None) => return Err("give document (a layer document) or path".into()),
            (document, _) => {
                let text = match document {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                if text.len() > limits.max_document_bytes {
                    return Err("the layer document is too large".into());
                }
                let document =
                    LayerDocument::from_json(&text).map_err(|problem| problem.to_string())?;
                let base = self
                    .roots
                    .first()
                    .ok_or("the server has no folder to read assets from")?;
                let mut asset = LayeredAsset::load(document, &Folder(base), &limits);
                asset.base = Some(base.clone());
                asset
            }
        };
        let edits: Vec<Edit> = match &arguments["edits"] {
            Value::Null => Vec::new(),
            value => serde_json::from_value(value.clone())
                .map_err(|problem| format!("edits: {problem}"))?,
        };
        let (asset, mut lines) = if edits.is_empty() {
            (asset, Vec::new())
        } else {
            layered::apply(&asset, &edits, &limits).map_err(|problem| problem.to_string())?
        };
        let image = |png: &[u8]| {
            json!({"type": "image", "mimeType": "image/png",
                "data": base64::engine::general_purpose::STANDARD.encode(png)})
        };
        let pictures = |fully: bool, layers: &[String]| {
            if fully {
                "Every layer is vector art or text.".to_string()
            } else {
                format!(
                    "Stays a picture (not vectorized): {}.",
                    if layers.is_empty() {
                        "the whole output".to_string()
                    } else {
                        layers.join(", ")
                    }
                )
            }
        };
        let mut content = Vec::new();
        match arguments["action"].as_str().unwrap_or("validate") {
            "validate" => {
                let report = asset.validate(&limits);
                lines.insert(
                    0,
                    format!(
                        "{} layer(s), {} structure; {}.",
                        asset.document.walk().len(),
                        asset.document.structure.name(),
                        if report.ok() { "valid" } else { "not valid" }
                    ),
                );
                lines.extend(report.issues.iter().map(ToString::to_string));
            }
            "review" => {
                let threshold = arguments["threshold"]
                    .as_f64()
                    .unwrap_or(DEFAULT_REVIEW_THRESHOLD);
                lines.push(
                    serde_json::to_string(&layered::review(&asset, threshold))
                        .map_err(|problem| problem.to_string())?,
                );
            }
            "preview" => {
                let preview =
                    layered::preview(&asset, &limits).map_err(|problem| problem.to_string())?;
                lines.insert(
                    0,
                    "The source (left) and the composed layers (right):".into(),
                );
                if let Some(m) = &preview.visual_match {
                    lines.push(format!(
                        "Looks like the source: pixels {:.3}, structure {:.3}, edges {:.3}.",
                        m.pixels, m.structure, m.edges
                    ));
                }
                lines.push(pictures(
                    preview.composition.fully_vectorized,
                    &preview.composition.picture_layers,
                ));
                lines.extend(
                    preview
                        .composition
                        .notes
                        .iter()
                        .map(|n| format!("Note: {n}.")),
                );
                content.push(image(&preview.png));
            }
            "extract" => {
                let id = arguments["id"]
                    .as_str()
                    .ok_or("extract needs the layer id")?;
                let part = layered::extract(
                    &asset,
                    id,
                    arguments["fit"].as_bool().unwrap_or(false),
                    &limits,
                )
                .map_err(|problem| problem.to_string())?;
                lines.insert(0, format!("{id} on its own, self-contained SVG:"));
                lines.push(pictures(part.fully_vectorized, &part.picture_layers));
                lines.extend(part.notes.iter().map(|n| format!("Note: {n}.")));
                content.push(json!({"type": "text", "text": part.svg}));
            }
            "export" => {
                let format = match arguments["format"].as_str() {
                    Some(name) => Some(
                        ExportFormat::from_name(name)
                            .ok_or(format!("format {name:?} is not known"))?,
                    ),
                    None => None,
                };
                match arguments["output"].as_str() {
                    Some(output) => {
                        let output = self.allowed(output)?;
                        let report = layered::export(&asset, &output, format, 1.0, &limits)
                            .map_err(|problem| problem.to_string())?;
                        lines.insert(0, format!("Wrote {}.", output.display()));
                        lines.push(pictures(report.fully_vectorized, &report.picture_layers));
                        lines.extend(report.notes.iter().map(|n| format!("Note: {n}.")));
                    }
                    None => {
                        let composition = layered::compose(&asset, &limits)
                            .map_err(|problem| problem.to_string())?;
                        if format == Some(ExportFormat::Png) {
                            let canvas = &asset.document.canvas;
                            let png = layered::render_png(
                                &composition.svg,
                                canvas.width.round().max(1.0) as u32,
                                canvas.height.round().max(1.0) as u32,
                                &limits,
                            )
                            .map_err(|problem| problem.to_string())?;
                            lines.insert(0, "PNG of the composed layers; PNG is a picture.".into());
                            content.push(image(&png));
                        } else if format.is_none() || format == Some(ExportFormat::Svg) {
                            lines.insert(0, "SVG of the composed layers:".into());
                            lines.push(pictures(
                                composition.fully_vectorized,
                                &composition.picture_layers,
                            ));
                            content.push(json!({"type": "text", "text": composition.svg}));
                        } else {
                            return Err("give output (a new file in the server's folders) for PPTX, DOCX, XLSX, draw.io or PDF".into());
                        }
                        lines.extend(composition.notes.iter().map(|n| format!("Note: {n}.")));
                    }
                }
            }
            other => {
                return Err(format!(
                    "action {other:?} is not one of validate, review, preview, extract, export"
                ));
            }
        }
        content.insert(0, json!({"type": "text", "text": lines.join("\n")}));
        Ok(Value::Array(content))
    }

    fn library_search(&self, arguments: &Value) -> Result<Value, String> {
        let query = arguments["query"].as_str().unwrap_or("");
        let entries = if query.is_empty() {
            self.options.library.list().map(|(entries, _)| entries)
        } else {
            self.options.library.search(query)
        }
        .map_err(|problem| problem.to_string())?;
        let limit = arguments["limit"].as_u64().unwrap_or(20).clamp(1, 200) as usize;
        let rows: Vec<Value> = entries
            .iter()
            .take(limit)
            .map(|entry| {
                json!({
                    "id": entry.id, "title": entry.title, "tags": entry.tags,
                    "source": entry.source.name, "format": entry.source_format,
                    "pages": entry.page_count, "warnings": entry.warning_count,
                    "converted_at": entry.converted_at,
                })
            })
            .collect();
        Ok(json!([{"type": "text", "text": format!(
            "{} of {} entr{} in the library.\n{}",
            rows.len(),
            entries.len(),
            if entries.len() == 1 { "y" } else { "ies" },
            serde_json::to_string_pretty(&rows).unwrap_or_default()
        )}]))
    }
}

/// The annotation tools: anchors and annotations on a document, checked
/// without any model. Each call converts the document again; nothing is
/// written.
impl Server {
    /// The sidecar given as `annotations` (an object or JSON text) or
    /// `annotations_path`.
    fn sidecar(&self, arguments: &Value) -> Result<Value, String> {
        match (
            &arguments["annotations"],
            arguments["annotations_path"].as_str(),
        ) {
            (Value::Object(_), _) => Ok(arguments["annotations"].clone()),
            (Value::String(text), _) => serde_json::from_str(text)
                .map_err(|problem| format!("annotations is not JSON: {problem}")),
            (_, Some(path)) => {
                let path = self.allowed(path)?;
                let bytes =
                    crate::convert::read_limited_file(&path, MAX_LINE_BYTES as u64, "annotations")
                        .map_err(|problem| problem.to_string())?;
                serde_json::from_slice(&bytes)
                    .map_err(|problem| format!("{}: {problem}", path.display()))
            }
            _ => Err("give annotations (the sidecar JSON) or annotations_path".into()),
        }
    }

    /// The document at `key`, indexed under the id given, the sidecar's,
    /// or the default.
    fn indexed(
        &self,
        arguments: &Value,
        key: &str,
        sidecar: Option<&Value>,
        include_svg: bool,
    ) -> Result<crate::sdk::IndexedDocument, String> {
        let input = self.allowed(arguments[key].as_str().unwrap_or(""))?;
        if !input.is_file() {
            return Err(format!("{} is not a file", input.display()));
        }
        let document_id = arguments["document_id"]
            .as_str()
            .or_else(|| sidecar.and_then(|value| value["documentId"].as_str()))
            .map(str::to_string);
        crate::sdk::index_path(
            &input,
            &self.options.convert,
            crate::sdk::IndexOptions {
                document_id,
                include_svg,
                ..crate::sdk::IndexOptions::default()
            },
        )
        .map_err(|problem| format!("could not index {}: {problem}", input.display()))
    }

    fn annotation_set(sidecar: Value) -> Result<crate::sdk::AnnotationSet, String> {
        serde_json::from_value(sidecar).map_err(|problem| {
            format!("not an annotation sidecar ({problem}); validate_annotations says why")
        })
    }

    fn index_document(&self, arguments: &Value) -> Result<Value, String> {
        let document = self.indexed(arguments, "input", None, false)?;
        let mut text = format!(
            "{} page(s) of {} ({}); coordinates are page points from the top left, y down.\n{}",
            document.manifest.page_count,
            document.manifest.source_name,
            document.manifest.source_format,
            serde_json::to_string_pretty(&document.manifest).unwrap_or_default()
        );
        if let Some(page) = arguments["page"].as_str().map(str::to_string).or_else(|| {
            arguments["page"]
                .as_u64()
                .map(|number| crate::sdk::manifest::page_id(number as usize))
        }) {
            let page_index = document
                .pages
                .iter()
                .find(|indexed| indexed.elements.page_id == page)
                .ok_or_else(|| format!("the document has no page {page}"))?;
            let limit = arguments["max_elements"]
                .as_u64()
                .unwrap_or(300)
                .clamp(1, 20_000) as usize;
            let mut elements = page_index.elements.clone();
            let total = elements.elements.len();
            if total > limit {
                elements.elements.truncate(limit);
                elements.truncated = true;
            }
            text.push_str(&format!(
                "\n\nElement index of {page}: {} of {total} element(s).\n{}",
                elements.elements.len(),
                serde_json::to_string(&elements).unwrap_or_default()
            ));
        }
        Ok(json!([{"type": "text", "text": text}]))
    }

    fn validate_annotations(&self, arguments: &Value) -> Result<Value, String> {
        let sidecar = self.sidecar(arguments)?;
        let document = match arguments["input"].as_str() {
            Some(_) => Some(self.indexed(arguments, "input", Some(&sidecar), false)?),
            None => None,
        };
        let indexes = document
            .as_ref()
            .map(crate::sdk::IndexedDocument::indexes)
            .unwrap_or_default();
        let report = crate::sdk::validate(
            &sidecar,
            document.as_ref().map(|document| &document.manifest),
            &indexes,
        );
        Ok(json!([{"type": "text", "text": format!(
            "{} annotation(s): {} error(s), {} warning(s){}.\n{}",
            report.annotations,
            report.errors,
            report.warnings,
            if document.is_none() { "; give input to check the targets exist" } else { "" },
            serde_json::to_string_pretty(&report).unwrap_or_default()
        )}]))
    }

    fn resolve_annotations(&self, arguments: &Value) -> Result<Value, String> {
        let sidecar = self.sidecar(arguments)?;
        let document = self.indexed(arguments, "input", Some(&sidecar), false)?;
        let set = Self::annotation_set(sidecar)?;
        let resolutions = crate::sdk::resolve_all(&set, &document.manifest, &document.indexes());
        let resolved = resolutions
            .iter()
            .filter(|resolution| resolution.status == crate::sdk::ResolutionStatus::Resolved)
            .count();
        Ok(json!([{"type": "text", "text": format!(
            "{resolved} of {} annotation(s) resolved; boxes are page points.\n{}",
            resolutions.len(),
            serde_json::to_string_pretty(&resolutions).unwrap_or_default()
        )}]))
    }

    fn hit_test(&self, arguments: &Value) -> Result<Value, String> {
        let document = self.indexed(arguments, "input", None, false)?;
        let page = arguments["page"].as_str().unwrap_or("page-0001");
        let manifest_page = document
            .manifest
            .page(page)
            .ok_or_else(|| format!("the document has no page {page}"))?;
        let index = &document
            .pages
            .iter()
            .find(|indexed| indexed.elements.page_id == page)
            .ok_or_else(|| format!("the document has no page {page}"))?
            .elements;
        let (Some(x), Some(y)) = (arguments["x"].as_f64(), arguments["y"].as_f64()) else {
            return Err("x and y are required".into());
        };
        let space: crate::sdk::CoordinateSpace =
            serde_json::from_value(arguments.get("space").cloned().unwrap_or(json!("page-pt")))
                .map_err(|problem| format!("space: {problem}"))?;
        let viewport: Option<crate::sdk::Viewport> = match arguments.get("viewport") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                serde_json::from_value(value.clone())
                    .map_err(|problem| format!("viewport: {problem}"))?,
            ),
        };
        let matrix = crate::sdk::space_to_page(manifest_page, space, viewport.as_ref())?;
        let at = crate::sdk::geometry::apply(matrix, [x, y]);
        let hits = crate::sdk::hit_test(index, at, &crate::sdk::HitTestOptions::default());
        Ok(json!([{"type": "text", "text": format!(
            "{} element(s) at {:.2}, {:.2} pt on {page}, topmost first.\n{}",
            hits.len(),
            at[0],
            at[1],
            serde_json::to_string_pretty(&hits).unwrap_or_default()
        )}]))
    }

    fn draw_annotations(&self, arguments: &Value) -> Result<Value, String> {
        let sidecar = self.sidecar(arguments)?;
        let document = self.indexed(arguments, "input", Some(&sidecar), true)?;
        let set = Self::annotation_set(sidecar)?;
        let page = arguments["page"].as_str().unwrap_or("page-0001");
        let position = document
            .manifest
            .pages
            .iter()
            .position(|candidate| candidate.page_id == page)
            .ok_or_else(|| format!("the document has no page {page}"))?;
        let indexes = document.indexes();
        let resolutions = crate::sdk::resolve_all(&set, &document.manifest, &indexes);
        let annotations: Vec<_> = set.annotations.iter().collect();
        let page_svg = document.pages[position].svg.clone().unwrap_or_default();
        let composed = crate::sdk::compose(
            &document.manifest.pages[position],
            page_svg.as_bytes(),
            &annotations,
            &resolutions,
            &crate::sdk::OverlayOptions::default(),
        );
        let folder = tempfile::tempdir().map_err(|problem| problem.to_string())?;
        let svg = folder.path().join("overlay.svg");
        let png = folder.path().join("overlay.png");
        std::fs::write(&svg, &composed).map_err(|problem| problem.to_string())?;
        crate::svg_to_document(&svg, &png, &crate::ReverseOptions::default())
            .map_err(|problem| format!("could not draw the overlay: {problem}"))?;
        let image = std::fs::read(&png).map_err(|problem| problem.to_string())?;
        let on_page: Vec<_> = resolutions
            .iter()
            .filter(|resolution| resolution.page_id == page)
            .collect();
        let drawn = on_page
            .iter()
            .filter(|resolution| resolution.status == crate::sdk::ResolutionStatus::Resolved)
            .count();
        Ok(json!([
            {"type": "image", "mimeType": "image/png",
             "data": base64::engine::general_purpose::STANDARD.encode(image)},
            {"type": "text", "text": format!(
                "{page} with {drawn} of {} annotation(s) drawn over it: manual in blue, model proposals in amber, undecided ones dashed. Unresolved annotations are not drawn; resolve_annotations says why.",
                on_page.len()
            )}
        ]))
    }

    fn reanchor_annotations(&self, arguments: &Value) -> Result<Value, String> {
        let sidecar = self.sidecar(arguments)?;
        let before = self.indexed(arguments, "before", Some(&sidecar), false)?;
        let after = self.indexed(arguments, "after", Some(&sidecar), false)?;
        let set = Self::annotation_set(sidecar)?;
        let results = crate::sdk::reanchor_all(
            &set,
            (&before.manifest, &before.indexes()),
            (&after.manifest, &after.indexes()),
        );
        let count = |status: crate::sdk::ResolutionStatus| {
            results
                .iter()
                .filter(|result| result.status == status)
                .count()
        };
        Ok(json!([{"type": "text", "text": format!(
            "{} resolved, {} orphaned, {} ambiguous of {}. Resolved annotations come back retargeted to the new revision; orphaned and ambiguous ones need a person.\n{}",
            count(crate::sdk::ResolutionStatus::Resolved),
            count(crate::sdk::ResolutionStatus::Orphaned),
            count(crate::sdk::ResolutionStatus::Ambiguous),
            results.len(),
            serde_json::to_string_pretty(&results).unwrap_or_default()
        )}]))
    }
}

/// The session tools: read and check session JSON, and dry-run commands on a
/// copy. A host applies commands with a runtime that has the reducer; these
/// tools write nothing.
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

    /// The document given as `document` / `document_path` (the JSON
    /// indexDocument returns), or the file at `input` indexed under the
    /// session's document id.
    fn session_document(
        &self,
        arguments: &Value,
        document_id: Option<&str>,
    ) -> Result<Option<crate::sdk::SessionDocument>, String> {
        if !arguments["document"].is_null() || arguments["document_path"].is_string() {
            let value = self.json_argument(arguments, "document", "document_path")?;
            return crate::sdk::json::session_document(&value).map(Some);
        }
        if arguments["input"].as_str().is_none() {
            return Ok(None);
        }
        let id = document_id.map(|id| json!({"documentId": id}));
        let indexed = self.indexed(arguments, "input", id.as_ref(), false)?;
        let indexes = indexed.indexes();
        crate::sdk::SessionDocument::new(indexed.manifest, indexes).map(Some)
    }

    fn read_session(&self, arguments: &Value) -> Result<Value, String> {
        use crate::sdk::session::{DocumentSession, OutcomeStatus, replay};
        let value = self.json_argument(arguments, "session", "session_path")?;
        let session: DocumentSession = serde_json::from_value(value)
            .map_err(|problem| format!("not a session ({problem}); validate_session says why"))?;
        let document = self.session_document(arguments, Some(&session.source.document_id))?;
        let mut summary = json!({
            "sessionId": session.session_id,
            "status": session.status,
            "source": session.source,
            "displayRevision": session.display.display_revision,
            "renditionId": session.display.rendition_id,
            "permissions": session.permissions,
            "capabilities": session.capabilities,
            "snapshot": session.snapshot(),
            "currentDecisions": session.current_decisions(),
            "otherDecisions": session.decisions.iter()
                .filter(|decision| decision.display_revision != session.display.display_revision)
                .map(|decision| &decision.decision_id).collect::<Vec<_>>(),
            "respecify": session.respecify,
            "unsaved": session.unsaved(),
            "recovered": session.recovered.len(),
        });
        let mut notes = Vec::new();
        if let Some(document) = &document {
            let same = document.display_revision == session.display.display_revision;
            summary["documentDisplayRevision"] = json!(document.display_revision);
            if !same {
                notes.push("the document is another display than the session's: decisions are not in force on it; re-create the session on it (docsvg session reopen) to list what to specify again".to_string());
            }
        }
        if !arguments["commands"].is_null() || arguments["commands_path"].is_string() {
            let commands = self.json_argument(arguments, "commands", "commands_path")?;
            let commands = commands
                .get("commands")
                .unwrap_or(&commands)
                .as_array()
                .cloned()
                .ok_or("commands are a JSON array")?;
            let (after, outcomes) = replay(&session, &commands, document.as_ref());
            let rejected = outcomes
                .iter()
                .filter(|outcome| outcome.status == OutcomeStatus::Rejected)
                .count();
            notes.push(format!(
                "dry run of {} command(s): {rejected} rejected; nothing was written",
                outcomes.len()
            ));
            summary["dryRun"] = json!({"outcomes": outcomes, "snapshot": after.snapshot()});
        }
        let snapshot = session.snapshot();
        Ok(json!([{"type": "text", "text": format!(
            "Session {} is {} ({} access) at annotation revision {} (stored {}), {} decision(s), {} unsaved change(s), {} to specify again.{}\n{}",
            session.session_id,
            serde_json::to_value(session.status).ok().and_then(|value| value.as_str().map(str::to_string)).unwrap_or_default(),
            session.permissions.level.name(),
            snapshot.annotation_revision,
            snapshot.persisted_revision,
            snapshot.decisions,
            snapshot.unsaved_changes,
            snapshot.respecify.len(),
            notes.iter().map(|note| format!("\n{note}")).collect::<String>(),
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        )}]))
    }

    fn validate_session(&self, arguments: &Value) -> Result<Value, String> {
        let value = self.json_argument(arguments, "value", "path")?;
        let document_id = value["source"]["documentId"]
            .as_str()
            .or_else(|| value["documentId"].as_str())
            .map(str::to_string);
        let document = self.session_document(arguments, document_id.as_deref())?;
        let report =
            crate::sdk::session::validate(&value, arguments["kind"].as_str(), document.as_ref());
        Ok(json!([{"type": "text", "text": format!(
            "{} {}: {} issue(s).\n{}",
            report.kind,
            if report.valid { "is valid" } else { "is not valid" },
            report.issues.len(),
            serde_json::to_string_pretty(&report).unwrap_or_default()
        )}]))
    }
}

impl Server {
    /// The workspace a call names: `workspace` inline (an object or JSON
    /// text) or `path`, a file inside the roots.
    fn workspace_input(
        &self,
        arguments: &Value,
    ) -> Result<(crate::workspace::Workspace, Option<PathBuf>), String> {
        use crate::workspace::parse_workspace;
        let findings = |diagnostics: Vec<crate::visual_spec::Diagnostic>| {
            let mut text = String::from("The workspace cannot be read:");
            for diagnostic in diagnostics {
                text.push_str(&format!("\n- {diagnostic}"));
            }
            text
        };
        match (&arguments["workspace"], arguments["path"].as_str()) {
            (Value::Object(_), _) => Ok((
                parse_workspace(&arguments["workspace"].to_string()).map_err(findings)?,
                None,
            )),
            (Value::String(text), _) => Ok((parse_workspace(text).map_err(findings)?, None)),
            (Value::Null, Some(path)) => {
                let path = self.allowed(path)?;
                let size = std::fs::metadata(&path)
                    .map_err(|problem| format!("{}: {problem}", path.display()))?
                    .len();
                if size > crate::workspace::MAX_WORKSPACE_BYTES as u64 {
                    return Err(format!("{} is too large to read", path.display()));
                }
                let text = std::fs::read_to_string(&path)
                    .map_err(|problem| format!("{}: {problem}", path.display()))?;
                Ok((parse_workspace(&text).map_err(findings)?, Some(path)))
            }
            _ => {
                Err("give path (a workspace file) or workspace (the workspace as an object)".into())
            }
        }
    }

    /// Draws the scene and lists its structure. Changes nothing.
    fn workspace_render(&self, arguments: &Value) -> Result<Value, String> {
        use crate::workspace::{DEFAULT_ELEMENT_LIMIT, RenderOptions, render};
        let (workspace, _) = self.workspace_input(arguments)?;
        let region = match &arguments["region"] {
            Value::Null => None,
            value => Some(
                serde_json::from_value::<crate::visual_spec::Frame>(value.clone())
                    .map_err(|_| "region is {x, y, width, height} in the scene's units")?,
            ),
        };
        let image = arguments["image"].as_str().unwrap_or("png");
        if !["png", "svg", "none"].contains(&image) {
            return Err("image is png, svg or none".into());
        }
        let options = RenderOptions {
            region,
            image: image != "none",
            structure: arguments["structure"].as_bool().unwrap_or(true),
            limit: arguments["limit"]
                .as_u64()
                .map_or(DEFAULT_ELEMENT_LIMIT, |limit| limit as usize),
            ..RenderOptions::default()
        };
        let mut view = render(&workspace, &options).map_err(|diagnostics| {
            let mut text = String::from("The scene was not drawn:");
            for diagnostic in diagnostics {
                text.push_str(&format!("\n- {diagnostic}"));
            }
            text
        })?;
        let svg = view.svg.take();
        let mut content = Vec::new();
        if let Some(svg) = svg {
            if image == "png" {
                let drawn = crate::review::render_png(
                    svg.as_bytes(),
                    &crate::review::RenderOptions::default(),
                )
                .map_err(|problem| format!("could not draw the scene: {problem}"))?;
                content.push(json!({"type": "image", "mimeType": "image/png",
                    "data": base64::engine::general_purpose::STANDARD.encode(drawn.png)}));
            } else {
                content.push(json!({"type": "text", "text": svg}));
            }
        }
        let text = serde_json::to_string(&view).map_err(|problem| problem.to_string())?;
        content.push(json!({"type": "text", "text": text}));
        Ok(Value::Array(content))
    }

    /// Answers geometry queries. Changes nothing.
    fn workspace_query(&self, arguments: &Value) -> Result<Value, String> {
        let (workspace, _) = self.workspace_input(arguments)?;
        let queries = match &arguments["queries"] {
            Value::String(text) => text.clone(),
            Value::Null => return Err("queries (a list of {\"query\": ...}) is required".into()),
            value => value.to_string(),
        };
        let queries = crate::workspace::parse_queries(&queries).map_err(|diagnostics| {
            diagnostics
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        let answers = workspace.query(&queries).map_err(|diagnostics| {
            diagnostics
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        let text = serde_json::to_string(&answers).map_err(|problem| problem.to_string())?;
        Ok(json!([{"type": "text", "text": format!(
            "Revision {}. Measured by docsvg from the drawn geometry (exactness exact, approximate or unknown; reasons say why):\n{text}",
            workspace.revision
        )}]))
    }

    /// Applies one call on the revision it names.
    fn workspace_apply(&self, arguments: &Value) -> Result<Value, String> {
        use crate::workspace::{ApplyError, parse_request};
        let (workspace, path) = self.workspace_input(arguments)?;
        let call = match &arguments["call"] {
            Value::String(text) => text.clone(),
            Value::Null => {
                return Err("call ({expected_revision, units, actor, ops}) is required".into());
            }
            value => value.to_string(),
        };
        let request = parse_request(&call).map_err(|diagnostics| {
            diagnostics
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        let refused = |error: ApplyError| {
            format!(
                "{error}\n{}",
                serde_json::to_string(&error).unwrap_or_default()
            )
        };
        let applied = workspace.apply(&request).map_err(refused)?;
        let target = match arguments["output"].as_str() {
            Some(output) => Some(self.allowed(output)?),
            None => path.clone(),
        };
        let json_text = applied
            .workspace
            .to_json()
            .map_err(|problem| problem.to_string())?;
        if let Some(target) = &target {
            if path.as_ref() == Some(target) {
                // The file may have moved on since it was read.
                let (now, _) = self.workspace_input(&json!({"path": target.to_string_lossy()}))?;
                if now.revision != workspace.revision {
                    return Err(refused(now.apply(&request).err().unwrap_or_else(|| {
                        unreachable!("a call on an older revision is a conflict")
                    })));
                }
            }
            let folder = target.parent().unwrap_or(Path::new("."));
            let mut file =
                tempfile::NamedTempFile::new_in(folder).map_err(|problem| problem.to_string())?;
            std::io::Write::write_all(&mut file, json_text.as_bytes())
                .map_err(|problem| problem.to_string())?;
            if let Ok(existing) = std::fs::metadata(target) {
                std::fs::set_permissions(file.path(), existing.permissions())
                    .map_err(|problem| problem.to_string())?;
            }
            file.persist(target)
                .map_err(|problem| format!("{}: {problem}", target.display()))?;
        }
        let mut result = serde_json::to_value(&applied).map_err(|problem| problem.to_string())?;
        if target.is_none() {
            result["workspace"] =
                serde_json::to_value(&applied.workspace).map_err(|problem| problem.to_string())?;
        }
        let summary = format!(
            "Applied as revision {}{}: {} added, {} removed, {} changed.{}",
            applied.revision,
            target
                .as_ref()
                .map(|target| format!(" and written to {}", target.display()))
                .unwrap_or_default(),
            applied.diff.added.len(),
            applied.diff.removed.len(),
            applied.diff.changed.len(),
            applied
                .task
                .as_ref()
                .map(|task| format!(" Task solved: {}.", task.solved))
                .unwrap_or_default()
        );
        Ok(json!([
            {"type": "text", "text": summary},
            {"type": "text", "text": result.to_string()}
        ]))
    }
}

impl Server {
    /// A JSON value given inline (object, array or JSON text) or read from
    /// an allowed path, as text: observations may be JSON Lines.
    fn text_argument(
        &self,
        arguments: &Value,
        key: &str,
        path_key: &str,
    ) -> Result<String, String> {
        match (&arguments[key], arguments[path_key].as_str()) {
            (Value::String(text), _) => Ok(text.clone()),
            (Value::Null, Some(path)) => {
                let path = self.allowed(path)?;
                let bytes = crate::convert::read_limited_file(&path, 256 * 1024 * 1024, key)
                    .map_err(|problem| problem.to_string())?;
                String::from_utf8(bytes).map_err(|_| format!("{} is not UTF-8", path.display()))
            }
            (Value::Null, None) => Err(format!("give {key} or {path_key}")),
            (value, _) => Ok(value.to_string()),
        }
    }

    /// Applies observations to a bound drawing and shows the states over it.
    fn evaluate_bindings(&self, arguments: &Value) -> Result<Value, String> {
        use crate::binding;
        let document =
            binding::parse_document(&self.text_argument(arguments, "binding", "binding_path")?)
                .map_err(|problem| problem.to_string())?;
        let observations: Vec<binding::Observation> = binding::read_records(
            "observations",
            &self.text_argument(arguments, "observations", "observations_path")?,
        )
        .map_err(|problem| problem.to_string())?;
        let drawing = self.allowed(arguments["drawing"].as_str().unwrap_or(""))?;
        if !drawing.is_file() {
            return Err(format!("{} is not a file", drawing.display()));
        }
        let indexed = crate::sdk::index_path(
            &drawing,
            &self.options.convert,
            crate::sdk::IndexOptions {
                document_id: Some(document.drawing.document_id.clone()),
                include_svg: true,
                ..crate::sdk::IndexOptions::default()
            },
        )
        .map_err(|problem| format!("could not index {}: {problem}", drawing.display()))?;
        let capabilities: Option<Vec<String>> = arguments["capabilities"].as_array().map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        });
        let evaluated = binding::evaluate_drawing(
            &document,
            &indexed,
            &observations,
            &binding::EvaluateOptions {
                now: arguments["now"].as_str().map(str::to_string),
                capabilities,
            },
        )
        .map_err(|problem| problem.to_string())?;
        let evaluation = &evaluated.evaluation;
        let mut content = Vec::new();
        if let Some((page, svg)) = evaluated.overlays.first() {
            let folder = tempfile::tempdir().map_err(|problem| problem.to_string())?;
            let svg_path = folder.path().join("state.svg");
            let png = folder.path().join("state.png");
            std::fs::write(&svg_path, svg).map_err(|problem| problem.to_string())?;
            crate::svg_to_document(&svg_path, &png, &crate::ReverseOptions::default())
                .map_err(|problem| format!("could not draw the overlay: {problem}"))?;
            let image = std::fs::read(&png).map_err(|problem| problem.to_string())?;
            content.push(json!({"type": "image", "mimeType": "image/png",
                "data": base64::engine::general_purpose::STANDARD.encode(image)}));
            content.push(json!({"type": "text", "text": format!(
                "{page} with each bound element in the colour of its state; dashed outlines are inferred or stale readings, and bindings that did not resolve are listed at the foot."
            )}));
        }
        let states: Vec<String> = evaluation
            .summary
            .states
            .iter()
            .map(|(state, count)| format!("{count} {state}"))
            .collect();
        content.push(json!({"type": "text", "text": format!(
            "{} binding(s) at {}: {}. {} re-observation request(s) ready, {} held; the drawing is {}. Requests ask for an observation only; nothing commands equipment or a robot.\n{}",
            evaluation.summary.bindings,
            evaluation.evaluated_at,
            states.join(", "),
            evaluation.summary.requests_ready,
            evaluation.summary.requests_held,
            evaluation.drawing.status,
            serde_json::to_string_pretty(evaluation).unwrap_or_default()
        )}));
        Ok(Value::Array(content))
    }
}

impl Server {
    /// Draws a visual spec into the formats asked for, or only checks it.
    fn compose_visual(&self, arguments: &Value) -> Result<Value, String> {
        use crate::visual_spec::{
            ComposeOptions, Diagnostic, ExportOptions, FolderAssets, OutputFormat, apply_changes,
            compose_spec_files, has_errors, parse_changes, parse_spec, validate,
        };
        let findings = |diagnostics: &[Diagnostic]| {
            let mut text = format!(
                "The visual spec was not drawn: {} finding(s). Fix the errors and call compose_visual again.\n",
                diagnostics.len()
            );
            for diagnostic in diagnostics {
                text.push_str(&format!("- {diagnostic}\n"));
            }
            text
        };
        let (spec_text, base) = match (&arguments["spec"], arguments["path"].as_str()) {
            (Value::Object(_), _) => (arguments["spec"].to_string(), None),
            (Value::String(text), _) => (text.clone(), None),
            (Value::Null, Some(path)) => {
                let path = self.allowed(path)?;
                let text = std::fs::read_to_string(&path)
                    .map_err(|problem| format!("{}: {problem}", path.display()))?;
                (text, path.parent().map(Path::to_path_buf))
            }
            _ => {
                return Err(
                    "give spec (the visual spec as an object) or path (a spec file)".into(),
                );
            }
        };
        let base = match base.or_else(|| self.roots.first().cloned()) {
            Some(base) => base,
            None => return Err("the server has no folder to read pictures from".into()),
        };
        let resolver = FolderAssets::new(&base);
        let spec = parse_spec(&spec_text).map_err(|diagnostics| findings(&diagnostics))?;
        let changes = match &arguments["changes"] {
            Value::Null => Vec::new(),
            value => {
                parse_changes(&value.to_string()).map_err(|diagnostics| findings(&diagnostics))?
            }
        };
        let options = ComposeOptions {
            allow_missing_assets: arguments["allow_missing_assets"].as_bool().unwrap_or(false),
            ..ComposeOptions::default()
        };
        if arguments["check_only"].as_bool().unwrap_or(false) {
            let spec =
                apply_changes(&spec, &changes).map_err(|diagnostics| findings(&diagnostics))?;
            let diagnostics = validate(&spec, &resolver, &options);
            if has_errors(&diagnostics) {
                return Err(findings(&diagnostics));
            }
            let mut text = format!(
                "The visual spec is valid ({} warning(s)).",
                diagnostics.len()
            );
            for diagnostic in &diagnostics {
                text.push_str(&format!("\n- {diagnostic}"));
            }
            return Ok(json!([{"type": "text", "text": text}]));
        }
        let output = self.allowed(
            arguments["output"]
                .as_str()
                .ok_or("output (a folder for the files) is required unless check_only is true")?,
        )?;
        let formats = match arguments["formats"].as_array() {
            None => OutputFormat::ALL.to_vec(),
            Some(names) => names
                .iter()
                .map(|name| {
                    name.as_str()
                        .and_then(OutputFormat::from_name)
                        .ok_or_else(|| format!("formats are svg, png, pdf and pptx, not {name}"))
                })
                .collect::<Result<_, _>>()?,
        };
        let report = compose_spec_files(
            &spec,
            &resolver,
            &output,
            &changes,
            &options,
            &ExportOptions {
                formats,
                stem: arguments["name"].as_str().unwrap_or("diagram").to_owned(),
            },
        )
        .map_err(|rejected| findings(&rejected.diagnostics))?;
        let mut text = format!(
            "Drew {} element(s) and {} connector(s) into {}.",
            report.elements,
            report.connectors,
            output.display()
        );
        for item in &report.outputs {
            let counts = item.editable;
            text.push_str(&format!(
                "\n- {:?} {} ({}): {} text, {} shapes, {} connectors, {} images editable; {} picture(s). {}",
                item.format,
                item.path,
                item.fidelity,
                counts.text,
                counts.shapes,
                counts.connectors,
                counts.images,
                counts.pictures,
                item.connectors
            ));
        }
        text.push_str(&format!(
            "\nSidecar (ids, relations, connector ends, data): {}. Missing glyphs: {}; lines out of their frame: {}; unresolved assets: {}; warnings: {}.",
            report.sidecar,
            report.text.missing_glyphs.len(),
            report.text.overflow.len(),
            report.unresolved_assets.len(),
            report.diagnostics.len()
        ));
        if !report.text.missing_glyphs.is_empty() || !report.text.overflow.is_empty() {
            text.push_str(" Check the PNG with render_svg or fix the text the report names.");
        }
        Ok(json!([
            {"type": "text", "text": text},
            {"type": "text", "text": serde_json::to_string(&report).unwrap_or_default()}
        ]))
    }
}

/// `approve` as page rectangles: each `{x, y, width, height}` or
/// `[x, y, width, height]`.
fn approved_regions(value: &Value) -> Result<Vec<crate::check::PageRect>, String> {
    let Some(list) = value.as_array() else {
        return match value {
            Value::Null => Ok(Vec::new()),
            _ => Err("approve is a list of {x, y, width, height} rectangles".into()),
        };
    };
    list.iter()
        .enumerate()
        .map(|(index, item)| {
            let numbers: Option<Vec<f64>> = match item {
                Value::Array(values) => values.iter().map(Value::as_f64).collect(),
                Value::Object(_) => ["x", "y", "width", "height"]
                    .iter()
                    .map(|key| item[*key].as_f64())
                    .collect(),
                _ => None,
            };
            let Some([x, y, width, height]) = numbers.and_then(|n| <[f64; 4]>::try_from(n).ok())
            else {
                return Err(format!("approve[{index}] is not {{x, y, width, height}}"));
            };
            crate::check::PageRect::new(x, y, width, height)
                .map_err(|problem| format!("approve[{index}]: {problem}"))
        })
        .collect()
}

/// The protected render check in words: preservation first, then the
/// requested change, kept apart.
fn protected_summary(report: &crate::check::ProtectedReport) -> String {
    use crate::check::Preservation;
    let place = |change: &crate::check::PixelChange| {
        change
            .damage
            .map(|rect| {
                format!(
                    " within x {}, y {}, width {}, height {}",
                    rect.x, rect.y, rect.width, rect.height
                )
            })
            .unwrap_or_default()
    };
    let mut text = match (&report.status, &report.preservation) {
        (Preservation::Unverified, _) | (_, None) => format!(
            "\nPreservation UNVERIFIED (this is not a pass): {}.",
            report.unverified.as_deref().unwrap_or("not checked")
        ),
        (status, Some(kept)) => format!(
            "\nPreservation (both drawn at {} × {} px, tolerance {}): {}: {} of {} protected pixel(s) changed outside the approved regions{}.{}",
            report.width,
            report.height,
            report.tolerance,
            if *status == Preservation::Preserved {
                "preserved"
            } else {
                "changed"
            },
            kept.changed_pixels,
            kept.pixels,
            place(kept),
            if *status == Preservation::Changed {
                " Undo what changed there unless the user asked for it."
            } else {
                ""
            }
        ),
    };
    if let Some(requested) = &report.requested_change {
        text.push_str(&format!(
            "\nRequested change: {} of {} approved pixel(s) changed{}.",
            requested.changed_pixels,
            requested.pixels,
            place(requested)
        ));
    }
    for note in &report.notes {
        text.push_str(&format!("\nNote: {note}."));
    }
    text
}

/// A `{x, y, width, height}` object as a page rectangle.
fn page_rect(value: &Value) -> Result<crate::check::PageRect, String> {
    let number = |name: &str| {
        value[name]
            .as_f64()
            .ok_or(format!("a rectangle needs a number {name}"))
    };
    crate::check::PageRect::new(
        number("x")?,
        number("y")?,
        number("width")?,
        number("height")?,
    )
}

fn number_list(value: &Value) -> Vec<f64> {
    match value {
        Value::Array(list) => list.iter().filter_map(Value::as_f64).collect(),
        value => value.as_f64().into_iter().collect(),
    }
}

/// The capability table, for the MCP server unless another runtime is asked
/// for.
fn capabilities(arguments: &Value) -> Result<Value, String> {
    use crate::capabilities::Runtime;
    let runtime = match arguments["runtime"].as_str() {
        Some(name) => Runtime::from_name(name)
            .ok_or_else(|| format!("runtime is one of {}", Runtime::NAMES.join(", ")))?,
        None => Runtime::Mcp,
    };
    let table = crate::capabilities::capabilities(runtime);
    let text = serde_json::to_string(&table).map_err(|problem| problem.to_string())?;
    Ok(json!([{"type": "text", "text": text}]))
}

impl Server {
    /// Fills a production template from data and draws every record and
    /// channel, or only checks them.
    fn render_template(&self, arguments: &Value) -> Result<Value, String> {
        use crate::templates::{
            CopyProvider, CopySet, DataKind, NoCopy, RenderOptions, SourceInfo, Sources,
            check_records, check_template, parse_template, read_data, read_json_value, render,
            sha256_hex,
        };
        use crate::visual_spec::{Diagnostic, OutputFormat, has_errors};
        let findings = |diagnostics: &[Diagnostic]| {
            let mut text = format!(
                "The template was not drawn: {} finding(s). Fix the errors and call render_template again.\n",
                diagnostics.len()
            );
            for diagnostic in diagnostics {
                text.push_str(&format!("- {diagnostic}\n"));
            }
            text
        };
        let first_root = || {
            self.roots
                .first()
                .cloned()
                .ok_or_else(|| "the server has no folder to read pictures from".to_owned())
        };
        let folder = |path: &Path| {
            path.parent()
                .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
        };
        let (template_text, template_info, template_folder) = match &arguments["template"] {
            Value::String(path) => {
                let path = self.allowed(path)?;
                let bytes = std::fs::read(&path)
                    .map_err(|problem| format!("{}: {problem}", path.display()))?;
                (
                    String::from_utf8_lossy(&bytes).into_owned(),
                    SourceInfo {
                        path: path.to_string_lossy().into_owned(),
                        sha256: sha256_hex(&bytes),
                    },
                    folder(&path),
                )
            }
            Value::Object(_) => {
                let text = arguments["template"].to_string();
                let info = SourceInfo {
                    path: "(inline)".into(),
                    sha256: sha256_hex(text.as_bytes()),
                };
                (text, info, first_root()?)
            }
            _ => {
                return Err(
                    "template (a template file, or the template as an object) is required".into(),
                );
            }
        };
        let template =
            parse_template(&template_text).map_err(|diagnostics| findings(&diagnostics))?;
        let copy = match &arguments["copy"] {
            Value::Null => None,
            value => Some(
                serde_json::from_value::<CopySet>(value.clone())
                    .map_err(|problem| format!("copy is not a copy set: {problem}"))?,
            ),
        };
        let provider: &dyn CopyProvider = match &copy {
            Some(copy) => copy,
            None => &NoCopy,
        };
        let data = match &arguments["data"] {
            Value::Null => None,
            Value::String(path) => {
                let path = self.allowed(path)?;
                let kind = DataKind::from_path(&path)
                    .ok_or_else(|| format!("{} is not .csv or .json", path.display()))?;
                let bytes = std::fs::read(&path)
                    .map_err(|problem| format!("{}: {problem}", path.display()))?;
                let text = String::from_utf8(bytes.clone())
                    .map_err(|_| format!("{} is not UTF-8 text", path.display()))?;
                let rows = read_data(&text, kind).map_err(|diagnostics| findings(&diagnostics))?;
                let info = SourceInfo {
                    path: path.to_string_lossy().into_owned(),
                    sha256: sha256_hex(&bytes),
                };
                Some((rows, info, kind, folder(&path)))
            }
            value => {
                let text = value.to_string();
                let rows =
                    read_json_value(value.clone()).map_err(|diagnostics| findings(&diagnostics))?;
                let info = SourceInfo {
                    path: "(inline)".into(),
                    sha256: sha256_hex(text.as_bytes()),
                };
                Some((rows, info, DataKind::Json, template_folder.clone()))
            }
        };
        if arguments["check_only"].as_bool().unwrap_or(false) {
            let diagnostics = match &data {
                Some((rows, ..)) => check_records(&template, rows, provider),
                None => check_template(&template),
            };
            if has_errors(&diagnostics) {
                return Err(findings(&diagnostics));
            }
            let mut text = format!("The template is valid ({} warning(s)).", diagnostics.len());
            for diagnostic in &diagnostics {
                text.push_str(&format!("\n- {diagnostic}"));
            }
            return Ok(json!([{"type": "text", "text": text}]));
        }
        let Some((rows, data_info, data_kind, data_folder)) = data else {
            return Err("data (a .csv or .json file, or the records as an array) is required unless check_only is true".into());
        };
        let output = self.allowed(
            arguments["output"]
                .as_str()
                .ok_or("output (a folder for the files) is required unless check_only is true")?,
        )?;
        let formats = match arguments["formats"].as_array() {
            None => Vec::new(),
            Some(names) => names
                .iter()
                .map(|name| {
                    name.as_str()
                        .and_then(OutputFormat::from_name)
                        .ok_or_else(|| format!("formats are svg, png, pdf and pptx, not {name}"))
                })
                .collect::<Result<_, _>>()?,
        };
        let manifest = render(
            &template,
            &Sources {
                template: template_info,
                template_folder,
                data: data_info,
                data_kind,
                data_folder,
            },
            &rows,
            &output,
            &RenderOptions {
                channels: string_list(&arguments["channels"]),
                records: string_list(&arguments["records"]),
                formats,
                incremental: arguments["changed"].as_bool().unwrap_or(false),
            },
            provider,
        )
        .map_err(|rejected| findings(&rejected.diagnostics))?;
        let summary = &manifest.summary;
        let mut text = format!(
            "{} record(s), {} output(s): {} written, {} unchanged, {} skipped, {} failed, {} with findings. Manifest: {}.",
            summary.records,
            summary.outputs,
            summary.written,
            summary.unchanged,
            summary.skipped,
            summary.failed,
            summary.with_findings,
            output.join(crate::templates::MANIFEST_FILE).display()
        );
        for entry in manifest.outputs.iter().filter(|entry| entry.has_findings()) {
            text.push_str(&format!(
                "\n- {} {} ({:?}): missing fields {:?}, cut text {}, dropped list items {}, lines out of their frame {}, missing glyphs {}, unresolved pictures {:?}, errors {}",
                entry.record_id,
                entry.channel,
                entry.status,
                entry.missing_fields,
                entry.truncated.len(),
                entry.dropped.iter().filter(|d| d.kind == "beyond-max").count(),
                entry.overflow.len(),
                entry.missing_glyphs.len(),
                entry.unresolved_assets,
                entry.diagnostics.iter().filter(|d| d.severity == crate::visual_spec::Severity::Error).count()
            ));
        }
        text.push_str("\nSVG and PPTX keep text and shapes editable; PNG and PDF keep the appearance only (one picture per page).");
        Ok(json!([
            {"type": "text", "text": text},
            {"type": "text", "text": serde_json::to_string(&manifest).unwrap_or_default()}
        ]))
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

/// The recipe tools: check an inspection recipe and plan it as a dry run.
/// Nothing is written and no model is called.
impl Server {
    fn recipe_value(&self, arguments: &Value) -> Result<Value, String> {
        let value = match (&arguments["recipe"], arguments["recipe_path"].as_str()) {
            (Value::Object(_), _) => arguments["recipe"].clone(),
            (Value::String(text), _) => serde_json::from_str(text)
                .map_err(|problem| format!("recipe is not JSON: {problem}"))?,
            (_, Some(path)) => {
                let path = self.allowed(path)?;
                let bytes =
                    crate::convert::read_limited_file(&path, MAX_LINE_BYTES as u64, "recipe")
                        .map_err(|problem| problem.to_string())?;
                serde_json::from_slice(&bytes)
                    .map_err(|problem| format!("{}: {problem}", path.display()))?
            }
            _ => return Err("give recipe (the recipe JSON) or recipe_path".into()),
        };
        Ok(
            if value["kind"].as_str() == Some(crate::sdk::recipe::definition::PACKAGE_KIND) {
                value["recipe"].clone()
            } else {
                value
            },
        )
    }

    fn validate_recipe(&self, arguments: &Value) -> Result<Value, String> {
        let recipe = self.recipe_value(arguments)?;
        let variables = arguments.get("variables").filter(|value| value.is_object());
        let (_, report) = crate::sdk::recipe::validate_value(&recipe, variables);
        Ok(json!([{"type": "text", "text": format!(
            "{}: {} error(s), {} warning(s).\n{}",
            if report.valid { "valid" } else { "invalid" },
            report.errors,
            report.warnings,
            serde_json::to_string_pretty(&report).unwrap_or_default()
        )}]))
    }

    /// Check a robot work card and its evidence on the documents as they
    /// are now. Nothing is written and nothing is sent to a robot.
    fn validate_action_sketch(&self, arguments: &Value) -> Result<Value, String> {
        use crate::action_sketch::{self as sketch, PolicyAdapter, PolicyProfile, ValidateOptions};
        let value = self.json_argument(arguments, "sketch", "sketch_path")?;
        let profile: Option<PolicyProfile> = match &arguments["profile"] {
            Value::Null => None,
            Value::String(name) if name == "demo" => {
                Some(sketch::ActionSketcherLiberoAdapter::demo_profile())
            }
            Value::String(text) => Some(
                serde_json::from_str(text)
                    .map_err(|problem| format!("profile is not a policy profile: {problem}"))?,
            ),
            other => Some(
                serde_json::from_value(other.clone())
                    .map_err(|problem| format!("profile is not a policy profile: {problem}"))?,
            ),
        };
        let options = ValidateOptions {
            profile: profile.as_ref(),
        };
        let (parsed, mut report) = sketch::validate_value(&value, &options);
        let mut result = json!({"validation": report});
        if let Some(path) = arguments["svg"].as_str() {
            let path = self.allowed(path)?;
            let bytes = crate::convert::read_limited_file(
                &path,
                sketch::limits::MAX_DOCUMENT_BYTES as u64,
                "svg",
            )
            .map_err(|problem| problem.to_string())?;
            let base = parsed
                .as_ref()
                .ok_or("the sketch is not valid enough to compare the SVG with")?;
            let read = sketch::import_svg(&bytes, Some(base), None)?;
            report = sketch::validate(&read.sketch, &options);
            result["validation"] = json!(report);
            result["import"] = json!({
                "sketchFrom": read.sketch_from,
                "baseRevision": read.base.plan_revision,
                "planRevision": read.sketch.plan_revision,
                "changes": read.changes,
                "patch": read.patch,
                "warnings": read.warnings,
                "sketch": read.sketch,
            });
        }
        if let (Some(profile), Some(current)) = (profile, parsed.filter(|_| report.is_valid())) {
            let adapter = sketch::ActionSketcherLiberoAdapter::new(profile);
            let current = match result["import"]["sketch"].clone() {
                Value::Null => current,
                imported => {
                    serde_json::from_value(imported).map_err(|problem| problem.to_string())?
                }
            };
            let request = sketch::PolicyRequest::for_sketch(&current, "mcp-preview");
            result["policyInput"] = match adapter.encode(&current, &request) {
                Ok(bundle) => json!(bundle),
                Err(issues) => json!({"status": "refused", "issues": issues}),
            };
        }
        let text = serde_json::to_string_pretty(&result).map_err(|problem| problem.to_string())?;
        Ok(json!([{"type": "text", "text": text}]))
    }

    /// Check a model's grounded answer claim by claim on a document as it
    /// is now. Nothing is written and no model is called.
    fn verify_answer(&self, arguments: &Value) -> Result<Value, String> {
        use crate::sdk::grounding;
        let value = self.json_argument(arguments, "answer", "answer_path")?;
        let (manifest, indexes) = match arguments["manifest"].as_str() {
            Some(path) => {
                let path = self.allowed(path)?;
                crate::sdk::manifest::read_indexed(&path)
                    .map_err(|problem| format!("could not read {}: {problem}", path.display()))?
            }
            None => {
                let id = value["document"]["documentId"]
                    .as_str()
                    .map(|id| json!({"documentId": id}));
                let indexed = self.indexed(arguments, "input", id.as_ref(), false)?;
                let indexes = indexed.indexes();
                (indexed.manifest, indexes)
            }
        };
        let report = grounding::verify_value(&value, &manifest, &indexes);
        let mut result = json!({"report": report});
        if arguments["kept"].as_bool() == Some(true)
            && let Ok(answer) = serde_json::from_value::<grounding::GroundedAnswer>(value)
        {
            result["kept"] = json!(grounding::kept_answer(&answer, &report));
            result["annotations"] =
                json!(grounding::evidence_annotations(&answer, &report, &manifest));
        }
        Ok(json!([{"type": "text", "text": format!(
            "{} of {} claim(s) supported, {} inferred only, {} not; {} citation(s) dropped. Supported means the cited text exists where cited in this revision, not that the claim is true.\n{}",
            report.summary.supported,
            report.summary.claims,
            report.summary.inferred_only,
            report.summary.unsupported,
            report.summary.citations_dropped,
            serde_json::to_string_pretty(&result).unwrap_or_default()
        )}]))
    }

    /// Compare several models' sidecars or grounded answers on one revision
    /// of a document. Nothing is written, decided or sent to a model.
    fn compare_annotations(&self, arguments: &Value) -> Result<Value, String> {
        use crate::sdk::compare;
        let mut inputs = Vec::new();
        for (position, value) in arguments["sidecars"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let value = match value {
                Value::String(text) => serde_json::from_str(text)
                    .map_err(|problem| format!("sidecars[{position}] is not JSON: {problem}"))?,
                other => other.clone(),
            };
            let bytes = serde_json::to_vec(&value).unwrap_or_default();
            let name = format!("inline-{}", &crate::sdk::manifest::sha256_hex(&bytes)[..12]);
            inputs.push(compare::CompareInput { name, value });
        }
        for path in arguments["sidecar_paths"].as_array().into_iter().flatten() {
            let path = path
                .as_str()
                .ok_or("sidecar_paths holds paths as strings")?;
            let full = self.allowed(path)?;
            let bytes = crate::convert::read_limited_file(&full, MAX_LINE_BYTES as u64, "sidecar")
                .map_err(|problem| problem.to_string())?;
            let value = serde_json::from_slice(&bytes)
                .map_err(|problem| format!("{}: {problem}", full.display()))?;
            inputs.push(compare::CompareInput {
                name: path.to_string(),
                value,
            });
        }
        if inputs.len() < 2 {
            return Err(
                "give two or more sidecars or grounded answers in sidecars or sidecar_paths".into(),
            );
        }
        let options = compare::CompareOptions {
            iou: arguments["iou"].as_f64().unwrap_or(compare::DEFAULT_IOU),
            text_overlap: arguments["text_overlap"]
                .as_f64()
                .unwrap_or(compare::DEFAULT_TEXT_OVERLAP),
        };
        let page = arguments["page"].as_str();
        let (manifest, indexes, page_svg) = match arguments["manifest"].as_str() {
            Some(path) => {
                let path = self.allowed(path)?;
                let (manifest, indexes) = crate::sdk::manifest::read_indexed(&path)
                    .map_err(|problem| format!("could not read {}: {problem}", path.display()))?;
                let svg = page
                    .and_then(|page| manifest.page(page))
                    .filter(|page| !page.svg.contains(['/', '\\']) && !page.svg.starts_with('.'))
                    .and_then(|page| {
                        std::fs::read(path.parent().unwrap_or(Path::new(".")).join(&page.svg)).ok()
                    });
                (manifest, indexes, svg)
            }
            None => {
                let mut ids: Vec<&str> = inputs
                    .iter()
                    .filter_map(|input| {
                        input.value["documentId"]
                            .as_str()
                            .or_else(|| input.value["document"]["documentId"].as_str())
                    })
                    .collect();
                ids.sort_unstable();
                ids.dedup();
                if ids.len() > 1 && arguments["document_id"].is_null() {
                    return Err(format!(
                        "the inputs name different documents ({}); give document_id",
                        ids.join(", ")
                    ));
                }
                let id = ids.first().map(|id| json!({"documentId": id}));
                let indexed = self.indexed(arguments, "input", id.as_ref(), page.is_some())?;
                let indexes = indexed.indexes();
                let svg = page.and_then(|page| {
                    indexed
                        .pages
                        .iter()
                        .find(|indexed| indexed.elements.page_id == page)
                        .and_then(|indexed| indexed.svg.clone())
                        .map(String::into_bytes)
                });
                (indexed.manifest, indexes, svg)
            }
        };
        let report = compare::compare(&inputs, &manifest, &indexes, &options)?;
        let mut result = json!({"report": report});
        if arguments["review"].as_bool() == Some(true) {
            result["review"] = json!(compare::review_set(&report));
        }
        if !arguments["session"].is_null() || arguments["session_path"].is_string() {
            let value = self.json_argument(arguments, "session", "session_path")?;
            let session: crate::sdk::DocumentSession = serde_json::from_value(value)
                .map_err(|problem| format!("not a session: {problem}"))?;
            result["commands"] = json!(compare::review_commands(&report, &session)?);
        }
        let summary = &report.summary;
        let text = format!(
            "{} agree, {} disagree, {} only in some inputs, {} unresolved, {} set apart; {} of {} input(s) compared; {} item(s) for a person to review. {}\n{}",
            summary.agree,
            summary.disagree,
            summary.only_in,
            summary.unresolved,
            summary.set_apart,
            summary.compared,
            summary.inputs,
            summary.review,
            compare::MEANING,
            serde_json::to_string_pretty(&result).unwrap_or_default()
        );
        let Some(page) = page else {
            return Ok(json!([{"type": "text", "text": text}]));
        };
        let composed = compare::overlay(&report, &manifest, &indexes, page, page_svg.as_deref())?;
        let folder = tempfile::tempdir().map_err(|problem| problem.to_string())?;
        let svg = folder.path().join("overlay.svg");
        let png = folder.path().join("overlay.png");
        std::fs::write(&svg, &composed).map_err(|problem| problem.to_string())?;
        crate::svg_to_document(&svg, &png, &crate::ReverseOptions::default())
            .map_err(|problem| format!("could not draw the overlay: {problem}"))?;
        let image = std::fs::read(&png).map_err(|problem| problem.to_string())?;
        Ok(json!([
            {"type": "image", "mimeType": "image/png",
             "data": base64::engine::general_purpose::STANDARD.encode(image)},
            {"type": "text", "text": format!(
                "{page} with the findings over it: agree in green, disagree in red, only in some inputs in dark yellow, all dashed (none is decided).\n{text}"
            )}
        ]))
    }

    fn validate_work_card(&self, arguments: &Value) -> Result<Value, String> {
        use crate::workcard;
        let card = self.json_argument(arguments, "card", "card_path")?;
        let ids: std::collections::BTreeMap<String, String> = card["documents"]
            .as_array()
            .map(|documents| {
                documents
                    .iter()
                    .filter_map(|document| {
                        Some((
                            document["role"].as_str()?.to_string(),
                            document["documentId"].as_str()?.to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut documents = Vec::new();
        if let Some(map) = arguments["documents"].as_object() {
            for (role, path) in map {
                let path = path.as_str().ok_or("documents are paths by role")?;
                let id = ids
                    .get(role)
                    .ok_or_else(|| format!("the card has no document with role {role:?}"))?;
                let document = self.indexed(
                    &json!({"input": path}),
                    "input",
                    Some(&json!({"documentId": id})),
                    false,
                )?;
                let indexes = document.indexes();
                documents.push((role.clone(), document.manifest, indexes));
            }
        }
        let optional = |key: &str, path_key: &str| {
            if arguments[key].is_null() && arguments[path_key].is_null() {
                Ok(None)
            } else {
                self.json_argument(arguments, key, path_key).map(Some)
            }
        };
        let recipe = match optional("recipe", "recipe_path")? {
            Some(value) => {
                let value = if value["kind"].as_str()
                    == Some(crate::sdk::recipe::definition::PACKAGE_KIND)
                {
                    value["recipe"].clone()
                } else {
                    value
                };
                let (definition, report) = crate::sdk::recipe::validate_value(&value, None);
                Some(definition.ok_or_else(|| {
                    format!(
                        "the recipe is invalid; validate_recipe says why.\n{}",
                        serde_json::to_string_pretty(&report).unwrap_or_default()
                    )
                })?)
            }
            None => None,
        };
        let adapter = match optional("adapter", "adapter_path")? {
            Some(value) => {
                let value = if value.get("initial").is_some() {
                    value["capabilities"].clone()
                } else {
                    value
                };
                Some(
                    serde_json::from_value::<workcard::AdapterCapabilities>(value)
                        .map_err(|problem| format!("adapter: {problem}"))?,
                )
            }
            None => None,
        };
        let current: Vec<workcard::CurrentDocument<'_>> = documents
            .iter()
            .map(|(role, manifest, indexes)| workcard::CurrentDocument {
                role,
                manifest,
                indexes,
            })
            .collect();
        let (_, report) = workcard::validate_value(
            &card,
            &workcard::ValidateOptions {
                documents: &current,
                recipe: recipe.as_ref(),
                adapter: adapter.as_ref(),
            },
        );
        Ok(json!([{"type": "text", "text": format!(
            "{}; executable: {}.\n{}",
            report.status.name(),
            report.executable,
            serde_json::to_string_pretty(&report).unwrap_or_default()
        )}]))
    }

    fn plan_recipe(&self, arguments: &Value) -> Result<Value, String> {
        let recipe_value = self.recipe_value(arguments)?;
        let (definition, report) = crate::sdk::recipe::validate_value(&recipe_value, None);
        let Some(definition) = definition else {
            return Err(format!(
                "the recipe is invalid; validate_recipe says why.\n{}",
                serde_json::to_string_pretty(&report).unwrap_or_default()
            ));
        };
        let mut paths: Vec<(String, String)> = Vec::new();
        if let Some(map) = arguments["documents"].as_object() {
            for (role, path) in map {
                let path = path.as_str().ok_or("documents are paths by role")?;
                paths.push((role.clone(), path.to_string()));
            }
        }
        if let Some(path) = arguments["input"].as_str() {
            let role = definition
                .annotated_role()
                .unwrap_or("document")
                .to_string();
            paths.push((role, path.to_string()));
        }
        if paths.is_empty() {
            return Err("give documents (paths by role) or input".into());
        }
        let sidecar = match self.sidecar(arguments) {
            Ok(value) => Some(Self::annotation_set(value)?),
            Err(_)
                if arguments["annotations"].is_null()
                    && arguments["annotations_path"].is_null() =>
            {
                None
            }
            Err(problem) => return Err(problem),
        };
        let mut documents = Vec::new();
        for (role, path) in &paths {
            let document = self.indexed(
                &json!({"input": path}),
                "input",
                sidecar
                    .as_ref()
                    .filter(|_| Some(role.as_str()) == definition.annotated_role())
                    .map(|set| json!({"documentId": set.document_id}))
                    .as_ref(),
                false,
            )?;
            let indexes = document.indexes();
            documents.push((role.clone(), document.manifest, indexes));
        }
        let adapters: Vec<(String, crate::sdk::recipe::IndexedAdapter<'_>)> = documents
            .iter()
            .map(|(role, manifest, indexes)| {
                (
                    role.clone(),
                    crate::sdk::recipe::IndexedAdapter::new(manifest, indexes),
                )
            })
            .collect();
        let roles: Vec<crate::sdk::recipe::RoleDocument<'_>> = adapters
            .iter()
            .map(|(role, adapter)| crate::sdk::recipe::RoleDocument {
                role,
                adapter: adapter as &dyn crate::sdk::recipe::DocumentAdapter,
            })
            .collect();
        let options = crate::sdk::recipe::PlanOptions {
            variables: match arguments.get("variables") {
                Some(Value::Object(map)) => map.clone().into_iter().collect(),
                _ => std::collections::BTreeMap::new(),
            },
            external: match arguments.get("external") {
                Some(value @ Value::Array(_)) => serde_json::from_value(value.clone())
                    .map_err(|problem| format!("external: {problem}"))?,
                _ => Vec::new(),
            },
            run_id: None,
            parent_run_id: None,
        };
        let run = crate::sdk::recipe::plan(&definition, &roles, sidecar.as_ref(), &options, None);
        let set = sidecar.or_else(|| {
            documents
                .iter()
                .find(|(role, _, _)| Some(role.as_str()) == definition.annotated_role())
                .map(|(_, manifest, _)| crate::sdk::AnnotationSet::new(manifest))
        });
        let dry_run = set.map(|set| crate::sdk::recipe::dry_run(&run, &set));
        let mut text = format!(
            "{} {}: {} of {} target(s) resolved, {} finding(s), {} proposal(s); nothing was written.\n",
            run.run_id,
            run.status.name(),
            run.summary.resolved,
            run.summary.targets,
            run.summary.findings,
            run.summary.proposals
        );
        for reason in &run.reasons {
            text.push_str(&format!("- {reason}\n"));
        }
        text.push_str(
            &serde_json::to_string_pretty(&json!({"run": run, "dryRun": dry_run}))
                .unwrap_or_default(),
        );
        Ok(json!([{"type": "text", "text": text}]))
    }
}

/// Longest sound play_media returns.
const MAX_AUDIO_SECONDS: f64 = 60.0;
/// Most frames play_media draws in one call.
const MAX_FRAMES: usize = 8;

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
    // Built on its own so the tool list stays within the macro recursion limit.
    let work_card = json!({
        "name": "validate_work_card",
        "title": "Check a robot work card against its documents",
        "description": "Check a robot work card (schemas/1.0/work-card.schema.json: steps, objects, locations, preconditions, safety holds and expected results, each resting on evidence with document id, source SHA-256, display revision, page, SDK selectors and the quoted value with its unit). Without documents it checks the card alone: undefined or duplicate objects, conflicting goals, dependency cycles, parameters that disagree with their evidence. With documents (paths by role) it resolves every piece of evidence on the current revision: resolved, orphaned, ambiguous, changed or stale. A revised document makes the card stale and blocked; with recipe, where the evidence would now be and whether its value changed is reported, but the card is never re-pointed. executable is true only when the card is current, approved for this content and adapter offers every capability it needs. Nothing is written and nothing is sent to a robot; generating, reviewing, drawing and running are docsvg workcard.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "card": {"type": ["object", "string"], "description": "The work card JSON."},
                "card_path": {"type": "string", "description": "Or a path to it."},
                "documents": {"type": "object", "additionalProperties": {"type": "string"}, "description": "Path of each document as it is now, by the card's role, e.g. {\"drawing\": \"tray.svg\"}."},
                "recipe": {"type": ["object", "string"], "description": "The card's inspection recipe, to say where recipe evidence is on a new revision."},
                "recipe_path": {"type": "string"},
                "adapter": {"type": ["object", "string"], "description": "Adapter capabilities {adapterId, kind, capabilities}, or a fake adapter script."},
                "adapter_path": {"type": "string"}
            }
        },
        "annotations": read_only
    });
    let layered = json!({
        "name": "layered_asset",
        "title": "Layered design asset from a picture",
        "description": "Work with a layer document (docsvg layer asset 1.0: text, RGBA pictures and SVG fragments as layers with ids, paint order, transforms, opacity, clips and masks, made from one source picture whose hash it records; `docsvg layered schema` prints the schema). action validate checks it and its assets (undefined assets, malformed or active SVG, external references); review returns low-confidence text, fonts not installed, inferred layers and splits and painted-in regions; preview shows the source beside the composed layers with how alike they look; extract returns one layer as self-contained SVG; export returns SVG text or a PNG, or writes output (SVG, PNG, PPTX, DOCX, XLSX, draw.io, PDF) to a new file. Every answer says which layers stay pictures; an embedded PNG is never called vectorized. edits (move, hide, show, recolor, replaceText, trace) apply for this call only.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["validate", "review", "preview", "extract", "export"], "description": "Default validate."},
                "path": {"type": "string", "description": "The layer document; asset paths are relative to its folder."},
                "document": {"description": "Or the document itself, as an object or JSON text; asset paths are relative to the first folder the server may use.", "type": ["object", "string"]},
                "edits": {"type": "array", "items": {"type": "object"}, "description": "Each {\"op\": \"move\", \"id\", \"dx\", \"dy\"}, {\"op\": \"hide\"|\"show\"|\"trace\", \"id\"}, {\"op\": \"recolor\", \"id\", \"from\"?, \"to\"} or {\"op\": \"replaceText\", \"id\", \"text\"}."},
                "id": {"type": "string", "description": "The layer, for extract."},
                "fit": {"type": "boolean", "description": "For extract: crop to the part."},
                "format": {"type": "string", "enum": ["svg", "png", "pptx", "docx", "xlsx", "drawio", "pdf"], "description": "For export. Default svg, or from output's extension."},
                "output": {"type": "string", "description": "For export: a new file inside the server's folders. Without it SVG comes back as text and PNG as an image."},
                "threshold": {"type": "number", "minimum": 0, "maximum": 1, "description": "For review: text below this confidence is listed. Default 0.8."}
            }
        },
        "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
    });
    let mut tools = json!([
        {
            "name": "convert_document",
            "title": "Convert a document to SVG pages",
            "description": "Convert a PDF, DOCX, XLSX, PPTX, draw.io, Visio, BPMN, Graphviz, Mermaid or other supported file into SVG pages kept in the docsvg library. The same file with the same options is reused, not converted again. Returns the entry id to pass to read_pages.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string", "description": "Path to the file, inside the folders the server may use."},
                    "title": {"type": "string", "description": "A title to find it by later."},
                    "tags": {"type": "array", "items": {"type": "string"}},
                    "refresh": {"type": "boolean", "description": "Convert again even if the library has it."}
                },
                "required": ["input"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
        },
        {
            "name": "read_pages",
            "title": "Read pages for the model",
            "description": "Pages of a document as text lines with their (x, y) positions in reading order, and optionally the page drawn as compact SVG, within a token budget. input is a library entry id, a folder of pages, one SVG, or a document (converted on the fly). Pages that do not fit are listed in an <omitted> tag.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string", "description": "Library entry id or path."},
                    "pages": {"type": "string", "description": "Pages such as 1,3-5. Default: all that fit."},
                    "mode": {"type": "string", "enum": PromptMode::NAMES, "description": "text (default, cheapest), svg, both, or outline (text plus the parts that have an id, each with its box on the page: ask for changes to named parts without the drawing)."},
                    "max_tokens": {"type": "integer", "minimum": 1, "description": "Estimated token budget. Default 20000."},
                    "precision": {"type": "integer", "minimum": 0, "maximum": 6, "description": "Decimal places in coordinates. Default 1."},
                    "keep_audio": {"type": "boolean", "description": "Keep <cosine>/<band> audio coefficients of an SVG that plays sound as code (Qwen-SVG style). Default false: they are left out and summed up in a <media> line."}
                },
                "required": ["input"]
            },
            "annotations": read_only
        },
        {
            "name": "check_svg",
            "title": "Check SVG",
            "description": "Check SVG markup or a file for what generated SVG gets wrong: markup that does not parse, no page size, scripts or event handlers, external references, shapes off the page, text running off the page or out of its box, and labels drawn over each other. For SVG that moves or plays sound as code (Qwen-SVG style: SMIL or @keyframes motion, <cosine>/<band> audio decoded by a script) it also says how long it moves, how much audio it carries, and whether the audio elements are well formed. Text widths are estimated, so treat findings as places to look.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "svg": {"type": "string", "description": "SVG markup."},
                    "path": {"type": "string", "description": "Or a path to an SVG file."},
                    "before_svg": {"type": "string", "description": "The SVG before your edit, to list what changed, element by id."},
                    "before_path": {"type": "string", "description": "Or a path to it."},
                    "allow": {"type": "array", "items": {"type": "string"}, "description": "With before_*: the named scopes you meant to change. Reports unexpected changes within checked scopes, including unnamed children. This is not a render comparison; protect is."},
                    "protect": {"type": "boolean", "description": "With before_*: also draw both still SVGs at the same page size and scale and count pixels changed outside the approve regions (preservation), apart from the requested change inside them. A different page, motion, a script or a failed drawing is reported as unverified, never as preserved."},
                    "approve": {"type": "array", "maxItems": crate::check::MAX_APPROVED_REGIONS, "items": {"type": "object", "properties": {"x": {"type": "number"}, "y": {"type": "number"}, "width": {"type": "number", "exclusiveMinimum": 0}, "height": {"type": "number", "exclusiveMinimum": 0}}, "required": ["x", "y", "width", "height"]}, "description": "With protect: the regions your edit may change, in the SVG's viewBox units (the boxes read_pages mode outline shows). Everything else is protected; none protects the whole page."},
                    "protect_tolerance": {"type": "integer", "minimum": 0, "maximum": 255, "description": "With protect: how far a pixel's colour or opacity may move before it counts as changed. Default 0."}
                }
            },
            "annotations": read_only
        },
        {
            "name": "render_svg",
            "title": "Draw SVG as an image",
            "description": "Draw SVG markup or a file as a PNG image, to see what it looks like. Use it after check_svg when you wrote or edited SVG. With reference (a PNG or JPEG the SVG should look like, such as the picture it was traced from) it also scores pixel, structural (SSIM) and edge similarity from 0 to 1 and returns an image of the differences in red: draw, compare, fix the part that differs, about two rounds.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "svg": {"type": "string", "description": "SVG markup."},
                    "path": {"type": "string", "description": "Or a path to an SVG file."},
                    "reference": {"type": "string", "description": "Path to a PNG or JPEG to compare the drawing with."},
                    "at": {"type": "number", "minimum": 0, "description": "For SVG that moves: draw it as a browser shows it this many seconds in. Default: the start."}
                }
            },
            "annotations": read_only
        },
        {
            "name": "play_media",
            "title": "Play back SVG that moves and speaks",
            "description": "For SVG that holds motion, captions and sound as code (Qwen-SVG style: SMIL or CSS @keyframes, timed <text>, <audio> with <cosine>/<band>): when each caption is shown, when sound is heard (decoded as the Qwen-SVG report describes, without running the file's script), problems in the audio code, frames drawn at the seconds you give, and with audio true the sound as WAV. Use it to check that captions and sound line up and that motion looks right at key moments.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "svg": {"type": "string", "description": "SVG markup."},
                    "path": {"type": "string", "description": "Or a path to an SVG file."},
                    "at": {"type": "array", "items": {"type": "number", "minimum": 0}, "maxItems": 8, "description": "Seconds to draw frames at, up to 8."},
                    "audio": {"type": "boolean", "description": "Return the decoded sound as WAV (up to 60 s). Background noise follows each band's level, not the file's own random sequence."}
                }
            },
            "annotations": read_only
        },
        {
            "name": "animate_svg",
            "title": "Editable motion for an SVG asset",
            "description": "Work with a motion document (docsvg motion 1.0: element ids of a still SVG bound to translate, rotate, scale and opacity keyframes with easing, in app states such as idle and success). action validate checks it against the SVG and reports ids that do not resolve after a rename or asset swap; sample returns each bound element's values at given seconds; frames draws PNG frames at up to 8 seconds from the same animated SVG a browser plays; export returns one state as animated SVG (SMIL) or Lottie JSON with what was dropped. speed, amplitude, recolor and text change the motion or asset for this call only. Scripts in the SVG are never run.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["validate", "sample", "frames", "export"], "description": "Default validate."},
                    "svg": {"type": "string", "description": "The asset's SVG markup."},
                    "path": {"type": "string", "description": "Or a path to it."},
                    "motion": {"description": "The motion document, as an object or JSON text.", "type": ["object", "string"]},
                    "motion_path": {"type": "string", "description": "Or a path to it."},
                    "state": {"type": "string", "description": "Default: the initial state."},
                    "at": {"type": "array", "items": {"type": "number", "minimum": 0}, "description": "Seconds, for sample and frames (up to 8 frames)."},
                    "width": {"type": "integer", "minimum": 1, "maximum": 4096, "description": "Frame width in pixels."},
                    "format": {"type": "string", "enum": ["svg", "lottie"], "description": "For export. Default svg."},
                    "speed": {"type": "number", "exclusiveMinimum": 0},
                    "amplitude": {"type": "number", "minimum": 0},
                    "recolor": {"type": "array", "items": {"type": "object", "properties": {"from": {"type": "string"}, "to": {"type": "string"}}, "required": ["from", "to"]}},
                    "text": {"type": "array", "items": {"type": "object", "properties": {"id": {"type": "string"}, "text": {"type": "string"}}, "required": ["id", "text"]}}
                },
                "required": ["motion"]
            },
            "annotations": read_only
        },
        read_motion_video_tool(&read_only),
        layered,
        work_card,
        {
            "name": "compose_visual",
            "title": "Draw a diagram from a visual spec",
            "description": "Draw a one-page explanatory diagram from a visual spec (JSON: canvas, theme, assets, elements of type text, shape, image, group and connector, relations, placement, data; the schema is schemas/visual-spec-1.0.schema.json, also printed by `docsvg compose --schema`) into SVG, PNG, PDF and PPTX in the output folder, with a sidecar JSON of ids, relations, connector ends and data. Errors (undefined ids, unresolved assets, invalid coordinates) come back with where and why; fix them and call again. The report says per format what stayed editable text and shapes and what became a picture, and which characters no installed font draws and which lines run out of their frame. changes applies edits first (set_text, set_style, set_theme, add_element, remove_element, set_placement, set_data, set_relation, set_asset), so one edit regenerates every format.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "spec": {"type": "object", "description": "The visual spec. Asset paths are read relative to the first folder the server may use."},
                    "path": {"type": "string", "description": "Or a spec file; asset paths are relative to its folder."},
                    "output": {"type": "string", "description": "Folder for NAME.svg/.png/.pdf/.pptx, NAME.sidecar.json, NAME.spec.json and NAME.report.json. Files of the same names are replaced."},
                    "formats": {"type": "array", "items": {"type": "string", "enum": ["svg", "png", "pdf", "pptx"]}, "description": "Default: all four."},
                    "changes": {"type": "array", "items": {"type": "object"}, "description": "Edits to apply first, each {\"op\": ...}."},
                    "name": {"type": "string", "description": "File name without extension. Default diagram."},
                    "allow_missing_assets": {"type": "boolean", "description": "Draw a marked placeholder for a picture that cannot be loaded instead of refusing."},
                    "check_only": {"type": "boolean", "description": "Only check the spec and the changes."}
                }
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
        },
        {
            "name": "render_template",
            "title": "Fill a production template from data",
            "description": "Fill a production template (JSON: a visual spec with {{field}} bindings, typed fields for text, numbers, money, dates, booleans, pictures and lists, declarative rules for visibility, repeats and text limits, and channels such as an A4 flyer, a banner, a square card and a 16:9 slide; the schema is schemas/template-1.0.schema.json, also printed by `docsvg template schema`) from CSV or JSON rows, and draw every record at every channel into OUTPUT/RECORD_ID/CHANNEL.svg/.png/.pdf/.pptx with a sidecar, plus OUTPUT/manifest.json: input hashes, template revision, pictures, fonts, locale, what each format keeps editable (SVG, PPTX) or only shows (PNG, PDF), and per output the missing fields, dropped elements and list items, cut, shrunk or overflowing text, missing glyphs and unresolved pictures. A record missing a required field or with a value of the wrong type is not drawn and says why. changed draws only records whose inputs changed. Prices, codes and dates always come from the data; copy gives candidates for generated text fields.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "template": {"description": "A template file, or the template as an object (pictures then read from the first folder the server may use)."},
                    "data": {"description": "A .csv or .json file, or the records as an array of objects."},
                    "output": {"type": "string", "description": "Folder for one folder per record and manifest.json. Files of the same names are replaced."},
                    "channels": {"type": "array", "items": {"type": "string"}, "description": "Default: every channel."},
                    "records": {"type": "array", "items": {"type": "string"}, "description": "Record ids. Default: every record."},
                    "formats": {"type": "array", "items": {"type": "string", "enum": ["svg", "png", "pdf", "pptx"]}, "description": "Over each channel's own formats."},
                    "changed": {"type": "boolean", "description": "Draw only what changed since the manifest in the output folder."},
                    "copy": {"type": "object", "description": "Copy candidates: {\"provider\": \"...\", \"records\": {\"ID\": {\"field\": \"text\"}}}."},
                    "check_only": {"type": "boolean", "description": "Only check the template and, with data, every record."}
                },
                "required": ["template"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
        },
        {
            "name": "web_page",
            "title": "Build a responsive web page from a document page",
            "description": "Turn one page of a PDF, PPTX, DOCX or other supported document into a web project: native HTML headings, paragraphs, lists, links and figures (no script), a mobile-first style sheet that reflows into the source's columns where they fit, the document's pictures and drawings as assets, and web.json with the scene manifest (text, shapes, colours, images, positions; what is missing or estimated), the page structure, layouts checked at each width, unresolved items and a check of the code. Buttons whose behaviour is unknown are shown as text and listed as unimplemented unless behavior says what they do. Nothing in the document is run or fetched.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string", "description": "Path to the document, inside the folders the server may use."},
                    "output": {"type": "string", "description": "Folder to write the project into; it must not exist or be empty."},
                    "page": {"type": "integer", "minimum": 1, "description": "Page of the document. Default 1."},
                    "widths": {"type": "array", "items": {"type": "integer", "minimum": 200, "maximum": 4000}, "minItems": 1, "maxItems": 8, "description": "Viewport widths in CSS pixels to lay out and check at. Default [375, 1280]."},
                    "behavior": {"type": "object", "description": "Behaviour specification (schemas/web-page-1.0.schema.json#/$defs/behavior): actions [{target, type: link|button|form, href | event | action, method, fields, submit_label}] and alt [{target, alt}]."},
                    "lang": {"type": "string", "description": "Language of the text, such as en or ja. Detected when omitted."},
                    "title": {"type": "string", "description": "Page title."}
                },
                "required": ["input", "output"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
        },
        {
            "name": "library_search",
            "title": "Search converted documents",
            "description": "List documents already converted into the docsvg library, newest first, optionally only those whose title, tags or file name contain the query.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 200}
                }
            },
            "annotations": read_only
        },
        {
            "name": "index_document",
            "title": "Describe a document for anchoring",
            "description": "Convert a file and return its manifest: source SHA-256, converter version and options digest, each page's size, viewBox and the matrices between page points, normalized 0..1, SVG user units and the source's own space, warnings, and which source references (cell ids, shape names, sheet cells) exist. With page, also that page's element index: stable element ids, parents, paint order, roles, source ids, boxes in page points and text. Point annotations at element ids or page points from here.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string", "description": "Path to the document."},
                    "page": {"type": ["string", "integer"], "description": "page-0001 or 1: include its element index."},
                    "max_elements": {"type": "integer", "minimum": 1, "maximum": 20000, "description": "Most elements returned. Default 300."},
                    "document_id": {"type": "string", "description": "Document id to record. Default: doc- and the start of the source hash."}
                },
                "required": ["input"]
            },
            "annotations": read_only
        },
        {
            "name": "validate_annotations",
            "title": "Check an annotation sidecar",
            "description": "Check annotations (schema 1.0 sidecar JSON) and, with input, that their document, pages, element ids, text ranges and regions exist. Every bad annotation is reported, not only the first. No model is used.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "annotations": {"type": ["object", "string"], "description": "The sidecar JSON."},
                    "annotations_path": {"type": "string", "description": "Or a path to it."},
                    "input": {"type": "string", "description": "The document the annotations are on."},
                    "document_id": {"type": "string"}
                }
            },
            "annotations": read_only
        },
        {
            "name": "resolve_annotations",
            "title": "Find annotations on their pages",
            "description": "Resolve each annotation's selectors on the document: its box in page points and the elements it covers, or why it is orphaned (not found), ambiguous (found in several places, or its alternative selectors disagree) or stale (made on another revision).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string", "description": "Path to the document."},
                    "annotations": {"type": ["object", "string"]},
                    "annotations_path": {"type": "string"},
                    "document_id": {"type": "string"}
                },
                "required": ["input"]
            },
            "annotations": read_only
        },
        {
            "name": "hit_test",
            "title": "What is at a point",
            "description": "The elements under a point of a page, topmost first, with their ids, roles, source ids, boxes and text. The point is in page points unless space says normalized (0..1), svg-user, source, or pixel (give the viewport: the CSS size of the rendered page and devicePixelRatio).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string"},
                    "page": {"type": "string", "description": "Default page-0001."},
                    "x": {"type": "number"},
                    "y": {"type": "number"},
                    "space": {"type": "string", "enum": ["page-pt", "normalized", "svg-user", "pixel", "source"]},
                    "viewport": {"type": "object", "properties": {"width": {"type": "number"}, "height": {"type": "number"}, "devicePixelRatio": {"type": "number"}}}
                },
                "required": ["input", "x", "y"]
            },
            "annotations": read_only
        },
        {
            "name": "draw_annotations",
            "title": "Draw annotations over a page",
            "description": "Draw a page with its resolved annotations over it as a PNG, to see whether they sit where they should. The page itself is not changed.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string"},
                    "page": {"type": "string", "description": "Default page-0001."},
                    "annotations": {"type": ["object", "string"]},
                    "annotations_path": {"type": "string"},
                    "document_id": {"type": "string"}
                },
                "required": ["input"]
            },
            "annotations": read_only
        },
        {
            "name": "reanchor_annotations",
            "title": "Carry annotations to a new revision",
            "description": "Carry annotations made on one revision of a document to another by source ids, element ids, text and unchanged geometry, in that order. Each comes back resolved (retargeted), orphaned or ambiguous with candidates; nothing is guessed and nothing is written.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "before": {"type": "string", "description": "Path to the revision the annotations were made on."},
                    "after": {"type": "string", "description": "Path to the new revision."},
                    "annotations": {"type": ["object", "string"]},
                    "annotations_path": {"type": "string"},
                    "document_id": {"type": "string"}
                },
                "required": ["before", "after"]
            },
            "annotations": read_only
        },
        {
            "name": "evaluate_bindings",
            "title": "Show observations on an equipment drawing",
            "description": "Apply field observations (values or states with observation and arrival times, evidence pictures and provenance: measured, device_reported, inferred from an image, manual) to the drawing elements a binding document ties to equipment and data points, and return the drawing with each bound element in the colour of its state as a PNG, plus the evaluation as JSON: per binding ok, out_of_range, unexpected_state, stale, missing, unreadable, unit_mismatch or unresolved, the observation used and its evidence, and re-observation requests (ready or held, with idempotent ids). Readings are ordered by observation time, not arrival; units are converted by a fixed table or reported as a mismatch; nothing is written, and nothing commands equipment or a robot.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "binding": {"type": ["object", "string"], "description": "The binding document (schemas/observation-binding-1.0.schema.json)."},
                    "binding_path": {"type": "string"},
                    "drawing": {"type": "string", "description": "Path to the drawing the bindings were made on (SVG, PDF or any format docsvg reads)."},
                    "observations": {"type": ["array", "string"], "description": "Observations as an array or JSON Lines text."},
                    "observations_path": {"type": "string", "description": "An observation JSONL file."},
                    "now": {"type": "string", "description": "RFC 3339 time to judge at. Default: the latest received_at."},
                    "capabilities": {"type": "array", "items": {"type": "string"}, "description": "What the re-observation executor can do; requests needing anything else are held."}
                },
                "required": ["drawing"]
            },
            "annotations": read_only
        },
        {
            "name": "read_session",
            "title": "Read an annotation session",
            "description": "Summarize an annotation session (schema 1.0 session JSON a host keeps): its status, permissions, source and display identities, annotation revision and what is stored, the decisions in force on its display and those made on other displays, what must be specified again, and the unsaved changes and decisions. With input, compares the document's display with the session's. With commands, applies them to a copy and returns every outcome (applied, duplicate or rejected with a code) without writing anything.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": {"type": ["object", "string"], "description": "The session JSON."},
                    "session_path": {"type": "string", "description": "Or a path to it."},
                    "input": {"type": "string", "description": "The document the session is on, to check its display and to resolve targets in a dry run."},
                    "document": {"type": ["object", "string"], "description": "Or the document already indexed: {manifest, pages}."},
                    "document_path": {"type": "string"},
                    "commands": {"type": ["array", "string"], "description": "Commands to dry-run, in order."},
                    "commands_path": {"type": "string"}
                }
            },
            "annotations": read_only
        },
        {
            "name": "validate_session",
            "title": "Check session, command or event JSON",
            "description": "Check a session, a command, a list of commands or an event against the session contract (schemas/1.0/session, command and event): that it parses and, for a session, that its revisions, decisions, pages and log agree. With input, also that the document is the session's display.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "value": {"type": ["object", "array", "string"], "description": "The JSON to check."},
                    "path": {"type": "string", "description": "Or a path to it."},
                    "kind": {"type": "string", "enum": ["session", "command", "commands", "event"]},
                    "input": {"type": "string", "description": "The document, for a session."},
                    "document": {"type": ["object", "string"], "description": "Or the document already indexed: {manifest, pages}."},
                    "document_path": {"type": "string"}
                }
            },
            "annotations": read_only
        },
        {
            "name": "validate_recipe",
            "title": "Check an inspection recipe",
            "description": "Check an inspection recipe (schemas/1.0/recipe.schema.json): its shape, step types, references, value types, units and limits, and with variables the values given. A step type this version does not run makes the recipe invalid rather than being skipped. No model is used.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "recipe": {"type": ["object", "string"], "description": "The recipe JSON, or a package holding it."},
                    "recipe_path": {"type": "string", "description": "Or a path to it."},
                    "variables": {"type": "object", "description": "Variable values; a quantity as {value, unit}."}
                }
            },
            "annotations": read_only
        },
        {
            "name": "plan_recipe",
            "title": "Plan an inspection recipe as a dry run",
            "description": "Run an inspection recipe on documents of its family without changing anything: each target found by label, column heading, text or source reference (resolved, missing, ambiguous or unsupported, with candidates), the values read with their units, the comparisons, and the annotations it would propose with evidence. Returns the run record and what applying it to the sidecar would add, update or put beside a person's annotation. External (model) steps take the answers given in external; without them the run waits and lists the questions. Nothing is written; apply with docsvg recipe apply.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "recipe": {"type": ["object", "string"]},
                    "recipe_path": {"type": "string"},
                    "documents": {"type": "object", "additionalProperties": {"type": "string"}, "description": "Path of each document by role, e.g. {\"report\": \"report.pdf\", \"spec\": \"spec.xlsx\"}."},
                    "input": {"type": "string", "description": "Or the path of the one annotated document."},
                    "annotations": {"type": ["object", "string"], "description": "The annotated document's sidecar, to report clashes and what would change."},
                    "annotations_path": {"type": "string"},
                    "variables": {"type": "object"},
                    "external": {"type": "array", "items": {"type": "object"}, "description": "Answers of external steps: {stepId, modelId, inputsDigest, observation, output}."}
                }
            },
            "annotations": read_only
        },
        {
            "name": "fabricate_profile",
            "title": "Make a plate from outlines",
            "description": "Turn the closed outlines of an SVG or DXF drawing into a plate of a given thickness with round through holes, in real units, and write fabrication.json (the operation history: source reference, unit, scale, axes, origin, tolerance, the outline, parameters, any proposal and the operations profile/extrude/hole/placement), a mesh (STL, OBJ), the 2D cutting profile as DXF and a preview SVG (picture only). Every mesh and DXF is read back and its width, thickness and hole positions and diameters compared with the specification. Open contours, self-intersections, crossing contours, holes off the material and walls thinner than min_feature are refused with reasons. The size is taken from the drawing only when it declares one (SVG width in mm/cm/in, DXF $INSUNITS); otherwise give scale or width. To change the part, call again with plan (the fabrication.json) and set, e.g. {\"thickness\": 5}: the drawing is not read again. A proposal is data; code in it is never run.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string", "description": "SVG or DXF drawing, inside the folders the server may use."},
                    "plan": {"type": "string", "description": "Instead of input: a fabrication.json, or the folder that holds it, to make again."},
                    "output": {"type": "string", "description": "Folder for fabrication.json and the files."},
                    "unit": {"type": "string", "enum": crate::fabrication::Unit::NAMES},
                    "scale": {"type": "number", "exclusiveMinimum": 0, "description": "Part units per drawing unit."},
                    "width": {"type": "number", "exclusiveMinimum": 0, "description": "Scale the profile uniformly to this width, in part units."},
                    "assume_css_units": {"type": "boolean", "description": "Take px/pt/unitless SVG lengths at 96 px per inch; the size is marked estimated."},
                    "thickness": {"type": "number", "exclusiveMinimum": 0, "description": "Default 3."},
                    "holes": {"type": "array", "items": {"type": "object", "properties": {"x": {"type": "number"}, "y": {"type": "number"}, "diameter": {"type": "number", "exclusiveMinimum": 0}}, "required": ["x", "y", "diameter"]}, "description": "Round through holes, in part units from the origin (default: lower left of the profile, +y up)."},
                    "origin": {"type": "string", "enum": crate::fabrication::Origin::NAMES},
                    "tolerance": {"type": "number", "exclusiveMinimum": 0, "description": "Default 0.01 mm."},
                    "min_feature": {"type": "number", "minimum": 0, "description": "Thinnest wall or gap accepted. Default 0.5 mm; 0 turns the check off."},
                    "rotate_deg": {"type": "number", "description": "Turn the finished part about +z."},
                    "skip_unusable": {"type": "boolean", "description": "Leave out open contours, text, images, splines and blocks (listed) instead of refusing."},
                    "formats": {"type": "array", "items": {"type": "string", "enum": crate::fabrication::ExportFormat::NAMES}, "description": "Default stl, dxf, svg."},
                    "set": {"type": "object", "additionalProperties": {"type": "number"}, "description": "Parameters to change, such as thickness, width, scale, hole1.diameter."},
                    "proposal": {"type": "object", "description": "A proposal to record: origin, prompt, summary, parameters, operations (profile, extrude, hole, placement)."},
                    "accept_proposal": {"type": "boolean", "description": "Use the proposal's parameters and operations."}
                },
                "required": ["output"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
        },
        {
            "name": "simtest",
            "title": "Check or run a simulation test contract",
            "description": "Work with a simulation test contract (docsvg simtest 1.0: conditions read from SVG elements by id with the drawing's document and display revisions, a frame with unit, scale, direction of +y and calibration, sensor channels with unit, range and interface, a scenario of time and region triggers with set_sensor, delay_response and observe, expectations reach, avoid, stay_within, enter, follow and state, an adapter, seed, virtual clock step and limits; `docsvg simtest schema` prints the schema). action check refuses before running: unit, frame or calibration mismatches, a stale drawing (with svg), unsupported channels, interfaces, triggers or actions. run runs it on the built-in kinematic adapter (a fake waypoint follower and point or differential-drive model, deterministic for a seed) and returns the result: each expectation pass, fail or unknown with evidence back to the SVG element ids; a run stopped by a fault or a limit is partial and leaves unknown what it does not settle. evaluate judges a recorded JSON Lines trace. Times are virtual time, not host time or hardware timing. Nothing is written; bind and overlay are in `docsvg simtest`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["check", "run", "evaluate"], "description": "Default check."},
                    "path": {"type": "string", "description": "A bound contract file inside the folders the server may use."},
                    "contract": {"description": "Or the contract itself.", "type": ["object", "string"]},
                    "svg": {"type": "string", "description": "The drawing, to refuse a contract bound to another revision of it."},
                    "trace": {"type": "string", "description": "For evaluate: a JSON Lines trace file."},
                    "calibration": {"type": "string", "description": "ID@VERSION the kinematic model is calibrated as."}
                }
            },
            "annotations": read_only
        },
        {
            "name": "counterexample",
            "title": "Counterexample scenarios from an SVG scene",
            "description": "Work with a counterexample specification (docsvg counterexample 1.0: a base scene of an SVG drawing and a docsvg simtest contract made from it, the frame its numbers are in, declarative parameters translate, gap, initial_offset, sensor_dropout, sensor_noise, sensor_delay, controller_speed and run_seed with ranges or levels, a generator strategy and seed, placement constraints, proposed cases and physical properties; `docsvg counterexample schema` prints the schema). action check refuses before generating: unit, frame or calibration mismatches, a stale drawing or contract, missing or changed assets, unsupported parameters or required physical properties. generate enumerates the cases, checks each placement, runs the valid ones on the built-in kinematic adapter (a fake in virtual time), judges them with the contract's expectations, shrinks the first failure of each falsified expectation to a boundary and returns the manifest and cases: pass, fail, invalid, excluded and incomplete all counted. Nothing is written; the dataset files and overlays are written by `docsvg counterexample generate`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["check", "generate"], "description": "Default check."},
                    "path": {"type": "string", "description": "The specification file inside the folders the server may use; the drawing, contract and assets it names are read beside it."}
                },
                "required": ["path"]
            },
            "annotations": read_only
        },
        {
            "name": "firmware_trace",
            "title": "Link SVG elements to firmware instruction traces",
            "description": "Index one run of a machine (docsvg trace 1.0, `docsvg trace schema`): a session (drawing revisions, robot, firmware build id, frame, calibration, clock domains with offset, drift, error and lost intervals, streams), an action log of operations on SVG element ids, JSON Lines instruction traces (or another adapter's format bound as STREAM=path) and a symbol table. Spans of instructions link to operations by the ids the firmware marked (exact_id, confirmed), else by a bounded time window on the reference clock (time_window or inferred, probable); a span that fits several operations or a lost part of the log is ambiguous and none is chosen; unsynced clocks, missing time and missing symbols are reported, never filled in. Logs of another run, drawing revision, calibration, frame or build are refused. Without query: a summary. query is {kind: element, element_id} | {kind: operation, operation_id} | {kind: time, from, to, clock?} | {kind: code, pc | range | function | line: {file, line}, build_id?}; spans are paged with limit and cursor; an empty answer says why. Nothing is written or executed; the overlay is in `docsvg trace overlay`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "index": {"type": "string", "description": "An index file written by docsvg trace index."},
                    "session": {"type": "string", "description": "Or a session file, to build the index in memory."},
                    "actions": {"type": "string", "description": "The action log (JSON Lines)."},
                    "instructions": {"description": "Instruction traces: a path or a list of [STREAM=]paths.", "type": ["string", "array"], "items": {"type": "string"}},
                    "symbols": {"type": "string", "description": "The symbol table."},
                    "svg": {"type": "string", "description": "The drawing, to refuse another revision of it."},
                    "query": {"type": "object", "description": "The question; omit for a summary."},
                    "limit": {"type": "integer", "minimum": 1},
                    "cursor": {"type": "integer", "minimum": 0}
                }
            },
            "annotations": read_only
        },
        {
            "name": "kernel_eval",
            "title": "Kernel output quality against cost",
            "description": "Evaluate geometry kernels (docsvg kernel-eval 1.0; `docsvg kernel-eval schema` prints the schema). action run reads a plan file: SVG cases pinned to their SHA-256, kernels (flatten.adaptive, flatten.uniform, flatten.work_ir, simplify.rdp, compact.path_data, raster.resvg) with parameter sweeps (tolerance, steps, epsilon, precision, pitch) in the plan's physical unit, the reference and acceptance limits; it returns the report: per row and per element the Hausdorff distance, area and length error, topology changes, raster IoU and non-finite coordinates against an independent reference, deterministic costs (abstract instructions from instrumented twins checked against the kernel, points, bytes, pixels), and Pareto fronts with the cheapest passing row. Stale cases, unit mismatches, unknown kernels, versions or builds are refused before anything runs. action compare (report, optional candidate, base_kernel, candidate_kernel as ID@VERSION) judges a candidate kernel against a baseline: a candidate cheaper only by losing quality is rejected; external times are ranked only on the same target, clock and tool. action import (report, trace, expect_build) attaches a JSON Lines trace of measured, virtual or static_estimate numbers, keeping every sample, outliers and an unsupported CPU model, and refusing another build, kernel version, case revision or unit. No CPU is measured here and nothing is written.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["run", "compare", "import"], "description": "Default run."},
                    "path": {"type": "string", "description": "For run: the plan file; its cases are read beside it."},
                    "report": {"type": "string", "description": "For compare and import: a report written by docsvg kernel-eval run."},
                    "candidate": {"type": "string", "description": "For compare: the candidate's report (default: the same report)."},
                    "base_kernel": {"type": "string", "description": "ID@VERSION of the baseline."},
                    "candidate_kernel": {"type": "string", "description": "ID@VERSION of the candidate."},
                    "trace": {"type": "string", "description": "For import: a JSON Lines measurement trace."},
                    "expect_build": {"type": "string", "description": "For import: refuse a trace of another build."}
                }
            },
            "annotations": read_only
        },
        {
            "name": "spatial_map",
            "title": "Floor plan to a Nav2 map",
            "description": "Turn a calibrated SVG or DXF floor plan into a Nav2 occupancy map (map.pgm + map.yaml for map_server, trinary), a keepout filter mask, zones.json (zones, work cells, docks and waypoints in metres in the map frame, each with its drawing element) and spatial.json (source hash, calibration with residuals, transform, rasterisation rules, checks, read-back). The specification (schema document-svg/spatial-spec) gives the calibration (control points, or the drawing's declared unit with a drawing scale and an anchor) and rules that pick elements by id, id prefix, SVG group or DXF layer as free, unknown, wall, opening, obstacle, keepout, work_cell, dock or waypoint; colours never decide. A missing, stale or insufficient calibration, residuals above the limit, unit mismatches, open outlines used as areas and oversized maps are refused with reasons and no map is written. Every file is read back by an independent parser and probe cells traced back to their drawing elements. Nothing is loaded in ROS or Nav2.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string", "description": "SVG or DXF floor plan, inside the folders the server may use."},
                    "spec": {"description": "The specification: a JSON file path, or the object itself.", "type": ["string", "object"]},
                    "output": {"type": "string", "description": "Folder for spatial.json, map.pgm, map.yaml, keepout_mask.* and zones.json."}
                },
                "required": ["input", "spec", "output"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
        },
        {
            "name": "capabilities",
            "title": "What this server can do",
            "description": "The capability table as JSON: operations and the tool or function that runs each, input formats read by path or from memory, output formats written as a picture or as editable shapes, limits and error codes, with a reason for everything unsupported. Defaults to this MCP server; runtime asks about another (native, node, python, wasm, cli).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "runtime": {"type": "string", "enum": crate::capabilities::Runtime::NAMES}
                }
            },
            "annotations": read_only
        },
        {
            "name": "condition_export",
            "title": "Make image generation conditions from an SVG layout",
            "description": "Draw chosen elements of an SVG layout (by id, or the whole page) as spatial conditions for an image generation model, into a folder: outline.png (edges), mask.png (binary), id-mask.png (one value per element or named rectangle) and, for protected ids such as a product name, price or logo, foreground.png, with manifest.json recording the size, viewBox, crop, padding, the page-to-pixel matrix and the id-to-value table. No model is called; how closely a generated picture follows the conditions is not guaranteed. ID mask values are not semantic class labels.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "svg": {"type": "string", "description": "SVG markup."},
                    "path": {"type": "string", "description": "Or a path to an SVG file (recorded in the manifest for condition_composite)."},
                    "output": {"type": "string", "description": "Folder to write the pictures and manifest.json into."},
                    "select": {"type": "array", "items": {"type": "string"}, "description": "Ids of the elements that become regions, in value order. None and no regions: the whole page."},
                    "regions": {"type": "array", "maxItems": 255, "items": {"type": "object", "properties": {"name": {"type": "string"}, "x": {"type": "number"}, "y": {"type": "number"}, "width": {"type": "number", "exclusiveMinimum": 0}, "height": {"type": "number", "exclusiveMinimum": 0}}, "required": ["name", "x", "y", "width", "height"]}, "description": "Named rectangles in viewBox units that become regions whatever is painted there, such as room left for a price."},
                    "protect": {"type": "array", "items": {"type": "string"}, "description": "Ids drawn into the protected foreground that condition_composite puts back."},
                    "width": {"type": "integer", "minimum": 1, "maximum": crate::condition::MAX_SIDE, "description": "Pixels. Default 1024."},
                    "height": {"type": "integer", "minimum": 1, "maximum": crate::condition::MAX_SIDE, "description": "Pixels. Default 1024."},
                    "fit": {"type": "string", "enum": crate::condition::Fit::NAMES, "description": "Placing the page in a frame of other proportions. Default contain (letterbox)."},
                    "crop": {"type": "object", "properties": {"x": {"type": "number"}, "y": {"type": "number"}, "width": {"type": "number", "exclusiveMinimum": 0}, "height": {"type": "number", "exclusiveMinimum": 0}}, "required": ["x", "y", "width", "height"], "description": "Draw only this part of the page, in viewBox units."},
                    "padding": {"type": "number", "minimum": 0, "description": "viewBox units added around the page or crop."},
                    "threshold": {"type": "integer", "minimum": 1, "maximum": 255, "description": "Opacity from which a pixel counts as covered. Default 128."}
                },
                "required": ["output"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
        },
        {
            "name": "condition_composite",
            "title": "Put protected text and logos back on a generated picture",
            "description": "Draw the protected elements of a condition_export again from the SVG at a generated picture's resolution and lay them over it, so names, prices and logos are exact. A picture of other proportions than the conditions needs fit: contain (letterbox), cover (crop) or stretch. Reports where each element landed, any that were cut off, and fonts or pictures that could not be drawn.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "generated": {"type": "string", "description": "Path to the generated PNG or JPEG."},
                    "conditions": {"type": "string", "description": "The folder condition_export wrote, or its manifest.json."},
                    "svg": {"type": "string", "description": "Path to the layout SVG. Default: the path the manifest records."},
                    "output": {"type": "string", "description": "Path of the composite PNG to write."},
                    "fit": {"type": "string", "enum": crate::condition::Fit::NAMES}
                },
                "required": ["generated", "conditions", "output"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false}
        }
    ]);
    let list = tools.as_array_mut().expect("the tools are a list");
    let after_spatial = list
        .iter()
        .position(|tool| tool["name"] == "spatial_map")
        .map_or(list.len(), |index| index + 1);
    list.insert(after_spatial, plan_work_tool(&read_only));
    list.insert(after_spatial + 1, action_sketch_tool(&read_only));
    let after_reanchor = list
        .iter()
        .position(|tool| tool["name"] == "reanchor_annotations")
        .map_or(list.len(), |index| index + 1);
    list.insert(after_reanchor, verify_answer_tool(&read_only));
    list.insert(after_reanchor + 1, compare_annotations_tool(&read_only));
    let after = list
        .iter()
        .position(|tool| tool["name"] == "compose_visual")
        .map_or(list.len(), |index| index + 1);
    for (offset, tool) in workspace_tools(&read_only).into_iter().enumerate() {
        list.insert(after + offset, tool);
    }
    tools
}

/// The work plan tool, listed after spatial_map.
fn plan_work_tool(read_only: &Value) -> Value {
    json!({
        "name": "plan_work",
        "title": "Plan drawing and capture work from an SVG",
        "description": "Turn the lines, circles and curves of an SVG into a work plan (a MotionRecipe: tracePath, moveWithoutDrawing and captureAtPoint operations in machine units for a calibrated two-axis machine, each with its operation id, the element id and segment it came from, tool state, speed, pre- and post-conditions and an input digest) and check it against the machine as it is now. The job places the drawing on the work surface by the size the SVG declares in mm, cm or in, by a scale or by measured points (document pt and px are never read as millimetres); the machine profile's calibration places the surface on the machine. Curves are flattened to the job's tolerance in machine units within a point limit; closed contours, duplicate lines and moves are told apart, and drawing order is kept beside work order. A missing physical size, another unit, a stale or poor calibration, an unknown tool, text or pictures, targets out of reach, too many points or a stale display revision give a blocked plan with reasons. Sends nothing and writes nothing: simulate, write G-code, resume and reconcile runs with docsvg work.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "input": {"type": "string", "description": "The SVG drawing, inside the folders the server may use."},
                "job": {"type": "object", "description": "The work job (document-svg/work-job, schemas/1.0/work-recipe.schema.json#/$defs/job)."},
                "job_path": {"type": "string"},
                "profile": {"type": "object", "description": "The machine profile (document-svg/machine-profile): axes, tools, calibration."},
                "profile_path": {"type": "string"},
                "display_revision": {"type": "string", "description": "The display revision the application shows; a plan on another is refused."},
                "adapter": {"type": "string", "enum": ["simulation", "gcode"], "description": "Whose tools to check. Default simulation."},
                "document_id": {"type": "string"}
            },
            "required": ["input"]
        },
        "annotations": read_only
    })
}

/// The comparison tool, listed after verify_answer.
fn compare_annotations_tool(read_only: &Value) -> Value {
    json!({
        "name": "compare_annotations",
        "title": "Compare several models' annotations at the same places",
        "description": "Compare two or more annotation sidecars or grounded answers (from different models, runs or people) about one document. Each is resolved on the document as it is now; grounded answers are verified first and their found evidence compared. Items of different inputs are matched by place: overlapping text ranges (text_overlap), otherwise the same elements, otherwise overlapping boxes (iou). What they say (label and value, or comment; a claim's values or text) is compared exactly, then normalised. Findings are agree (every input says the same there), disagree, or only_in (some inputs have nothing there); annotations that do not resolve are unresolved, and inputs or annotations made on another document, revision or rendition are set apart with the reason (reanchor_annotations first). Every item keeps its origin (provider, model, runId). Nothing is adopted or rejected and no majority is taken: with review, the disagree and only_in items come back as undecided proposals (an annotation sidecar); with a session, as propose commands for the session's review queue, which a host applies and a person decides. With page, the page is drawn with agree in green, disagree in red and only_in in dark yellow. The order of the inputs does not change the result. No model is called and nothing is written.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "sidecars": {"type": "array", "items": {"type": ["object", "string"]}, "description": "Annotation sidecars or grounded answers as JSON."},
                "sidecar_paths": {"type": "array", "items": {"type": "string"}, "description": "Or paths to them."},
                "input": {"type": "string", "description": "The document, indexed under the inputs' document id."},
                "manifest": {"type": "string", "description": "Or the manifest.json docsvg manifest --output wrote, with the element indexes beside it."},
                "document_id": {"type": "string"},
                "iou": {"type": "number", "minimum": 0, "maximum": 1, "description": "Least box intersection over union for a region match. Default 0.5."},
                "text_overlap": {"type": "number", "minimum": 0, "maximum": 1, "description": "Least text range intersection over union for a text match. Default 0.5."},
                "review": {"type": "boolean", "description": "Also return the review queue as an annotation sidecar of undecided proposals."},
                "session": {"type": ["object", "string"], "description": "A session: also return propose commands that queue the disagree and only_in items in it."},
                "session_path": {"type": "string"},
                "page": {"type": "string", "description": "Also draw this page with the findings over it, as a PNG."}
            }
        },
        "annotations": read_only
    })
}

/// The video read tool, listed after animate_svg.
fn read_motion_video_tool(read_only: &Value) -> Value {
    json!({
        "name": "read_motion_video",
        "title": "Read an SVG that moves as a video",
        "description": "Answer a video reader (such as a client-executed video_read) from an SVG without encoding a video: a still SVG with a motion document (one state is the video) or an SVG that moves and plays sound as code. action metadata gives video_id, duration_seconds, width and height in source pixels, source_fps, loop and has_audio. action read draws PNG frames every 1/frames.fps seconds of [start_seconds, end_seconds) (the end is never drawn; timestamp_seconds increase), each at its exact second as docsvg motion frames --at draws it, at frames.size, of frames.crop (source pixels from the top left; a size of another shape fits the crop inside and leaves the rest transparent), plus the interval's sound as WAV when the SVG has code audio (none under 12.5 ms), and a record of what was returned with the source hashes and render settings. A looping state is one period and reads past the length are refused. Over 64 frames, 60 fps, 4096 pixels a side, 8294400 pixels a frame, 33177600 pixels a read or 60 s of sound the read is refused with the reason, never made smaller. A video_id of another revision is refused. action findings turns a model's timed findings (document-svg/motion-video-findings) into annotations with a TimeRangeSelector, origin ai and needs_review, citing the returned frames and sound in each interval; findings of another revision are not applied. Scripts are never run and external references are refused. Nothing is written and no model is called.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["metadata", "read", "findings"], "description": "Default: read when start_seconds is given, else metadata."},
                "svg": {"type": "string", "description": "SVG markup."},
                "path": {"type": "string", "description": "Or a path to an SVG or SVGZ file."},
                "motion": {"type": ["object", "string"], "description": "A motion document for a still SVG. Without it the SVG's own animation and sound are the video."},
                "motion_path": {"type": "string", "description": "Or a path to it."},
                "state": {"type": "string", "description": "The motion state that is the video. Default: the initial state."},
                "video_id": {"type": "string", "description": "Refuse the read unless this is the source's video_id."},
                "start_seconds": {"type": "number", "minimum": 0},
                "end_seconds": {"type": "number", "description": "Exclusive."},
                "frames": {
                    "type": "object",
                    "properties": {
                        "fps": {"type": "number", "exclusiveMinimum": 0, "maximum": 60},
                        "size": {"description": "{width, height} (either may be left out), [width, height] or WIDTHxHEIGHT, in pixels."},
                        "crop": {"description": "{x, y, width, height} or [x, y, width, height] in source pixels from the top left."}
                    },
                    "required": ["fps"]
                },
                "audio": {"type": "boolean", "description": "Return the interval's sound. Default true."},
                "findings": {"type": ["object", "string"], "description": "For findings: the model's findings."},
                "findings_path": {"type": "string"},
                "reads": {"type": "array", "items": {"type": "object"}, "description": "For findings: the records of the reads the model was shown."},
                "read_paths": {"type": "array", "items": {"type": "string"}, "description": "Or paths to read.json files written by docsvg motion read."}
            }
        },
        "annotations": read_only
    })
}

/// The grounded answer tool, listed after reanchor_annotations.
fn verify_answer_tool(read_only: &Value) -> Value {
    json!({
        "name": "verify_answer",
        "title": "Check a grounded answer against its document",
        "description": "Check a model's answer about a document claim by claim (schemas/1.0/grounded-answer.schema.json or its strict form for Structured Outputs; `docsvg annotate answer-schema` prints them). Each claim is quoted, computed or inferred and cites the document id, revision (source SHA-256), page (page-0001 or the physical number from 1, as read_pages numbers pages) and a quote, element ids, a box in page points or SDK selectors. Every citation is resolved on the document as it is now: wrong_document, stale_revision, page_not_found, quote_not_found, wrong_page (with where the quote is), ambiguous, element_not_found or location_mismatch; quotes are compared exactly, then after whitespace, NFKC and hyphenation rules, and the document's own words are returned, never a corrected quote. A claim's numbers and units must be in its cited text (number_mismatch, unit_mismatch) and a computed claim's formula must give its result (computation_mismatch); quoted claims without citations are uncited and inferred claims at best inferred_only. supported means the cited text exists where cited, not that the claim is true. With kept, also returns the answer with only the kept claims and their evidence as an annotation sidecar for draw_annotations. No model is called and nothing is written.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "answer": {"type": ["object", "string"], "description": "The grounded answer JSON."},
                "answer_path": {"type": "string", "description": "Or a path to it."},
                "input": {"type": "string", "description": "The document, indexed under the answer's document id."},
                "manifest": {"type": "string", "description": "Or the manifest.json docsvg manifest --output wrote, with the element indexes beside it."},
                "document_id": {"type": "string"},
                "kept": {"type": "boolean", "description": "Also return the kept answer and the evidence annotations."}
            }
        },
        "annotations": read_only
    })
}

/// The action sketch tool, listed after plan_work.
fn action_sketch_tool(read_only: &Value) -> Value {
    json!({
        "name": "validate_action_sketch",
        "title": "Check an action sketch for a robot policy",
        "description": "Check an action sketch (document-svg/robot-sketch 0.1, RFC #325: boxes, points, translation arrows, paths and rotation cues drawn on one camera frame or document page, with the observation's id and SHA-256, display and viewport revisions, plan revision, relations such as part-of and move-to, intent, provenance and whether a person confirmed it; `docsvg sketch schema` prints the schema). Reports errors and warnings with codes and the primitive they concern: dangling or wrong-kind references, inverted boxes, NaN or Infinity, coordinates off the image, a part-of point outside its box, unit or space mismatches, a display transform that disagrees with its steps, unknown kinds, limits. With profile (an object, or \"demo\" for the built-in Action-Sketcher demo profile) it also checks what that policy accepts and returns the answer the policy would be given. With svg (an overlay from docsvg sketch render, possibly edited by hand) it reads the edits back as a typed patch and checks the sketch after them. Coordinates stay in image pixels or page points: nothing is resolved in a robot frame, no model is run and nothing is sent to a robot.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "sketch": {"type": ["object", "string"], "description": "The sketch JSON."},
                "sketch_path": {"type": "string", "description": "Or a path to it."},
                "profile": {"type": ["object", "string"], "description": "A policy profile, or \"demo\"."},
                "svg": {"type": "string", "description": "Path to an overlay SVG to read back as edits of the sketch."}
            }
        },
        "annotations": read_only
    })
}

/// The workspace tools, listed after compose_visual.
fn workspace_tools(read_only: &Value) -> Vec<Value> {
    vec![
        json!({
            "name": "workspace_render",
            "title": "Look at a workspace scene",
            "description": "Draw a visual workspace (docsvg workspace 1.0: an editable one-page scene of rectangles, text, lines, groups and connectors with a revision, a log and an optional task) as a PNG (or SVG text), optionally cropped to a region, with its revision, the elements whose box meets the region (ids, types, frames, line points, exactness; at most limit) and the task's report. Read the revision here before workspace_apply. Changes nothing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "A workspace file inside the folders the server may use."},
                    "workspace": {"type": "object", "description": "Or the workspace itself."},
                    "region": {"type": "object", "properties": {"x": {"type": "number"}, "y": {"type": "number"}, "width": {"type": "number", "exclusiveMinimum": 0}, "height": {"type": "number", "exclusiveMinimum": 0}}, "required": ["x", "y", "width", "height"], "description": "Only this part of the canvas, in the scene's units."},
                    "image": {"type": "string", "enum": ["png", "svg", "none"], "description": "Default png; none for the structure only."},
                    "structure": {"type": "boolean", "description": "List elements and the task report. Default true."},
                    "limit": {"type": "integer", "minimum": 0, "maximum": crate::workspace::MAX_ELEMENT_LIMIT, "description": "Most elements listed. Default 200."}
                }
            },
            "annotations": read_only.clone()
        }),
        json!({
            "name": "workspace_query",
            "title": "Measure a workspace scene",
            "description": "Answer geometry questions about a workspace scene exactly, from the drawn outlines, instead of estimating from a picture: bbox, distance (with nearest points), intersect (disjoint, touching, overlapping, crossing, contains, within, equal; overlap box and area for boxes), contains (with the margin on each side), angle between two straight lines (and where they meet), length, area, connected (through connectors and relations), overlaps (every overlapping pair), elements (in a region, limit at a time) and task (the task's report). Each answer says exact, approximate (ellipses, rounded corners, curves, text boxes, groups as boxes) or unknown, with the reasons. Lengths are in the scene's units; tolerance defaults to 0.001. Changes nothing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "workspace": {"type": "object"},
                    "queries": {"type": "array", "maxItems": crate::workspace::MAX_QUERIES_PER_CALL, "items": {"type": "object"}, "description": "Each {\"query\": \"distance\", \"a\": \"id1\", \"b\": \"id2\"} and so on; see schemas/workspace-1.0.schema.json $defs/query."}
                },
                "required": ["queries"]
            },
            "annotations": read_only.clone()
        }),
        json!({
            "name": "workspace_apply",
            "title": "Change a workspace scene",
            "description": "Apply one call to a workspace: typed operations in order, all or none, deterministic. call is {expected_revision, units, actor, author, ops}: expected_revision is the revision you last read (a different one is refused as a conflict that lists who changed what since, and nothing is overwritten: read again and retry); units must be the scene's units; actor is ai for a model. ops: add_rect, add_text, add_line (auxiliary lines), connect, group, ungroup, move_by, move_to, resize, remove, set_text, set_style, snapshot, restore, set_task, note (a judgement you want kept; it is not a measurement). Coordinates are canvas coordinates, also inside groups. With path the file is updated in place (or output is written); with workspace the new workspace is returned. Returns the new revision, the diff by element id, layout warnings and the task's report. No code in the scene or the call is run.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "A workspace file inside the folders the server may use; it is updated in place unless output is given."},
                    "workspace": {"type": "object", "description": "Or the workspace itself; the result then holds the new workspace."},
                    "call": {"type": "object", "description": "{\"expected_revision\": 3, \"units\": \"px\", \"actor\": \"ai\", \"ops\": [{\"op\": \"move_to\", \"id\": \"a\", \"x\": 60, \"y\": 50}]}"},
                    "output": {"type": "string", "description": "Write the new workspace here instead."}
                },
                "required": ["call"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(root: &Path, library: &Path, requests: &[Value]) -> Vec<Value> {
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

    fn call(id: u64, name: &str, arguments: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": name, "arguments": arguments}})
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
    fn works_with_a_layered_asset_inside_its_folders() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/layered/icon");
        for name in ["icon.layers.json", "icon.png", "ring.svg", "spark.png"] {
            std::fs::copy(fixtures.join(name), folder.path().join(name)).unwrap();
        }
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "layered_asset", json!({"path": "icon.layers.json"})),
                call(
                    2,
                    "layered_asset",
                    json!({"path": "icon.layers.json", "action": "preview"}),
                ),
                call(
                    3,
                    "layered_asset",
                    json!({"path": "icon.layers.json", "action": "extract", "id": "ring", "fit": true}),
                ),
                call(
                    4,
                    "layered_asset",
                    json!({"path": "icon.layers.json", "action": "export", "output": "icon.pptx",
                    "edits": [{"op": "recolor", "id": "plate", "to": "#073b4c"}]}),
                ),
                call(
                    5,
                    "layered_asset",
                    json!({"path": "../outside.layers.json"}),
                ),
                call(
                    6,
                    "layered_asset",
                    json!({"document": {"layerAsset": "1.0", "canvas": {"width": 4, "height": 4},
                    "structure": "authored", "assets": {"far": {"kind": "raster", "href": "https://example.com/a.png", "role": "authored"}},
                    "layers": [{"id": "a", "kind": "image", "asset": "far"}]}}),
                ),
            ],
        );
        let text = |i: usize| {
            replies[i]["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
        assert!(
            text(0).contains("5 layer(s), inferred structure; valid"),
            "{}",
            text(0)
        );
        assert_eq!(replies[1]["result"]["content"][1]["type"], "image");
        assert!(
            text(1).contains("Stays a picture (not vectorized): spark"),
            "{}",
            text(1)
        );
        assert!(
            replies[2]["result"]["content"][1]["text"]
                .as_str()
                .unwrap()
                .contains("ring--fill")
        );
        assert!(text(3).contains("Wrote"), "{}", text(3));
        assert!(folder.path().join("icon.pptx").exists());
        assert_eq!(replies[4]["result"]["isError"], true);
        assert!(text(5).contains("external-reference"), "{}", text(5));
        // The source picture is untouched.
        assert_eq!(
            std::fs::read(folder.path().join("icon.png")).unwrap(),
            std::fs::read(fixtures.join("icon.png")).unwrap()
        );
    }

    #[test]
    fn workspace_tools_look_measure_and_apply_on_a_revision() {
        let folder = tempfile::tempdir().unwrap();
        let scene = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workspace/sheet.scene.json"),
        )
        .unwrap();
        let workspace = crate::workspace::Workspace::from_scene_json(&scene, None).unwrap();
        let path = folder.path().join("plan.workspace.json");
        std::fs::write(&path, workspace.to_json().unwrap()).unwrap();
        let path = path.to_str().unwrap();
        let call_on = |revision: u64, x: f64| {
            json!({"expected_revision": revision, "units": "px", "actor": "ai",
                   "ops": [{"op": "move_to", "id": "a", "x": x, "y": 50}]})
        };
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "workspace_render",
                    json!({"path": path, "image": "none"}),
                ),
                call(
                    2,
                    "workspace_query",
                    json!({"path": path, "queries": [
                        {"query": "intersect", "a": "b", "b": "c"},
                        {"query": "contains", "outer": "sheet", "inner": "a"}
                    ]}),
                ),
                call(
                    3,
                    "workspace_apply",
                    json!({"path": path, "call": call_on(0, 60.0)}),
                ),
                call(
                    4,
                    "workspace_apply",
                    json!({"path": path, "call": call_on(0, 90.0)}),
                ),
                call(5, "workspace_render", json!({"path": path})),
                call(
                    6,
                    "workspace_apply",
                    json!({"path": "/etc/passwd", "call": call_on(0, 1.0)}),
                ),
            ],
        );
        let text = |reply: &Value, index: usize| {
            reply["result"]["content"][index]["text"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        assert_eq!(replies[0]["result"]["isError"], false);
        let view: Value = serde_json::from_str(&text(&replies[0], 0)).unwrap();
        assert_eq!(view["revision"], 0);
        assert!(view.get("svg").is_none());
        assert_eq!(view["elements"].as_array().unwrap().len(), 4);
        let measured = text(&replies[1], 0);
        assert!(
            measured.contains(r#""relation":"overlapping""#),
            "{measured}"
        );
        assert!(measured.contains(r#""contains":false"#), "{measured}");
        assert_eq!(replies[2]["result"]["isError"], false, "{}", replies[2]);
        assert!(text(&replies[2], 0).contains("revision 1"));
        // The second call was made on revision 0 too: a conflict, and the
        // first call's move stays.
        assert_eq!(replies[3]["result"]["isError"], true);
        assert!(text(&replies[3], 0).contains("conflict"), "{}", replies[3]);
        let saved =
            crate::workspace::parse_workspace(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(saved.revision, 1);
        assert_eq!(saved.scene.placement["a"].x, Some(60.0));
        assert_eq!(replies[4]["result"]["content"][0]["type"], "image");
        assert_eq!(replies[5]["result"]["isError"], true);
    }

    #[test]
    fn exports_conditions_and_composites_inside_the_roots() {
        let folder = tempfile::tempdir().unwrap();
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 50"><rect id="product" x="40" y="10" width="20" height="30" fill="#963"/><rect id="logo" x="2" y="2" width="10" height="6" fill="#0a5"/></svg>"##;
        std::fs::write(folder.path().join("layout.svg"), svg).unwrap();
        image::RgbaImage::from_pixel(200, 100, image::Rgba([9, 9, 9, 255]))
            .save(folder.path().join("generated.png"))
            .unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "condition_export",
                    json!({"path": "layout.svg", "output": "cond", "select": ["product"],
                     "regions": [{"name": "margin", "x": 70, "y": 30, "width": 25, "height": 15}],
                     "protect": ["logo"], "width": 100, "height": 50}),
                ),
                call(
                    2,
                    "condition_composite",
                    json!({"generated": "generated.png", "conditions": "cond", "output": "final.png"}),
                ),
                call(
                    3,
                    "condition_export",
                    json!({"path": "layout.svg", "output": "/elsewhere/cond"}),
                ),
            ],
        );
        let export = &replies[0]["result"];
        assert_eq!(export["isError"], false, "{export}");
        let text = export["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("1 = product, 2 = margin"), "{text}");
        assert_eq!(export["content"][1]["type"], "image");
        assert!(folder.path().join("cond/id-mask.png").is_file());
        let composite = &replies[1]["result"];
        assert_eq!(composite["isError"], false, "{composite}");
        let picture = image::open(folder.path().join("final.png"))
            .unwrap()
            .to_rgba8();
        assert_eq!(*picture.get_pixel(10, 8), image::Rgba([0, 170, 85, 255]));
        assert_eq!(*picture.get_pixel(100, 50), image::Rgba([9, 9, 9, 255]));
        assert_eq!(replies[2]["result"]["isError"], true);
    }

    #[test]
    fn plans_a_recipe_as_a_dry_run_without_writing() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/recipe");
        for (from, to) in [
            ("documents/report-b.pdf", "report.pdf"),
            ("documents/spec.xlsx", "spec.xlsx"),
            ("recipes/pump-inspection.recipe.json", "pump.recipe.json"),
        ] {
            std::fs::copy(fixtures.join(from), folder.path().join(to)).unwrap();
        }
        let before = std::fs::read_dir(folder.path()).unwrap().count();
        let broken = json!({"schemaVersion": "1.0", "recipeId": "x", "revision": 1,
            "confirmation": {"status": "draft"}, "documents": [{"role": "r", "family": "f"}],
            "steps": [{"id": "s", "type": "script"}]});
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "validate_recipe",
                    json!({"recipe_path": "pump.recipe.json"}),
                ),
                call(2, "validate_recipe", json!({"recipe": broken})),
                call(
                    3,
                    "plan_recipe",
                    json!({"recipe_path": "pump.recipe.json",
                           "documents": {"report": "report.pdf", "spec": "spec.xlsx"}}),
                ),
                call(
                    4,
                    "plan_recipe",
                    json!({"recipe_path": "pump.recipe.json", "input": "report.pdf"}),
                ),
            ],
        );
        let text = |reply: &Value| {
            reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string()
        };
        assert!(
            text(&replies[0]).starts_with("valid"),
            "{}",
            text(&replies[0])
        );
        assert!(text(&replies[1]).contains("unsupported_step"));
        let planned = text(&replies[2]);
        assert!(
            planned.contains(" planned: 5 of 5 target(s) resolved"),
            "{planned}"
        );
        assert!(planned.contains("\"0.38 MPa\""));
        assert!(planned.contains("\"wouldAdd\""));
        // Without the specification sheet the run is invalid, and says so.
        assert!(
            text(&replies[3]).contains("invalid"),
            "{}",
            text(&replies[3])
        );
        let after = std::fs::read_dir(folder.path()).unwrap().count();
        assert_eq!(before, after);
    }

    #[test]
    fn validates_a_work_card_without_writing_or_running_anything() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workcard");
        for (from, to) in [
            ("documents/tray-asbuilt.svg", "tray.svg"),
            ("documents/tray-asbuilt-rev-c.svg", "tray-rev-c.svg"),
            ("documents/procedure.pdf", "procedure.pdf"),
            ("tray-kitting.recipe.json", "tray.recipe.json"),
            ("fake-adapter.json", "adapter.json"),
        ] {
            std::fs::copy(fixtures.join(from), folder.path().join(to)).unwrap();
        }
        let read = |name: &str| -> Value {
            serde_json::from_slice(&std::fs::read(fixtures.join(name)).unwrap()).unwrap()
        };
        let index = |name: &str, id: &str| {
            crate::sdk::index_path(
                &fixtures.join("documents").join(name),
                &crate::ConvertOptions::default(),
                crate::sdk::IndexOptions {
                    document_id: Some(id.into()),
                    ..crate::sdk::IndexOptions::default()
                },
            )
            .unwrap()
        };
        let drawing = index("tray-asbuilt.svg", "DWG-T1");
        let procedure = index("procedure.pdf", "WS-12");
        let (drawing_indexes, procedure_indexes) = (drawing.indexes(), procedure.indexes());
        let set: crate::sdk::AnnotationSet =
            serde_json::from_value(read("procedure.annotations.json")).unwrap();
        let (recipe, _) =
            crate::sdk::recipe::validate_value(&read("tray-kitting.recipe.json"), None);
        let spec: crate::workcard::CardSpec =
            serde_json::from_value(read("tray-kitting.spec.json")).unwrap();
        let report = crate::workcard::generate(
            &spec,
            recipe.as_ref(),
            &[
                crate::workcard::SourceDocument {
                    role: "drawing",
                    manifest: &drawing.manifest,
                    indexes: &drawing_indexes,
                    annotations: None,
                },
                crate::workcard::SourceDocument {
                    role: "procedure",
                    manifest: &procedure.manifest,
                    indexes: &procedure_indexes,
                    annotations: Some(&set),
                },
            ],
        );
        let card = serde_json::to_value(report.card.unwrap()).unwrap();
        let before = std::fs::read_dir(folder.path()).unwrap().count();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "validate_work_card", json!({"card": card})),
                call(
                    2,
                    "validate_work_card",
                    json!({"card": card, "adapter_path": "adapter.json",
                           "documents": {"drawing": "tray.svg", "procedure": "procedure.pdf"}}),
                ),
                call(
                    3,
                    "validate_work_card",
                    json!({"card": card, "recipe_path": "tray.recipe.json",
                           "documents": {"drawing": "tray-rev-c.svg", "procedure": "procedure.pdf"}}),
                ),
                call(
                    4,
                    "validate_work_card",
                    json!({"card": {"kind": "nothing"}}),
                ),
            ],
        );
        let text = |reply: &Value| {
            reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string()
        };
        assert!(
            text(&replies[0]).starts_with("unchecked"),
            "{}",
            text(&replies[0])
        );
        let current = text(&replies[1]);
        assert!(
            current.starts_with("current; executable: false"),
            "{current}"
        );
        assert!(current.contains("not approved"), "{current}");
        let stale = text(&replies[2]);
        assert!(stale.starts_with("stale; executable: false"), "{stale}");
        assert!(stale.contains("\"valueChanged\": true"), "{stale}");
        assert!(
            text(&replies[3]).starts_with("invalid"),
            "{}",
            text(&replies[3])
        );
        let after = std::fs::read_dir(folder.path()).unwrap().count();
        assert_eq!(before, after);
    }

    #[test]
    fn animates_an_svg_without_writing_files() {
        let folder = tempfile::tempdir().unwrap();
        let svg = include_str!("../tests/fixtures/motion/logo.svg");
        let motion = include_str!("../tests/fixtures/motion/logo.motion.json");
        std::fs::write(folder.path().join("logo.svg"), svg).unwrap();
        std::fs::write(folder.path().join("logo.motion.json"), motion).unwrap();
        let renamed = svg.replace(r#"id="word""#, r#"id="words""#);
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "animate_svg",
                    json!({"path": "logo.svg", "motion_path": "logo.motion.json"}),
                ),
                call(2, "animate_svg", json!({"svg": renamed, "motion": motion})),
                call(
                    3,
                    "animate_svg",
                    json!({"action": "frames", "path": "logo.svg", "motion_path": "logo.motion.json", "at": [0, 2], "width": 60}),
                ),
                call(
                    4,
                    "animate_svg",
                    json!({"action": "export", "format": "lottie", "path": "logo.svg", "motion": serde_json::from_str::<Value>(motion).unwrap(), "speed": 2}),
                ),
                call(
                    5,
                    "animate_svg",
                    json!({"action": "sample", "path": "logo.svg", "motion_path": "logo.motion.json", "at": [1]}),
                ),
                call(
                    6,
                    "animate_svg",
                    json!({"path": "logo.svg", "motion_path": "../outside.json"}),
                ),
            ],
        );
        let text = |i: usize| {
            replies[i]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert!(
            text(0).contains("2 of 2 binding(s) resolve; valid"),
            "{}",
            text(0)
        );
        assert!(
            text(1).contains("unresolved-id /bindings/word"),
            "{}",
            text(1)
        );
        let frames = replies[2]["result"]["content"].as_array().unwrap();
        assert_eq!(frames.iter().filter(|c| c["type"] == "image").count(), 2);
        let lottie: Value =
            serde_json::from_str(replies[3]["result"]["content"][1]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(lottie["op"], 10.0);
        assert!(text(4).contains("\"target\":\"mark\""));
        assert_eq!(replies[5]["result"]["isError"], true);
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    #[test]
    fn checks_renders_and_reads_svg() {
        let folder = tempfile::tempdir().unwrap();
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 40"><rect x="2" y="2" width="40" height="20" fill="#eee"/><text x="4" y="16" font-size="10">A label that is too long</text></svg>"##;
        std::fs::write(folder.path().join("a.svg"), svg).unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "check_svg", json!({"svg": svg})),
                call(2, "render_svg", json!({"path": "a.svg"})),
                call(3, "read_pages", json!({"input": "a.svg"})),
            ],
        );
        let check = &replies[0]["result"];
        assert_eq!(check["isError"], false);
        assert!(
            check["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("text-overflow")
        );
        let render = &replies[1]["result"]["content"][0];
        assert_eq!(render["type"], "image");
        assert!(render["data"].as_str().unwrap().starts_with("iVBOR"));
        let read = replies[2]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(read.contains("(4, 16) A label that is too long"), "{read}");
    }

    #[test]
    fn capabilities_describe_the_server() {
        let folder = tempfile::tempdir().unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "capabilities", json!({})),
                call(2, "capabilities", json!({"runtime": "wasm"})),
                call(3, "capabilities", json!({"runtime": "nope"})),
            ],
        );
        let table: Value =
            serde_json::from_str(replies[0]["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(table["runtime"], "mcp");
        let check = table["operations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|operation| operation["id"] == "check_svg")
            .unwrap();
        assert_eq!(check["access"], "tool");
        assert_eq!(check["entry_point"], "check_svg");
        let wasm: Value =
            serde_json::from_str(replies[1]["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(wasm["runtime"], "wasm");
        assert_eq!(replies[2]["result"]["isError"], true);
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

    #[test]
    fn composes_a_visual_spec_and_explains_a_bad_one() {
        let folder = tempfile::tempdir().unwrap();
        let spec = json!({
            "version": "1.0",
            "canvas": {"width": 300, "height": 120},
            "elements": [
                {"id": "a", "type": "shape", "text": "入力 Input"},
                {"id": "b", "type": "shape", "text": "Output"},
                {"id": "ab", "type": "connector", "from": "a", "to": "b"}
            ],
            "placement": {"a": {"x": 10, "y": 30}, "b": {"x": 190, "y": 30}}
        });
        let mut broken = spec.clone();
        broken["elements"][2]["to"] = json!("nowhere");
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "compose_visual",
                    json!({"spec": spec, "output": "out", "formats": ["svg", "pptx"],
                    "changes": [{"op": "set_text", "id": "b", "text": "出力"}]}),
                ),
                call(
                    2,
                    "compose_visual",
                    json!({"spec": broken, "output": "out"}),
                ),
                call(
                    3,
                    "compose_visual",
                    json!({"spec": spec, "output": "../elsewhere"}),
                ),
                call(
                    4,
                    "compose_visual",
                    json!({"spec": spec, "check_only": true}),
                ),
            ],
        );
        let drawn = &replies[0]["result"];
        assert_eq!(drawn["isError"], false, "{drawn}");
        let svg = std::fs::read_to_string(folder.path().join("out/diagram.svg")).unwrap();
        assert!(svg.contains("出力") && svg.contains("id=\"ab\""));
        assert!(folder.path().join("out/diagram.pptx").is_file());
        assert!(folder.path().join("out/diagram.sidecar.json").is_file());
        let report: Value =
            serde_json::from_str(drawn["content"][1]["text"].as_str().unwrap()).unwrap();
        assert_eq!(report["outputs"][1]["format"], "pptx");
        let refused = &replies[1]["result"];
        assert_eq!(refused["isError"], true);
        let text = refused["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("undefined-id") && text.contains("nowhere"),
            "{text}"
        );
        assert_eq!(replies[2]["result"]["isError"], true);
        assert!(
            replies[3]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("valid")
        );
    }

    #[test]
    fn annotations_are_indexed_resolved_and_drawn_inside_the_roots() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sdk");
        std::fs::copy(
            fixtures.join("documents/report-v1.pdf"),
            folder.path().join("v1.pdf"),
        )
        .unwrap();
        std::fs::copy(
            fixtures.join("documents/report-v2.pdf"),
            folder.path().join("v2.pdf"),
        )
        .unwrap();
        let sidecar: Value = serde_json::from_slice(
            &std::fs::read(fixtures.join("annotations/report-v1.json")).unwrap(),
        )
        .unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "index_document", json!({"input": "v1.pdf", "page": 1})),
                call(
                    2,
                    "validate_annotations",
                    json!({"input": "v1.pdf", "annotations": sidecar}),
                ),
                call(
                    3,
                    "resolve_annotations",
                    json!({"input": "v1.pdf", "annotations": sidecar}),
                ),
                call(
                    4,
                    "hit_test",
                    json!({"input": "v1.pdf", "x": 0.1, "y": 0.135, "space": "normalized"}),
                ),
                call(
                    5,
                    "draw_annotations",
                    json!({"input": "v1.pdf", "annotations": sidecar}),
                ),
                call(
                    6,
                    "reanchor_annotations",
                    json!({"before": "v1.pdf", "after": "v2.pdf", "annotations": sidecar}),
                ),
                call(
                    7,
                    "index_document",
                    json!({"input": fixtures.join("documents/report-v1.pdf")}),
                ),
            ],
        );
        let text = |reply: &Value| {
            reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string()
        };
        assert!(
            text(&replies[0]).contains("\"elementId\":\"pdf-text-1-4\""),
            "{}",
            text(&replies[0])
        );
        assert!(
            text(&replies[1]).starts_with("5 annotation(s): 0 error(s)"),
            "{}",
            text(&replies[1])
        );
        assert!(
            text(&replies[2]).starts_with("5 of 5 annotation(s) resolved"),
            "{}",
            text(&replies[2])
        );
        assert!(
            text(&replies[3]).contains("Pump P-7"),
            "{}",
            text(&replies[3])
        );
        assert_eq!(
            replies[4]["result"]["content"][0]["type"], "image",
            "{}",
            replies[4]
        );
        assert!(
            text(&replies[5]).starts_with("3 resolved, 1 orphaned, 1 ambiguous of 5"),
            "{}",
            text(&replies[5])
        );
        assert_eq!(replies[6]["result"]["isError"], true);
        assert!(text(&replies[6]).contains("outside the folders"));
    }

    #[test]
    fn sessions_are_read_validated_and_dry_run_without_writing() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sdk-session");
        for name in [
            "sessions/review.json",
            "documents/layout-a.json",
            "documents/layout-b.json",
        ] {
            let target = folder.path().join(name.replace('/', "-"));
            std::fs::copy(fixtures.join(name), &target).unwrap();
        }
        let session: Value = serde_json::from_slice(
            &std::fs::read(folder.path().join("sessions-review.json")).unwrap(),
        )
        .unwrap();
        let before = std::fs::read(folder.path().join("sessions-review.json")).unwrap();
        let display = session["display"]["displayRevision"].clone();
        let replies = session_replies(
            folder.path(),
            &[
                call(
                    1,
                    "read_session",
                    json!({"session_path": "sessions-review.json",
                    "document_path": "documents-layout-b.json",
                    "commands": [
                        {"schemaVersion": "1.0", "requestId": "m-1", "sessionId": "session-a",
                         "documentId": "pump-record", "type": "read"},
                        {"schemaVersion": "1.0", "requestId": "m-2", "sessionId": "session-a",
                         "documentId": "pump-record", "type": "approve", "annotationId": "p-85",
                         "expectedRevision": 4, "expectedDisplayRevision": display}
                    ]}),
                ),
                call(
                    2,
                    "validate_session",
                    json!({"value": session, "document_path": "documents-layout-a.json"}),
                ),
                call(
                    3,
                    "validate_session",
                    json!({"value": {"sessionId": "x"}, "kind": "session"}),
                ),
                call(4, "read_session", json!({"session": {"not": "a session"}})),
            ],
        );
        let text = replies[0]["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(replies[0]["result"]["isError"], false, "{text}");
        assert!(
            text.contains("review access") && text.contains("another display"),
            "{text}"
        );
        assert!(text.contains("2 rejected; nothing was written"), "{text}");
        assert!(text.contains("display_mismatch"), "{text}");
        let valid = replies[1]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(valid.starts_with("session is valid"), "{valid}");
        let invalid = replies[2]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(invalid.starts_with("session is not valid"), "{invalid}");
        assert_eq!(replies[3]["result"]["isError"], true);
        assert_eq!(
            std::fs::read(folder.path().join("sessions-review.json")).unwrap(),
            before
        );
    }

    fn session_replies(root: &Path, requests: &[Value]) -> Vec<Value> {
        session(root, &root.join("library"), requests)
    }

    #[test]
    fn builds_a_web_page_inside_the_roots_only() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("work");
        std::fs::create_dir(&root).unwrap();
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/web/event-flyer.pdf");
        std::fs::copy(&fixture, root.join("flyer.pdf")).unwrap();
        let replies = session(
            &root,
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "web_page",
                    json!({"input": "flyer.pdf", "output": "site", "widths": [360, 1024],
                           "behavior": {"alt": []}}),
                ),
                call(
                    2,
                    "web_page",
                    json!({"input": "flyer.pdf", "output": "../elsewhere"}),
                ),
                call(
                    3,
                    "web_page",
                    json!({"input": "flyer.pdf", "output": "site2", "behavior": {"actions": 3}}),
                ),
            ],
        );
        let first = &replies[0]["result"];
        assert_eq!(first["isError"], false, "{first}");
        let text = first["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("\"passed\": true"), "{text}");
        assert!(root.join("site/index.html").is_file());
        assert!(root.join("site/web.json").is_file());
        assert_eq!(replies[1]["result"]["isError"], true);
        assert!(!folder.path().join("elsewhere").exists());
        assert_eq!(replies[2]["result"]["isError"], true);
    }

    #[test]
    fn renders_a_production_template_from_records() {
        let folder = tempfile::tempdir().unwrap();
        let template = json!({
            "template_version": "1.0", "id": "card", "record_id": "sku", "locale": "en-US",
            "fields": {"sku": {"required": true}, "name": {}, "price": {"type": "money", "currency": "USD", "required": true}},
            "spec": {"version": "1.0", "elements": [
                {"id": "name", "type": "text", "text": "{{name}}"},
                {"id": "price", "type": "text", "text": "{{price}}"}
            ], "placement": {"name": {"x": 10, "y": 10, "width": 200, "height": 30}, "price": {"x": 10, "y": 50, "width": 200, "height": 30}}},
            "channels": {"square": {"canvas": {"width": 300, "height": 300}, "formats": ["svg"]}}
        });
        let records = json!([{"sku": "A-1", "name": "Tea", "price": 3.5}, {"sku": "A-2", "name": "No price"}]);
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "render_template",
                    json!({"template": template, "data": records, "output": "out"}),
                ),
                call(
                    2,
                    "render_template",
                    json!({"template": template, "data": records, "check_only": true}),
                ),
                call(
                    3,
                    "render_template",
                    json!({"template": template, "data": records, "output": "../elsewhere"}),
                ),
            ],
        );
        let drawn = &replies[0]["result"];
        assert_eq!(drawn["isError"], false, "{drawn}");
        let svg = std::fs::read_to_string(folder.path().join("out/A-1/square.svg")).unwrap();
        assert!(svg.contains("$3.50"));
        assert!(!folder.path().join("out/A-2").exists());
        let manifest: Value =
            serde_json::from_str(drawn["content"][1]["text"].as_str().unwrap()).unwrap();
        assert_eq!(manifest["summary"]["written"], 1);
        assert_eq!(manifest["summary"]["failed"], 1);
        let checked = &replies[1]["result"];
        assert_eq!(checked["isError"], true);
        assert!(
            checked["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("missing-field")
        );
        assert_eq!(replies[2]["result"]["isError"], true);
    }

    #[test]
    fn simtest_checks_runs_and_judges_a_contract_without_writing() {
        use crate::simtest::{BindOptions, KinematicAdapter, bind, parse_contract, run};
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/simtest");
        let svg = std::fs::read(fixtures.join("cell.svg")).unwrap();
        std::fs::write(folder.path().join("cell.svg"), &svg).unwrap();
        let draft =
            parse_contract(&std::fs::read_to_string(fixtures.join("dropout.json")).unwrap())
                .unwrap();
        let contract = bind(&draft, &svg, &BindOptions::default()).unwrap();
        std::fs::write(
            folder.path().join("contract.json"),
            contract.to_json().unwrap(),
        )
        .unwrap();
        let trace = run(&contract, &KinematicAdapter::new()).unwrap().trace;
        std::fs::write(folder.path().join("trace.jsonl"), &trace).unwrap();
        let moved = String::from_utf8(svg)
            .unwrap()
            .replace("cx=\"180\"", "cx=\"175\"");
        std::fs::write(folder.path().join("moved.svg"), moved).unwrap();
        let names = || {
            let mut names: Vec<_> = std::fs::read_dir(folder.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .filter(|name| name != "library")
                .collect();
            names.sort();
            names
        };
        let before = names();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "simtest",
                    json!({"path": "contract.json", "svg": "cell.svg"}),
                ),
                call(
                    2,
                    "simtest",
                    json!({"path": "contract.json", "svg": "moved.svg"}),
                ),
                call(
                    3,
                    "simtest",
                    json!({"action": "run", "path": "contract.json"}),
                ),
                call(
                    4,
                    "simtest",
                    json!({"action": "evaluate", "path": "contract.json", "trace": "trace.jsonl"}),
                ),
                call(5, "simtest", json!({"contract": {"format": "nope"}})),
            ],
        );
        let text = |index: usize| {
            let result = &replies[index]["result"];
            result["content"][0]["text"].as_str().unwrap().to_string()
        };
        assert!(text(0).contains("\"ok\":true"), "{}", text(0));
        assert!(text(1).contains("stale_document"), "{}", text(1));
        assert!(text(2).contains("\"status\":\"complete\""), "{}", text(2));
        assert!(text(2).contains("\"pass\":5"), "{}", text(2));
        assert!(text(3).contains("\"pass\":5"), "{}", text(3));
        assert_eq!(replies[4]["result"]["isError"], true);
        // Nothing was written.
        assert_eq!(names(), before);
    }

    #[test]
    fn kernel_eval_runs_compares_and_imports_without_writing() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kernel-eval");
        for name in ["small.svg", "boundary.svg", "dense.svg"] {
            std::fs::copy(fixtures.join(name), folder.path().join(name)).unwrap();
        }
        let mut plan: Value =
            serde_json::from_str(&std::fs::read_to_string(fixtures.join("plan.json")).unwrap())
                .unwrap();
        plan["kernels"] = json!([
            {"id": "flatten.adaptive", "version": "1", "sweep": {"tolerance": {"values": [0.02], "unit": "mm"}}},
            {"id": "flatten.uniform", "version": "1", "sweep": {"steps": {"values": [8], "unit": "count"}}}
        ]);
        std::fs::write(folder.path().join("plan.json"), plan.to_string()).unwrap();
        plan["kernels"][0]["sweep"]["tolerance"]["unit"] = "in".into();
        std::fs::write(folder.path().join("inches.json"), plan.to_string()).unwrap();
        let report = crate::kernel_eval::evaluate(
            &std::fs::read_to_string(folder.path().join("plan.json")).unwrap(),
            folder.path(),
        )
        .unwrap();
        std::fs::write(
            folder.path().join("report.json"),
            crate::kernel_eval::to_json(&report),
        )
        .unwrap();
        let names = || {
            let mut names: Vec<_> = std::fs::read_dir(folder.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .filter(|name| name != "library")
                .collect();
            names.sort();
            names
        };
        let before = names();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "kernel_eval", json!({"path": "plan.json"})),
                call(2, "kernel_eval", json!({"path": "inches.json"})),
                call(
                    3,
                    "kernel_eval",
                    json!({"action": "compare", "report": "report.json", "base_kernel": "flatten.uniform@1", "candidate_kernel": "flatten.adaptive@1"}),
                ),
                call(4, "kernel_eval", json!({"path": "../outside.json"})),
            ],
        );
        let text = |index: usize| {
            let result = &replies[index]["result"];
            result["content"][0]["text"].as_str().unwrap().to_string()
        };
        assert!(text(0).contains(&report.digest), "{}", text(0));
        assert!(text(1).contains("unit_mismatch"), "{}", text(1));
        assert!(
            text(2).contains("\"mode\": \"at_equal_quality\""),
            "{}",
            text(2)
        );
        assert_eq!(replies[3]["result"]["isError"], true);
        assert_eq!(names(), before);
    }

    #[test]
    fn counterexample_checks_and_generates_without_writing() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/counterexample");
        for name in ["aisle.json", "warehouse.svg", "warehouse.json"] {
            std::fs::copy(fixtures.join(name), folder.path().join(name)).unwrap();
        }
        let mut metres: Value =
            serde_json::from_str(&std::fs::read_to_string(fixtures.join("aisle.json")).unwrap())
                .unwrap();
        metres["scene"]["frame"]["unit"] = "m".into();
        std::fs::write(folder.path().join("metres.json"), metres.to_string()).unwrap();
        let names = || {
            let mut names: Vec<_> = std::fs::read_dir(folder.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .filter(|name| name != "library")
                .collect();
            names.sort();
            names
        };
        let before = names();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "counterexample", json!({"path": "aisle.json"})),
                call(2, "counterexample", json!({"path": "metres.json"})),
                call(
                    3,
                    "counterexample",
                    json!({"action": "generate", "path": "aisle.json"}),
                ),
                call(4, "counterexample", json!({"path": "../outside.json"})),
            ],
        );
        let text = |index: usize| {
            let result = &replies[index]["result"];
            result["content"][0]["text"].as_str().unwrap().to_string()
        };
        assert!(text(0).contains("\"ok\":true"), "{}", text(0));
        assert!(text(1).contains("unit_mismatch"), "{}", text(1));
        assert!(text(2).contains("\"total\":20"), "{}", text(2));
        assert!(text(2).contains("\"minimal\""), "{}", text(2));
        assert_eq!(replies[3]["result"]["isError"], true);
        // Nothing was written.
        assert_eq!(names(), before);
    }

    #[test]
    fn read_motion_video_gives_metadata_frames_sound_and_findings_and_writes_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        for (from, to) in [
            ("motion/logo.svg", "logo.svg"),
            ("motion/logo.motion.json", "logo.motion.json"),
            ("code-media-lighthouse.svg", "scene.svg"),
        ] {
            std::fs::copy(fixtures.join(from), folder.path().join(to)).unwrap();
        }
        let logo = json!({"path": "logo.svg", "motion_path": "logo.motion.json"});
        let with = |extra: Value| {
            let mut arguments = logo.clone();
            for (key, value) in extra.as_object().unwrap() {
                arguments[key] = value.clone();
            }
            arguments
        };
        let first = session(
            folder.path(),
            &folder.path().join("library"),
            &[call(1, "read_motion_video", logo.clone())],
        );
        let text = first[0]["result"]["content"][0]["text"].as_str().unwrap();
        let metadata: Value = serde_json::from_str(&text[text.find('\n').unwrap() + 1..]).unwrap();
        assert_eq!(metadata["duration_seconds"], 2.0);
        assert_eq!(metadata["width"], 240);
        let id = metadata["video_id"].as_str().unwrap();
        let revision = metadata["revision"].as_str().unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    2,
                    "read_motion_video",
                    with(
                        json!({"video_id": id, "start_seconds": 0.5, "end_seconds": 1.0,
                                "frames": {"fps": 4, "crop": [0, 0, 120, 120], "size": "60x60"}}),
                    ),
                ),
                call(
                    3,
                    "read_motion_video",
                    json!({"path": "scene.svg", "start_seconds": 1, "end_seconds": 1.5,
                           "frames": {"fps": 2}}),
                ),
                call(
                    4,
                    "read_motion_video",
                    with(json!({"start_seconds": 0, "end_seconds": 2, "frames": {"fps": 60}})),
                ),
                call(
                    5,
                    "read_motion_video",
                    with(json!({"video_id": "docsvg-0", "start_seconds": 0, "end_seconds": 1})),
                ),
            ],
        );
        let content = replies[0]["result"]["content"].as_array().unwrap();
        let kinds: Vec<&str> = content
            .iter()
            .map(|c| c["type"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["text", "text", "text", "image", "text", "image"]);
        let record: Value = serde_json::from_str(content[1]["text"].as_str().unwrap()).unwrap();
        assert_eq!(record["render"]["width"], 60);
        assert_eq!(record["frames"][1]["timestamp_seconds"], 0.75);
        let sound = replies[1]["result"]["content"].as_array().unwrap();
        assert_eq!(sound.last().unwrap()["mimeType"], "audio/wav");
        assert_eq!(replies[2]["result"]["isError"], true);
        assert!(
            replies[2]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("at most 64")
        );
        assert_eq!(replies[3]["result"]["isError"], true);

        let findings = json!({
            "schema": "document-svg/motion-video-findings", "schema_version": "1.0",
            "video_id": id, "revision": revision,
            "findings": [{"id": "f", "start_seconds": 0.5, "end_seconds": 0.6, "text": "fades in"}]
        });
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    6,
                    "read_motion_video",
                    with(json!({"action": "findings", "findings": findings, "reads": [record]})),
                ),
                call(
                    7,
                    "read_motion_video",
                    with(
                        json!({"action": "findings", "state": "idle", "findings": findings, "reads": [record]}),
                    ),
                ),
            ],
        );
        let body = |index: usize| -> Value {
            let text = replies[index]["result"]["content"][0]["text"]
                .as_str()
                .unwrap();
            serde_json::from_str(&text[text.find('\n').unwrap() + 1..]).unwrap()
        };
        let accepted = body(0);
        assert_eq!(accepted["status"], "accepted");
        assert_eq!(
            accepted["annotations"]["annotations"][0]["target"]["selectors"][0]["type"],
            "TimeRangeSelector"
        );
        assert_eq!(body(1)["status"], "stale");
        let mut names: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "library")
            .collect();
        names.sort();
        assert_eq!(names, ["logo.motion.json", "logo.svg", "scene.svg"]);
    }

    #[test]
    fn verify_answer_checks_claims_on_the_document_and_writes_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/grounding");
        std::fs::copy(
            fixtures.join("documents/estimate-v1.md"),
            folder.path().join("estimate.md"),
        )
        .unwrap();
        std::fs::copy(
            fixtures.join("answers/estimate-mixed.json"),
            folder.path().join("answer.json"),
        )
        .unwrap();
        let strict: Value = serde_json::from_slice(
            &std::fs::read(fixtures.join("answers/estimate-strict.json")).unwrap(),
        )
        .unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "verify_answer",
                    json!({"answer_path": "answer.json", "input": "estimate.md"}),
                ),
                call(
                    2,
                    "verify_answer",
                    json!({"answer": strict, "input": "estimate.md", "kept": true}),
                ),
                call(3, "verify_answer", json!({"input": "estimate.md"})),
            ],
        );
        let body = |index: usize| -> Value {
            let text = replies[index]["result"]["content"][0]["text"]
                .as_str()
                .unwrap();
            serde_json::from_str(&text[text.find('\n').unwrap() + 1..]).unwrap()
        };
        let first = body(0);
        assert_eq!(first["report"]["status"], "unsupported");
        assert_eq!(first["report"]["summary"]["supported"], 9);
        let wrong_page = first["report"]["claims"]
            .as_array()
            .unwrap()
            .iter()
            .find(|claim| claim["id"] == "wrong-page")
            .unwrap();
        assert_eq!(wrong_page["status"], "wrong_page");
        assert_eq!(
            wrong_page["dropped"][0]["foundOn"][0]["pageId"],
            "page-0002"
        );
        let second = body(1);
        assert_eq!(second["report"]["status"], "supported");
        assert_eq!(second["kept"]["claims"].as_array().unwrap().len(), 2);
        assert_eq!(
            second["annotations"]["annotations"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert_eq!(replies[2]["result"]["isError"], true);
        let mut names: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "library")
            .collect();
        names.sort();
        assert_eq!(names, ["answer.json", "estimate.md"]);
    }

    #[test]
    fn compare_annotations_sorts_findings_queues_disagreements_and_writes_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let fixtures = root.join("tests/fixtures/annotation-compare");
        std::fs::copy(
            root.join("tests/fixtures/grounding/documents/estimate-v1.md"),
            folder.path().join("estimate.md"),
        )
        .unwrap();
        for name in ["model-a.json", "model-b.json"] {
            std::fs::copy(fixtures.join(name), folder.path().join(name)).unwrap();
        }
        let inline: Value =
            serde_json::from_slice(&std::fs::read(fixtures.join("model-c.json")).unwrap()).unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "compare_annotations",
                    json!({"sidecar_paths": ["model-a.json", "model-b.json"], "input": "estimate.md", "review": true}),
                ),
                call(
                    2,
                    "compare_annotations",
                    json!({"sidecar_paths": ["model-b.json", "model-a.json"], "sidecars": [inline], "input": "estimate.md", "page": "page-0001"}),
                ),
                call(
                    3,
                    "compare_annotations",
                    json!({"sidecar_paths": ["model-a.json"], "input": "estimate.md"}),
                ),
            ],
        );
        let body = |index: usize, part: usize| -> Value {
            let text = replies[index]["result"]["content"][part]["text"]
                .as_str()
                .unwrap();
            serde_json::from_str(&text[text.find("\n{").unwrap() + 1..]).unwrap()
        };
        let first = body(0, 0);
        assert_eq!(first["report"]["summary"]["disagree"], 1);
        assert_eq!(first["report"]["summary"]["agree"], 2);
        assert_eq!(first["review"]["annotations"].as_array().unwrap().len(), 6);
        assert!(
            first["review"]["annotations"]
                .as_array()
                .unwrap()
                .iter()
                .all(|annotation| annotation["review"]["status"] == "needs_review")
        );
        assert_eq!(replies[1]["result"]["content"][0]["type"], "image");
        let second = body(1, 1);
        assert_eq!(second["report"]["summary"]["compared"], 3);
        assert_eq!(
            second["report"]["disagree"][0]["items"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert_eq!(replies[2]["result"]["isError"], true);
        let mut names: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "library")
            .collect();
        names.sort();
        assert_eq!(names, ["estimate.md", "model-a.json", "model-b.json"]);
    }

    #[test]
    fn validate_action_sketch_checks_reads_edits_back_and_writes_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/action-sketch");
        std::fs::copy(
            fixtures.join("place-cup.sketch.json"),
            folder.path().join("sketch.json"),
        )
        .unwrap();
        std::fs::copy(
            fixtures.join("failures/inverted-box.json"),
            folder.path().join("bad.json"),
        )
        .unwrap();
        let sketch: crate::action_sketch::RobotSketch = serde_json::from_str(
            &std::fs::read_to_string(fixtures.join("place-cup.sketch.json")).unwrap(),
        )
        .unwrap();
        let overlay = crate::action_sketch::render(&sketch, &Default::default())
            .unwrap()
            .svg;
        let edited = overlay.replace(
            "data-sketch-id=\"goal-point\" data-sketch-kind=\"point\" cx=\"430\"",
            "data-sketch-id=\"goal-point\" data-sketch-kind=\"point\" cx=\"450\"",
        );
        assert_ne!(edited, overlay);
        std::fs::write(folder.path().join("edited.svg"), edited).unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "validate_action_sketch",
                    json!({"sketch_path": "sketch.json", "profile": "demo"}),
                ),
                call(
                    2,
                    "validate_action_sketch",
                    json!({"sketch_path": "bad.json"}),
                ),
                call(
                    3,
                    "validate_action_sketch",
                    json!({"sketch_path": "sketch.json", "svg": "edited.svg"}),
                ),
                call(4, "validate_action_sketch", json!({})),
            ],
        );
        let body = |index: usize| -> Value {
            serde_json::from_str(
                replies[index]["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap()
        };
        let first = body(0);
        assert_eq!(first["validation"]["status"], "valid");
        assert_eq!(
            first["policyInput"]["answer"]["bbox"][0],
            json!([48.0, 96.0, 88.0, 154.67])
        );
        let second = body(1);
        assert_eq!(second["validation"]["status"], "invalid");
        assert_eq!(second["validation"]["issues"][0]["code"], "inverted_box");
        assert_eq!(
            second["validation"]["issues"][0]["primitiveId"],
            "cup-region"
        );
        let third = body(2);
        assert_eq!(third["import"]["planRevision"], 5);
        assert_eq!(third["import"]["patch"]["ops"][0]["op"], "set-geometry");
        assert_eq!(
            third["import"]["patch"]["ops"][0]["primitive"]["xy"],
            json!([450.0, 260.0])
        );
        assert_eq!(replies[3]["result"]["isError"], true);
        let mut names: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "library")
            .collect();
        names.sort();
        assert_eq!(names, ["bad.json", "edited.svg", "sketch.json"]);
    }

    #[test]
    fn firmware_trace_indexes_and_queries_without_writing() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fwtrace");
        for (from, to) in [
            ("stop/session.json", "session.json"),
            ("stop/actions.jsonl", "actions.jsonl"),
            ("stop/cpu0.jsonl", "cpu0.jsonl"),
            ("normal/cpu0-other-build.jsonl", "other.jsonl"),
            ("symbols.json", "symbols.json"),
            ("plot.svg", "plot.svg"),
        ] {
            std::fs::copy(fixtures.join(from), folder.path().join(to)).unwrap();
        }
        let names = || {
            let mut names: Vec<_> = std::fs::read_dir(folder.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .filter(|name| name != "library")
                .collect();
            names.sort();
            names
        };
        let before = names();
        let inputs = json!({"session": "session.json", "actions": "actions.jsonl", "instructions": ["cpu0.jsonl"], "symbols": "symbols.json", "svg": "plot.svg"});
        let with = |extra: Value| {
            let mut arguments = inputs.clone();
            for (key, value) in extra.as_object().unwrap() {
                arguments[key] = value.clone();
            }
            arguments
        };
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "firmware_trace", inputs.clone()),
                call(
                    2,
                    "firmware_trace",
                    with(json!({"query": {"kind": "code", "function": "limit_switch_isr"}})),
                ),
                call(
                    3,
                    "firmware_trace",
                    with(json!({"query": {"kind": "element", "element_id": "stroke-c"}})),
                ),
                call(
                    4,
                    "firmware_trace",
                    with(json!({"instructions": "other.jsonl"})),
                ),
                call(5, "firmware_trace", json!({"query": {"kind": "element"}})),
            ],
        );
        let text = |index: usize| {
            let result = &replies[index]["result"];
            result["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
        assert!(text(0).contains("\"confirmed\":6"), "{}", text(0));
        assert!(
            text(1).contains("\"elements\":[\"stroke-b\"]"),
            "{}",
            text(1)
        );
        assert!(text(2).contains("\"status\":\"empty\""), "{}", text(2));
        assert!(text(3).contains("build_id_mismatch"), "{}", text(3));
        assert_eq!(replies[4]["result"]["isError"], true);
        assert_eq!(names(), before);
    }

    #[test]
    fn fabricate_profile_makes_and_regenerates_a_plate() {
        let folder = tempfile::tempdir().unwrap();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="20mm" viewBox="0 0 40 20"><rect width="40" height="20"/></svg>"#;
        std::fs::write(folder.path().join("plate.svg"), svg).unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "fabricate_profile",
                    json!({"input": "plate.svg", "output": "out", "thickness": 2,
                           "holes": [{"x": 10, "y": 10, "diameter": 4}], "formats": ["stl", "dxf"]}),
                ),
                call(
                    2,
                    "fabricate_profile",
                    json!({"plan": "out", "output": "out5", "set": {"thickness": 5}}),
                ),
                call(
                    3,
                    "fabricate_profile",
                    json!({"input": "plate.svg", "output": "out-code",
                           "proposal": {"origin": "test", "code": "import os"}, "accept_proposal": true}),
                ),
            ],
        );
        let first = &replies[0]["result"];
        assert_eq!(first["isError"], false, "{first}");
        let text = first["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("40.0000 x 20.0000 x 2.0000 mm"), "{text}");
        let second = &replies[1]["result"];
        assert_eq!(second["isError"], false, "{second}");
        assert!(
            second["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("x 5.0000 mm")
        );
        assert_eq!(replies[2]["result"]["isError"], true);
        assert!(
            replies[2]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("never runs CAD code")
        );
        assert!(folder.path().join("out5/part.stl").is_file());
    }

    #[test]
    fn evaluate_bindings_draws_states_and_lists_requests() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/binding");
        for name in ["plant-rev-a.svg", "binding.json", "observations.jsonl"] {
            std::fs::copy(fixtures.join(name), folder.path().join(name)).unwrap();
        }
        let binding: Value =
            serde_json::from_str(&std::fs::read_to_string(fixtures.join("binding.json")).unwrap())
                .unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "evaluate_bindings",
                    json!({"binding_path": "binding.json", "drawing": "plant-rev-a.svg",
                           "observations_path": "observations.jsonl", "now": "2026-12-01T10:00:00Z",
                           "capabilities": ["gauge-photo"]}),
                ),
                call(
                    2,
                    "evaluate_bindings",
                    json!({"binding": binding, "drawing": "plant-rev-a.svg",
                           "observations": [], "now": "2026-12-01T10:00:00Z"}),
                ),
                call(
                    3,
                    "evaluate_bindings",
                    json!({"binding_path": "binding.json", "drawing": "/etc/hosts", "observations": []}),
                ),
            ],
        );
        let first = &replies[0]["result"];
        assert_eq!(first["isError"], false, "{first}");
        assert_eq!(first["content"][0]["type"], "image");
        let text = first["content"][2]["text"].as_str().unwrap();
        assert!(
            text.contains(
                "1 missing, 1 ok, 1 stale, 1 unreadable. 3 re-observation request(s) ready, 0 held"
            ),
            "{text}"
        );
        let second = replies[1]["result"]["content"][2]["text"].as_str().unwrap();
        assert!(second.contains("4 missing"), "{second}");
        assert_eq!(replies[2]["result"]["isError"], true);
    }

    #[test]
    fn spatial_map_writes_a_checked_map_and_refuses_without_calibration() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/spatial");
        for name in ["floor-mm.svg", "floor-mm.spec.json"] {
            std::fs::copy(fixtures.join(name), folder.path().join(name)).unwrap();
        }
        let mut uncalibrated: Value = serde_json::from_str(
            &std::fs::read_to_string(fixtures.join("floor-mm.spec.json")).unwrap(),
        )
        .unwrap();
        uncalibrated["calibration"] = Value::Null;
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "spatial_map",
                    json!({"input": "floor-mm.svg", "spec": "floor-mm.spec.json", "output": "map"}),
                ),
                call(
                    2,
                    "spatial_map",
                    json!({"input": "floor-mm.svg", "spec": uncalibrated, "output": "none"}),
                ),
                call(
                    3,
                    "spatial_map",
                    json!({"input": "../outside.svg", "spec": "floor-mm.spec.json", "output": "map"}),
                ),
            ],
        );
        let first = &replies[0]["result"];
        assert_eq!(first["isError"], false, "{first}");
        assert!(folder.path().join("map/map.pgm").is_file());
        assert!(folder.path().join("map/map.yaml").is_file());
        let second = &replies[1]["result"];
        assert_eq!(second["isError"], true);
        assert!(
            second["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("calibration-missing")
        );
        assert!(!folder.path().join("none/map.pgm").exists());
        assert_eq!(replies[2]["result"]["isError"], true);
    }

    #[test]
    fn plan_work_plans_and_refuses_without_sending_anything() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/work");
        for name in ["drawing.svg", "drawing-px.svg", "job.json", "profile.json"] {
            std::fs::copy(fixtures.join(name), folder.path().join(name)).unwrap();
        }
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "plan_work",
                    json!({"input": "drawing.svg", "job_path": "job.json", "profile_path": "profile.json", "adapter": "gcode"}),
                ),
                call(
                    2,
                    "plan_work",
                    json!({"input": "drawing-px.svg", "job_path": "job.json", "profile_path": "profile.json"}),
                ),
                call(
                    3,
                    "plan_work",
                    json!({"input": "../elsewhere.svg", "job_path": "job.json", "profile_path": "profile.json"}),
                ),
            ],
        );
        let first = &replies[0]["result"];
        assert_eq!(first["isError"], false, "{first}");
        let text = first["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("planned; ready for gcode"), "{text}");
        assert!(text.contains("\"elementId\": \"svg-line-1\""), "{text}");
        let second = replies[1]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(second.contains("unit_not_physical"), "{second}");
        assert_eq!(replies[2]["result"]["isError"], true);
        let names: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 4, "plan_work writes nothing: {names:?}");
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
