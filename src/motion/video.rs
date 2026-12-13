//! SVG motion read as a video, without encoding one.
//!
//! A video reader that runs in the app (GPT-6.3 Astra's client-executed
//! `video_read`) asks for an interval, a frame rate, a size and a crop, and
//! the app answers with frames and the interval's sound. An SVG that moves
//! can answer that directly: every frame is drawn at its exact second, as
//! `docsvg motion frames --at` and `play_media` draw it, so no MP4 is made
//! and nothing is resampled from one.
//!
//! [`VideoSource::open`] reads a still SVG with a motion document (one app
//! state of it is the video) or an SVG that moves and plays sound as code
//! (SMIL, CSS animation, `<audio>` with `<cosine>`/`<band>`).
//! [`VideoSource::metadata`] says how long it is, its size, its rate and
//! whether it has sound; [`VideoSource::read`] answers one request with PNG
//! frames, a WAV of the interval and a [`ReadRecord`] of what was returned.
//! [`annotate_findings`] turns a model's timed findings into annotations
//! with a `TimeRangeSelector`, for a person to review, and refuses them when
//! the source has changed since the frames were read.
//!
//! Decisions, in one place:
//!
//! - **Time.** Seconds from the start of the state (a motion document) or of
//!   the document timeline (an SVG). An interval is `[start, end)`: the end
//!   is never drawn. Frames are at `start + i / fps`, rounded to the
//!   microsecond, while before `end`; the first is always at `start`.
//! - **Length.** A motion state lasts its `duration`. A looping state is one
//!   period: its end shows its start again, which is why the end is
//!   exclusive. An SVG lasts until its last finite animation, caption or
//!   sound ends; an animation that repeats forever counts one cycle, and the
//!   video is that window (`loops_forever`). Reads past the length are
//!   refused rather than wrapped or clamped.
//! - **Pixels.** "Source pixels" are the frame `docsvg motion frames` draws
//!   without `--width`: the SVG's own size at one pixel per CSS pixel (PNG
//!   output's size for the SVG), origin top-left. [`Reference`] holds the
//!   map from the root's user units (its `viewBox`) to them. A crop is a
//!   rectangle of source pixels; a size is the PNG's size. When the size's
//!   shape differs from the crop's, the crop is fitted inside and the rest
//!   stays transparent (never stretched); the record says where it landed.
//! - **Limits.** Frames, pixels and seconds of sound per call are capped
//!   ([`VideoLimits`]). A request over a cap is refused with the reason;
//!   nothing is quietly scaled down or cut short. An interval shorter than
//!   [`MIN_AUDIO_SECONDS`] returns no sound.
//! - **Safety.** Scripts and event handlers are never run: frames are drawn
//!   from the still SVG of the moment, with the renderer that refuses
//!   scripts, animation elements and external references.
//!
//! Nothing here calls a model or reads the clock: the same source and the
//! same request give the same bytes.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Cancel, Limits, Motion, MotionError, push_note, sha256_hex};
use crate::sdk::annotation::{
    Annotation, AnnotationSet, Body, EvidenceRef, Origin, OriginType, Review, ReviewStatus, Target,
};
use crate::sdk::selector::{Selector, TimeRangeSelector};

/// The schema name of a [`ReadRecord`].
pub const RECORD_SCHEMA: &str = "document-svg/motion-video-read";
/// The schema name of a model's findings, read by [`annotate_findings`].
pub const FINDINGS_SCHEMA: &str = "document-svg/motion-video-findings";
/// The version of both.
pub const SCHEMA_VERSION: &str = "1.0";
/// The JSON Schema of [`Findings`], usable in strict structured output.
pub const FINDINGS_JSON_SCHEMA: &str =
    include_str!("../../schemas/motion-video-findings-1.0.schema.json");
/// The rate reported for an SVG whose timeline is continuous: any second
/// can be drawn, so the rate only says how often a reader might sample.
pub const CONTINUOUS_SOURCE_FPS: f64 = 30.0;
/// Intervals shorter than this, in seconds, return no sound.
pub const MIN_AUDIO_SECONDS: f64 = 0.0125;
/// The page id annotations of a video use: an SVG is one page.
pub const PAGE_ID: &str = "page-0001";

/// Caps on one read. Over a cap the read is refused with the reason.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VideoLimits {
    /// Most frames one read returns.
    pub max_frames: usize,
    /// Highest frames per second asked for.
    pub max_fps: f64,
    /// Largest side of a returned frame, in pixels.
    pub max_frame_dimension: u32,
    /// Most pixels in one returned frame.
    pub max_frame_pixels: u64,
    /// Most pixels in all frames of one read together.
    pub max_total_pixels: u64,
    /// Longest sound one read returns, in seconds.
    pub max_audio_seconds: f64,
}

impl Default for VideoLimits {
    fn default() -> Self {
        Self {
            max_frames: 64,
            max_fps: 60.0,
            max_frame_dimension: 4_096,
            max_frame_pixels: 3_840 * 2_160,
            max_total_pixels: 16 * 1_920 * 1_080,
            max_audio_seconds: 60.0,
        }
    }
}

/// What identifies a source: the exact bytes read and the state drawn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRef {
    pub asset_sha256: String,
    /// `None` for an SVG that moves by itself.
    pub motion_sha256: Option<String>,
    /// The motion state drawn; `None` for an SVG that moves by itself.
    pub state: Option<String>,
}

impl SourceRef {
    /// The SHA-256 of the asset hash, motion hash and state: one value for
    /// "this revision of this video".
    #[must_use]
    pub fn revision(&self) -> String {
        sha256_hex(
            format!(
                "{RECORD_SCHEMA}\n{}\n{}\n{}",
                self.asset_sha256,
                self.motion_sha256.as_deref().unwrap_or("-"),
                self.state.as_deref().unwrap_or("-")
            )
            .as_bytes(),
        )
    }

    /// The `video_id` an app can give the reader: `docsvg-` and the first
    /// 24 hex digits of [`SourceRef::revision`]. A new revision is a new id.
    #[must_use]
    pub fn video_id(&self) -> String {
        format!("docsvg-{}", &self.revision()[..24])
    }
}

/// The source pixel grid and how the SVG's user units map onto it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Reference {
    /// Source pixels across and down.
    pub width: u32,
    pub height: u32,
    /// The root `viewBox`, when it has a usable one.
    pub view_box: Option<[f64; 4]>,
    /// User unit (x, y) is source pixel (a·x + c·y + e, b·x + d·y + f).
    pub user_to_source: [f64; 6],
}

