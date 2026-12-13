//! Readings from an inspection video: the question a video-reading model is
//! asked, its answers turned into observations, and the requests of an
//! evaluation as a list of what to film on the next round.
//!
//! A model that can watch a recording of an inspection round (find where
//! each gauge is in view, read it again at a higher rate or a crop, hear an
//! alarm) is asked by [`video_question`]: per bound point the instrument
//! tag printed on the drawing, the equipment, the unit and, for a state
//! point, the states it may take. The normal range and the normal states
//! are **never** in the question, so the reading is not pulled towards
//! them. The answer has the shape of [`READINGS_SCHEMA`] (strict Structured
//! Outputs): per reading the point, a value and unit or a status, the
//! confidence and the seconds of the recording it was read in; and the
//! sounds heard, as notes.
//!
//! [`import_readings`] turns the answer into [`Observation`]s that
//! [`super::evaluate`] reads unchanged:
//!
//! - every value is `provenance: "inferred"`, whatever the answer says;
//! - the evidence is `kind: "video"` with the recording's SHA-256 and the
//!   seconds (`start_seconds`, `end_seconds`); the recording itself is never
//!   embedded;
//! - `observed_at` is the recording's start time plus `start_seconds`, with
//!   the recorder's [`ClockStatus`]: an `unsynced` clock is not used for
//!   ordering, as for any observation, and without a start time readings
//!   are ordered by `received_at`;
//! - a point the binding does not have, a reading outside the recording or
//!   one that was only heard is not an observation but a line of the
//!   [`VideoImportReport`]; a point that was asked about and not answered
//!   gets no observation, so the evaluation shows it `missing` (or the last
//!   reading, stale); a status other than `ok` drops the value; `ok` with no
//!   value becomes `unreadable`; a value in a unit that does not convert is
//!   left for the evaluation to call `unit_mismatch`. No value is made up.
//! - sounds (an alarm, an unusual noise, someone reading a value aloud) are
//!   kept as notes on the observations of the point they are about and in
//!   the report, never as values.
//!
//! [`video_requests`] lists the re-observation requests of an evaluation
//! with each point's tag and the stretch of the recording it was last read
//! in: what to film on the next round. They are still requests for an
//! observation; nothing here commands equipment or moves a robot.
//!
//! Nothing here calls a model, reads the clock, the network or the video:
//! the same inputs give the same bytes. Whether a site's recordings may be
//! sent to a model outside is for the user to decide.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::evaluate::{Evaluation, parse_time};
use super::model::{
    BindingDocument, ClockStatus, Dispatch, EquipmentBinding, Evidence, Needed, Observation,
    ObservationSource, Provenance, ReadStatus, ReobserveRequest, RequestReason, VERSION, ValueKind,
};
use crate::sdk::Selector;

/// What a question's `format` field holds.
pub const QUESTION_FORMAT: &str = "document-svg/inspection-video-question";
/// What a readings answer's `schema` field holds.
pub const READINGS_FORMAT: &str = "document-svg/inspection-video-readings";
/// What an import report's `format` field holds.
pub const REPORT_FORMAT: &str = "document-svg/inspection-video-import";
/// What a list of what to film's `format` field holds.
pub const FILMING_FORMAT: &str = "document-svg/inspection-video-requests";
/// The version of the question's wording; it changes whenever the
/// instructions do.
pub const PROMPT_VERSION: &str = "inspection-video-1";
/// The adapter name observations from a video answer carry by default.
pub const ADAPTER: &str = "inspection-video";
/// `schemas/inspection-video-readings-1.0.schema.json`: every field required
/// and optional ones nullable, so it serves Structured Outputs in strict
/// mode.
pub const READINGS_SCHEMA: &str =
    include_str!("../../schemas/inspection-video-readings-1.0.schema.json");
/// Most readings or sounds read from one answer.
pub const MAX_READINGS: usize = 100_000;

/// What an observation from a recording means; every report states it.
pub const MEANING: &str = "every value was estimated by a model from a recording (provenance inferred) and can be wrong even when it is within range; the evidence names the recording by SHA-256 and the seconds read, and the recording is not embedded. Sounds are notes, never values. Requests ask for an observation only and never command equipment or a robot.";

