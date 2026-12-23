//! `docsvg mcp --transport responses`: the MCP tools as function tools for
//! an app that talks to the OpenAI Responses API.
//!
//! docsvg never calls the API itself and holds no key. The app does: it asks
//! this bridge for the tool definitions to put in `tools`, sends its request,
//! hands the `function_call` items of the answer back to the bridge, and puts
//! the `function_call_output` items it gets into the next request's `input`.
//! The calls run here, through the same dispatch, folders, library and
//! [`ToolPolicy`] as `docsvg mcp`; only the outputs leave, and only when the
//! app sends them.
//!
//! The bridge speaks JSON Lines on standard input and output, one request per
//! line:
//!
//! - `{"op": "tools"}` answers `{"tools": [...]}`, Responses function tool
//!   definitions (`type`, `name`, `description`, `parameters`, `strict`);
//! - `{"op": "call", "items": [...]}` (or `"response": {...}`, a whole
//!   Responses answer whose `output` is read) runs every `function_call`
//!   item naming a docsvg tool and answers `{"input": [...], "report":
//!   [...], "ignored": [...]}`: the outputs to send, what each would send
//!   (never sent itself), and the call ids of functions that are not
//!   docsvg's, left to the app.
//!
//! What the model gets is decided here, not by the model:
//!
//! - only read-only tools are offered unless a writing tool is named in
//!   [`ToolPolicy::allow`], and a writing tool needs a call log;
//! - pictures and sound stay behind, replaced by a line naming their type and
//!   size, unless `send_images` is set (sound always stays behind);
//! - an output over `max_output_tokens` (estimated) is replaced by a note
//!   asking for less;
//! - each output's estimated tokens, pages and pictures are in the report.
//!
//! Client-executed video reads (`video_read_call` items, for GPT-6.3 Astra's
//! `video_read` with `"execution": "client"`) are answered from an SVG that
//! moves: `{"op": "video", "path": ..., "motion_path": ..., "state": ...}`
//! registers one and answers its metadata, whose `video_id` the app gives the
//! model; a `video_read_call` naming it runs `read_motion_video` with the
//! call's `start_seconds`, `end_seconds`, `frames` and `modalities` and
//! answers a `video_read_call_output` item whose `output` holds `frames`
//! (`timestamp_seconds` and a data URL each, with `send_images`) and `audio`
//! (`start_seconds` and a WAV data URL, with `send_audio`), or a string that
//! says why there are none; a `video_metadata_call` is answered with the
//! length, size, rate and whether there is sound. The answer's
//! `video_records` holds each read's record for the app to keep. The items
//! follow OpenAI's published guide and are not yet checked against the API;
//! a `video_id` the bridge did not register is left to the app.
//!
//! With a call log every call is written to it (call id, tool, arguments
//! digest, output and report, made durable before the output is returned),
//! and a `call_id` seen before, in this run or an earlier one, is answered
//! from the log without running the tool again; the same `call_id` with other
//! arguments is refused. Without a log the same holds for the run only.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::policy::{find, sent, writes};
use super::{McpOptions, Server, ToolPolicy};
use crate::digest::hex;
use crate::prompt::approx_tokens;

/// The estimated tokens one output may hold unless told: well under the
/// 272K input tokens above which a GPT-6.3 Astra request costs more.
pub const DEFAULT_MAX_OUTPUT_TOKENS: usize = 100_000;

/// How the bridge treats what goes to the model.
#[derive(Clone, Debug)]
pub struct BridgeOptions {
    /// A JSON Lines file of every call; required when a writing tool is on.
    pub call_log: Option<PathBuf>,
    /// Send pictures as `input_image` parts instead of leaving them behind.
    pub send_images: bool,
    /// Send sound as `input_audio` parts instead of leaving it behind.
    pub send_audio: bool,
    /// The estimated tokens one output may hold.
    pub max_output_tokens: usize,
}

impl Default for BridgeOptions {
    fn default() -> Self {
        Self {
            call_log: None,
            send_images: false,
            send_audio: false,
            max_output_tokens: DEFAULT_MAX_OUTPUT_TOKENS,
        }
    }
}

/// A call answered once, kept to answer the same `call_id` again.
#[derive(Clone, Debug)]
struct Record {
    arguments: String,
    output: Value,
    report: Value,
    /// The record of a video read, which the model is not sent.
    video: Option<Value>,
}

