//! Offline measures: round trips, references kept, agreement between the
//! overlay and the policy picture, conflicts caught, timings by size,
//! reproducibility, and run summaries that keep conditions, simulation and
//! real runs, task and subtask completion apart.
//!
//! None of these is a robot success rate. Timings are measured on the
//! machine that runs them and are a baseline, not a target.

use std::collections::BTreeMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::model::{PrimitiveKind, RobotSketch};
use super::policy::{ActionSketcherLiberoAdapter, PolicyAdapter, PolicyProfile, PolicyRequest};
use super::render::{DisplayProfile, render};
use super::replay::ReplayReport;
use super::svg_import::import_svg;
use super::transform::{Target, canonical_points, round_trip_error};
use super::validate::{ValidateOptions, validate};
use crate::sdk::geometry::{apply, invert};

/// What survives a JSON and an SVG round trip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundTrip {
    pub json_identical: bool,
    pub svg_identical: bool,
    pub ids_kept: bool,
    pub source_hash_kept: bool,
    pub revision_kept: bool,
    pub provenance_kept: bool,
    /// Largest canonical → view → canonical error, in the sketch's unit.
    pub view_round_trip_error: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_round_trip_error: Option<f64>,
}

/// Exports `sketch` as JSON and as the overlay SVG, reads both back and
/// compares.
#[must_use]
pub fn round_trip(sketch: &RobotSketch) -> RoundTrip {
    let json = sketch.to_json().ok();
    let from_json: Option<RobotSketch> = json
        .as_deref()
        .and_then(|text| super::parse_sketch(text).ok());
    let from_svg = render(sketch, &DisplayProfile::default())
        .ok()
        .and_then(|bundle| import_svg(bundle.svg.as_bytes(), None, None).ok())
        .map(|read| read.sketch);
    let ids = |s: &RobotSketch| {
        s.primitives
            .iter()
            .map(|p| p.id.clone())
            .collect::<Vec<_>>()
    };
    let both = [from_json.as_ref(), from_svg.as_ref()];
    let all = |check: &dyn Fn(&RobotSketch) -> bool| both.iter().all(|s| s.is_some_and(check));
    RoundTrip {
        json_identical: from_json.as_ref() == Some(sketch),
        svg_identical: from_svg.as_ref() == Some(sketch),
        ids_kept: all(&|s| ids(s) == ids(sketch)),
        source_hash_kept: all(&|s| s.source.content_hash == sketch.source.content_hash),
        revision_kept: all(&|s| s.plan_revision == sketch.plan_revision),
        provenance_kept: all(&|s| s.provenance == sketch.provenance),
        view_round_trip_error: round_trip_error(sketch, Target::View, None)
            .unwrap_or(f64::INFINITY),
        device_round_trip_error: sketch
            .display
            .viewport
            .as_ref()
            .and_then(|_| round_trip_error(sketch, Target::Device, None).ok()),
    }
}

/// How many references (arrow ends, cue centres, relation ends, intent
/// targets) resolve in `after`, of those that resolved in `before`.
#[must_use]
pub fn references_kept(before: &RobotSketch, after: &RobotSketch) -> (usize, usize) {
    fn references(sketch: &RobotSketch) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for p in &sketch.primitives {
            for target in [&p.from_point_id, &p.to_point_id, &p.center_point_id]
                .into_iter()
                .flatten()
            {
                out.push((p.id.clone(), target.clone()));
            }
        }
        for r in &sketch.relations {
            out.push((r.id.clone(), r.from.clone()));
            out.push((r.id.clone(), r.to.clone()));
        }
        if let Some(intent) = &sketch.intent {
            for target in [&intent.target_ref, &intent.destination_ref]
                .into_iter()
                .flatten()
            {
                out.push(("intent".into(), target.clone()));
            }
        }
        out
    }
    let resolves = |sketch: &RobotSketch, target: &str| sketch.primitive(target).is_some();
    let had: Vec<_> = references(before)
        .into_iter()
        .filter(|(_, target)| resolves(before, target))
        .collect();
    let now = references(after);
    let kept = had
        .iter()
        .filter(|reference| now.contains(reference) && resolves(after, &reference.1))
        .count();
    (kept, had.len())
}