/// The fixed instructions of the question. They name no normal range or
/// normal state, on purpose.
pub const INSTRUCTIONS: &str = "You are given a recording of an inspection round and a list of instruments, each by the tag printed beside it on the equipment drawing. For each instrument, find where its tag or the instrument is in view and read what the instrument shows. Report what is shown, not what it should be: no normal range or normal state is given, on purpose. Give one reading per instrument and stretch of the recording you read it in, with the seconds from the start of the recording, the value and the unit as printed on the dial or display (for a state instrument, one of its states), and your confidence. When the reading cannot be made out give no value and a status instead: glare, occluded, unreadable, no_image, target_not_found (the instrument is not in the recording) or unit_unknown. Never guess a value. Sounds such as an alarm, an unusual noise or someone reading a value aloud go in audio_cues as notes; a value you only heard is perceived \"heard\". Answer only for the instruments listed.";

// ------------------------------------------------------------------ the question

/// The recording a question or an import is about, by hash only.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recording {
    /// SHA-256 of the recording file, 64 lower-case hex digits.
    pub sha256: String,
    /// Where the recording is, for a person; written as the evidence's
    /// `uri`. Default `sha256:` and the hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// How long it is; readings past it are refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<f64>,
}

impl Recording {
    fn check(&self) -> crate::Result<()> {
        if !is_sha256(&self.sha256) {
            return Err(crate::Error::InvalidInput(
                "the recording's SHA-256 must be 64 lower-case hex digits".into(),
            ));
        }
        if let Some(duration) = self.duration_seconds
            && !(duration.is_finite() && duration >= 0.0)
        {
            return Err(crate::Error::InvalidInput(format!(
                "the recording's duration must be 0 or more seconds, not {duration}"
            )));
        }
        Ok(())
    }

    fn uri(&self) -> String {
        self.uri
            .clone()
            .filter(|uri| !uri.trim().is_empty())
            .unwrap_or_else(|| format!("sha256:{}", self.sha256))
    }
}

/// One instrument the model is asked to read: no normal range or normal
/// state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionPoint {
    pub point_id: String,
    pub equipment_id: String,
    /// The tag printed on the drawing (the binding's text quote), when it
    /// has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub kind: ValueKind,
    /// The unit the binding judges in. A reading in another unit is fine:
    /// it is converted, or reported as a mismatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// For a state point: every state it may take, normal or not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub states: Vec<String>,
}

/// The binding and drawing a question was made from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionDrawing {
    pub document_id: String,
    pub source_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_revision: Option<String>,
}

/// What a video-reading model is asked: the instruments to read in one
/// recording and the shape of the answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoQuestion {
    pub format: String,
    pub version: String,
    pub prompt_version: String,
    pub site: String,
    pub binding_revision: u64,
    pub drawing: QuestionDrawing,
    pub recording: Recording,
    pub instructions: String,
    pub points: Vec<QuestionPoint>,
    /// [`READINGS_SCHEMA`], for the model's structured output.
    pub answer_schema: Value,
}

/// Which points a question asks about.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QuestionOptions {
    /// Only these point ids (or tags). Empty: every binding.
    pub points: Vec<String>,
    /// Only the points these requests are for, when given: the next round
    /// after an evaluation. Held requests are left out.
    pub requests: Option<Vec<ReobserveRequest>>,
}

/// The tag printed on the drawing: the binding's first text quote.
#[must_use]
pub fn tag_of(binding: &EquipmentBinding) -> Option<String> {
    binding
        .selectors
        .iter()
        .find_map(|selector| match selector {
            Selector::TextQuote(quote) if !quote.exact.trim().is_empty() => {
                Some(quote.exact.trim().to_string())
            }
            _ => None,
        })
}

