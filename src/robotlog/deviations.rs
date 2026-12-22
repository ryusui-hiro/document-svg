//! Where a robot's surroundings differ from the drawing: a model says what
//! and when, and the laser has to agree before it has a place.
//!
//! - **Obstacle**: returns in the direction the model gives, on floor the
//!   map has as free and away from everything it has as occupied.
//! - **Closed door**: returns inside an opening of the drawing.
//! - **Missing**: rays that pass through an obstacle of the drawing and end
//!   behind it, and no more returns from it than that.
//!
//! What the laser does not confirm stays unlocated: it is reported with its
//! words and never becomes an annotation, so it cannot reach a map.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::findings::{Answer, Claim, Ground, Sight, View, across_picture, turn};
use super::{LogError, ReadRecord, RobotLog, micro};
use crate::motion::video::FindingsOrigin;
use crate::sdk::DocumentManifest;
use crate::sdk::annotation::{Annotation, AnnotationSet};
use crate::sdk::geometry::apply;
use crate::sdk::selector::{Frame, PolygonSelector, Selector};
use crate::spatial::plan::Plan;
use crate::spatial::update::{DeviationKind, Persistence};
use crate::spatial::{Occupancy, Region, RegionClass};

/// The schema name of [`Deviations`].
pub const DEVIATIONS_SCHEMA: &str = "document-svg/robotlog-deviations";
/// Their JSON Schema, usable in strict structured output.
pub const DEVIATIONS_JSON_SCHEMA: &str =
    include_str!("../../schemas/robotlog-deviations-1.0.schema.json");
/// How far, in metres, a return may be from what the map has and still be
/// taken for it: localisation, calibration and cells together.
pub const TOLERANCE: f64 = 0.15;
/// Fewest returns or rays that say something.
pub const MIN_RETURNS: usize = 3;
/// Returns further apart than this, in metres, are of different things.
const GAP: f64 = 0.4;
/// Floor kept around the returns of an obstacle, in metres.
const MARGIN: f64 = 0.1;
/// Radians added on both sides of the direction a model gives.
const SIDE: f64 = 0.026;

/// One difference a model saw. It has no place: docsvg finds that.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenDeviation {
    pub id: String,
    pub kind: DeviationKind,
    pub persistence: Persistence,
    pub start_seconds: f64,
    pub end_seconds: f64,
    /// The `timestamp_seconds` of the returned frame that shows it best.
    pub frame_seconds: f64,
    pub text: String,
    /// Where it starts and ends across that frame, 0 (left) to 1 (right).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_left: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_right: Option<f64>,
    /// As the model gave it; not a probability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
}

/// A model's comparison of one log with the drawing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deviations {
    pub schema: String,
    pub schema_version: String,
    pub video_id: String,
    pub revision: String,
    #[serde(default)]
    pub origin: FindingsOrigin,
    pub deviations: Vec<SeenDeviation>,
}

/// A difference without a place on the drawing, and why.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Unlocated {
    /// `not_confirmed` when the laser does not agree or cannot be asked,
    /// else as for findings: `invalid`, `duplicate_id`,
    /// `outside_recording`, `not_shown`, `no_pose` or `outside_drawing`.
    pub reason: &'static str,
    pub message: String,
    pub deviation: SeenDeviation,
}

/// What [`locate_deviations`] did.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DeviationsReport {
    pub video_id: String,
    pub revision: String,
    pub located: Vec<String>,
    pub unlocated: Vec<Unlocated>,
    /// Read records of another log or revision, left out.
    pub reads_ignored: usize,
    /// On the drawing, for a person to accept or reject.
    pub annotations: AnnotationSet,
}

/// What the laser confirms.
struct Confirmed {
    /// In metres in the map frame.
    polygon: Vec<[f64; 2]>,
    region: Option<String>,
    returns: usize,
    /// From the camera, in metres.
    distance: f64,
}