/// Runs `function_call` items against the docsvg tools.
pub struct Bridge {
    server: Server,
    policy: ToolPolicy,
    options: BridgeOptions,
    answered: HashMap<String, Record>,
    log: Option<File>,
    /// Registered videos: `video_id` to the source arguments of
    /// `read_motion_video`.
    videos: HashMap<String, Value>,
}

impl Bridge {
    /// A bridge over the tools of `mcp`. Read-only tools are offered, plus
    /// the writing tools `mcp.policy.allow` names, which need a call log.
    pub fn new(mcp: &McpOptions, options: BridgeOptions) -> crate::Result<Self> {
        let policy = ToolPolicy {
            read_only: true,
            ..mcp.policy.clone()
        };
        policy.validate().map_err(crate::Error::InvalidInput)?;
        let writers = policy.allowed_writers();
        if !writers.is_empty() && options.call_log.is_none() {
            return Err(crate::Error::InvalidInput(format!(
                "{} write; give --call-log so a call sent again is not run twice",
                writers.join(", ")
            )));
        }
        if options.max_output_tokens == 0 {
            return Err(crate::Error::InvalidInput(
                "the output token limit must be at least 1".into(),
            ));
        }
        let mut answered = HashMap::new();
        let log = match &options.call_log {
            None => None,
            Some(path) => {
                if path.exists() {
                    let text = std::fs::read_to_string(path)?;
                    for (number, line) in text.lines().enumerate() {
                        if line.trim().is_empty() {
                            continue;
                        }
                        let entry: Value = serde_json::from_str(line).map_err(|problem| {
                            crate::Error::InvalidInput(format!(
                                "{} line {}: not a call record ({problem}); fix or move the log rather than run calls again",
                                path.display(),
                                number + 1
                            ))
                        })?;
                        let Some(call_id) = entry["call_id"].as_str() else {
                            return Err(crate::Error::InvalidInput(format!(
                                "{} line {}: a call record needs call_id",
                                path.display(),
                                number + 1
                            )));
                        };
                        answered.insert(
                            call_id.to_owned(),
                            Record {
                                arguments: entry["arguments_sha256"]
                                    .as_str()
                                    .unwrap_or("")
                                    .to_owned(),
                                output: entry["output"].clone(),
                                report: entry["report"].clone(),
                                video: entry.get("video_record").cloned(),
                            },
                        );
                    }
                }
                Some(
                    std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(path)?,
                )
            }
        };
        Ok(Self {
            server: Server::new(mcp),
            policy,
            options,
            answered,
            log,
            videos: HashMap::new(),
        })
    }

    /// Register an SVG that moves as a video and give its metadata; its
    /// `video_id` is what a `video_read_call` names.
    pub fn register_video(&mut self, request: &Value) -> Result<Value, String> {
        let mut source = serde_json::Map::new();
        for key in ["svg", "path", "motion", "motion_path", "state"] {
            if !request[key].is_null() {
                source.insert(key.to_owned(), request[key].clone());
            }
        }
        let mut arguments = Value::Object(source.clone());
        arguments["action"] = json!("metadata");
        let result = self.policy.call(
            &json!({"name": "read_motion_video", "arguments": arguments}),
            |params| self.server.call(params),
        );
        let text = result["content"][0]["text"].as_str().unwrap_or("");
        if result["isError"] == true {
            return Err(text.to_owned());
        }
        let metadata: Value = text
            .split_once('\n')
            .and_then(|(_, body)| serde_json::from_str(body).ok())
            .ok_or("read_motion_video gave no metadata")?;
        let id = metadata["video_id"].as_str().unwrap_or("").to_owned();
        self.videos.insert(id, Value::Object(source));
        Ok(metadata)
    }