/// The question for a video-reading model: per bound point its tag,
/// equipment, label, kind, unit and possible states, never its normal
/// range or normal states.
///
/// # Errors
///
/// When the recording's hash is not 64 lower-case hex digits, a duration
/// is negative, a point asked for is not bound, or no point is left.
pub fn video_question(
    document: &BindingDocument,
    recording: &Recording,
    options: &QuestionOptions,
) -> crate::Result<VideoQuestion> {
    recording.check()?;
    let mut wanted: Option<BTreeSet<String>> = None;
    if !options.points.is_empty() {
        let mut ids = BTreeSet::new();
        for asked in &options.points {
            match find_binding(document, asked) {
                Ok(binding) => {
                    ids.insert(binding.binding_id.clone());
                }
                Err(reason) => {
                    return Err(crate::Error::InvalidInput(format!(
                        "{asked}: {}",
                        reason.message()
                    )));
                }
            }
        }
        wanted = Some(ids);
    }
    if let Some(requests) = &options.requests {
        let ids: BTreeSet<String> = requests
            .iter()
            .filter(|request| request.dispatch == Dispatch::Ready && request.site == document.site)
            .map(|request| request.binding_id.clone())
            .collect();
        wanted = Some(match wanted {
            Some(points) => points.intersection(&ids).cloned().collect(),
            None => ids,
        });
    }
    let points: Vec<QuestionPoint> = document
        .bindings
        .iter()
        .filter(|binding| {
            wanted
                .as_ref()
                .is_none_or(|ids| ids.contains(&binding.binding_id))
        })
        .map(|binding| QuestionPoint {
            point_id: binding.point_id.clone(),
            equipment_id: binding.equipment_id.clone(),
            tag: tag_of(binding),
            label: binding.label.clone(),
            kind: binding.kind,
            unit: binding.unit.clone(),
            states: if binding.kind == ValueKind::State {
                binding.states.clone()
            } else {
                Vec::new()
            },
        })
        .collect();
    if points.is_empty() {
        return Err(crate::Error::InvalidInput(
            "no point to ask about: the requests and points given leave none".into(),
        ));
    }
    Ok(VideoQuestion {
        format: QUESTION_FORMAT.into(),
        version: VERSION.into(),
        prompt_version: PROMPT_VERSION.into(),
        site: document.site.clone(),
        binding_revision: document.binding_revision,
        drawing: QuestionDrawing {
            document_id: document.drawing.document_id.clone(),
            source_sha256: document.drawing.source_sha256.clone(),
            display_revision: document.drawing.display_revision.clone(),
        },
        recording: Recording {
            sha256: recording.sha256.clone(),
            uri: None,
            media_type: recording.media_type.clone(),
            duration_seconds: recording.duration_seconds,
        },
        instructions: INSTRUCTIONS.into(),
        points,
        answer_schema: serde_json::from_str(READINGS_SCHEMA).unwrap_or(Value::Null),
    })
}

// ------------------------------------------------------------------ the answer

/// The stretch of the recording a reading was made in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TimeRange {
    #[serde(default)]
    pub start_seconds: Option<f64>,
    #[serde(default)]
    pub end_seconds: Option<f64>,
}

/// Whether a reading was seen or only heard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Perceived {
    #[default]
    Seen,
    /// Only heard, such as someone reading the gauge aloud: a note, never a
    /// value.
    Heard,
}

/// One reading a model returns. Read leniently: what is missing is
/// treated as not given, never filled in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VideoReading {
    #[serde(default)]
    pub point_id: String,
    #[serde(default)]
    pub value: Option<Value>,
    #[serde(default)]
    pub unit: Option<String>,
    /// A read status name; anything else is recorded as `unreadable`.
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default)]
    pub perceived: Perceived,
    #[serde(default)]
    pub evidence: TimeRange,
    #[serde(default)]
    pub note: Option<String>,
}

/// A sound the model heard.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioCue {
    #[serde(default)]
    pub point_id: Option<String>,
    #[serde(default)]
    pub start_seconds: Option<f64>,
    #[serde(default)]
    pub end_seconds: Option<f64>,
    #[serde(default)]
    pub note: String,
}

/// A model's answer: [`READINGS_SCHEMA`], or readings alone as a JSON array
/// or JSON Lines.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VideoReadings {
    #[serde(default)]
    pub schema: Option<String>,
    #[serde(default)]
    pub schema_version: Option<String>,
    /// The recording the model was asked about, as the question gave it.
    #[serde(default)]
    pub recording_sha256: Option<String>,
    #[serde(default)]
    pub readings: Vec<VideoReading>,
    #[serde(default)]
    pub audio_cues: Vec<AudioCue>,
}