impl Reference {
    /// The map from user units to source pixels of a parsed still page.
    fn user_to_source(page: &crate::reverse::ParsedPage, width: u32, height: u32) -> [f64; 6] {
        let size = page.tree.size();
        let kx = f64::from(width) / f64::from(size.width());
        let ky = f64::from(height) / f64::from(size.height());
        [
            page.scale.0 * kx,
            0.0,
            0.0,
            page.scale.1 * ky,
            page.offset.0 * kx,
            page.offset.1 * ky,
        ]
    }
}

/// What a reader asks for first: how long, how large, how fast and whether
/// there is sound.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Metadata {
    pub schema: &'static str,
    pub schema_version: &'static str,
    pub video_id: String,
    pub revision: String,
    pub source: SourceRef,
    pub duration_seconds: f64,
    /// Source pixels.
    pub width: u32,
    pub height: u32,
    pub source_fps: f64,
    /// `frames` (a motion document's rate) or `continuous` (any second).
    pub timeline: &'static str,
    /// The state loops: its end shows its start again.
    #[serde(rename = "loop")]
    pub looping: bool,
    /// Something keeps moving forever; the video is the window up to
    /// `duration_seconds`.
    pub loops_forever: bool,
    pub has_audio: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioInfo>,
    pub coordinates: Coordinates,
    pub limits: VideoLimits,
    pub notes: Vec<String>,
}

/// The decoded sound's rate and length.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AudioInfo {
    pub rate: u32,
    pub seconds: f64,
}

/// How crops are read.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Coordinates {
    pub unit: &'static str,
    pub origin: &'static str,
    pub view_box: Option<[f64; 4]>,
    pub user_to_source: [f64; 6],
}

/// A rectangle of source pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The size asked for. A missing side follows the crop's shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Size {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

/// The frames asked for.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameRequest {
    pub fps: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<Crop>,
}

/// One read: an interval, its frames and whether to return its sound.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReadRequest {
    /// When given, it must be this revision's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_id: Option<String>,
    pub start_seconds: f64,
    /// Exclusive.
    pub end_seconds: f64,
    /// No frames when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames: Option<FrameRequest>,
    /// Return the interval's sound when the source has some. Default true.
    #[serde(default = "yes")]
    pub audio: bool,
}

fn yes() -> bool {
    true
}

fn invalid(why: impl Into<String>) -> MotionError {
    MotionError::Invalid(why.into())
}

impl ReadRequest {
    /// Read a request from JSON as a `video_read_call` might carry it:
    /// `start_seconds`, `end_seconds`, `frames.fps`, `frames.size` and
    /// `frames.crop`. A size is `{"width", "height"}` (either may be left
    /// out), `[width, height]` or `"WIDTHxHEIGHT"`; a crop is
    /// `{"x", "y", "width", "height"}` or `[x, y, width, height]`. Other
    /// fields are ignored and named in the second value.
    ///
    /// # Errors
    ///
    /// When a field is missing or has the wrong type.
    pub fn from_value(value: &Value) -> Result<(Self, Vec<String>), MotionError> {
        const KNOWN: [&str; 5] = [
            "video_id",
            "start_seconds",
            "end_seconds",
            "frames",
            "audio",
        ];
        let object = value
            .as_object()
            .ok_or_else(|| invalid("a read request is a JSON object"))?;
        let ignored = object
            .keys()
            .filter(|key| !KNOWN.contains(&key.as_str()))
            .cloned()
            .collect();
        let number = |key: &str| {
            value[key]
                .as_f64()
                .ok_or_else(|| invalid(format!("{key} is a number of seconds")))
        };
        let frames = match &value["frames"] {
            Value::Null => None,
            Value::Object(frames) => {
                for key in frames.keys() {
                    if !["fps", "size", "crop"].contains(&key.as_str()) {
                        return Err(invalid(format!(
                            "frames.{key} is not read; frames has fps, size and crop"
                        )));
                    }
                }
                Some(FrameRequest {
                    fps: value["frames"]["fps"]
                        .as_f64()
                        .ok_or_else(|| invalid("frames.fps is a number"))?,
                    size: parse_size(&value["frames"]["size"])?,
                    crop: parse_crop(&value["frames"]["crop"])?,
                })
            }
            _ => return Err(invalid("frames is an object with fps, size and crop")),
        };
        let audio = match &value["audio"] {
            Value::Null => true,
            Value::Bool(audio) => *audio,
            _ => return Err(invalid("audio is true or false")),
        };
        let video_id = match &value["video_id"] {
            Value::Null => None,
            Value::String(id) => Some(id.clone()),
            _ => return Err(invalid("video_id is a string")),
        };
        Ok((
            Self {
                video_id,
                start_seconds: number("start_seconds")?,
                end_seconds: number("end_seconds")?,
                frames,
                audio,
            },
            ignored,
        ))
    }
}

fn pixels(value: &Value, what: &str) -> Result<Option<u32>, MotionError> {
    match value {
        Value::Null => Ok(None),
        _ => value
            .as_u64()
            .filter(|n| *n >= 1)
            .and_then(|n| u32::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| invalid(format!("{what} is a whole number of pixels from 1"))),
    }
}

/// `{"width", "height"}`, `[width, height]` or `"WIDTHxHEIGHT"`.
pub fn parse_size(value: &Value) -> Result<Option<Size>, MotionError> {
    let size = match value {
        Value::Null => return Ok(None),
        Value::Object(_) => Size {
            width: pixels(&value["width"], "frames.size.width")?,
            height: pixels(&value["height"], "frames.size.height")?,
        },
        Value::Array(pair) if pair.len() == 2 => Size {
            width: pixels(&pair[0], "frames.size[0]")?,
            height: pixels(&pair[1], "frames.size[1]")?,
        },
        Value::String(text) => {
            let (w, h) = text
                .split_once(['x', 'X', '×'])
                .ok_or_else(|| invalid("frames.size is WIDTHxHEIGHT"))?;
            let side = |s: &str| {
                s.trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n >= 1)
                    .ok_or_else(|| invalid("frames.size is WIDTHxHEIGHT in whole pixels"))
            };
            Size {
                width: Some(side(w)?),
                height: Some(side(h)?),
            }
        }
        _ => {
            return Err(invalid(
                "frames.size is {width, height}, [width, height] or WIDTHxHEIGHT",
            ));
        }
    };
    if size.width.is_none() && size.height.is_none() {
        return Err(invalid("frames.size needs a width or a height"));
    }
    Ok(Some(size))
}

