//! A recorded run and a simulated one at the same seconds.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

use base64::Engine;

use super::examine::{Frames, Setting};
use super::model::{Alignment, Comparison, Failure, Pair, RecordedSide, SimulatedSide};
use super::recording::Recording;
use super::{MAX_PAIRS, Refusal, micro, refusal};
use crate::counterexample::{Dataset, Pen, Prepared, insert, number};
use crate::ir::Matrix;
use crate::motion::video::{FrameRequest, ReadRequest, Size, VideoLimits, VideoSource};
use crate::motion::{
    AssetRef, Binding, Cancel, Easing, KeyValue, Keyframe, Limits, Motion, Origin, Property, Track,
};
use crate::robotlog::PoseRecord;
use crate::sdk::geometry::apply;
use crate::sdk::manifest::sha256_hex;
use crate::simtest::{
    Contract, ModelKind, Pose, TestResult, TraceRecord, YAxis, overlay, parse_contract, read_trace,
};
use crate::spatial::plan::Plan;
use crate::xml_escape::single_line as escape;

/// The element the motion moves.
const ROBOT: &str = "docsvg-simulated-robot";
const STATE: &str = "run";
/// Width of a simulated frame, in pixels.
const WIDTH: u32 = 640;
/// Most samples kept as keyframes of one property.
const MAX_KEYS: usize = 5_000;

/// The recorded positions on the contract's frame.
pub(super) struct Places {
    frame: String,
    to_drawing: Matrix,
    scale: f64,
    up: bool,
}

impl Places {
    /// Opens the calibrated map the poses were recorded on.
    pub fn open(map: &Path, prepared: &Prepared, recording: &Recording) -> Result<Self, Refusal> {
        let bad = |message: String| refusal("invalid_map", Some("map"), message);
        let plan = Plan::open(map).map_err(|problem| bad(problem.to_string()))?;
        if plan.manifest.source.sha256 != prepared.scene.drawing_sha256 {
            return Err(refusal(
                "stale_map",
                Some("map"),
                format!(
                    "the map was made from drawing {}, the specification's is {}",
                    plan.manifest.source.sha256, prepared.scene.drawing_sha256
                ),
            ));
        }
        let frame = plan
            .manifest
            .frame
            .frame_id
            .trim_start_matches('/')
            .to_owned();
        if let Some(other) = recording
            .frames
            .iter()
            .filter_map(|f| f.pose.as_ref())
            .find(|pose| pose.frame_id != frame)
        {
            return Err(refusal(
                "frame_mismatch",
                Some("map"),
                format!(
                    "the poses are in frame {:?} and the map in {frame:?}",
                    other.frame_id
                ),
            ));
        }
        Ok(Self {
            frame,
            to_drawing: plan
                .manifest
                .frame
                .map_to_drawing
                .ok_or_else(|| bad("the map has no transform back to the drawing".into()))?,
            scale: prepared.scene.scale,
            up: prepared.base.frame.y_axis == YAxis::Up,
        })
    }

    /// A recorded pose in the contract's frame.
    pub fn place(&self, pose: &PoseRecord) -> Option<[f64; 2]> {
        if pose.frame_id != self.frame {
            return None;
        }
        let [x, y] = apply(self.to_drawing, [pose.x, pose.y]);
        let y = if self.up { -y } else { y };
        Some([micro(x * self.scale), micro(y * self.scale)])
    }
}

/// A sample of the simulated run.
#[derive(Clone)]
pub(super) struct Sample {
    pub t: f64,
    pub pose: Pose,
    state: String,
}

/// The simulated run at `t`: between two samples as the motion draws it.
fn at(samples: &[Sample], t: f64) -> ([f64; 2], &str) {
    let after = samples.partition_point(|sample| sample.t <= t);
    let before = &samples[after.saturating_sub(1)];
    let place = |pose: &Pose| [pose.x, pose.y];
    let from = place(&before.pose);
    let Some(next) = samples.get(after).filter(|next| next.t > before.t) else {
        return (from, &before.state);
    };
    let part = ((t - before.t) / (next.t - before.t)).clamp(0.0, 1.0);
    let to = place(&next.pose);
    (
        [
            from[0] + (to[0] - from[0]) * part,
            from[1] + (to[1] - from[1]) * part,
        ],
        &before.state,
    )
}

