//! Brings the motion of an SVG closer to a reference video, round by round.
//!
//! The caller takes frames out of the video ([`Recording`]) and shows them to
//! a model it runs. The model answers with keyframe tracks for elements the
//! asset has ([`FitAnswer`]) and, when the video looks different from the
//! asset, with where it sees each element. [`fit`] puts the tracks into the
//! motion, draws the asset at the very seconds of the frames, and measures
//! how far the two are apart at each: by the picture, or by the places of the
//! elements alone. The seconds furthest apart go back to the model.
//!
//! No model is called. Of the video only times, hashes and numbers are kept.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::video::{FindingsOrigin, PAGE_ID, VideoSource, empty_set};
use super::{
    AssetInfo, Binding, Cancel, Easing, EasingName, FrameOptions, KeyValue, Keyframe, Limits,
    Motion, MotionError, Origin, OriginKeyword, Property, Track, UNMOVABLE, render_frames,
    sha256_hex, validate,
};
use crate::failure::Recording;
use crate::sdk::annotation::{self, Annotation, AnnotationSet, Body, Review, ReviewStatus, Target};
use crate::sdk::selector::{Selector, TimeRangeSelector};

/// The `schema` of a round's record.
pub const RECORD_SCHEMA: &str = "document-svg/motion-fit";
/// The `schema` of a model's answer.
pub const ANSWER_SCHEMA: &str = "document-svg/motion-fit-answer";
/// The version of both.
pub const SCHEMA_VERSION: &str = "1.0";
/// The JSON Schema of [`Fit`].
pub const RECORD_JSON_SCHEMA: &str = include_str!("../../schemas/motion-fit-1.0.schema.json");
/// The JSON Schema of [`FitAnswer`], usable for structured outputs.
pub const ANSWER_JSON_SCHEMA: &str =
    include_str!("../../schemas/motion-fit-answer-1.0.schema.json");

/// The seconds of a record that are given back, at most.
const MAX_WORST: usize = 5;
/// Rounds without a better one after which it is not worth going on.
const PATIENCE: usize = 3;
const MAX_OBSERVATIONS: usize = 4096;
const MAX_LISTED_ELEMENTS: usize = 256;

/// The fixed instructions, sent with [`context`].
pub const INSTRUCTIONS: &str = "Make the still SVG asset move as the thing in the reference video does. You are given the asset's elements with the centre of each at rest, the motion so far, and the seconds of the reference frames you can look at. Answer with tracks: for one element and one property (translate in user units from rest, rotate in degrees clockwise, scale as a factor, opacity 0 to 1) all of its keyframes, with times in seconds of the motion. A track replaces the one the motion has for that element and property; a track without keyframes removes it; what you leave out stays. Values are always x and y; for rotate and opacity give the same number twice. Move only elements of the list. Easing says how a value goes on from its keyframe. When a list of the worst seconds is given, look at those first, in the reference and in the drawn frame, and change what explains the difference. Also give in observations where you see the centre of each moving element in reference frames, as fractions of the frame's width and height from its top left corner, with the frame's own seconds: this is what counts when the video does not look like the asset.";

/// What two moments are compared by.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// One minus the structural similarity of the two pictures.
    Picture,
    /// The distance of the elements from where they were seen, in diagonals
    /// of the asset.
    Position,
}

/// Where the asset is in the reference video.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReferenceView {
    /// The second of the video at which the motion starts.
    pub start_seconds: f64,
    /// The part of the frame that shows the asset: x, y, width, height as
    /// fractions of the frame.
    pub crop: [f64; 4],
}

impl Default for ReferenceView {
    fn default() -> Self {
        Self {
            start_seconds: 0.0,
            crop: [0.0, 0.0, 1.0, 1.0],
        }
    }
}

/// When to stop.
#[derive(Clone, Debug, PartialEq)]
pub struct Goal {
    pub by: By,
    /// The error that is good enough.
    pub within: f64,
    pub max_rounds: usize,
}