/// `{"x", "y", "width", "height"}` or `[x, y, width, height]`, in source
/// pixels from the top left.
pub fn parse_crop(value: &Value) -> Result<Option<Crop>, MotionError> {
    let numbers: Vec<Option<f64>> = match value {
        Value::Null => return Ok(None),
        Value::Object(_) => ["x", "y", "width", "height"]
            .iter()
            .map(|key| value[*key].as_f64())
            .collect(),
        Value::Array(list) if list.len() == 4 => list.iter().map(Value::as_f64).collect(),
        _ => {
            return Err(invalid(
                "frames.crop is {x, y, width, height} or [x, y, width, height] in source pixels",
            ));
        }
    };
    let n: Vec<f64> = numbers
        .into_iter()
        .collect::<Option<_>>()
        .ok_or_else(|| invalid("frames.crop holds four numbers of source pixels"))?;
    Ok(Some(Crop {
        x: n[0],
        y: n[1],
        width: n[2],
        height: n[3],
    }))
}

/// Where the source comes from.
enum Kind {
    /// A still SVG moved by a motion document: the SMIL export of one state.
    Motion,
    /// An SVG that moves by itself.
    Timeline,
}

/// An SVG opened as a video.
pub struct VideoSource {
    kind: Kind,
    source: SourceRef,
    scene: crate::timeline::Scene,
    reference: Reference,
    duration: f64,
    looping: bool,
    loops_forever: bool,
    source_fps: f64,
    audio: Option<crate::codeaudio::Decoded>,
    notes: Vec<String>,
    limits: Limits,
}

impl VideoSource {
    /// Open `asset` (SVG or SVGZ bytes, hashed as given) as a video: with
    /// `motion` (a motion document's bytes) one state of it, the initial one
    /// unless `state` names another; without, the SVG's own animation and
    /// sound.
    ///
    /// # Errors
    ///
    /// When the asset or motion cannot be read or is over [`Limits`], or the
    /// motion is not valid for the asset.
    pub fn open(
        asset: &[u8],
        motion: Option<&[u8]>,
        state: Option<&str>,
        limits: &Limits,
    ) -> Result<Self, MotionError> {
        if asset.len() > limits.max_asset_bytes {
            return Err(MotionError::Limit(format!(
                "the SVG is {} bytes; at most {} are read",
                asset.len(),
                limits.max_asset_bytes
            )));
        }
        let asset_sha256 = sha256_hex(asset);
        let bytes = if crate::svgz::is_compressed(asset) {
            crate::svgz::decompress(asset, limits.max_asset_bytes as u64)
                .map_err(|e| MotionError::Render(e.to_string()))?
        } else {
            asset.to_vec()
        };
        let svg = String::from_utf8_lossy(&bytes).into_owned();
        let mut notes = Vec::new();
        let (layers, problems) = crate::layers::inspect(&svg);
        // A motion export names the scripts it leaves out itself.
        if motion.is_none() && layers.scripts > 0 {
            notes.push(format!(
                "{} script(s) in the SVG are not run; frames show what the markup draws without them",
                layers.scripts
            ));
        }
        let (kind, source, scene, text, duration, looping, loops_forever, source_fps) = match motion
        {
            Some(motion_bytes) => {
                if motion_bytes.len() > limits.max_motion_bytes {
                    return Err(MotionError::Limit(format!(
                        "the motion is {} bytes; at most {} are read",
                        motion_bytes.len(),
                        limits.max_motion_bytes
                    )));
                }
                let text = std::str::from_utf8(motion_bytes)
                    .map_err(|_| MotionError::Format("the motion is not UTF-8".into()))?;
                let document = Motion::from_json(text)?;
                let (name, clip) = document.state(state)?;
                let (name, duration, looping) = (name.to_string(), clip.duration, clip.looping);
                let export = super::export_svg(&document, &svg, Some(&name), limits)?;
                for note in export.report.notes.iter().chain(&export.report.dropped) {
                    push_note(&mut notes, note.clone());
                }
                let scene = crate::timeline::Scene::parse(&export.text)
                    .map_err(|e| MotionError::Render(e.to_string()))?;
                (
                    Kind::Motion,
                    SourceRef {
                        asset_sha256,
                        motion_sha256: Some(sha256_hex(motion_bytes)),
                        state: Some(name),
                    },
                    scene,
                    export.text,
                    duration,
                    looping,
                    false,
                    document.fps,
                )
            }
            None => {
                if state.is_some() {
                    return Err(invalid(
                        "a state is a state of a motion document; this SVG has none",
                    ));
                }
                let scene = crate::timeline::Scene::parse(&svg)
                    .map_err(|e| MotionError::Render(e.to_string()))?;
                let (end, forever) = scene.motion_end();
                let mut duration = end.unwrap_or(0.0);
                for caption in &layers.captions {
                    if caption.end.is_finite() {
                        duration = duration.max(caption.end);
                    }
                }
                (
                    Kind::Timeline,
                    SourceRef {
                        asset_sha256,
                        motion_sha256: None,
                        state: None,
                    },
                    scene,
                    svg.clone(),
                    duration,
                    false,
                    forever,
                    CONTINUOUS_SOURCE_FPS,
                )
            }
        };
        for note in scene.notes() {
            push_note(&mut notes, note.clone());
        }
        let audio = if layers.has_audio() {
            for problem in &problems {
                push_note(&mut notes, format!("audio code: {}", problem.message));
            }
            match crate::codeaudio::decode(&svg, crate::codeaudio::DecodeOptions::default()) {
                Ok(decoded) => {
                    for note in &decoded.notes {
                        push_note(&mut notes, note.clone());
                    }
                    Some(decoded)
                }
                Err(problem) => {
                    push_note(
                        &mut notes,
                        format!("the audio cannot be decoded, so none is returned: {problem}"),
                    );
                    None
                }
            }
        } else {
            None
        };
        let duration = match (&kind, &audio) {
            (Kind::Timeline, Some(decoded)) => duration.max(decoded.seconds()),
            _ => duration,
        };
        if loops_forever {
            push_note(
                &mut notes,
                format!(
                    "an animation repeats forever; the video is the first {duration} s, with every repeating animation through one cycle"
                ),
            );
        }
        let (width, height) = super::frame_size(&text, None, limits)?;
        let first = crate::layers::still_frame(&scene.frame(0.0).svg).0;
        let page = crate::reverse::parse_page_for_drawing(first.as_bytes())
            .map_err(|e| MotionError::Render(format!("the frame at 0 s: {e}")))?;
        let reference = Reference {
            width,
            height,
            view_box: root_view_box(&first),
            user_to_source: Reference::user_to_source(&page, width, height),
        };
        Ok(Self {
            kind,
            source,
            scene,
            reference,
            duration,
            looping,
            loops_forever,
            source_fps,
            audio,
            notes,
            limits: limits.clone(),
        })
    }