/// The still scene of a case with the robot where it starts.
fn scene(
    contract: &Contract,
    result: &TestResult,
    drawing: &[u8],
    start: &Pose,
) -> crate::Result<(String, [f64; 2])> {
    // No verdict or event: a frame shows what is known at its second.
    let mut result = result.clone();
    result.assertions.clear();
    result.events.clear();
    let still = overlay(contract, &result, None, drawing)?;
    let pen = Pen::new(&still, contract)?;
    let [x, y] = pen.user([start.x, start.y]);
    let radius = pen.stroke * 7.0;
    let mut group = format!(
        "  <g id=\"{ROBOT}\"><circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"#0969da\" stroke=\"#ffffff\" stroke-width=\"{}\"/>",
        number(x),
        number(y),
        number(radius),
        number(pen.stroke)
    );
    if contract.scenario.model.kind == ModelKind::DifferentialDrive {
        let _ = write!(
            group,
            "<path d=\"M{} {}h{}\" stroke=\"#ffffff\" stroke-width=\"{}\"/>",
            number(x),
            number(y),
            number(radius),
            number(pen.stroke * 1.5)
        );
    }
    group.push_str("</g>\n");
    Ok((insert(&still, &group)?, [x, y]))
}

/// The simulated run as a motion of the scene's robot.
fn motion(
    contract: &Contract,
    scene: &str,
    origin: [f64; 2],
    samples: &[Sample],
    duration: f64,
    pen: &Pen,
) -> Motion {
    let mut motion = Motion::new(STATE, duration, false);
    motion.asset = Some(AssetRef {
        href: Some("scene.svg".into()),
        sha256: Some(sha256_hex(scene.as_bytes())),
    });
    motion.bindings.insert(
        ROBOT.into(),
        Binding {
            origin: Origin::Point(origin),
            label: Some("the simulated robot".into()),
        },
    );
    let stride = samples.len().div_ceil(MAX_KEYS).max(1);
    let kept: Vec<&Sample> = samples
        .iter()
        .enumerate()
        .filter(|(index, _)| index % stride == 0 || index + 1 == samples.len())
        .map(|(_, sample)| sample)
        .collect();
    let track = |property, value: &dyn Fn(&Sample) -> KeyValue| {
        let mut keyframes: Vec<Keyframe> = Vec::new();
        for sample in &kept {
            let time = micro(sample.t);
            if keyframes.last().is_some_and(|last| last.time >= time) || time > duration {
                continue;
            }
            keyframes.push(Keyframe {
                time,
                value: value(sample),
                easing: Easing::default(),
            });
        }
        Track {
            target: ROBOT.into(),
            property,
            keyframes,
        }
    };
    let mut tracks = vec![track(Property::Translate, &|sample| {
        let [x, y] = pen.user([sample.pose.x, sample.pose.y]);
        KeyValue::Pair([micro(x - origin[0]), micro(y - origin[1])])
    })];
    if contract.scenario.model.kind == ModelKind::DifferentialDrive {
        let sign = if contract.frame.y_axis == YAxis::Up {
            -1.0
        } else {
            1.0
        };
        tracks.push(track(Property::Rotate, &|sample| {
            KeyValue::Number(micro(sign * sample.pose.heading.to_degrees()))
        }));
    }
    if let Some(state) = motion.states.get_mut(STATE) {
        state.tracks = tracks;
    }
    motion
}

/// When the case fails what the recording fails: the first of them.
fn failure_time(result: &TestResult, observed: &[String]) -> Option<f64> {
    result
        .assertions
        .iter()
        .filter(|a| observed.contains(&a.id))
        .filter_map(|a| a.evidence.at.as_ref().map(|at| at.t))
        .min_by(f64::total_cmp)
}