/// The smallest rectangle around `points`, `margin` wider on every side.
fn rectangle(points: &[[f64; 2]], margin: f64) -> Vec<[f64; 2]> {
    let mut best: Option<(f64, [f64; 5])> = None;
    // A quarter turn in steps of half a degree covers every rectangle.
    for step in 0..180 {
        let angle = f64::from(step) * std::f64::consts::PI / 360.0;
        let (s, c) = angle.sin_cos();
        let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for [x, y] in points {
            let (u, v) = (c * x + s * y, c * y - s * x);
            bounds = [
                bounds[0].min(u),
                bounds[1].min(v),
                bounds[2].max(u),
                bounds[3].max(v),
            ];
        }
        let size = (bounds[2] - bounds[0] + 2.0 * margin) * (bounds[3] - bounds[1] + 2.0 * margin);
        if best.is_none_or(|(least, _)| size < least - 1e-12) {
            best = Some((size, [angle, bounds[0], bounds[1], bounds[2], bounds[3]]));
        }
    }
    let Some((_, [angle, u0, v0, u1, v1])) = best else {
        return Vec::new();
    };
    let (s, c) = angle.sin_cos();
    [
        (u0 - margin, v0 - margin),
        (u1 + margin, v0 - margin),
        (u1 + margin, v1 + margin),
        (u0 - margin, v1 + margin),
    ]
    .into_iter()
    .map(|(u, v)| [micro(c * u - s * v), micro(s * u + c * v)])
    .collect()
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values.get(values.len() / 2).copied().unwrap_or(0.0)
}

fn obstacle(plan: &Plan, view: &View, sector: &[[f64; 2]]) -> Result<Confirmed, String> {
    let mut free: Vec<[f64; 2]> = sector
        .iter()
        .copied()
        .filter(|p| plan.state(*p) == Some(Occupancy::Free) && !plan.occupied_within(*p, TOLERANCE))
        .collect();
    free.sort_by(|a, b| view.bearing(*a).total_cmp(&view.bearing(*b)));
    // Neighbouring returns near each other are one thing; the nearest such
    // thing is what the camera shows in front.
    let mut things: Vec<Vec<[f64; 2]>> = Vec::new();
    for p in free {
        let near = |thing: &&mut Vec<[f64; 2]>| {
            thing
                .last()
                .is_some_and(|q| (p[0] - q[0]).hypot(p[1] - q[1]) <= GAP)
        };
        match things.iter_mut().find(near) {
            Some(thing) => thing.push(p),
            None => things.push(vec![p]),
        }
    }
    let distance =
        |thing: &Vec<[f64; 2]>| median(thing.iter().map(|p| view.distance(*p)).collect());
    let thing = things
        .into_iter()
        .filter(|thing| thing.len() >= MIN_RETURNS)
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
        .ok_or("the laser meets nothing there that the map does not have")?;
    Ok(Confirmed {
        polygon: rectangle(&thing, MARGIN),
        region: None,
        returns: thing.len(),
        distance: distance(&thing),
    })
}

/// A region's drawn outline on the map.
fn outline(plan: &Plan, region: &Region) -> Vec<[f64; 2]> {
    let Some(matrix) = plan.manifest.frame.drawing_to_map else {
        return Vec::new();
    };
    region
        .contours
        .iter()
        .max_by_key(|contour| contour.points.len())
        .map(|contour| contour.points.iter().map(|p| apply(matrix, *p)).collect())
        .unwrap_or_default()
}

fn most<'a>(plan: &'a Plan, counts: &BTreeMap<String, usize>) -> Option<(&'a Region, usize)> {
    let (id, count) = counts.iter().max_by_key(|(_, count)| **count)?;
    let region = plan.manifest.regions.iter().find(|r| r.id == *id)?;
    (*count >= MIN_RETURNS).then_some((region, *count))
}