    /// What identifies this source.
    #[must_use]
    pub fn source(&self) -> &SourceRef {
        &self.source
    }

    /// The source pixel grid.
    #[must_use]
    pub fn reference(&self) -> &Reference {
        &self.reference
    }

    /// Length, size, rate and sound, for a reader's metadata request.
    #[must_use]
    pub fn metadata(&self, limits: &VideoLimits) -> Metadata {
        Metadata {
            schema: RECORD_SCHEMA,
            schema_version: SCHEMA_VERSION,
            video_id: self.source.video_id(),
            revision: self.source.revision(),
            source: self.source.clone(),
            duration_seconds: self.duration,
            width: self.reference.width,
            height: self.reference.height,
            source_fps: self.source_fps,
            timeline: match self.kind {
                Kind::Motion => "frames",
                Kind::Timeline => "continuous",
            },
            looping: self.looping,
            loops_forever: self.loops_forever,
            has_audio: self.audio.is_some(),
            audio: self.audio.as_ref().map(|decoded| AudioInfo {
                rate: decoded.rate,
                seconds: decoded.seconds(),
            }),
            coordinates: Coordinates {
                unit: "source pixel",
                origin: "top-left",
                view_box: self.reference.view_box,
                user_to_source: self.reference.user_to_source,
            },
            limits: limits.clone(),
            notes: self.notes.clone(),
        }
    }

    /// The seconds a read of `[start, end)` at `fps` draws.
    ///
    /// # Errors
    ///
    /// When the interval or rate is not valid or asks for more than
    /// `limits.max_frames` frames.
    pub fn frame_times(
        &self,
        start: f64,
        end: f64,
        fps: f64,
        limits: &VideoLimits,
    ) -> Result<Vec<f64>, MotionError> {
        self.check_interval(start, end)?;
        if !(fps.is_finite() && fps > 0.0 && fps <= limits.max_fps) {
            return Err(MotionError::Limit(format!(
                "frames.fps is above 0 and at most {}; {fps} was asked for",
                limits.max_fps
            )));
        }
        let span = (end - start) * fps;
        let count = (span - 1e-9).ceil().max(1.0);
        if count > limits.max_frames as f64 {
            return Err(MotionError::Limit(format!(
                "{start} to {end} s at {fps} fps is {count} frames; at most {} are returned per read. Ask for a shorter interval or a lower fps",
                limits.max_frames
            )));
        }
        let mut times = Vec::with_capacity(count as usize);
        for i in 0..count as usize {
            let t = ((start + i as f64 / fps) * 1e6).round() / 1e6;
            if t >= end {
                break;
            }
            if times.last().is_some_and(|last| t <= *last) {
                continue;
            }
            times.push(t);
        }
        Ok(times)
    }

    fn check_interval(&self, start: f64, end: f64) -> Result<(), MotionError> {
        if !(start.is_finite() && end.is_finite()) || start < 0.0 || end <= start {
            return Err(invalid(format!(
                "an interval is 0 <= start_seconds < end_seconds; {start} to {end} was asked for"
            )));
        }
        if self.duration <= 0.0 {
            return Err(invalid(
                "the SVG neither moves nor plays, so it has no length to read; render_svg draws it",
            ));
        }
        if end > self.duration + 1e-9 {
            return Err(invalid(format!(
                "the video is {} s long{}; {end} s is past its end",
                self.duration,
                if self.looping {
                    " (one period of a looping state)"
                } else if self.loops_forever {
                    " (the first cycle of animation that repeats forever)"
                } else {
                    ""
                }
            )));
        }
        Ok(())
    }

    /// Answer one read: frames at the request's seconds, drawn at its size
    /// and crop, and the interval's sound. `cancel` is checked before each
    /// frame.
    ///
    /// # Errors
    ///
    /// When the request is not valid, names another `video_id`, or is over a
    /// limit; or a frame cannot be drawn.
    pub fn read(
        &self,
        request: &ReadRequest,
        limits: &VideoLimits,
        cancel: &Cancel,
    ) -> Result<Read, MotionError> {
        cancel.check()?;
        let video_id = self.source.video_id();
        if let Some(asked) = &request.video_id
            && *asked != video_id
        {
            return Err(invalid(format!(
                "video_id {asked} is not this source: it is {video_id}. The SVG, the motion or the state changed since that id was given; nothing was read"
            )));
        }
        let (start, end) = (request.start_seconds, request.end_seconds);
        self.check_interval(start, end)?;
        let mut notes = self.notes.clone();
        let plan = match &request.frames {
            Some(frames) => Some((
                self.frame_times(start, end, frames.fps, limits)?,
                self.layout(frames, limits)?,
            )),
            None => None,
        };
        if let Some((times, layout)) = &plan {
            let total = times.len() as u64 * u64::from(layout.width) * u64::from(layout.height);
            if total > limits.max_total_pixels {
                return Err(MotionError::Limit(format!(
                    "{} frames of {} × {} is {total} pixels; at most {} are returned per read. Ask for fewer frames, a smaller size or a crop",
                    times.len(),
                    layout.width,
                    layout.height,
                    limits.max_total_pixels
                )));
            }
        }
        let audio = self.audio_between(request, limits, &mut notes)?;
        let mut frames = Vec::new();
        if let Some((times, layout)) = &plan {
            for (index, seconds) in times.iter().enumerate() {
                cancel.check()?;
                let frame = self.scene.frame(*seconds);
                for note in frame.notes {
                    push_note(&mut notes, note);
                }
                let (still, _) = crate::layers::still_frame(&frame.svg);
                let png = self.draw(&still, layout, *seconds)?;
                frames.push(ReadFrame {
                    sequence: index + 1,
                    timestamp_seconds: *seconds,
                    sha256: sha256_hex(&png),
                    png,
                });
            }
        }
        let record = ReadRecord {
            schema: RECORD_SCHEMA.into(),
            schema_version: SCHEMA_VERSION.into(),
            video_id,
            revision: self.source.revision(),
            source: self.source.clone(),
            request: request.clone(),
            render: plan.as_ref().map(|(_, layout)| RenderSettings {
                reference: [self.reference.width, self.reference.height],
                width: layout.width,
                height: layout.height,
                crop: layout.crop,
                content_box: layout.content_box,
                scale: layout.scale,
                background: "transparent".into(),
                renderer: format!("docsvg {} (resvg)", env!("CARGO_PKG_VERSION")),
            }),
            frames: frames
                .iter()
                .map(|frame| FrameRecord {
                    sequence: frame.sequence,
                    timestamp_seconds: frame.timestamp_seconds,
                    sha256: frame.sha256.clone(),
                })
                .collect(),
            audio: audio.as_ref().map(|(record, _)| record.clone()),
            notes,
        };
        Ok(Read {
            frames,
            wav: audio.map(|(_, wav)| wav),
            record,
        })
    }