impl Default for Goal {
    fn default() -> Self {
        Self {
            by: By::Picture,
            within: 0.02,
            max_rounds: 8,
        }
    }
}

/// What a model answers.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FitAnswer {
    pub schema: String,
    pub schema_version: String,
    /// SHA-256 of the motion the tracks change; null when there was none.
    pub motion_sha256: Option<String>,
    /// The revision of the reference frames.
    pub revision: String,
    #[serde(default)]
    pub origin: FindingsOrigin,
    pub tracks: Vec<FitTrack>,
    pub observations: Vec<Observation>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FitTrack {
    pub target: String,
    pub property: Property,
    pub keyframes: Vec<FitKeyframe>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FitKeyframe {
    pub time: f64,
    pub value: [f64; 2],
    pub easing: EasingName,
}

/// Where the centre of an element is seen in a reference frame, in fractions
/// of that frame.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub element_id: String,
    pub seconds: f64,
    pub center: [f64; 2],
}

/// One round: the motion measured against the reference.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fit {
    pub schema: String,
    pub schema_version: String,
    /// 0 for the motion before any answer.
    pub round: usize,
    pub reference: ReferenceUsed,
    pub asset_sha256: String,
    pub motion_sha256: String,
    pub state: String,
    pub origin: FindingsOrigin,
    pub by: By,
    /// The mean of the times' errors.
    pub error: f64,
    pub within: f64,
    /// Seconds of the video, the furthest apart first.
    pub worst: Vec<f64>,
    pub times: Vec<TimeFit>,
    /// Of every round so far; a newer one replaces that of the same element
    /// and frame.
    pub observations: Vec<Observation>,
    pub history: Vec<Round>,
    /// The round with the smallest error.
    pub best_round: usize,
    /// Why to stop: `within`, `max_rounds` or `no_improvement`.
    pub stop: Option<String>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReferenceUsed {
    pub video_id: String,
    pub revision: String,
    pub view: ReferenceView,
    /// Frames before the start or after the end of the motion.
    pub frames_outside: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Round {
    pub round: usize,
    pub motion_sha256: String,
    pub error: f64,
}

/// The two at one second.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TimeFit {
    /// Of the video.
    pub seconds: f64,
    pub motion_seconds: f64,
    pub frame_sha256: String,
    /// Structural similarity of the pictures, 1 when they are the same.
    pub structure: f64,
    pub offsets: Vec<Offset>,
    /// null when nothing says how far apart they are.
    pub error: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Offset {
    pub element_id: String,
    /// In user units of the asset from its top left corner.
    pub observed: [f64; 2],
    /// null when the asset draws nothing of it then.
    pub drawn: Option<[f64; 2]>,
    /// In diagonals of the asset.
    pub distance: f64,
}

/// What a round is made from.
pub struct Setting<'a> {
    pub asset: &'a str,
    /// SHA-256 of the asset's file.
    pub asset_sha256: &'a str,
    /// The motion to change or measure.
    pub motion: &'a Motion,
    /// SHA-256 of its file; none when it was made for this round.
    pub motion_sha256: Option<&'a str>,
    pub state: Option<&'a str>,
    pub reference: &'a Recording,
    pub view: &'a ReferenceView,
    pub goal: &'a Goal,
    /// The record of the round before.
    pub previous: Option<&'a Fit>,
    pub limits: &'a Limits,
}

/// A round's files.
#[derive(Debug)]
pub struct Fitted {
    pub motion: Motion,
    pub record: Fit,
    /// The asset at the worst seconds, by file name.
    pub frames: BTreeMap<String, Vec<u8>>,
    /// The worst seconds for a person to look at.
    pub annotations: AnnotationSet,
}

fn invalid(why: impl Into<String>) -> MotionError {
    MotionError::Invalid(why.into())
}