    /// The `read_motion_video` arguments of a `video_read_call` item, when it
    /// names a registered video. The call's values are read from the item
    /// itself or from its `arguments` (an object or JSON text).
    fn video_arguments(&self, item: &Value) -> Option<Value> {
        let fields = match &item["arguments"] {
            Value::String(text) => serde_json::from_str::<Value>(text).unwrap_or(Value::Null),
            Value::Object(_) => item["arguments"].clone(),
            _ => item.clone(),
        };
        let fields = if fields.is_object() {
            fields
        } else {
            item.clone()
        };
        let id = fields["video_id"].as_str()?;
        let mut arguments = self.videos.get(id)?.clone();
        for key in [
            "video_id",
            "start_seconds",
            "end_seconds",
            "frames",
            "audio",
        ] {
            if !fields[key].is_null() {
                arguments[key] = fields[key].clone();
            }
        }
        // `modalities` says which of the two to return; without it, both.
        if let Some(asked) = fields["modalities"].as_array() {
            let wants = |name: &str| asked.iter().any(|kind| kind == name);
            if !wants("frames")
                && let Some(arguments) = arguments.as_object_mut()
            {
                arguments.remove("frames");
            }
            arguments["audio"] = json!(wants("audio"));
        }
        arguments["action"] = json!(if item["type"] == "video_metadata_call"
            || fields["start_seconds"].is_null()
        {
            "metadata"
        } else {
            "read"
        });
        Some(arguments)
    }

    /// The offered tools as Responses API function tool definitions.
    pub fn function_tools(&self) -> Vec<Value> {
        let offered = self.policy.offered(super::tools());
        offered
            .as_array()
            .into_iter()
            .flatten()
            .map(|tool| {
                let title = tool["title"].as_str().unwrap_or("");
                let description = tool["description"].as_str().unwrap_or("");
                let mut parameters = tool["inputSchema"].clone();
                if parameters.get("properties").is_none() {
                    parameters["properties"] = json!({});
                }
                json!({
                    "type": "function",
                    "name": tool["name"],
                    "description": if title.is_empty() {
                        description.to_owned()
                    } else {
                        format!("{title}. {description}")
                    },
                    "parameters": parameters,
                    // The schemas are not written for strict mode (every
                    // property required, no additional ones).
                    "strict": false,
                })
            })
            .collect()
    }

    /// Run the `function_call` items of `items` that name docsvg tools.
    pub fn run(&mut self, items: &[Value]) -> crate::Result<Value> {
        let tools = super::tools();
        let mut input = Vec::new();
        let mut report = Vec::new();
        let mut ignored = Vec::new();
        let mut records = Vec::new();
        for item in items {
            if item["type"] == "video_read_call" || item["type"] == "video_metadata_call" {
                let call_id = item["call_id"]
                    .as_str()
                    .or_else(|| item["id"].as_str())
                    .unwrap_or("")
                    .to_owned();
                let Some(arguments) = self.video_arguments(item) else {
                    ignored.push(Value::String(call_id));
                    continue;
                };
                if call_id.is_empty() {
                    return Err(crate::Error::InvalidInput(format!(
                        "a {} has no call_id",
                        item["type"].as_str().unwrap_or("video call")
                    )));
                }
                let kind = if arguments["action"] == "metadata" {
                    Kind::VideoMetadata
                } else {
                    Kind::VideoRead
                };
                let (output, entry) = self.call(&call_id, "read_motion_video", &arguments, kind)?;
                if let Some(record) = self
                    .answered
                    .get(&call_id)
                    .filter(|_| entry["status"] != "refused")
                    .and_then(|answered| answered.video.clone())
                {
                    records.push(json!({"call_id": call_id, "record": record}));
                }
                let mut answer = json!({
                    "type": if item["type"] == "video_metadata_call" {
                        "video_metadata_call_output"
                    } else {
                        "video_read_call_output"
                    },
                    "call_id": call_id,
                    "execution": "client",
                    "output": output,
                });
                if item["type"] == "video_read_call" {
                    // A read that cannot be answered is completed too, with
                    // the reason as its output.
                    answer["status"] = json!("completed");
                }
                input.push(answer);
                report.push(entry);
                continue;
            }
            if item["type"] != "function_call" {
                continue;
            }
            let call_id = item["call_id"].as_str().unwrap_or("").to_owned();
            let name = item["name"].as_str().unwrap_or("");
            if find(&tools, name).is_none() {
                ignored.push(Value::String(call_id));
                continue;
            }
            if call_id.is_empty() {
                return Err(crate::Error::InvalidInput(format!(
                    "a function_call for {name} has no call_id"
                )));
            }
            let (output, entry) = self.call(&call_id, name, &item["arguments"], Kind::Function)?;
            input.push(
                json!({"type": "function_call_output", "call_id": call_id, "output": output}),
            );
            report.push(entry);
        }
        let mut answer = json!({"input": input, "report": report, "ignored": ignored});
        if !records.is_empty() {
            // What each video read returned, for the app to keep: the
            // evidence `docsvg motion findings` cites.
            answer["video_records"] = Value::Array(records);
        }
        Ok(answer)
    }