/// Reads a model's answer: an object of [`READINGS_SCHEMA`], a JSON array
/// of readings or JSON Lines of readings.
///
/// # Errors
///
/// When it is none of those, names another schema, or holds more than
/// [`MAX_READINGS`] readings or sounds.
pub fn parse_readings(text: &str) -> crate::Result<VideoReadings> {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    let readings = if trimmed.starts_with('{') && serde_json::from_str::<Value>(trimmed).is_ok() {
        let readings: VideoReadings = serde_json::from_str(trimmed)
            .map_err(|problem| crate::Error::InvalidInput(format!("readings: {problem}")))?;
        if let Some(schema) = &readings.schema
            && schema != READINGS_FORMAT
        {
            return Err(crate::Error::InvalidInput(format!(
                "readings: schema {schema} is not {READINGS_FORMAT}"
            )));
        }
        readings
    } else {
        VideoReadings {
            readings: super::read_records("readings", trimmed)?,
            ..VideoReadings::default()
        }
    };
    if readings.readings.len() > MAX_READINGS || readings.audio_cues.len() > MAX_READINGS {
        return Err(crate::Error::InvalidInput(format!(
            "readings: more than {MAX_READINGS} readings or sounds"
        )));
    }
    Ok(readings)
}

// ------------------------------------------------------------------ the import

/// How the readings of one recording become observations.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoImportOptions {
    pub recording: Recording,
    /// When the recording started (RFC 3339). Without it observations have
    /// no `observed_at` and are ordered by `received_at`.
    pub started_at: Option<String>,
    /// Whether the recorder's clock was synchronised. `unsynced` keeps the
    /// observation time out of ordering, as for any observation.
    pub clock: ClockStatus,
    /// When the answer was received (RFC 3339); required, since docsvg reads
    /// no clock.
    pub received_at: String,
    /// The adapter, device, model and run id; the adapter defaults to
    /// [`ADAPTER`].
    pub source: ObservationSource,
    /// The camera, written as each observation's `camera_id`.
    pub camera_id: Option<String>,
    /// The points the question asked about; those not answered are listed.
    /// Default: every binding.
    pub asked: Option<Vec<String>>,
}

impl Default for VideoImportOptions {
    fn default() -> Self {
        Self {
            recording: Recording::default(),
            started_at: None,
            clock: ClockStatus::Unknown,
            received_at: String::new(),
            source: ObservationSource {
                adapter: ADAPTER.into(),
                device: None,
                model: None,
                run_id: None,
            },
            camera_id: None,
            asked: None,
        }
    }
}

/// Why a reading was not made an observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DropReason {
    /// No point id or tag.
    NoPoint,
    /// The binding has no such point or tag.
    UnknownPoint,
    /// The name matches more than one binding.
    AmbiguousPoint,
    /// No seconds, or the end before the start.
    InvalidTimeRange,
    /// Past the end of the recording.
    OutsideRecording,
    /// Only heard: kept as a note.
    HeardOnly,
}

impl DropReason {
    fn message(self) -> &'static str {
        match self {
            DropReason::NoPoint => "the reading names no point",
            DropReason::UnknownPoint => "the binding has no such point or tag",
            DropReason::AmbiguousPoint => "the name matches more than one binding",
            DropReason::InvalidTimeRange => {
                "the reading needs start_seconds and end_seconds with 0 <= start <= end"
            }
            DropReason::OutsideRecording => "the reading is past the end of the recording",
            DropReason::HeardOnly => {
                "only heard: kept as a note, since a sound is never taken as a value"
            }
        }
    }
}

/// A reading that did not become an observation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DroppedReading {
    /// The reading's position in the answer, from 0.
    pub index: usize,
    pub point_id: String,
    pub reason: DropReason,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_seconds: Option<f64>,
}

/// A sound kept as a note.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeptCue {
    /// The bound point it is about, when the answer named one the binding
    /// has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_seconds: Option<f64>,
    pub note: String,
}

/// One observation written, in short.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportedReading {
    pub index: usize,
    pub observation_id: String,
    pub point_id: String,
    pub status: ReadStatus,
    pub has_value: bool,
    pub start_seconds: f64,
    pub end_seconds: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// Counts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportSummary {
    pub readings: usize,
    pub observations: usize,
    pub values: usize,
    pub statuses: usize,
    pub dropped: usize,
    pub not_answered: usize,
    pub audio_cues: usize,
}