    /// The pixel size and placement of frames.
    fn layout(&self, frames: &FrameRequest, limits: &VideoLimits) -> Result<Layout, MotionError> {
        let (w, h) = (
            f64::from(self.reference.width),
            f64::from(self.reference.height),
        );
        let crop = match frames.crop {
            None => None,
            Some(crop) => {
                let numbers = [crop.x, crop.y, crop.width, crop.height];
                if numbers.iter().any(|n| !n.is_finite())
                    || crop.x < 0.0
                    || crop.y < 0.0
                    || crop.width <= 0.0
                    || crop.height <= 0.0
                    || crop.x + crop.width > w + 1e-6
                    || crop.y + crop.height > h + 1e-6
                {
                    return Err(invalid(format!(
                        "frames.crop {} {} {} {} is not inside the {} × {} source pixels (top-left origin, width and height above 0)",
                        crop.x,
                        crop.y,
                        crop.width,
                        crop.height,
                        self.reference.width,
                        self.reference.height
                    )));
                }
                Some(crop)
            }
        };
        let region = crop.unwrap_or(Crop {
            x: 0.0,
            y: 0.0,
            width: w,
            height: h,
        });
        let follow = |side: u32, along: f64, across: f64| -> u32 {
            (f64::from(side) * across / along)
                .round()
                .clamp(1.0, f64::from(u32::MAX)) as u32
        };
        let size = frames.size.unwrap_or_default();
        let (width, height) = match (size.width, size.height) {
            (Some(width), Some(height)) => (width, height),
            (Some(width), None) => (width, follow(width, region.width, region.height)),
            (None, Some(height)) => (follow(height, region.height, region.width), height),
            (None, None) => (
                (region.width.round().max(1.0)) as u32,
                (region.height.round().max(1.0)) as u32,
            ),
        };
        if width > limits.max_frame_dimension
            || height > limits.max_frame_dimension
            || u64::from(width) * u64::from(height) > limits.max_frame_pixels
            || width > self.limits.max_dimension
            || height > self.limits.max_dimension
            || u64::from(width) * u64::from(height) > self.limits.max_pixels
        {
            return Err(MotionError::Limit(format!(
                "a {width} × {height} frame is over the limit of {} pixels a side and {} pixels; it is refused rather than made smaller",
                limits.max_frame_dimension.min(self.limits.max_dimension),
                limits.max_frame_pixels.min(self.limits.max_pixels)
            )));
        }
        // The whole frame at a width-led size is drawn exactly as `docsvg
        // motion frames --width` draws it.
        let whole = crop.is_none()
            && (size.width.is_none() || size.height.is_none() || height == follow(width, w, h));
        let scale = (f64::from(width) / region.width).min(f64::from(height) / region.height);
        let content = [
            (f64::from(width) - region.width * scale) / 2.0,
            (f64::from(height) - region.height * scale) / 2.0,
            region.width * scale,
            region.height * scale,
        ];
        Ok(Layout {
            width,
            height,
            crop,
            region,
            scale,
            content_box: if whole {
                [0.0, 0.0, f64::from(width), f64::from(height)]
            } else {
                content
            },
            whole,
        })
    }

    fn draw(&self, still: &str, layout: &Layout, seconds: f64) -> Result<Vec<u8>, MotionError> {
        let estimate =
            u64::from(layout.width) * u64::from(layout.height) * 4 + still.len() as u64 * 8;
        if estimate > self.limits.max_memory_bytes {
            return Err(MotionError::Limit(format!(
                "a frame would take about {estimate} bytes; at most {} are used",
                self.limits.max_memory_bytes
            )));
        }
        if layout.whole {
            return crate::reverse::draw_still_png(still.as_bytes(), layout.width, layout.height)
                .map_err(|e| MotionError::Render(format!("the frame at {seconds} s: {e}")));
        }
        let page = crate::reverse::parse_page_for_drawing(still.as_bytes())
            .map_err(|e| MotionError::Render(format!("the frame at {seconds} s: {e}")))?;
        let [a, b, c, d, e, f] =
            Reference::user_to_source(&page, self.reference.width, self.reference.height);
        let s = layout.scale;
        let (px, py) = (layout.content_box[0], layout.content_box[1]);
        let (cx, cy) = (layout.region.x, layout.region.y);
        let page_to_pixel = [
            a * s,
            b * s,
            c * s,
            d * s,
            (e - cx) * s + px,
            (f - cy) * s + py,
        ];
        let mut pixmap =
            crate::reverse::draw_parsed_page(&page, layout.width, layout.height, page_to_pixel)
                .map_err(|e| MotionError::Render(format!("the frame at {seconds} s: {e}")))?;
        // Only the crop is shown: what the fit leaves around it stays
        // transparent rather than showing the source beyond the crop.
        let [bx, by, bw, bh] = layout.content_box;
        let width = layout.width as usize;
        for (index, pixel) in pixmap.data_mut().chunks_exact_mut(4).enumerate() {
            let x = (index % width) as f64 + 0.5;
            let y = (index / width) as f64 + 0.5;
            if x < bx || y < by || x > bx + bw || y > by + bh {
                pixel.fill(0);
            }
        }
        pixmap
            .encode_png()
            .map_err(|e| MotionError::Render(format!("the frame at {seconds} s: {e}")))
    }