/// The largest distance, in canonical pixels, between a primitive's
/// canonical points and the same points as encoded for the policy and
/// taken back: how far the policy picture's coordinates are from the
/// overlay's.
///
/// # Errors
///
/// When the sketch cannot be encoded for the profile.
pub fn display_policy_agreement(
    sketch: &RobotSketch,
    profile: &PolicyProfile,
) -> Result<f64, String> {
    let adapter = ActionSketcherLiberoAdapter::new(profile.clone());
    let request = PolicyRequest::for_sketch(sketch, "agreement");
    let bundle = adapter.encode(sketch, &request).map_err(|issues| {
        issues
            .iter()
            .map(|i| i.code.clone())
            .collect::<Vec<_>>()
            .join(", ")
    })?;
    let matrix = profile.image_to_policy(sketch.observation.width, sketch.observation.height)?;
    let back = invert(matrix).ok_or("the raster fit cannot be inverted")?;
    let mut encoded: BTreeMap<&str, Vec<[f64; 2]>> = BTreeMap::new();
    let pair = |v: &Value| {
        [
            v[0].as_f64().unwrap_or(f64::NAN),
            v[1].as_f64().unwrap_or(f64::NAN),
        ]
    };
    for (key, list) in bundle.answer.as_object().into_iter().flatten() {
        for item in list.as_array().into_iter().flatten() {
            let points: Vec<[f64; 2]> = match key.as_str() {
                "bbox" => vec![
                    [
                        item[0].as_f64().unwrap_or(f64::NAN),
                        item[1].as_f64().unwrap_or(f64::NAN),
                    ],
                    [
                        item[2].as_f64().unwrap_or(f64::NAN),
                        item[3].as_f64().unwrap_or(f64::NAN),
                    ],
                ],
                "arrow" => vec![pair(&item[0]), pair(&item[1])],
                _ => vec![pair(item)],
            };
            encoded
                .entry(key.as_str())
                .or_default()
                .extend(points.into_iter().map(|p| apply(back, p)));
        }
    }
    let mut worst: f64 = 0.0;
    let mut cursor: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, kind, points) in canonical_points(sketch) {
        let (key, used): (&str, Vec<[f64; 2]>) = match kind {
            PrimitiveKind::Box => ("bbox", vec![points[0], points[2]]),
            PrimitiveKind::Point => ("point", points),
            PrimitiveKind::TranslationArrow => ("arrow", points),
            PrimitiveKind::RotationCue => ("rotation_x_cw", points),
            PrimitiveKind::Path => continue,
        };
        let start = cursor.entry(key).or_default();
        let list = encoded.get(key).cloned().unwrap_or_default();
        for (offset, point) in used.iter().enumerate() {
            let Some(other) = list.get(*start + offset) else {
                return Err(format!("{key} was not encoded"));
            };
            worst = worst.max((other[0] - point[0]).hypot(other[1] - point[1]));
        }
        *start += used.len();
    }
    Ok(worst)
}

/// Conflicts and stale results a replay caught, against those it expected.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictDetection {
    pub expected: usize,
    pub detected: usize,
}

/// Codes that mean a stale or conflicting input was caught.
pub const CONFLICT_CODES: &[&str] = &[
    "revision_conflict",
    "hash_conflict",
    "stale_plan",
    "stale_observation",
    "session_mismatch",
    "conflict",
    "late_result_discarded",
    "calibration_changed",
    "superseded",
    "stale",
];

#[must_use]
pub fn conflict_detection(report: &ReplayReport) -> ConflictDetection {
    let mut expected = 0;
    let mut detected = 0;
    for step in &report.steps {
        for code in step
            .expected
            .iter()
            .filter(|c| CONFLICT_CODES.contains(&c.as_str()))
        {
            expected += 1;
            if step.outcome.contains(code) {
                detected += 1;
            }
        }
    }
    ConflictDetection { expected, detected }
}

/// Timings of one size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScaleTiming {
    pub primitives: usize,
    pub runs: usize,
    pub validate_p50_us: f64,
    pub validate_p95_us: f64,
    pub render_p50_us: f64,
    pub render_p95_us: f64,
    pub import_p50_us: f64,
    pub import_p95_us: f64,
}

fn percentile(sorted: &[f64], fraction: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = ((sorted.len() - 1) as f64 * fraction).round() as usize;
    sorted[rank.min(sorted.len() - 1)]
}

/// `sketch` with `count` points spread over its image (a synthetic load).
#[must_use]
pub fn scaled(sketch: &RobotSketch, count: usize) -> RobotSketch {
    let mut out = sketch.clone();
    out.primitives = (0..count)
        .map(|index| {
            let columns = (count as f64).sqrt().ceil().max(1.0) as usize;
            let (column, row) = (index % columns, index / columns);
            let x = (column as f64 + 0.5) * sketch.observation.width / columns as f64;
            let y = (row as f64 + 0.5) * sketch.observation.height / columns as f64;
            super::model::Primitive::point(format!("p{index}"), [x, y])
        })
        .collect();
    out.relations.clear();
    out.intent = None;
    out
}

