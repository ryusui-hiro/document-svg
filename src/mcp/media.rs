//! The tools for SVG that moves or speaks: play_media shows frames and
//! when captions and sound happen, animate_svg checks and applies a motion
//! document, and read_motion_video answers a video reader from such an SVG
//! without encoding a video.
//!
//! Their schemas live beside them, and [`super::tools`] lists them where
//! they have always been.

use base64::Engine;
use serde_json::{Value, json};

use super::{MAX_LINE_BYTES, Server, number_list};

/// Longest sound play_media returns.
const MAX_AUDIO_SECONDS: f64 = 60.0;
/// Most frames play_media draws in one call.
const MAX_FRAMES: usize = 8;

impl Server {
    /// Play back an SVG that moves and speaks as code without a browser:
    /// what it does and when, frames at given seconds, and its sound.
    pub(super) fn play_media(&self, arguments: &Value) -> Result<Value, String> {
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

    /// Validate, sample, draw or export editable motion for an SVG asset.
    /// Nothing is written to disk: exports come back as text.
    /// An SVG that moves, read as a video: metadata, frames and sound of an
    /// interval, or a model's timed findings as annotations. Nothing is
    /// written and no model is called.
    pub(super) fn read_motion_video(&self, arguments: &Value) -> Result<Value, String> {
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

    pub(super) fn animate_svg(&self, arguments: &Value) -> Result<Value, String> {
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
}

/// The media tool schemas, listed after render_svg.
pub(super) fn tools(read_only: &Value) -> Vec<Value> {
    let tools = json!([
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
        read_motion_video_tool(read_only),
    ]);
    match tools {
        Value::Array(tools) => tools,
        _ => unreachable!("the media tools are a list"),
    }
}

/// The video read tool, listed after animate_svg.
pub(super) fn read_motion_video_tool(read_only: &Value) -> Value {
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::super::tests::{call, session};

    #[test]
    fn animates_an_svg_without_writing_files() {
        let folder = tempfile::tempdir().unwrap();
        let svg = include_str!("../../tests/fixtures/motion/logo.svg");
        let motion = include_str!("../../tests/fixtures/motion/logo.motion.json");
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
}