/// What [`import_readings`] did with every reading and sound.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VideoImportReport {
    pub format: String,
    pub version: String,
    pub meaning: String,
    pub site: String,
    pub binding_revision: u64,
    pub recording: Recording,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    pub clock: ClockStatus,
    pub received_at: String,
    pub source: ObservationSource,
    pub summary: ImportSummary,
    pub observations: Vec<ImportedReading>,
    pub dropped: Vec<DroppedReading>,
    /// Points asked about with no reading: the evaluation shows them
    /// missing, or their last reading.
    pub not_answered: Vec<String>,
    pub audio_cues: Vec<KeptCue>,
    pub notes: Vec<String>,
}

/// The observations and the report.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoImport {
    pub observations: Vec<Observation>,
    pub report: VideoImportReport,
}

/// Turns a model's readings of one recording into observations
/// (`provenance: "inferred"`, evidence of kind `video` with the recording's
/// SHA-256 and seconds) and a report of what was dropped and why.
///
/// # Errors
///
/// When the recording's hash is not 64 lower-case hex digits, the answer
/// is about another recording, or `received_at` or `started_at` does not
/// parse.
pub fn import_readings(
    document: &BindingDocument,
    answer: &VideoReadings,
    options: &VideoImportOptions,
) -> crate::Result<VideoImport> {
    let recording = &options.recording;
    recording.check()?;
    if let Some(sha256) = answer
        .recording_sha256
        .as_deref()
        .filter(|sha256| !sha256.trim().is_empty())
        && !sha256.trim().eq_ignore_ascii_case(&recording.sha256)
    {
        return Err(crate::Error::InvalidInput(format!(
            "the readings are about recording {sha256}, not {}",
            recording.sha256
        )));
    }
    if parse_time(&options.received_at).is_none() {
        return Err(crate::Error::InvalidInput(format!(
            "received_at {:?} is not an RFC 3339 time",
            options.received_at
        )));
    }
    let started = match &options.started_at {
        Some(text) => Some(parse_time(text).ok_or_else(|| {
            crate::Error::InvalidInput(format!(
                "the recording start {text:?} is not an RFC 3339 time"
            ))
        })?),
        None => None,
    };
    let mut source = options.source.clone();
    if source.adapter.trim().is_empty() {
        source.adapter = ADAPTER.into();
    }

    // Sounds first: they become notes on the observations of their point.
    let mut audio_cues = Vec::new();
    let mut heard: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for cue in &answer.audio_cues {
        let binding = cue
            .point_id
            .as_deref()
            .filter(|point| !point.trim().is_empty())
            .and_then(|point| find_binding(document, point).ok());
        let note = cue.note.trim().to_string();
        if let Some(binding) = binding {
            heard
                .entry(binding.binding_id.clone())
                .or_default()
                .push(audio_note(cue.start_seconds, cue.end_seconds, &note));
        }
        audio_cues.push(KeptCue {
            point_id: binding
                .map(|binding| binding.point_id.clone())
                .or_else(|| cue.point_id.clone()),
            start_seconds: cue.start_seconds,
            end_seconds: cue.end_seconds,
            note,
        });
    }

    let mut observations = Vec::new();
    let mut positions = Vec::new();
    let mut dropped = Vec::new();
    let mut answered = BTreeSet::new();
    let mut notes = Vec::new();
    for (index, reading) in answer.readings.iter().enumerate() {
        let range = (reading.evidence.start_seconds, reading.evidence.end_seconds);
        let drop = |reason: DropReason| DroppedReading {
            index,
            point_id: reading.point_id.clone(),
            reason,
            message: reason.message().into(),
            start_seconds: range.0,
            end_seconds: range.1,
        };
        let binding = match find_binding(document, &reading.point_id) {
            Ok(binding) => binding,
            Err(reason) => {
                dropped.push(drop(reason));
                continue;
            }
        };
        let (start, end) = match range {
            (Some(start), Some(end))
                if start.is_finite() && end.is_finite() && 0.0 <= start && start <= end =>
            {
                (start, end)
            }
            _ => {
                dropped.push(drop(DropReason::InvalidTimeRange));
                continue;
            }
        };
        if recording
            .duration_seconds
            .is_some_and(|duration| end > duration)
        {
            dropped.push(drop(DropReason::OutsideRecording));
            continue;
        }
        if reading.perceived == Perceived::Heard {
            let mut text = String::from("heard, not seen");
            if let Some(value) = reading.value.as_ref().filter(|value| !value.is_null()) {
                text.push_str(&format!(": {}", value_text(value)));
                if let Some(unit) = reading.unit.as_deref().filter(|unit| !unit.is_empty()) {
                    text.push_str(&format!(" {unit}"));
                }
            }
            if let Some(note) = reading
                .note
                .as_deref()
                .filter(|note| !note.trim().is_empty())
            {
                text.push_str(&format!(" ({})", note.trim()));
            }
            heard
                .entry(binding.binding_id.clone())
                .or_default()
                .push(audio_note(Some(start), Some(end), &text));
            audio_cues.push(KeptCue {
                point_id: Some(binding.point_id.clone()),
                start_seconds: Some(start),
                end_seconds: Some(end),
                note: text,
            });
            dropped.push(drop(DropReason::HeardOnly));
            continue;
        }
        answered.insert(binding.binding_id.clone());

        let mut observation_notes = Vec::new();
        let status = match reading.status.as_deref().map(str::trim) {
            None | Some("") => ReadStatus::Ok,
            Some(name) => {
                serde_json::from_value(Value::String(name.to_string())).unwrap_or_else(|_| {
                    observation_notes.push(format!(
                        "status {name:?} is not a read status; recorded as unreadable"
                    ));
                    ReadStatus::Unreadable
                })
            }
        };
        let given = reading.value.clone().filter(|value| !value.is_null());
        let (value, unit, status) = if status == ReadStatus::Ok {
            match given {
                Some(value) => (Some(value), reading.unit.clone(), ReadStatus::Ok),
                None => {
                    observation_notes.push(
                        "the answer gave status ok and no value; recorded as unreadable".into(),
                    );
                    (None, None, ReadStatus::Unreadable)
                }
            }
        } else {
            if given.is_some() {
                observation_notes.push(format!(
                    "the value given with status {} was dropped",
                    status_name(status)
                ));
            }
            (None, None, status)
        };
        let confidence = match reading.confidence {
            Some(confidence) if confidence.is_finite() => Some(confidence),
            Some(confidence) => {
                observation_notes.push(format!("confidence {confidence} was dropped"));
                None
            }
            None => None,
        };
        if let Some(note) = reading
            .note
            .as_deref()
            .filter(|note| !note.trim().is_empty())
        {
            observation_notes.push(format!("model: {}", note.trim()));
        }
        let observation_id = observation_id(
            &recording.sha256,
            source.run_id.as_deref(),
            index,
            &binding.point_id,
            start,
            end,
        );
        let observed_at =
            started.map(|started| format_time(started + (start * 1000.0).round() as i64));
        let observation = Observation {
            observation_id: observation_id.clone(),
            site: Some(document.site.clone()),
            equipment_id: binding.equipment_id.clone(),
            point_id: binding.point_id.clone(),
            observed_at,
            received_at: options.received_at.clone(),
            clock: options.clock,
            frame_id: None,
            camera_id: options.camera_id.clone(),
            calibration_revision: None,
            evidence: vec![Evidence {
                kind: "video".into(),
                uri: recording.uri(),
                sha256: Some(recording.sha256.clone()),
                media_type: recording.media_type.clone(),
                start_seconds: Some(start),
                end_seconds: Some(end),
            }],
            value,
            unit,
            status,
            provenance: Provenance::Inferred,
            confidence,
            source: Some(source.clone()),
            request_id: None,
            notes: observation_notes,
        };
        observations.push(observation);
        positions.push(index);
    }
    // Sounds about a point are noted on each of its observations.
    for observation in &mut observations {
        if let Some(binding) = document
            .bindings
            .iter()
            .find(|binding| binding.point_id == observation.point_id)
            && let Some(cues) = heard.get(&binding.binding_id)
        {
            observation.notes.extend(cues.iter().cloned());
        }
    }
    let imported: Vec<ImportedReading> = observations
        .iter()
        .zip(&positions)
        .map(|(observation, index)| {
            let (start, end) = observation.evidence[0].time_range().unwrap_or_default();
            ImportedReading {
                index: *index,
                observation_id: observation.observation_id.clone(),
                point_id: observation.point_id.clone(),
                status: observation.status,
                has_value: observation.value.is_some(),
                start_seconds: start,
                end_seconds: end,
                notes: observation.notes.clone(),
            }
        })
        .collect();

    let asked: Vec<&EquipmentBinding> = match &options.asked {
        Some(points) => points
            .iter()
            .filter_map(|point| find_binding(document, point).ok())
            .collect(),
        None => document.bindings.iter().collect(),
    };
    let mut not_answered: Vec<String> = asked
        .iter()
        .filter(|binding| !answered.contains(&binding.binding_id))
        .map(|binding| binding.point_id.clone())
        .collect();
    not_answered.sort();
    not_answered.dedup();

    if started.is_none() {
        notes.push("no recording start time: observations have no observed_at and are ordered by received_at".into());
    } else if options.clock == ClockStatus::Unsynced {
        notes.push("the recorder's clock was not synchronised: observed_at is kept but not used for ordering".into());
    }
    if !not_answered.is_empty() {
        notes.push(format!(
            "{} point(s) asked about got no reading and no observation: {}",
            not_answered.len(),
            not_answered.join(", ")
        ));
    }
    let values = observations
        .iter()
        .filter(|observation| observation.value.is_some())
        .count();
    let summary = ImportSummary {
        readings: answer.readings.len(),
        observations: observations.len(),
        values,
        statuses: observations.len() - values,
        dropped: dropped.len(),
        not_answered: not_answered.len(),
        audio_cues: audio_cues.len(),
    };
    let report = VideoImportReport {
        format: REPORT_FORMAT.into(),
        version: VERSION.into(),
        meaning: MEANING.into(),
        site: document.site.clone(),
        binding_revision: document.binding_revision,
        recording: Recording {
            sha256: recording.sha256.clone(),
            uri: Some(recording.uri()),
            media_type: recording.media_type.clone(),
            duration_seconds: recording.duration_seconds,
        },
        started_at: options.started_at.clone(),
        clock: options.clock,
        received_at: options.received_at.clone(),
        source,
        summary,
        observations: imported,
        dropped,
        not_answered,
        audio_cues,
        notes,
    };
    Ok(VideoImport {
        observations,
        report,
    })
}