fn round6(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

fn check_view(view: &ReferenceView, goal: &Goal) -> Result<(), MotionError> {
    let [x, y, w, h] = view.crop;
    if !(x >= 0.0 && y >= 0.0 && w > 0.0 && h > 0.0 && x + w <= 1.0 + 1e-9 && y + h <= 1.0 + 1e-9) {
        return Err(invalid(
            "the crop is x, y, width, height inside the frame, as fractions from 0 to 1",
        ));
    }
    if !(view.start_seconds.is_finite() && view.start_seconds >= 0.0) {
        return Err(invalid("the start is a second of the video, 0 or more"));
    }
    if !(goal.within.is_finite() && goal.within >= 0.0) || goal.max_rounds == 0 {
        return Err(invalid(
            "the error to reach is 0 or more, in at least one round",
        ));
    }
    Ok(())
}

/// Elements a track can move, in document order of their ids.
fn movable(asset: &str) -> Result<BTreeSet<String>, MotionError> {
    let info = AssetInfo::read(asset).map_err(invalid)?;
    Ok(info
        .elements
        .iter()
        .filter(|(id, element)| {
            element.depth > 0
                && !element.in_defs
                && !UNMOVABLE.contains(&element.name.as_str())
                && !info.duplicate_ids.contains(id)
        })
        .map(|(id, _)| id.clone())
        .collect())
}

/// Centres by element id, as fractions of the page.
type Places = BTreeMap<String, [f64; 2]>;

/// The centre of each element of a still SVG, as fractions of its page, and
/// the page's size in user units.
fn centres<'a>(
    still: &str,
    ids: impl Iterator<Item = &'a String>,
) -> Result<(Places, [f64; 2]), MotionError> {
    let tree = resvg::usvg::Tree::from_str(still, &crate::reverse::system_render_options())
        .map_err(|problem| MotionError::Render(problem.to_string()))?;
    let size = [
        f64::from(tree.size().width()),
        f64::from(tree.size().height()),
    ];
    let found = ids
        .filter_map(|id| {
            let area = tree.node_by_id(id)?.abs_bounding_box();
            (area.width() > 0.0 || area.height() > 0.0).then(|| {
                (
                    id.clone(),
                    [
                        f64::from(area.x() + area.width() / 2.0) / size[0],
                        f64::from(area.y() + area.height() / 2.0) / size[1],
                    ],
                )
            })
        })
        .collect();
    Ok((found, size))
}

/// The JSON a model gets beside the reference frames.
///
/// # Errors
///
/// When the asset cannot be read or `previous` is of something else.
pub fn context(setting: &Setting<'_>) -> Result<Value, MotionError> {
    check_view(setting.view, setting.goal)?;
    check_previous(setting)?;
    let ids = movable(setting.asset)?;
    let (still, _) = crate::layers::still_frame(setting.asset);
    let (rest, size) = centres(&still, ids.iter())?;
    let (state, now) = setting.motion.state(setting.state)?;
    let previous = setting.previous;
    let mut notes = Vec::new();
    if rest.len() > MAX_LISTED_ELEMENTS {
        notes.push(format!(
            "the asset has {} elements with an id; the first {MAX_LISTED_ELEMENTS} are listed",
            rest.len()
        ));
    }
    let listed: Vec<&String> = rest.keys().take(MAX_LISTED_ELEMENTS).collect();
    Ok(json!({
        "schema": "document-svg/motion-fit-context",
        "schema_version": SCHEMA_VERSION,
        "instructions": INSTRUCTIONS,
        "asset": {"width": round6(size[0]), "height": round6(size[1])},
        "elements": listed.iter().map(|id| json!({
            "id": id,
            "label": setting.motion.bindings.get(*id).and_then(|b| b.label.as_ref()),
            "center": [round6(rest[*id][0] * size[0]), round6(rest[*id][1] * size[1])],
        })).collect::<Vec<_>>(),
        "motion": {
            "state": state,
            "duration_seconds": now.duration,
            "loop": now.looping,
            "tracks": now.tracks,
        },
        "reference": {
            "video_id": setting.reference.video_id,
            "revision": setting.reference.revision,
            "start_seconds": setting.view.start_seconds,
            "crop": setting.view.crop,
            "frames": setting.reference.frames.iter().map(|frame| json!({
                "seconds": frame.seconds,
                "motion_seconds": round6(frame.seconds - setting.view.start_seconds),
                "sha256": frame.sha256,
                "size": frame.size,
            })).collect::<Vec<_>>(),
        },
        "last_round": previous.map(|fit| json!({
            "round": fit.round,
            "by": fit.by,
            "error": fit.error,
            "within": fit.within,
            "worst": fit.worst.iter().filter_map(|at| {
                fit.times.iter().find(|time| time.seconds == *at)
            }).map(|time| json!({"time": time, "drawn": frame_name(time.seconds)})).collect::<Vec<_>>(),
            "history": fit.history,
        })),
        "notes": notes,
        "answer_schema": answer_schema(setting, &listed),
    }))
}