    fn call(
        &mut self,
        call_id: &str,
        name: &str,
        arguments: &Value,
        kind: Kind,
    ) -> crate::Result<(Value, Value)> {
        // The Responses API gives arguments as JSON text.
        let parsed = match arguments {
            Value::String(text) if text.trim().is_empty() => Ok(json!({})),
            Value::String(text) => serde_json::from_str::<Value>(text),
            Value::Null => Ok(json!({})),
            other => Ok(other.clone()),
        };
        let digest = {
            let canonical = match &parsed {
                Ok(value) => value.to_string(),
                Err(_) => arguments.as_str().unwrap_or("").to_owned(),
            };
            hex(&Sha256::digest(format!("{name}\n{canonical}").as_bytes()))
        };
        if let Some(record) = self.answered.get(call_id) {
            if record.arguments != digest {
                let text = format!(
                    "docsvg refused call {call_id}: it was answered before with other arguments, so it is not run again"
                );
                let report =
                    self.report(call_id, name, "refused", &Value::String(text.clone()), 0, 0);
                return Ok((Value::String(text), report));
            }
            let mut report = record.report.clone();
            report["status"] = json!("replayed");
            return Ok((record.output.clone(), report));
        }
        let tool = find(&super::tools(), name).cloned().unwrap_or(Value::Null);
        let mut video = None;
        let (output, report) = match parsed {
            Err(problem) => {
                let text =
                    format!("docsvg could not read the arguments of {name} as JSON: {problem}");
                let report = self.report(
                    call_id,
                    name,
                    "bad-arguments",
                    &Value::String(text.clone()),
                    0,
                    0,
                );
                (Value::String(text), report)
            }
            Ok(arguments) => {
                let params = json!({"name": name, "arguments": arguments});
                let result = self.policy.call(&params, |params| self.server.call(params));
                match kind {
                    Kind::Function => self.output(call_id, name, &result),
                    Kind::VideoRead | Kind::VideoMetadata => {
                        let (output, report, record) =
                            self.video_output(call_id, name, &result, kind);
                        video = record;
                        (output, report)
                    }
                }
            }
        };
        let record = Record {
            arguments: digest,
            output: output.clone(),
            report: report.clone(),
            video,
        };
        if let Some(log) = &mut self.log {
            let mut entry = json!({
                "call_id": call_id,
                "name": name,
                "writes": writes(&tool),
                "arguments_sha256": record.arguments,
                "output": record.output,
                "report": record.report,
            });
            if let Some(video) = &record.video {
                entry["video_record"] = video.clone();
            }
            let mut line = serde_json::to_string(&entry)?;
            line.push('\n');
            log.write_all(line.as_bytes())?;
            // Durable before the output goes back, so a resend after a
            // crash finds it.
            log.sync_data()?;
        }
        self.answered.insert(call_id.to_owned(), record);
        Ok((output, report))
    }