// ------------------------------------------------------------------ the next round

/// Where a point was last read in a recording.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LastSeen {
    pub observation_id: String,
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_sha256: Option<String>,
    pub start_seconds: f64,
    pub end_seconds: f64,
}

/// One instrument to film again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FilmingItem {
    pub request_id: String,
    pub binding_id: String,
    pub equipment_id: String,
    pub point_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub reason: RequestReason,
    pub needed: Needed,
    pub dispatch: Dispatch,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_because: Vec<String>,
    /// The stretch of the recording the point was last read in, when its
    /// reading came from one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<LastSeen>,
}

/// The re-observation requests of an evaluation as instruments and
/// stretches of recording to film on the next round.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FilmingList {
    pub format: String,
    pub version: String,
    pub meaning: String,
    pub site: String,
    pub binding_revision: u64,
    pub evaluated_at: String,
    pub items: Vec<FilmingItem>,
}

/// What a filming list means; it states it.
pub const FILMING_MEANING: &str = "requests for an observation only: what to film on the next inspection round and where in the last recording each instrument was read. They never command equipment or move a robot; whether and how to film is decided outside docsvg.";

/// The requests of `evaluation` with each point's tag and the stretch of
/// the recording it was last read in, ready requests first.
#[must_use]
pub fn video_requests(document: &BindingDocument, evaluation: &Evaluation) -> FilmingList {
    let mut items: Vec<FilmingItem> = evaluation
        .requests
        .iter()
        .map(|request| {
            let binding = document
                .bindings
                .iter()
                .find(|binding| binding.binding_id == request.binding_id);
            let last_seen = evaluation
                .states
                .iter()
                .find(|state| state.binding_id == request.binding_id)
                .and_then(|state| state.observation.as_ref())
                .and_then(|observation| {
                    observation.evidence.iter().find_map(|evidence| {
                        evidence.time_range().map(|(start, end)| LastSeen {
                            observation_id: observation.observation_id.clone(),
                            uri: evidence.uri.clone(),
                            recording_sha256: evidence.sha256.clone(),
                            start_seconds: start,
                            end_seconds: end,
                        })
                    })
                });
            FilmingItem {
                request_id: request.request_id.clone(),
                binding_id: request.binding_id.clone(),
                equipment_id: request.equipment_id.clone(),
                point_id: request.point_id.clone(),
                tag: binding.and_then(tag_of),
                label: binding.and_then(|binding| binding.label.clone()),
                reason: request.reason,
                needed: request.needed.clone(),
                dispatch: request.dispatch,
                held_because: request.held_because.clone(),
                last_seen,
            }
        })
        .collect();
    items.sort_by(|a, b| {
        (a.dispatch != Dispatch::Ready)
            .cmp(&(b.dispatch != Dispatch::Ready))
            .then_with(|| a.point_id.cmp(&b.point_id))
            .then_with(|| a.request_id.cmp(&b.request_id))
    });
    FilmingList {
        format: FILMING_FORMAT.into(),
        version: VERSION.into(),
        meaning: FILMING_MEANING.into(),
        site: evaluation.site.clone(),
        binding_revision: evaluation.binding_revision,
        evaluated_at: evaluation.evaluated_at.clone(),
        items,
    }
}