fn answer_schema(setting: &Setting<'_>, ids: &[&String]) -> Value {
    let mut schema: Value = serde_json::from_str(ANSWER_JSON_SCHEMA).unwrap_or_default();
    let properties = &mut schema["properties"];
    properties["motion_sha256"] = match setting.motion_sha256 {
        Some(sha256) => json!({"const": sha256}),
        None => json!({"type": "null"}),
    };
    properties["revision"]["const"] = json!(setting.reference.revision);
    if !ids.is_empty() {
        properties["tracks"]["items"]["properties"]["target"]["enum"] = json!(ids);
        properties["observations"]["items"]["properties"]["element_id"]["enum"] = json!(ids);
    }
    schema
}

fn check_previous(setting: &Setting<'_>) -> Result<(), MotionError> {
    let Some(previous) = setting.previous else {
        return Ok(());
    };
    let wrong = if previous.schema != RECORD_SCHEMA || previous.schema_version != SCHEMA_VERSION {
        "is not a motion fit record of this version"
    } else if previous.asset_sha256 != setting.asset_sha256 {
        "is of another asset"
    } else if previous.reference.revision != setting.reference.revision {
        "is of another reference video"
    } else if previous.reference.view != *setting.view {
        "was measured with another start or crop"
    } else if previous.by != setting.goal.by {
        "was measured by something else"
    } else if previous.state != setting.motion.state(setting.state)?.0 {
        "is of another state"
    } else {
        return Ok(());
    };
    Err(invalid(format!("the previous record {wrong}")))
}

/// An element that turns and scales about its middle.
fn centred() -> Binding {
    Binding {
        origin: Origin::Keyword(OriginKeyword::Center),
        label: None,
    }
}

/// `motion` with the tracks of `answer`.
fn apply(setting: &Setting<'_>, answer: &FitAnswer) -> Result<Motion, MotionError> {
    if answer.schema != ANSWER_SCHEMA || answer.schema_version != SCHEMA_VERSION {
        return Err(invalid(format!(
            "the answer is not {ANSWER_SCHEMA} {SCHEMA_VERSION}"
        )));
    }
    if answer.motion_sha256.as_deref() != setting.motion_sha256 {
        return Err(invalid("the answer is about another motion"));
    }
    if answer.revision != setting.reference.revision {
        return Err(invalid("the answer is about another reference video"));
    }
    let ids = movable(setting.asset)?;
    let mut motion = setting.motion.clone();
    let name = motion.state(setting.state)?.0.to_owned();
    let mut seen = BTreeSet::new();
    for track in &answer.tracks {
        if !ids.contains(&track.target) {
            return Err(invalid(format!(
                "the asset has no element {:?} that can move",
                track.target
            )));
        }
        if !seen.insert((&track.target, track.property)) {
            return Err(invalid(format!(
                "{} of {} is answered twice",
                track.property.name(),
                track.target
            )));
        }
        let Some(state) = motion.states.get_mut(&name) else {
            continue;
        };
        state
            .tracks
            .retain(|old| old.target != track.target || old.property != track.property);
        if track.keyframes.is_empty() {
            continue;
        }
        state.tracks.push(Track {
            target: track.target.clone(),
            property: track.property,
            keyframes: track
                .keyframes
                .iter()
                .map(|key| Keyframe {
                    time: key.time,
                    value: match track.property {
                        Property::Rotate | Property::Opacity => KeyValue::Number(key.value[0]),
                        Property::Translate | Property::Scale => KeyValue::Pair(key.value),
                    },
                    easing: Easing::Named(key.easing),
                })
                .collect(),
        });
        motion
            .bindings
            .entry(track.target.clone())
            .or_insert_with(centred);
    }
    Ok(motion)
}