    /// A `function_call_output` output from a tool result, and its report.
    fn output(&self, call_id: &str, name: &str, result: &Value) -> (Value, Value) {
        let failed = result["isError"] == true;
        let mut texts = Vec::new();
        let mut images = Vec::new();
        let mut sounds = Vec::new();
        let mut kept_back = 0usize;
        let mut kept_back_bytes = 0usize;
        for part in result["content"].as_array().into_iter().flatten() {
            match part["type"].as_str() {
                Some("text") => texts.push(part["text"].as_str().unwrap_or("").to_owned()),
                Some(kind @ ("image" | "audio")) => {
                    let mime = part["mimeType"]
                        .as_str()
                        .unwrap_or("application/octet-stream");
                    let data = part["data"].as_str().unwrap_or("");
                    let bytes = super::policy::decoded_len(&part["data"]);
                    if kind == "image" && self.options.send_images {
                        images.push(format!("data:{mime};base64,{data}"));
                    } else if kind == "audio" && self.options.send_audio && mime == "audio/wav" {
                        sounds.push(data.to_owned());
                    } else {
                        kept_back += 1;
                        kept_back_bytes += bytes;
                        texts.push(format!(
                            "[docsvg kept back {mime} ({bytes} bytes) from the model{}]",
                            if kind == "image" {
                                "; the app sends pictures only when the bridge runs with --send-images"
                            } else {
                                "; the app sends sound only when the bridge runs with --send-audio"
                            }
                        ));
                    }
                }
                Some(other) => texts.push(format!("[docsvg left out a {other} part]")),
                None => {}
            }
        }
        let mut text = texts.join("\n\n");
        if failed {
            text = format!("docsvg tool error: {text}");
        }
        let tokens = approx_tokens(&text);
        if tokens > self.options.max_output_tokens {
            let note = format!(
                "docsvg kept back this result of {name}: about {tokens} tokens is over the bridge's limit of {}. Ask for fewer pages, a smaller max_tokens or mode text.",
                self.options.max_output_tokens
            );
            let mut report = self.report(
                call_id,
                name,
                "too-large",
                &Value::String(note.clone()),
                0,
                0,
            );
            report["withheld_tokens"] = json!(tokens);
            return (Value::String(note), report);
        }
        let output = if images.is_empty() && sounds.is_empty() {
            Value::String(text)
        } else {
            let mut parts = vec![json!({"type": "input_text", "text": text})];
            parts.extend(
                images
                    .into_iter()
                    .map(|url| json!({"type": "input_image", "image_url": url})),
            );
            parts.extend(sounds.into_iter().map(
                |data| json!({"type": "input_audio", "input_audio": {"data": data, "format": "wav"}}),
            ));
            Value::Array(parts)
        };
        let status = if failed { "error" } else { "ran" };
        let report = self.report(call_id, name, status, &output, kept_back, kept_back_bytes);
        (output, report)
    }

    /// The `output` of a `video_read_call_output` or
    /// `video_metadata_call_output`, its report and the read's record. The
    /// output is an object of what was read, or a string saying why not.
    fn video_output(
        &self,
        call_id: &str,
        name: &str,
        result: &Value,
        kind: Kind,
    ) -> (Value, Value, Option<Value>) {
        let parts = result["content"].as_array().cloned().unwrap_or_default();
        let text = parts
            .iter()
            .filter(|part| part["type"] == "text")
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let told = |text: String, status: &str, kept: usize, bytes: usize| {
            let output = Value::String(text);
            let report = self.report(call_id, name, status, &output, kept, bytes);
            (output, report)
        };
        if result["isError"] == true {
            let (output, report) = told(format!("docsvg tool error: {text}"), "error", 0, 0);
            return (output, report, None);
        }
        let body = text
            .split_once('\n')
            .and_then(|(_, body)| serde_json::from_str::<Value>(body).ok());
        if kind == Kind::VideoMetadata {
            let Some(metadata) = body else {
                let (output, report) = told("docsvg gave no metadata".into(), "error", 0, 0);
                return (output, report, None);
            };
            let mut output = json!({});
            for key in [
                "duration_seconds",
                "width",
                "height",
                "source_fps",
                "has_audio",
            ] {
                output[key] = metadata[key].clone();
            }
            let report = self.report(call_id, name, "ran", &output, 0, 0);
            return (output, report, None);
        }
        let record = video_record(&text);
        let seconds = record
            .as_ref()
            .and_then(|record| record["frames"].as_array().cloned())
            .unwrap_or_default();
        let (mut frames, mut audio) = (Vec::new(), None);
        let (mut kept_back, mut kept_back_bytes, mut pictures) = (0usize, 0usize, 0usize);
        for part in &parts {
            let mime = part["mimeType"].as_str().unwrap_or("");
            let url = || format!("data:{mime};base64,{}", part["data"].as_str().unwrap_or(""));
            let sent = match part["type"].as_str() {
                Some("image") => {
                    let at = seconds
                        .get(pictures)
                        .map_or(Value::Null, |frame| frame["timestamp_seconds"].clone());
                    pictures += 1;
                    if self.options.send_images {
                        frames.push(json!({"timestamp_seconds": at, "image_url": url()}));
                    }
                    self.options.send_images
                }
                Some("audio") => {
                    if self.options.send_audio {
                        let start = record.as_ref().map_or(Value::Null, |record| {
                            record["audio"]["start_seconds"].clone()
                        });
                        audio = Some(json!({"start_seconds": start, "audio_url": url()}));
                    }
                    self.options.send_audio
                }
                _ => continue,
            };
            if !sent {
                kept_back += 1;
                kept_back_bytes += super::policy::decoded_len(&part["data"]);
            }
        }
        if frames.is_empty() && audio.is_none() {
            let why = if kept_back > 0 {
                format!(
                    "docsvg kept back {kept_back} frame(s) or sound clip(s) ({kept_back_bytes} bytes) from the model; the app sends frames only when the bridge runs with --send-images, and sound only with --send-audio"
                )
            } else {
                "docsvg has no frames or sound for this read".to_owned()
            };
            let (output, report) = told(why, "ran", kept_back, kept_back_bytes);
            return (output, report, record);
        }
        let mut output = json!({});
        if !frames.is_empty() {
            output["frames"] = Value::Array(frames);
        }
        if let Some(audio) = audio {
            output["audio"] = audio;
        }
        let report = self.report(call_id, name, "ran", &output, kept_back, kept_back_bytes);
        (output, report, record)
    }