/// p50 and p95 of validate, render and import at each size, `runs` times.
#[must_use]
pub fn timings(sketch: &RobotSketch, sizes: &[usize], runs: usize) -> Vec<ScaleTiming> {
    sizes
        .iter()
        .map(|&size| {
            let load = scaled(sketch, size);
            let svg = render(&load, &DisplayProfile::default())
                .map(|b| b.svg)
                .unwrap_or_default();
            let measure = |work: &dyn Fn()| {
                let mut times: Vec<f64> = (0..runs.max(1))
                    .map(|_| {
                        let start = Instant::now();
                        work();
                        start.elapsed().as_secs_f64() * 1e6
                    })
                    .collect();
                times.sort_by(f64::total_cmp);
                (percentile(&times, 0.5), percentile(&times, 0.95))
            };
            let validate_t = measure(&|| {
                let _ = validate(&load, &ValidateOptions::default());
            });
            let render_t = measure(&|| {
                let _ = render(&load, &DisplayProfile::default());
            });
            let import_t = measure(&|| {
                let _ = import_svg(svg.as_bytes(), None, None);
            });
            ScaleTiming {
                primitives: size,
                runs: runs.max(1),
                validate_p50_us: validate_t.0,
                validate_p95_us: validate_t.1,
                render_p50_us: render_t.0,
                render_p95_us: render_t.1,
                import_p50_us: import_t.0,
                import_p95_us: import_t.1,
            }
        })
        .collect()
}

/// Whether drawing the same sketch twice gives the same bytes.
#[must_use]
pub fn reproducible(sketch: &RobotSketch, profile: &PolicyProfile) -> bool {
    let overlay = || {
        render(sketch, &DisplayProfile::default())
            .map(|b| b.svg)
            .ok()
    };
    let raster = || {
        super::render::policy_raster(sketch, profile, None)
            .map(|r| r.svg)
            .ok()
    };
    overlay().is_some() && overlay() == overlay() && raster() == raster()
}

/// How a comparison run was conditioned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Condition {
    TextOnly,
    BoxOnly,
    FullSketch,
    FullSketchCorrected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunEnvironment {
    /// A user-interface study without a robot.
    UiOnly,
    Simulation,
    Real,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FailureCategory {
    Grounding,
    ModeSwitch,
    PolicyAction,
    Projection,
    Transport,
}

/// One run of a comparison, as an external harness recorded it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunRecord {
    pub run_id: String,
    pub task_id: String,
    pub condition: Condition,
    pub environment: RunEnvironment,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_completed: Option<bool>,
    #[serde(default)]
    pub subtasks_completed: u32,
    #[serde(default)]
    pub subtasks_total: u32,
    #[serde(default)]
    pub interventions: u32,
    #[serde(default)]
    pub operator_seconds: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<FailureCategory>,
}

/// One group of a summary: one condition in one environment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunGroup {
    pub condition: Condition,
    pub environment: RunEnvironment,
    pub runs: usize,
    /// Task completion over runs that judged it; absent when none did
    /// (UI studies).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_completion: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtask_completion: Option<f64>,
    pub interventions: u32,
    pub operator_seconds: f64,
    pub failures: BTreeMap<String, usize>,
}

/// Summarises runs by condition and environment. Simulation and real runs
/// are never pooled, and task and subtask completion stay separate.
#[must_use]
pub fn summarize_runs(records: &[RunRecord]) -> Vec<RunGroup> {
    let mut groups: BTreeMap<(Condition, RunEnvironment), Vec<&RunRecord>> = BTreeMap::new();
    for record in records {
        groups
            .entry((record.condition, record.environment))
            .or_default()
            .push(record);
    }
    groups
        .into_iter()
        .map(|((condition, environment), runs)| {
            let judged: Vec<bool> = runs.iter().filter_map(|r| r.task_completed).collect();
            let (done, total) = runs.iter().fold((0u32, 0u32), |(d, t), r| {
                (d + r.subtasks_completed, t + r.subtasks_total)
            });
            let mut failures = BTreeMap::new();
            for run in &runs {
                if let Some(category) = run.failure {
                    let name = serde_json::to_value(category)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_string))
                        .unwrap_or_default();
                    *failures.entry(name).or_insert(0) += 1;
                }
            }
            RunGroup {
                condition,
                environment,
                runs: runs.len(),
                task_completion: (!judged.is_empty())
                    .then(|| judged.iter().filter(|d| **d).count() as f64 / judged.len() as f64),
                subtask_completion: (total > 0).then(|| f64::from(done) / f64::from(total)),
                interventions: runs.iter().map(|r| r.interventions).sum(),
                operator_seconds: runs.iter().map(|r| r.operator_seconds).sum(),
                failures,
            }
        })
        .collect()
}