/// The observations so far with those of `answer`, each at its own frame.
fn observations(
    setting: &Setting<'_>,
    answer: Option<&FitAnswer>,
) -> Result<Vec<Observation>, MotionError> {
    let mut all: Vec<Observation> = setting
        .previous
        .map(|fit| fit.observations.clone())
        .unwrap_or_default();
    let ids = movable(setting.asset)?;
    for seen in answer.iter().flat_map(|answer| &answer.observations) {
        let frame = setting
            .reference
            .frames
            .iter()
            .find(|frame| (frame.seconds - seen.seconds).abs() < 0.000_5)
            .ok_or_else(|| {
                invalid(format!(
                    "{} was observed at {} s, where no reference frame is",
                    seen.element_id, seen.seconds
                ))
            })?;
        if !ids.contains(&seen.element_id) {
            return Err(invalid(format!(
                "the asset has no element {:?} that can move",
                seen.element_id
            )));
        }
        if !seen.center.iter().all(|v| (0.0..=1.0).contains(v)) {
            return Err(invalid(format!(
                "{} was observed outside the frame at {} s",
                seen.element_id, seen.seconds
            )));
        }
        all.retain(|old| old.element_id != seen.element_id || old.seconds != frame.seconds);
        all.push(Observation {
            seconds: frame.seconds,
            ..seen.clone()
        });
    }
    if all.len() > MAX_OBSERVATIONS {
        return Err(MotionError::Limit(format!(
            "at most {MAX_OBSERVATIONS} observations are kept"
        )));
    }
    all.sort_by(|a, b| {
        a.seconds
            .total_cmp(&b.seconds)
            .then(a.element_id.cmp(&b.element_id))
    });
    Ok(all)
}

fn frame_name(seconds: f64) -> String {
    format!("drawn-{seconds:.3}s.png")
}