    /// What an output gives the model.
    fn report(
        &self,
        call_id: &str,
        name: &str,
        status: &str,
        output: &Value,
        kept_back: usize,
        kept_back_bytes: usize,
    ) -> Value {
        let content: Vec<Value> = match output {
            Value::String(text) => vec![json!({"type": "text", "text": text})],
            Value::Array(parts) => parts
                .iter()
                .map(|part| match part["type"].as_str() {
                    Some("input_text") => json!({"type": "text", "text": part["text"]}),
                    Some("input_audio") => {
                        json!({"type": "audio", "data": part["input_audio"]["data"]})
                    }
                    _ => {
                        let url = part["image_url"].as_str().unwrap_or("");
                        let data = url.split_once(',').map_or("", |(_, data)| data);
                        json!({"type": "image", "data": data})
                    }
                })
                .collect(),
            Value::Object(read) if read.contains_key("frames") || read.contains_key("audio") => {
                let data = |url: &Value| {
                    let url = url.as_str().unwrap_or("");
                    url.split_once(',').map_or("", |(_, data)| data).to_owned()
                };
                let frames = output["frames"].as_array().into_iter().flatten();
                let mut parts: Vec<Value> = frames
                    .map(|frame| json!({"type": "image", "data": data(&frame["image_url"])}))
                    .collect();
                if let Some(audio) = read.get("audio") {
                    parts.push(json!({"type": "audio", "data": data(&audio["audio_url"])}));
                }
                parts
            }
            Value::Object(_) => vec![json!({"type": "text", "text": output.to_string()})],
            _ => Vec::new(),
        };
        let size = sent(&Value::Array(content));
        json!({
            "call_id": call_id,
            "name": name,
            "status": status,
            "estimated_tokens": size["estimated_tokens"],
            "token_estimate": "characters / 3",
            "characters": size["characters"],
            "pages": size["pages"],
            "images_sent": size["images"],
            "image_bytes_sent": size["image_bytes"],
            "audio_sent": size["audio"],
            "audio_bytes_sent": size["audio_bytes"],
            "kept_back": kept_back,
            "kept_back_bytes": kept_back_bytes,
        })
    }
}

/// What the item being answered expects back.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Function,
    VideoRead,
    VideoMetadata,
}

/// The read record a `read_motion_video` text carries, if any.
fn video_record(text: &str) -> Option<Value> {
    text.split("\n\n")
        .filter(|part| part.starts_with('{'))
        .filter_map(|part| serde_json::from_str::<Value>(part).ok())
        .find(|value| value["schema"] == crate::motion::video::RECORD_SCHEMA)
}