fn closed_door(plan: &Plan, view: &View, sector: &[[f64; 2]]) -> Result<Confirmed, String> {
    let mut counts = BTreeMap::new();
    let mut distances = Vec::new();
    for p in sector {
        // A return beside an open door is its frame.
        if plan.occupied_within(*p, TOLERANCE) {
            continue;
        }
        for region in plan.regions_at(RegionClass::Opening, *p, 0.05) {
            *counts.entry(region.id.clone()).or_default() += 1;
            distances.push(view.distance(*p));
        }
    }
    let (region, returns) = most(plan, &counts)
        .ok_or("the laser meets nothing inside an opening of the drawing there")?;
    Ok(Confirmed {
        polygon: outline(plan, region),
        region: Some(region.id.clone()),
        returns,
        distance: median(distances),
    })
}

fn missing(plan: &Plan, view: &View, sector: &[[f64; 2]]) -> Result<Confirmed, String> {
    let mut through: BTreeMap<String, usize> = BTreeMap::new();
    let mut from: BTreeMap<String, usize> = BTreeMap::new();
    for p in sector {
        for region in plan.regions_at(RegionClass::Obstacle, *p, TOLERANCE) {
            *from.entry(region.id.clone()).or_default() += 1;
        }
        let (dx, dy) = (p[0] - view.scanner[0], p[1] - view.scanner[1]);
        let length = dx.hypot(dy);
        let step = (plan.manifest.raster.as_ref().map_or(0.05, |r| r.resolution) / 2.0).max(0.005);
        let mut crossed = HashSet::new();
        for k in 1..((length - TOLERANCE).max(0.0) / step) as usize {
            let part = k as f64 * step / length;
            let at = [view.scanner[0] + dx * part, view.scanner[1] + dy * part];
            // Only where the map really is occupied.
            if plan.state(at) != Some(Occupancy::Occupied) {
                continue;
            }
            for region in plan.regions_at(RegionClass::Obstacle, at, 0.0) {
                crossed.insert(region.id.clone());
            }
        }
        for id in crossed {
            *through.entry(id).or_default() += 1;
        }
    }
    let (region, rays) = most(plan, &through).ok_or(
        "no laser ray passes through an obstacle of the drawing there; walls are not taken off",
    )?;
    let seen = from.get(&region.id).copied().unwrap_or(0);
    if seen >= rays {
        return Err(format!(
            "the laser still meets {}: {seen} return(s) from it, {rays} ray(s) through it",
            region.id
        ));
    }
    let polygon = outline(plan, region);
    let count = polygon.len().max(1) as f64;
    let middle = polygon.iter().fold([0.0, 0.0], |sum, p| {
        [sum[0] + p[0] / count, sum[1] + p[1] / count]
    });
    Ok(Confirmed {
        distance: view.distance(middle),
        polygon,
        region: Some(region.id.clone()),
        returns: rays,
    })
}

/// Asks the laser about one deviation.
fn confirm(
    log: &mut RobotLog,
    ground: &Ground,
    deviation: &SeenDeviation,
    sight: &Sight,
) -> Result<(Confirmed, Value), String> {
    let (Some(left), Some(right)) = (deviation.image_left, deviation.image_right) else {
        return Err("it does not say where in the frame it is".into());
    };
    if left >= right {
        return Err("image_left is not left of image_right".into());
    }
    let left = across_picture(sight.read, left)?;
    let right = across_picture(sight.read, right)?;
    let view = log.laser_view(sight.time, &sight.robot)?;
    // Left in the picture is the larger angle.
    let (from, to) = (view.direction(right), view.direction(left));
    let (middle, half) = (
        from + turn(to, from) / 2.0,
        turn(to, from).abs() / 2.0 + SIDE,
    );
    let sector: Vec<[f64; 2]> = view
        .returns
        .iter()
        .copied()
        .filter(|p| turn(view.bearing(*p), middle).abs() <= half)
        .collect();
    let confirmed = match deviation.kind {
        DeviationKind::Obstacle => obstacle(&ground.plan, &view, &sector),
        DeviationKind::ClosedDoor => closed_door(&ground.plan, &view, &sector),
        DeviationKind::Missing => missing(&ground.plan, &view, &sector),
    }?;
    let laser = json!({
        "topic": view.topic,
        "message_sha256": view.sha256,
        "scan_offset_seconds": micro(view.offset),
        "returns": confirmed.returns,
        "distance_m": micro(confirmed.distance),
    });
    Ok((confirmed, laser))
}