/// Puts the tracks of `answer` into the motion, if there is one, and measures
/// the motion against every reference frame that falls into it.
///
/// # Errors
///
/// When the answer or the previous record is about something else, the motion
/// it makes is not valid for the asset, or nothing can be compared.
pub fn fit(
    setting: &Setting<'_>,
    answer: Option<&FitAnswer>,
    cancel: &Cancel,
) -> Result<Fitted, MotionError> {
    check_view(setting.view, setting.goal)?;
    check_previous(setting)?;
    let mut motion = match answer {
        Some(answer) => apply(setting, answer)?,
        None => setting.motion.clone(),
    };
    if motion.bindings.is_empty() {
        // One that stands still, yet a motion binds what it could move.
        for id in movable(setting.asset)?
            .into_iter()
            .take(MAX_LISTED_ELEMENTS)
        {
            motion.bindings.insert(id, centred());
        }
    }
    let validation = validate(&motion, setting.asset, setting.limits);
    if !validation.ok() {
        return Err(invalid(format!(
            "the motion is not valid for the asset: {}",
            validation.summary()
        )));
    }
    let seen = observations(setting, answer)?;
    let (state, now) = motion.state(setting.state)?;
    let (state, duration, looping) = (state.to_owned(), now.duration, now.looping);
    let start = setting.view.start_seconds;
    let frames: Vec<_> = setting
        .reference
        .frames
        .iter()
        .filter(|frame| {
            let at = frame.seconds - start;
            // A looping state shows its start again at its end.
            at >= -1e-6 && (at < duration - 1e-6 || (!looping && at <= duration + 1e-6))
        })
        .collect();
    if frames.is_empty() {
        return Err(invalid(format!(
            "no reference frame falls into the {duration} s of the motion from {start} s"
        )));
    }

    let mut notes = Vec::new();
    let mut times = Vec::new();
    let mut pictures = Vec::new();
    let options = FrameOptions {
        state: Some(state.clone()),
        times: frames
            .iter()
            .map(|frame| (frame.seconds - start).clamp(0.0, duration))
            .collect(),
        ..Default::default()
    };
    let report = render_frames(
        &motion,
        setting.asset,
        &options,
        setting.limits,
        cancel,
        |drawn| {
            let frame = frames[drawn.index];
            let bad = |why: String| MotionError::Render(format!("{} s: {why}", frame.seconds));
            let reference = crate::similarity::decode_reference(&frame.png).map_err(bad)?;
            let (width, height) = (f64::from(reference.width()), f64::from(reference.height()));
            let [x, y, w, h] = setting.view.crop;
            let reference = image::imageops::crop_imm(
                &reference,
                (x * width).round() as u32,
                (y * height).round() as u32,
                ((w * width).round() as u32).max(1),
                ((h * height).round() as u32).max(1),
            )
            .to_image();
            let own = crate::similarity::decode_reference(&drawn.png).map_err(bad)?;
            let similar = crate::similarity::compare(&own, &reference)
                .ok_or_else(|| bad("there is nothing to compare".into()))?;
            for note in similar.notes {
                super::push_note(&mut notes, note.to_string());
            }
            let here: Vec<&Observation> = seen
                .iter()
                .filter(|one| one.seconds == frame.seconds)
                .collect();
            let (places, size) = centres(&drawn.svg, here.iter().map(|one| &one.element_id))?;
            let diagonal = size[0].hypot(size[1]);
            let offsets: Vec<Offset> = here
                .iter()
                .map(|one| {
                    let observed = [
                        (one.center[0] - x) / w * size[0],
                        (one.center[1] - y) / h * size[1],
                    ];
                    let place = places
                        .get(&one.element_id)
                        .map(|p| [p[0] * size[0], p[1] * size[1]]);
                    Offset {
                        element_id: one.element_id.clone(),
                        observed: observed.map(round6),
                        drawn: place.map(|p| p.map(round6)),
                        // One that is seen but not drawn is as wrong as can be.
                        distance: place.map_or(1.0, |p| {
                            round6((p[0] - observed[0]).hypot(p[1] - observed[1]) / diagonal)
                        }),
                    }
                })
                .collect();
            let structure = round6(similar.structure);
            let error = match setting.goal.by {
                By::Picture => Some(round6((1.0 - structure).max(0.0))),
                By::Position if offsets.is_empty() => None,
                By::Position => Some(round6(
                    offsets.iter().map(|one| one.distance).sum::<f64>() / offsets.len() as f64,
                )),
            };
            times.push(TimeFit {
                seconds: frame.seconds,
                motion_seconds: round6(drawn.seconds),
                frame_sha256: frame.sha256.clone(),
                structure,
                offsets,
                error,
            });
            pictures.push(drawn.png);
            Ok(())
        },
    )?;
    for note in report.notes {
        super::push_note(&mut notes, note);
    }

    let errors: Vec<f64> = times.iter().filter_map(|time| time.error).collect();
    if errors.is_empty() {
        return Err(invalid(
            "comparing by position needs an observation at a reference frame of the motion",
        ));
    }
    let error = round6(errors.iter().sum::<f64>() / errors.len() as f64);
    let mut order: Vec<usize> = (0..times.len())
        .filter(|&index| times[index].error.is_some_and(|e| e > setting.goal.within))
        .collect();
    order.sort_by(|&a, &b| {
        times[b]
            .error
            .unwrap_or_default()
            .total_cmp(&times[a].error.unwrap_or_default())
    });
    order.truncate(MAX_WORST);
    let drawn = order
        .iter()
        .map(|&index| {
            (
                frame_name(times[index].seconds),
                std::mem::take(&mut pictures[index]),
            )
        })
        .collect();
    let worst: Vec<f64> = order.iter().map(|&index| times[index].seconds).collect();

    let text = motion.to_json();
    let motion_sha256 = sha256_hex(text.as_bytes());
    let mut history = setting
        .previous
        .map(|fit| fit.history.clone())
        .unwrap_or_default();
    let round = history.last().map_or_else(
        || usize::from(answer.is_some()),
        |last: &Round| last.round + 1,
    );
    history.push(Round {
        round,
        motion_sha256: motion_sha256.clone(),
        error,
    });
    let best = history
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| a.error.total_cmp(&b.error))
        .map_or(0, |(index, _)| index);
    let stop = if error <= setting.goal.within {
        Some("within")
    } else if round >= setting.goal.max_rounds {
        Some("max_rounds")
    } else if history.len() - 1 - best >= PATIENCE {
        Some("no_improvement")
    } else {
        None
    };
    if setting.goal.by == By::Position {
        notes.push(
            "the places in the video are as a model saw them; docsvg did not measure them".into(),
        );
    }
    let record = Fit {
        schema: RECORD_SCHEMA.into(),
        schema_version: SCHEMA_VERSION.into(),
        round,
        reference: ReferenceUsed {
            video_id: setting.reference.video_id.clone(),
            revision: setting.reference.revision.clone(),
            view: setting.view.clone(),
            frames_outside: setting.reference.frames.len() - frames.len(),
        },
        asset_sha256: setting.asset_sha256.into(),
        motion_sha256,
        state,
        origin: answer
            .map(|answer| answer.origin.clone())
            .unwrap_or_default(),
        by: setting.goal.by,
        error,
        within: setting.goal.within,
        worst,
        times,
        observations: seen,
        best_round: history[best].round,
        history,
        stop: stop.map(Into::into),
        notes,
    };
    let annotations = annotate(setting, &record, &text, duration)?;
    Ok(Fitted {
        motion,
        record,
        frames: drawn,
        annotations,
    })
}