    /// The WAV of `[start, end)` and its record, when the source has sound
    /// and the request wants it.
    fn audio_between(
        &self,
        request: &ReadRequest,
        limits: &VideoLimits,
        notes: &mut Vec<String>,
    ) -> Result<Option<(AudioRecord, Vec<u8>)>, MotionError> {
        let Some(decoded) = &self.audio else {
            return Ok(None);
        };
        if !request.audio {
            return Ok(None);
        }
        let (start, end) = (request.start_seconds, request.end_seconds);
        let span = end - start;
        // A microsecond of slack, so 1.0125 - 1 counts as 12.5 ms.
        if span < MIN_AUDIO_SECONDS - 1e-6 {
            push_note(
                notes,
                format!(
                    "the interval is shorter than {} ms, so no sound is returned",
                    MIN_AUDIO_SECONDS * 1000.0
                ),
            );
            return Ok(None);
        }
        if span > limits.max_audio_seconds {
            return Err(MotionError::Limit(format!(
                "{span} s of sound asked for; at most {} s is returned per read. Ask for a shorter interval or audio false",
                limits.max_audio_seconds
            )));
        }
        let rate = f64::from(decoded.rate);
        let first = (start * rate).round() as usize;
        let count = (span * rate).round() as usize;
        let mut samples: Vec<f32> = decoded
            .samples
            .iter()
            .skip(first)
            .take(count)
            .copied()
            .collect();
        let padded = count - samples.len();
        samples.resize(count, 0.0);
        if padded > 0 {
            push_note(
                notes,
                format!(
                    "the sound ends at {} s; the WAV is silent after it",
                    decoded.seconds()
                ),
            );
        }
        // Only the interval is copied, never the whole sound.
        let slice = crate::codeaudio::Decoded {
            rate: decoded.rate,
            hop: decoded.hop,
            samples,
            frames: decoded.frames,
            coefficients: decoded.coefficients,
            bands: decoded.bands,
            background: decoded.background,
            scale: decoded.scale,
            peak: decoded.peak,
            notes: Vec::new(),
        };
        let wav = crate::codeaudio::wav(&slice);
        Ok(Some((
            AudioRecord {
                start_seconds: first as f64 / rate,
                end_seconds: (first + count) as f64 / rate,
                rate: decoded.rate,
                samples: count,
                silent_padding_samples: padded,
                background: decoded.background,
                sha256: sha256_hex(&wav),
            },
            wav,
        )))
    }
}

/// The root `viewBox` of `svg`, when it has a usable one.
fn root_view_box(svg: &str) -> Option<[f64; 4]> {
    let mut reader = quick_xml::Reader::from_str(svg);
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) => {
                if e.local_name().as_ref() != b"svg" {
                    return None;
                }
                let value = crate::prompt::attribute(&e, b"viewBox")?;
                let numbers: Vec<f64> = value
                    .split(|c: char| c == ',' || c.is_whitespace())
                    .filter(|s| !s.is_empty())
                    .map(str::parse)
                    .collect::<Result<_, _>>()
                    .ok()?;
                return match numbers[..] {
                    [x, y, w, h] if w > 0.0 && h > 0.0 => Some([x, y, w, h]),
                    _ => None,
                };
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => return None,
            _ => {}
        }
    }
}

/// Where frames are drawn.
struct Layout {
    width: u32,
    height: u32,
    crop: Option<Crop>,
    /// The crop, or the whole source.
    region: Crop,
    /// Output pixels per source pixel.
    scale: f64,
    /// Where the region lands in the frame: x, y, width, height in pixels.
    content_box: [f64; 4],
    /// The whole frame at the source's own shape: drawn as `motion frames`.
    whole: bool,
}

/// One returned frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadFrame {
    pub sequence: usize,
    pub timestamp_seconds: f64,
    pub png: Vec<u8>,
    pub sha256: String,
}

/// What one read returned.
#[derive(Clone, Debug, PartialEq)]
pub struct Read {
    pub frames: Vec<ReadFrame>,
    /// A mono 16-bit WAV of the interval.
    pub wav: Option<Vec<u8>>,
    pub record: ReadRecord,
}

/// How frames were drawn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RenderSettings {
    /// The source pixel grid.
    pub reference: [u32; 2],
    pub width: u32,
    pub height: u32,
    pub crop: Option<Crop>,
    /// Where the crop (or the whole source) landed: x, y, width, height.
    pub content_box: [f64; 4],
    /// Frame pixels per source pixel.
    pub scale: f64,
    pub background: String,
    pub renderer: String,
}

/// A returned frame, without its pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameRecord {
    pub sequence: usize,
    pub timestamp_seconds: f64,
    pub sha256: String,
}

/// The returned sound.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioRecord {
    /// The first sample's time.
    pub start_seconds: f64,
    /// Exclusive.
    pub end_seconds: f64,
    pub rate: u32,
    pub samples: usize,
    /// Silence added after the sound ends.
    pub silent_padding_samples: usize,
    /// Whether `<band>` noise was added (not the file's own sequence).
    pub background: bool,
    pub sha256: String,
}

/// What one read returned, with the source it was drawn from and how: the
/// evidence a model's finding rests on. Holds no time of day.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReadRecord {
    pub schema: String,
    pub schema_version: String,
    pub video_id: String,
    pub revision: String,
    pub source: SourceRef,
    pub request: ReadRequest,
    pub render: Option<RenderSettings>,
    pub frames: Vec<FrameRecord>,
    pub audio: Option<AudioRecord>,
    pub notes: Vec<String>,
}

// ---------------------------------------------------------------- findings

/// Who made the findings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindingsOrigin {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_version: Option<String>,
}

/// One timed finding.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub id: String,
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// An element of the SVG the finding is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    /// As the model gave it; not a probability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
}

/// A model's findings about one revision of a video.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Findings {
    pub schema: String,
    pub schema_version: String,
    pub video_id: String,
    pub revision: String,
    #[serde(default)]
    pub origin: FindingsOrigin,
    pub findings: Vec<Finding>,
}

/// A finding that did not become an annotation, and why.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DroppedFinding {
    pub id: String,
    /// `invalid`, `duplicate_id`, `outside_video` or `not_shown`.
    pub reason: &'static str,
    pub message: String,
}

/// What [`annotate_findings`] did.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FindingsReport {
    /// `accepted` (every finding became an annotation), `partial`, `none`
    /// or `stale` (another revision: nothing was applied).
    pub status: &'static str,
    pub video_id: String,
    pub revision: String,
    /// Why the findings were not applied, when stale.
    pub stale: Vec<String>,
    /// Read records of another revision, left out.
    pub reads_ignored: usize,
    pub accepted: Vec<String>,
    pub dropped: Vec<DroppedFinding>,
    /// The annotations, for a person to review; `None` when stale.
    pub annotations: Option<AnnotationSet>,
}