// ------------------------------------------------------------------ helpers

/// The binding a model's name for a point stands for: its point id, its
/// tag, then either without regard to case.
fn find_binding<'a>(
    document: &'a BindingDocument,
    name: &str,
) -> Result<&'a EquipmentBinding, DropReason> {
    let name = name.trim();
    if name.is_empty() {
        return Err(DropReason::NoPoint);
    }
    let pick = |matches: Vec<&'a EquipmentBinding>| match matches.len() {
        0 => None,
        1 => Some(Ok(matches[0])),
        _ => Some(Err(DropReason::AmbiguousPoint)),
    };
    let exact_point = document
        .bindings
        .iter()
        .filter(|binding| binding.point_id == name)
        .collect();
    if let Some(found) = pick(exact_point) {
        return found;
    }
    let exact_tag = document
        .bindings
        .iter()
        .filter(|binding| tag_of(binding).as_deref() == Some(name))
        .collect();
    if let Some(found) = pick(exact_tag) {
        return found;
    }
    let folded = name.to_lowercase();
    let loose = document
        .bindings
        .iter()
        .filter(|binding| {
            binding.point_id.to_lowercase() == folded
                || tag_of(binding).is_some_and(|tag| tag.to_lowercase() == folded)
        })
        .collect();
    pick(loose).unwrap_or(Err(DropReason::UnknownPoint))
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn status_name(status: ReadStatus) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn audio_note(start: Option<f64>, end: Option<f64>, note: &str) -> String {
    let at = match (start, end) {
        (Some(start), Some(end)) if start.is_finite() && end.is_finite() && end > start => {
            format!(" at {}–{} s", seconds(start), seconds(end))
        }
        (Some(start), _) if start.is_finite() => format!(" at {} s", seconds(start)),
        _ => String::new(),
    };
    format!("sound{at} (a note, not a value): {note}")
}