/// Finds where on the drawing the differences a model saw are, with the
/// laser. The map in the folder `map` is the one the robot drove with.
///
/// Every located one is an annotation with its area, for a person to accept
/// or reject; [`crate::spatial::update::propose`] makes a new map from the
/// accepted ones. What the laser does not confirm is reported unlocated.
///
/// # Errors
///
/// When the answer is about another log, or the map does not read back, is
/// in another frame than the poses or is of another drawing.
pub fn locate_deviations(
    log: &mut RobotLog,
    map: &Path,
    drawing: &DocumentManifest,
    answer: &Deviations,
    reads: &[ReadRecord],
) -> Result<DeviationsReport, LogError> {
    let ground = Ground::new(
        log,
        map,
        drawing,
        &Answer {
            schema: (&answer.schema, DEVIATIONS_SCHEMA),
            schema_version: &answer.schema_version,
            video_id: &answer.video_id,
            revision: &answer.revision,
        },
        reads,
    )?;
    let mut unlocated = Vec::new();
    let mut candidates: Vec<Annotation> = Vec::new();
    let mut seen = HashSet::new();
    for deviation in &answer.deviations {
        match locate(log, &ground, answer, deviation, &mut seen) {
            Ok(annotation) => candidates.push(annotation),
            Err((reason, message)) => unlocated.push(Unlocated {
                reason,
                message,
                deviation: deviation.clone(),
            }),
        }
    }
    Ok(DeviationsReport {
        video_id: log.source.video_id(),
        revision: log.source.revision(),
        located: candidates.iter().map(|note| note.id.clone()).collect(),
        unlocated,
        reads_ignored: ground.ignored,
        annotations: ground.sidecar(candidates),
    })
}

fn locate(
    log: &mut RobotLog,
    ground: &Ground,
    answer: &Deviations,
    deviation: &SeenDeviation,
    seen: &mut HashSet<String>,
) -> Result<Annotation, (&'static str, String)> {
    let label = match deviation.kind {
        DeviationKind::Obstacle => "obstacle",
        DeviationKind::ClosedDoor => "closed_door",
        DeviationKind::Missing => "missing",
    };
    let claim = Claim {
        id: &deviation.id,
        text: &deviation.text,
        label: Some(label),
        start: deviation.start_seconds,
        end: deviation.end_seconds,
        shown: deviation.frame_seconds,
        confidence: deviation.confidence,
    };
    let sight = ground.sight(log, &claim, seen)?;
    let (confirmed, laser) =
        confirm(log, ground, deviation, &sight).map_err(|why| ("not_confirmed", why))?;
    let points = confirmed
        .polygon
        .iter()
        .map(|p| ground.on_page(*p))
        .collect::<Result<Vec<_>, _>>()?;
    let revision = &ground.plan.manifest.revision;
    let value = json!({
        "deviation": {
            "kind": deviation.kind,
            "persistence": deviation.persistence,
            "region": confirmed.region,
        },
        "place_from": "laser",
        "laser": laser,
        "map_polygon": confirmed.polygon,
        "robot": sight.pose,
        "calibration_revision": revision.calibration_revision,
        "geometry_revision": revision.geometry_revision,
        "video_id": log.source.video_id(),
        "frame_seconds": sight.returned.timestamp_seconds,
    });
    let selector = Selector::Polygon(PolygonSelector {
        frame: Frame::page(),
        points,
    });
    Ok(ground.annotation(log, &answer.origin, &claim, &sight, selector, value))
}