/// Turn a model's timed findings into annotations on `source`, citing the
/// frames and sound of `reads` that fall in each finding's `[start, end)`.
///
/// Findings of another `video_id` or revision are not applied at all
/// (`stale`). A finding whose interval is not valid or lies outside the
/// video, or in which no returned frame or sound falls, is dropped with the
/// reason, never moved. Every annotation is a model's proposal
/// (`origin.type` `ai`) that needs review; its only selector is a
/// `TimeRangeSelector` of the model's own seconds.
#[must_use]
pub fn annotate_findings(
    source: &VideoSource,
    findings: &Findings,
    reads: &[ReadRecord],
) -> FindingsReport {
    let video_id = source.source.video_id();
    let revision = source.source.revision();
    let mut report = FindingsReport {
        status: "none",
        video_id: video_id.clone(),
        revision: revision.clone(),
        stale: Vec::new(),
        reads_ignored: 0,
        accepted: Vec::new(),
        dropped: Vec::new(),
        annotations: None,
    };
    if findings.schema != FINDINGS_SCHEMA || findings.schema_version != SCHEMA_VERSION {
        report.stale.push(format!(
            "the findings are not {FINDINGS_SCHEMA} {SCHEMA_VERSION}"
        ));
    }
    if findings.video_id != video_id {
        report.stale.push(format!(
            "the findings are about video {}, and this source is {video_id}",
            findings.video_id
        ));
    }
    if findings.revision != revision {
        report
            .stale
            .push("the findings were made on another revision of the SVG, motion or state".into());
    }
    if !report.stale.is_empty() {
        report.status = "stale";
        return report;
    }
    let current: Vec<&ReadRecord> = reads
        .iter()
        .filter(|read| read.revision == revision && read.video_id == video_id)
        .collect();
    report.reads_ignored = reads.len() - current.len();
    let origin = &findings.origin;
    let mut candidates = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for finding in &findings.findings {
        let mut drop = |reason: &'static str, message: String| {
            report.dropped.push(DroppedFinding {
                id: finding.id.clone(),
                reason,
                message,
            });
        };
        let (start, end) = (finding.start_seconds, finding.end_seconds);
        if finding.id.trim().is_empty()
            || finding.text.trim().is_empty()
            || !(start.is_finite() && end.is_finite())
            || start < 0.0
            || end <= start
        {
            drop(
                "invalid",
                "a finding needs an id, text and 0 <= start_seconds < end_seconds".into(),
            );
            continue;
        }
        if !seen.insert(finding.id.clone()) {
            drop("duplicate_id", "another finding has this id".into());
            continue;
        }
        if end > source.duration + 1e-9 {
            drop(
                "outside_video",
                format!("the video is {} s long", source.duration),
            );
            continue;
        }
        let mut evidence = Vec::new();
        let mut shown = Vec::new();
        for (call, read) in current.iter().enumerate() {
            for frame in &read.frames {
                if frame.timestamp_seconds >= start && frame.timestamp_seconds < end {
                    shown.push(frame.timestamp_seconds);
                    evidence.push(EvidenceRef {
                        kind: "frame".into(),
                        page_id: Some(PAGE_ID.into()),
                        element_id: finding.element_id.clone(),
                        text: None,
                        note: Some(format!(
                            "read {} frame {} at {} s, sha256 {}",
                            call + 1,
                            frame.sequence,
                            frame.timestamp_seconds,
                            frame.sha256
                        )),
                        ..Default::default()
                    });
                }
            }
            if let Some(audio) = &read.audio
                && audio.start_seconds < end
                && start < audio.end_seconds
            {
                evidence.push(EvidenceRef {
                    kind: "audio".into(),
                    page_id: Some(PAGE_ID.into()),
                    element_id: None,
                    text: None,
                    note: Some(format!(
                        "read {} sound {} to {} s, sha256 {}",
                        call + 1,
                        audio.start_seconds,
                        audio.end_seconds,
                        audio.sha256
                    )),
                    ..Default::default()
                });
            }
        }
        if evidence.is_empty() {
            drop(
                "not_shown",
                "no returned frame or sound falls in this interval".into(),
            );
            continue;
        }
        shown.sort_by(f64::total_cmp);
        shown.dedup();
        report.accepted.push(finding.id.clone());
        candidates.push(Annotation {
            schema_version: crate::sdk::SCHEMA_VERSION.into(),
            id: finding.id.clone(),
            target: Target {
                document_id: video_id.clone(),
                source_sha256: Some(source.source.asset_sha256.clone()),
                rendition_id: Some(revision.clone()),
                page_id: PAGE_ID.into(),
                selectors: vec![Selector::TimeRange(TimeRangeSelector { start, end })],
            },
            body: Body {
                kind: "comment".into(),
                label: finding.label.clone(),
                comment: Some(finding.text.clone()),
                value: Some(serde_json::json!({
                    "time_basis": "source_seconds",
                    "interval": "[start, end)",
                    "element_id": finding.element_id,
                    "frames_shown_seconds": shown,
                    "motion_sha256": source.source.motion_sha256,
                    "state": source.source.state,
                })),
                taxonomy: None,
            },
            origin: Origin {
                origin_type: OriginType::Ai,
                author: None,
                provider: origin.provider.clone(),
                model: origin.model.clone(),
                run_id: origin.run_id.clone(),
                rerun_of: None,
                prompt_version: origin.prompt_version.clone(),
                confidence: finding.confidence,
                evidence,
            },
            review: Review {
                status: ReviewStatus::NeedsReview,
                requires_review: true,
                history: Vec::new(),
            },
            revision: 1,
            created: None,
            modified: None,
            conflicts_with: Vec::new(),
            reanchored: None,
        });
    }
    let mut set = empty_set(source);
    if !candidates.is_empty() {
        // An empty set is at revision 0, so the merge cannot conflict.
        let _ = crate::sdk::annotation::merge_candidates(&mut set, candidates, 0);
    }
    report.status = if report.dropped.is_empty() && !report.accepted.is_empty() {
        "accepted"
    } else if report.accepted.is_empty() {
        "none"
    } else {
        "partial"
    };
    report.annotations = Some(set);
    report
}

