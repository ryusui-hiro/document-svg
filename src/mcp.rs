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

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::{Value, json};

use crate::ConvertOptions;
use crate::check::check_svg;
use crate::library::{AddOptions, EntryLabels, Library};
use crate::prompt::{
    PromptFormat, PromptMode, PromptOptions, build, load_pages, parse_pages, render,
};

/// The protocol version this server speaks unless the client asks for an
/// older one it also knows.
const PROTOCOL_VERSION: &str = "2025-06-18";
const KNOWN_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// The longest request line read, so a runaway client cannot exhaust memory.
const MAX_LINE_BYTES: usize = 64 * 1024 * 1024;

/// Where the server may read and write.
#[derive(Clone, Debug)]
pub struct McpOptions {
    /// Folders inputs and outputs must be inside.
    pub roots: Vec<PathBuf>,
    pub library: Library,
    /// Conversion options for `convert_document`.
    pub convert: ConvertOptions,
}

/// Serve requests from `input` until it closes, writing replies to `output`.
pub fn serve(
    options: &McpOptions,
    mut input: impl BufRead,
    mut output: impl Write,
) -> crate::Result<()> {
    let roots: Vec<PathBuf> = options
        .roots
        .iter()
        .filter_map(|root| root.canonicalize().ok())
        .collect();
    let server = Server {
        roots,
        options: options.clone(),
    };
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
            "tools/list" => Ok(json!({"tools": tools()})),
            "tools/call" => Ok(self.call(&params)),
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
            "library_search" => self.library_search(arguments),
            "fabricate_profile" => self.fabricate(arguments),
            "capabilities" => capabilities(arguments),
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
        let loaded =
            load_pages(&input, &self.options.convert).map_err(|problem| problem.to_string())?;
        let bundle = build(
            &loaded.source,
            loaded.source_format,
            &loaded.pages,
            loaded.warnings,
            &PromptOptions {
                mode,
                precision: arguments["precision"].as_u64().unwrap_or(1).min(6) as usize,
                pages,
                max_tokens,
                keep_audio: arguments["keep_audio"].as_bool().unwrap_or(false),
            },
        )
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

/// Longest sound play_media returns.
const MAX_AUDIO_SECONDS: f64 = 60.0;
/// Most frames play_media draws in one call.
const MAX_FRAMES: usize = 8;

const INSTRUCTIONS: &str = "docsvg turns PDF, Office, drawing and diagram files into SVG pages. \
To read a document: convert_document, then read_pages with the id it returns (mode text is cheapest; \
mode both adds the drawing). Before converting, library_search may already have it. After writing \
SVG yourself, run check_svg and render_svg and fix what they show; for SVG that moves or speaks, \
play_media shows frames at given seconds and when captions and sound happen. Conversion warnings mean the \
pages are approximate. fabricate_profile turns the closed outlines of an SVG or DXF drawing into a plate with \
through holes in real units (operation history, STL/OBJ mesh, DXF cutting profile, preview), each read back and \
checked; it refuses open or crossing outlines and an unknown scale instead of guessing. capabilities says what \
each tool and runtime supports.";

fn tools() -> Value {
    let read_only = json!({"readOnlyHint": true, "openWorldHint": false});
    json!([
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
        }
    ])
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
                "library_search",
                "fabricate_profile",
                "capabilities"
            ]
        );
        assert_eq!(replies[2]["error"]["code"], -32601);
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
    fn bad_json_gets_a_parse_error() {
        let mut output = Vec::new();
        serve(
            &McpOptions {
                roots: Vec::new(),
                library: Library::open("unused"),
                convert: ConvertOptions::default(),
            },
            "{not json\n".as_bytes(),
            &mut output,
        )
        .unwrap();
        let reply: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(reply["error"]["code"], -32700);
    }
}