/// The worst seconds as annotations of the motion, as `docsvg motion
/// findings` would write them.
fn annotate(
    setting: &Setting<'_>,
    record: &Fit,
    motion: &str,
    duration: f64,
) -> Result<AnnotationSet, MotionError> {
    let source = VideoSource::open(
        setting.asset.as_bytes(),
        Some(motion.as_bytes()),
        Some(&record.state),
        setting.limits,
    )?;
    let mut set = empty_set(&source);
    let worst: Vec<Annotation> = record
        .worst
        .iter()
        .filter_map(|at| record.times.iter().find(|time| time.seconds == *at))
        .enumerate()
        .map(|(index, time)| {
            // An interval has a length, and the last frame is at the end.
            let end = (time.motion_seconds + 0.1).min(duration);
            Annotation {
                schema_version: crate::sdk::SCHEMA_VERSION.into(),
                id: format!("apart-{}", index + 1),
                target: Target {
                    document_id: set.document_id.clone(),
                    source_sha256: set.source_sha256.clone(),
                    rendition_id: set.rendition_id.clone(),
                    page_id: PAGE_ID.into(),
                    selectors: vec![Selector::TimeRange(TimeRangeSelector {
                        start: time.motion_seconds.min((end - 0.1).max(0.0)),
                        end,
                    })],
                },
                body: Body {
                    kind: "comment".into(),
                    label: Some("apart".into()),
                    comment: Some(format!(
                        "The motion is {} from the reference at {} s of the video.",
                        time.error.unwrap_or_default(),
                        time.seconds
                    )),
                    value: Some(json!({
                        "time_basis": "source_seconds",
                        "round": record.round,
                        "by": record.by,
                        "reference_seconds": time.seconds,
                        "reference_frame_sha256": time.frame_sha256,
                        "structure": time.structure,
                        "offsets": time.offsets,
                    })),
                    taxonomy: None,
                },
                origin: annotation::Origin {
                    origin_type: annotation::OriginType::Rule,
                    ..annotation::Origin::manual("docsvg motion fit")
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
            }
        })
        .collect();
    if !worst.is_empty() {
        let _ = annotation::merge_candidates(&mut set, worst, 0);
    }
    Ok(set)
}