/// An empty annotation sidecar for `source`.
#[must_use]
pub fn empty_set(source: &VideoSource) -> AnnotationSet {
    AnnotationSet {
        schema_version: crate::sdk::SCHEMA_VERSION.into(),
        document_id: source.source.video_id(),
        source_sha256: Some(source.source.asset_sha256.clone()),
        rendition_id: Some(source.source.revision()),
        revision: 0,
        taxonomy: None,
        annotations: Vec::new(),
    }
}

/// Add the annotations of `report` to an existing sidecar of `source`.
///
/// # Errors
///
/// When the sidecar belongs to another video or revision: it is not
/// changed.
pub fn merge_into(
    sidecar: &mut AnnotationSet,
    source: &VideoSource,
    report: &FindingsReport,
) -> Result<crate::sdk::annotation::MergeReport, MotionError> {
    let revision = source.source.revision();
    if sidecar.document_id != source.source.video_id()
        || sidecar.rendition_id.as_deref() != Some(revision.as_str())
        || sidecar.source_sha256.as_deref() != Some(source.source.asset_sha256.as_str())
    {
        return Err(invalid(
            "the sidecar belongs to another video or revision; the findings were not applied to it",
        ));
    }
    let Some(set) = &report.annotations else {
        return Err(invalid("the findings are stale; nothing was applied"));
    };
    let expected = sidecar.revision;
    crate::sdk::annotation::merge_candidates(sidecar, set.annotations.clone(), expected)
        .map_err(|conflict| invalid(conflict.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/motion")
                .join(name),
        )
        .unwrap()
    }

    fn logo(state: Option<&str>) -> VideoSource {
        VideoSource::open(
            &fixture("logo.svg"),
            Some(&fixture("logo.motion.json")),
            state,
            &Limits::default(),
        )
        .unwrap()
    }

    #[test]
    fn frame_times_are_increasing_and_never_reach_the_end() {
        let source = logo(None);
        let limits = VideoLimits::default();
        assert_eq!(
            source.frame_times(1.0, 2.0, 4.0, &limits).unwrap(),
            [1.0, 1.25, 1.5, 1.75]
        );
        assert_eq!(
            source.frame_times(0.1, 0.4, 10.0, &limits).unwrap(),
            [0.1, 0.2, 0.3]
        );
        // Shorter than one frame: the start only.
        assert_eq!(source.frame_times(0.5, 0.51, 2.0, &limits).unwrap(), [0.5]);
        assert!(matches!(
            source.frame_times(0.0, 2.0, 61.0, &limits),
            Err(MotionError::Limit(_))
        ));
        assert!(matches!(
            source.frame_times(0.0, 2.0, 40.0, &limits),
            Err(MotionError::Limit(_))
        ));
        assert!(source.frame_times(1.0, 1.0, 2.0, &limits).is_err());
        assert!(source.frame_times(0.0, 2.5, 2.0, &limits).is_err());
    }

    #[test]
    fn the_revision_and_video_id_follow_every_input() {
        let a = logo(None).source().clone();
        let b = logo(Some("idle")).source().clone();
        assert_ne!(a.revision(), b.revision());
        assert!(a.video_id().starts_with("docsvg-"));
        assert_eq!(a.video_id().len(), "docsvg-".len() + 24);
        assert_eq!(a.revision(), logo(None).source().revision());
    }

    #[test]
    fn the_findings_schema_names_every_field_and_strict_nulls_are_read() {
        let schema: Value = serde_json::from_str(FINDINGS_JSON_SCHEMA).unwrap();
        let keys = |value: &Value| -> Vec<String> {
            let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
            keys.sort();
            keys
        };
        let mut required: Vec<String> =
            serde_json::from_value(schema["properties"]["findings"]["items"]["required"].clone())
                .unwrap();
        required.sort();
        assert_eq!(
            required,
            keys(&schema["properties"]["findings"]["items"]["properties"])
        );
        let strict = serde_json::json!({
            "schema": FINDINGS_SCHEMA, "schema_version": "1.0", "video_id": "v", "revision": "r",
            "origin": {"provider": null, "model": "m", "run_id": null, "prompt_version": null},
            "findings": [{"id": "a", "start_seconds": 0, "end_seconds": 1, "text": "t",
                          "label": null, "element_id": null, "confidence": null}]
        });
        let findings: Findings = serde_json::from_value(strict.clone()).unwrap();
        assert_eq!(findings.findings[0].label, None);
        let full = Finding {
            label: Some("l".into()),
            element_id: Some("e".into()),
            confidence: Some(0.5),
            ..findings.findings[0].clone()
        };
        assert_eq!(
            keys(&serde_json::to_value(full).unwrap()),
            keys(&schema["properties"]["findings"]["items"]["properties"])
        );
        assert_eq!(keys(&strict), keys(&schema["properties"]));
    }

    #[test]
    fn requests_are_read_in_every_documented_form() {
        let value = serde_json::json!({
            "type": "video_read_call", "video_id": "v", "start_seconds": 1, "end_seconds": 3,
            "frames": {"fps": 2, "size": "768x432", "crop": [0, 0, 10, 20]}
        });
        let (request, ignored) = ReadRequest::from_value(&value).unwrap();
        assert_eq!(ignored, ["type"]);
        let frames = request.frames.unwrap();
        assert_eq!(
            frames.size,
            Some(Size {
                width: Some(768),
                height: Some(432)
            })
        );
        assert_eq!(frames.crop.unwrap().height, 20.0);
        assert!(request.audio);
        let other = serde_json::json!({"start_seconds": 0, "end_seconds": 1,
            "frames": {"fps": 1, "size": {"width": 10}, "crop": {"x": 1, "y": 2, "width": 3, "height": 4}}});
        let (request, _) = ReadRequest::from_value(&other).unwrap();
        assert_eq!(request.frames.unwrap().size.unwrap().height, None);
        for bad in [
            serde_json::json!({"start_seconds": 0}),
            serde_json::json!({"start_seconds": 0, "end_seconds": 1, "frames": {"fps": 1, "scale": 2}}),
            serde_json::json!({"start_seconds": 0, "end_seconds": 1, "frames": {"fps": 1, "size": "0x4"}}),
            serde_json::json!({"start_seconds": 0, "end_seconds": 1, "frames": {"fps": 1, "crop": [1, 2]}}),
        ] {
            assert!(ReadRequest::from_value(&bad).is_err(), "{bad}");
        }
    }
}