/// Serve bridge requests from `input` until it closes.
pub fn serve(
    mcp: &McpOptions,
    options: BridgeOptions,
    mut input: impl BufRead,
    mut output: impl Write,
) -> crate::Result<()> {
    let mut bridge = Bridge::new(mcp, options)?;
    let mut line = String::new();
    loop {
        line.clear();
        let read = std::io::Read::take(&mut input, super::MAX_LINE_BYTES as u64 + 1)
            .read_line(&mut line)?;
        if read == 0 {
            return Ok(());
        }
        let answer = if line.len() > super::MAX_LINE_BYTES {
            let mut rest = Vec::new();
            input.read_until(b'\n', &mut rest)?;
            json!({"error": "request is too long"})
        } else if line.trim().is_empty() {
            continue;
        } else {
            match serde_json::from_str::<Value>(&line) {
                Err(problem) => json!({"error": format!("parse error: {problem}")}),
                Ok(request) => {
                    let mut answer = answer(&mut bridge, &request)?;
                    if let Some(id) = request.get("id") {
                        answer["id"] = id.clone();
                    }
                    answer
                }
            }
        };
        let mut text = serde_json::to_string(&answer)?;
        text.push('\n');
        output.write_all(text.as_bytes())?;
        output.flush()?;
    }
}