/// Lays the reproducing case `case` beside the recording, or says why it
/// cannot. Also returns the simulated path, for the overlay.
#[allow(clippy::too_many_arguments)]
pub(super) fn compare(
    setting: &Setting,
    failure: &Failure,
    dataset: &Dataset,
    case: &str,
    places: Option<&Places>,
    folder: &str,
    frames: &mut Frames,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(Comparison, Vec<Sample>), String> {
    let text = |name: &str| {
        dataset
            .files
            .get(&format!("cases/{case}/{name}"))
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .ok_or_else(|| format!("{case} has no {name}"))
    };
    let contract = parse_contract(text("contract.json")?).map_err(|r| r.to_string())?;
    let result: TestResult =
        serde_json::from_str(text("result.json")?).map_err(|problem| problem.to_string())?;
    let trace = read_trace(text("trace.jsonl")?)
        .map_err(|_| "the trace of the case does not read back".to_owned())?;
    let mut samples: Vec<Sample> = trace
        .records
        .iter()
        .filter_map(|record| match record {
            TraceRecord::Sample {
                stamp, pose, state, ..
            } => Some(Sample {
                t: stamp.t,
                pose: *pose,
                state: state.clone(),
            }),
            _ => None,
        })
        .collect();
    // A turn past half a circle goes on, not back round between two frames.
    for index in 1..samples.len() {
        let before = samples[index - 1].pose.heading;
        let turns = (samples[index].pose.heading - before) / std::f64::consts::TAU;
        samples[index].pose.heading -= turns.round() * std::f64::consts::TAU;
    }
    let duration = micro(samples.last().map_or(0.0, |sample| sample.t));
    if duration <= 0.0 {
        return Err("the simulated run has no length".into());
    }
    let fails = failure_time(&result, &failure.expectations).unwrap_or(duration);
    let alignment = match setting.start_seconds {
        Some(start) => Alignment {
            basis: "start".into(),
            offset_seconds: micro(start),
            simulated_failure_seconds: micro(fails),
            failure_difference_seconds: Some(micro(failure.at_seconds - start - fails)),
        },
        None => Alignment {
            basis: "failure".into(),
            offset_seconds: micro(failure.at_seconds - fails),
            simulated_failure_seconds: micro(fails),
            failure_difference_seconds: None,
        },
    };

    let (still, origin) = scene(
        &contract,
        &result,
        &setting.inputs.drawing,
        &samples[0].pose,
    )
    .map_err(|problem| problem.to_string())?;
    let pen = Pen::new(&still, &contract).map_err(|problem| problem.to_string())?;
    let moved = motion(&contract, &still, origin, &samples, duration, &pen).to_json();
    let limits = Limits::default();
    let video = VideoSource::open(still.as_bytes(), Some(moved.as_bytes()), None, &limits)
        .map_err(|problem| problem.to_string())?;

    let seconds =
        |index: usize| micro(setting.recording.frames[index].seconds - alignment.offset_seconds);
    let all = setting.recording.frames.len();
    // A video's end is not part of it.
    let mut during: Vec<usize> = (0..all)
        .filter(|index| (0.0..duration).contains(&seconds(*index)))
        .collect();
    if during.is_empty() {
        return Err(format!(
            "no returned frame falls in the simulated run, which is {} to {} s of the recording",
            alignment.offset_seconds,
            micro(alignment.offset_seconds + duration)
        ));
    }
    let outside_run = all - during.len();
    let left_out = during.len().saturating_sub(MAX_PAIRS);
    during.sort_by(|a, b| {
        let away = |index: usize| (seconds(index) - fails).abs();
        away(*a).total_cmp(&away(*b))
    });
    during.truncate(MAX_PAIRS);
    during.sort_unstable();

    let mut pairs = Vec::new();
    let mut sheet = Vec::new();
    for index in during {
        let recorded = &setting.recording.frames[index];
        let t = seconds(index);
        let request = ReadRequest {
            video_id: None,
            start_seconds: t,
            end_seconds: (t + 0.001).min(duration),
            frames: Some(FrameRequest {
                fps: 1.0,
                size: Some(Size {
                    width: Some(WIDTH),
                    height: None,
                }),
                crop: None,
            }),
            audio: false,
        };
        let drawn = video
            .read(&request, &VideoLimits::default(), &Cancel::new())
            .map_err(|problem| format!("the simulated frame at {t} s: {problem}"))?
            .frames
            .into_iter()
            .next()
            .ok_or_else(|| format!("no simulated frame at {t} s"))?;
        let (position, state) = at(&samples, t);
        let name = format!("{folder}/simulated-{:04}-{t:.3}s.png", pairs.len() + 1);
        let place = recorded
            .pose
            .as_ref()
            .and_then(|pose| places.and_then(|places| places.place(pose)));
        let distance_missing = match (&place, &recorded.pose, places) {
            (Some(_), _, _) => None,
            (_, None, _) => Some(
                recorded
                    .pose_missing
                    .clone()
                    .unwrap_or_else(|| "the recording has no positions".into()),
            ),
            (_, _, None) => Some("no calibrated map was given".into()),
            _ => Some("the position is in another frame than the map".into()),
        };
        sheet.push((recorded, drawn.png.clone()));
        files.insert(name.clone(), drawn.png);
        pairs.push(Pair {
            recorded: RecordedSide {
                seconds: recorded.seconds,
                frame: frames.copy(setting.recording, index, files),
                sha256: recorded.sha256.clone(),
                pose: recorded.pose.clone(),
                position: place,
            },
            simulated: SimulatedSide {
                seconds: t,
                frame: name,
                sha256: drawn.sha256,
                position: position.map(micro),
                state: state.to_owned(),
            },
            distance: place.map(|p| micro((p[0] - position[0]).hypot(p[1] - position[1]))),
            distance_missing,
        });
    }
    let unit = contract.frame.unit.name().to_owned();
    let paths = ["scene.svg", "motion.json", "side-by-side.svg"].map(|n| format!("{folder}/{n}"));
    let drawn = side_by_side(&sheet, &pairs, &alignment, &unit);
    let comparison = Comparison {
        alignment,
        scene: paths[0].clone(),
        motion: paths[1].clone(),
        video_id: video.source().video_id(),
        sheet: paths[2].clone(),
        unit,
        pairs,
        outside_run,
        left_out,
        notes: video.metadata(&VideoLimits::default()).notes,
    };
    for (path, bytes) in
        paths
            .into_iter()
            .zip([still.into_bytes(), moved.into_bytes(), drawn.into_bytes()])
    {
        files.insert(path, bytes);
    }
    Ok((comparison, samples))
}

/// Every pair on one sheet, the recording on the left.
fn side_by_side(
    sheet: &[(&super::RecordedFrame, Vec<u8>)],
    pairs: &[Pair],
    alignment: &Alignment,
    unit: &str,
) -> String {
    const SIDE: f64 = 480.0;
    const GAP: f64 = 16.0;
    const LINE: f64 = 22.0;
    let encode = |png: &[u8]| base64::engine::general_purpose::STANDARD.encode(png);
    let shown = |size: [u32; 2]| SIDE * f64::from(size[1]) / f64::from(size[0].max(1));
    let mut rows = String::new();
    let mut y = GAP + LINE * 2.0;
    for ((recorded, png), pair) in sheet.iter().zip(pairs) {
        let size = image::ImageReader::with_format(
            std::io::Cursor::new(png.as_slice()),
            image::ImageFormat::Png,
        )
        .into_dimensions()
        .map_or([1, 1], |(w, h)| [w, h]);
        let height = shown(recorded.size).max(shown(size)).min(SIDE * 2.0);
        let distance = match (&pair.distance, &pair.distance_missing) {
            (Some(distance), _) => format!("{} {unit} apart", number(*distance)),
            (None, why) => format!("distance not known: {}", why.as_deref().unwrap_or("-")),
        };
        let captions = [
            format!("recording {} s", number(pair.recorded.seconds)),
            format!(
                "simulation {} s, {}",
                number(pair.simulated.seconds),
                pair.simulated.state
            ),
        ];
        let _ = writeln!(
            rows,
            "  <g data-recorded-seconds=\"{}\" data-simulated-seconds=\"{}\">",
            pair.recorded.seconds, pair.simulated.seconds
        );
        let _ = writeln!(
            rows,
            "    <text x=\"{}\" y=\"{}\" fill=\"#57606a\">{}</text>",
            number(GAP),
            number(y + LINE * 1.7),
            escape(&distance)
        );
        for (side, (caption, bytes)) in captions
            .iter()
            .zip([recorded.png.as_slice(), png.as_slice()])
            .enumerate()
        {
            let x = GAP + side as f64 * (SIDE + GAP);
            let _ = writeln!(
                rows,
                "    <text x=\"{}\" y=\"{}\">{}</text>\n    <image x=\"{}\" y=\"{}\" width=\"{SIDE}\" height=\"{}\" href=\"data:image/png;base64,{}\"/>",
                number(x),
                number(y + LINE * 0.7),
                escape(caption),
                number(x),
                number(y + LINE * 2.0),
                number(height),
                encode(bytes)
            );
        }
        rows.push_str("  </g>\n");
        y += LINE * 2.0 + height + GAP;
    }
    let width = SIDE * 2.0 + GAP * 3.0;
    let title = if alignment.basis == "start" {
        format!(
            "Second 0 of the simulation is {} s of the recording, as given",
            number(alignment.offset_seconds)
        )
    } else {
        "The two failures are laid on each other, so a difference in timing does not show"
            .to_owned()
    };
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"sans-serif\" font-size=\"14\" fill=\"#1f2328\">\n  <rect width=\"{w}\" height=\"{h}\" fill=\"#ffffff\"/>\n  <text x=\"{GAP}\" y=\"{}\" font-weight=\"bold\">{}</text>\n{rows}</svg>\n",
        number(GAP + LINE * 0.7),
        escape(&title),
        w = number(width),
        h = number(y),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(t: f64, x: f64) -> Sample {
        Sample {
            t,
            pose: Pose {
                x,
                y: 0.0,
                heading: 0.0,
            },
            state: format!("from {t}"),
        }
    }

    #[test]
    fn a_second_between_two_samples_is_between_their_places() {
        let samples = [sample(0.0, 0.0), sample(1.0, 10.0), sample(1.0, 12.0)];
        assert_eq!(at(&samples, 0.0), ([0.0, 0.0], "from 0"));
        assert_eq!(at(&samples, 0.25), ([2.5, 0.0], "from 0"));
        // The last of two samples of one second, and nothing past the end.
        assert_eq!(at(&samples, 1.0).0, [12.0, 0.0]);
        assert_eq!(at(&samples, 9.0).0, [12.0, 0.0]);
    }
}