fn seconds(value: f64) -> String {
    let text = format!("{value:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// `iv-` and 16 hex digits of the SHA-256 of the recording, run, position,
/// point and seconds: the same answer always gives the same ids.
fn observation_id(
    recording: &str,
    run_id: Option<&str>,
    index: usize,
    point: &str,
    start: f64,
    end: f64,
) -> String {
    let mut hash = Sha256::new();
    for part in [
        "document-svg/inspection-video/1",
        recording,
        run_id.unwrap_or(""),
        &index.to_string(),
        point,
        &seconds(start),
        &seconds(end),
    ] {
        hash.update(part.as_bytes());
        hash.update([0x1f]);
    }
    let digest = hash.finalize();
    let mut id = String::from("iv-");
    for byte in &digest[..8] {
        id.push_str(&format!("{byte:02x}"));
    }
    id
}

fn format_time(millis: i64) -> String {
    chrono::DateTime::from_timestamp_millis(millis)
        .map(|time| time.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_and_ids_are_stable() {
        assert_eq!(
            audio_note(Some(41.0), Some(43.5), "alarm"),
            "sound at 41–43.5 s (a note, not a value): alarm"
        );
        assert_eq!(
            audio_note(None, None, "hum"),
            "sound (a note, not a value): hum"
        );
        let a = observation_id("ab", Some("run"), 0, "PG-101", 1.0, 2.0);
        assert_eq!(a, observation_id("ab", Some("run"), 0, "PG-101", 1.0, 2.0));
        assert_ne!(a, observation_id("ab", Some("run"), 1, "PG-101", 1.0, 2.0));
        assert!(a.starts_with("iv-") && a.len() == 19);
        assert_eq!(format_time(1_764_582_012_500), "2025-12-01T09:40:12.500Z");
    }
}