fn answer(bridge: &mut Bridge, request: &Value) -> crate::Result<Value> {
    Ok(match request["op"].as_str() {
        Some("tools") => json!({"tools": bridge.function_tools()}),
        Some("video") => match bridge.register_video(request) {
            Ok(metadata) => json!({"video": metadata}),
            Err(problem) => json!({"error": problem}),
        },
        Some("call") => {
            let items = request["items"]
                .as_array()
                .or_else(|| request["response"]["output"].as_array());
            match items {
                None => json!({"error": "call needs items, or a response with output"}),
                Some(items) => match bridge.run(items) {
                    Ok(answer) => answer,
                    // A bad item is the app's mistake; a log that cannot be
                    // written stops the bridge.
                    Err(crate::Error::InvalidInput(problem)) => json!({"error": problem}),
                    Err(problem) => return Err(problem),
                },
            }
        }
        _ => json!({"error": "op is tools, video or call"}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ConvertOptions;
    use crate::library::Library;

    fn mcp(folder: &std::path::Path, allow: &[&str]) -> McpOptions {
        McpOptions {
            roots: vec![folder.to_path_buf()],
            library: Library::open(folder.join("library")),
            convert: ConvertOptions::default(),
            policy: ToolPolicy {
                allow: allow.iter().map(|name| (*name).to_owned()).collect(),
                ..ToolPolicy::default()
            },
        }
    }

    fn call(call_id: &str, name: &str, arguments: Value) -> Value {
        json!({"type": "function_call", "id": format!("fc_{call_id}"), "call_id": call_id,
               "name": name, "arguments": arguments.to_string()})
    }

    #[test]
    fn only_read_only_tools_are_offered_unless_allowed() {
        let folder = tempfile::tempdir().unwrap();
        let bridge = Bridge::new(&mcp(folder.path(), &[]), BridgeOptions::default()).unwrap();
        let tools = bridge.function_tools();
        let names: Vec<&str> = tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"read_pages") && names.contains(&"check_svg"));
        assert!(!names.contains(&"convert_document"), "{names:?}");
        for tool in &tools {
            assert_eq!(tool["type"], "function");
            assert_eq!(tool["parameters"]["type"], "object", "{}", tool["name"]);
        }

        let refused = Bridge::new(
            &mcp(folder.path(), &["convert_document"]),
            BridgeOptions::default(),
        );
        assert!(refused.err().unwrap().to_string().contains("--call-log"));
    }

    #[test]
    fn writing_tools_and_other_functions_are_told_apart() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(
            folder.path().join("a.svg"),
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"/>",
        )
        .unwrap();
        let mut bridge = Bridge::new(&mcp(folder.path(), &[]), BridgeOptions::default()).unwrap();
        let answer = bridge
            .run(&[
                json!({"type": "message", "role": "assistant", "content": []}),
                call("c1", "compose_visual", json!({})),
                call("c2", "get_weather", json!({"city": "Kyoto"})),
                call("c3", "render_svg", json!({"path": "a.svg"})),
                json!({"type": "function_call", "call_id": "c4", "name": "check_svg", "arguments": "{not json"}),
            ])
            .unwrap();
        assert_eq!(answer["ignored"], json!(["c2"]));
        let input = answer["input"].as_array().unwrap();
        assert_eq!(input.len(), 3);
        assert!(input[0]["output"].as_str().unwrap().contains("read-only"));
        assert_eq!(answer["report"][0]["status"], "error");
        let picture = input[1]["output"].as_str().unwrap();
        assert!(picture.contains("kept back image/png"), "{picture}");
        assert_eq!(answer["report"][1]["kept_back"], 1);
        assert_eq!(answer["report"][1]["images_sent"], 0);
        assert_eq!(answer["report"][2]["status"], "bad-arguments");

        let mut sending = Bridge::new(
            &mcp(folder.path(), &[]),
            BridgeOptions {
                send_images: true,
                ..BridgeOptions::default()
            },
        )
        .unwrap();
        let answer = sending
            .run(&[call("c5", "render_svg", json!({"path": "a.svg"}))])
            .unwrap();
        let output = &answer["input"][0]["output"];
        assert_eq!(output[0]["type"], "input_text");
        assert!(
            output[1]["image_url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        assert_eq!(answer["report"][0]["images_sent"], 1);
        assert!(answer["report"][0]["image_bytes_sent"].as_u64().unwrap() > 0);
    }

    #[test]
    fn large_outputs_are_kept_back() {
        let folder = tempfile::tempdir().unwrap();
        let mut bridge = Bridge::new(
            &mcp(folder.path(), &[]),
            BridgeOptions {
                max_output_tokens: 5,
                ..BridgeOptions::default()
            },
        )
        .unwrap();
        let answer = bridge
            .run(&[call("c1", "capabilities", json!({}))])
            .unwrap();
        assert_eq!(answer["report"][0]["status"], "too-large");
        assert!(answer["report"][0]["withheld_tokens"].as_u64().unwrap() > 5);
        assert!(
            answer["input"][0]["output"]
                .as_str()
                .unwrap()
                .contains("over the bridge's limit")
        );
    }

    #[test]
    fn a_call_sent_again_is_answered_from_the_log() {
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("calls.jsonl");
        let options = BridgeOptions {
            call_log: Some(log.clone()),
            ..BridgeOptions::default()
        };
        let mut bridge = Bridge::new(&mcp(folder.path(), &[]), options.clone()).unwrap();
        let first = bridge
            .run(&[call("c1", "capabilities", json!({}))])
            .unwrap();
        let again = bridge
            .run(&[call("c1", "capabilities", json!({}))])
            .unwrap();
        assert_eq!(first["input"], again["input"]);
        assert_eq!(again["report"][0]["status"], "replayed");
        let other = bridge
            .run(&[call("c1", "capabilities", json!({"runtime": "cli"}))])
            .unwrap();
        assert_eq!(other["report"][0]["status"], "refused");
        drop(bridge);

        let mut later = Bridge::new(&mcp(folder.path(), &[]), options.clone()).unwrap();
        let replayed = later.run(&[call("c1", "capabilities", json!({}))]).unwrap();
        assert_eq!(replayed["input"], first["input"]);
        assert_eq!(replayed["report"][0]["status"], "replayed");
        assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 1);

        std::fs::write(&log, "{broken\n").unwrap();
        assert!(Bridge::new(&mcp(folder.path(), &[]), options).is_err());
    }

    #[test]
    fn the_line_protocol_answers_tools_and_calls() {
        let folder = tempfile::tempdir().unwrap();
        let input = [
            json!({"op": "tools", "id": 7}),
            json!({"op": "call", "response": {"output": [call("c1", "capabilities", json!({}))]}}),
            json!({"op": "nope"}),
        ]
        .iter()
        .map(|line| format!("{line}\n"))
        .collect::<String>()
            + "{bad\n";
        let mut output = Vec::new();
        serve(
            &mcp(folder.path(), &[]),
            BridgeOptions::default(),
            input.as_bytes(),
            &mut output,
        )
        .unwrap();
        let answers: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(answers.len(), 4);
        assert_eq!(answers[0]["id"], 7);
        assert!(answers[0]["tools"].as_array().unwrap().len() > 10);
        assert_eq!(answers[1]["input"][0]["call_id"], "c1");
        assert!(answers[2]["error"].is_string());
        assert!(
            answers[3]["error"]
                .as_str()
                .unwrap()
                .starts_with("parse error")
        );
    }
}
