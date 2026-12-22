//! A model's timed findings about a robot's camera, put on the floor plan.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::cdr::{self, Transform};
use super::{LogError, ReadRecord, RobotLog, SCHEMA_VERSION, micro, nearest, seconds_between};
use crate::motion::video::FindingsOrigin;
use crate::sdk::DocumentManifest;
use crate::sdk::annotation::{
    Annotation, AnnotationSet, Body, EvidenceRef, MEDIA_TIME_RANGE, Origin, OriginType, Review,
    ReviewStatus, Target,
};
use crate::sdk::manifest::sha256_hex;
use crate::sdk::selector::{Frame, PointSelector, Selector};
use crate::spatial;

/// The schema name of [`Findings`].
pub const FINDINGS_SCHEMA: &str = "document-svg/robotlog-findings";
/// Their JSON Schema, usable in strict structured output.
pub const FINDINGS_JSON_SCHEMA: &str =
    include_str!("../../schemas/robotlog-findings-1.0.schema.json");
/// A laser scan further from the frame than this, in seconds, is not used.
const MAX_SCAN_OFFSET: f64 = 0.25;
/// Half the width, in degrees, of the rays taken for one direction.
const RAY_HALF_WIDTH: f64 = 1.5;

/// One timed finding. It has no place: docsvg finds that.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub id: String,
    pub start_seconds: f64,
    pub end_seconds: f64,
    /// The `timestamp_seconds` of the returned frame that shows it best.
    pub frame_seconds: f64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// How far across that frame it is, 0 (left) to 1 (right).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_x: Option<f64>,
    /// As the model gave it; not a probability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
}

/// A model's findings about one log.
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

/// A finding that is not on the drawing, and why. Its words are kept.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct UnplacedFinding {
    /// `invalid`, `duplicate_id`, `outside_recording`, `not_shown`,
    /// `no_pose` or `outside_drawing`.
    pub reason: &'static str,
    pub message: String,
    pub finding: Finding,
}

/// What [`annotate_findings`] did.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FindingsReport {
    pub video_id: String,
    pub revision: String,
    pub placed: Vec<String>,
    pub unplaced: Vec<UnplacedFinding>,
    /// Read records of another log or revision, left out.
    pub reads_ignored: usize,
    /// On the drawing, for a person to review.
    pub annotations: AnnotationSet,
}

/// Where something is, in the map frame, and what says so.
struct Placed {
    point: [f64; 2],
    from: &'static str,
    detail: Value,
}

impl RobotLog {
    /// The camera on the robot at `time`: its place and its direction.
    fn camera_mount(&self, time: u64) -> Result<([f64; 3], f64), String> {
        if let Some([x, y, yaw]) = self.options.camera_mount {
            return Ok(([x, y, 0.0], yaw.to_radians()));
        }
        let (mount, _, _) =
            self.between_frames(&self.options.base_frame, &self.camera_frame, time)?;
        // An optical frame looks along z, any other along x (REP 103).
        let ahead = if self.camera_frame.contains("optical") {
            [0.0, 0.0, 1.0]
        } else {
            [1.0, 0.0, 0.0]
        };
        let ahead = mount.rotate(ahead);
        if ahead[0].hypot(ahead[1]) < 0.1 {
            return Err("the camera looks up or down".into());
        }
        Ok((mount.position, ahead[1].atan2(ahead[0])))
    }

    /// What the laser meets in the direction `across` (0 to 1) of the
    /// camera's picture at `time`.
    fn laser_place(&mut self, time: u64, robot: &Transform, across: f64) -> Result<Placed, String> {
        let fov = self
            .options
            .camera_fov
            .ok_or("the camera's field of view was not given")?;
        let index = nearest(&self.laser, time, |scan| scan.times.used)
            .ok_or("no laser topic was given or it is empty")?;
        let message = self.laser[index];
        let offset = seconds_between(time, message.times.used);
        if offset.abs() > MAX_SCAN_OFFSET {
            return Err(format!(
                "the nearest laser scan is {:.3} s away",
                offset.abs()
            ));
        }
        let (mount, yaw) = self.camera_mount(time)?;
        let half = (fov.to_radians() / 2.0).tan();
        let turn = yaw - ((2.0 * across - 1.0) * half).atan();
        let camera = robot.apply(mount);
        let direction = robot.rotate([turn.cos(), turn.sin(), 0.0]);
        let direction = direction[1].atan2(direction[0]);

        let data = self
            .reader
            .again(message.place, message.channel, message.times.log)
            .map_err(|problem| problem.to_string())?;
        let scan = cdr::laser(&data).map_err(|problem| problem.to_string())?;
        // The robot may have moved between the scan and the frame.
        let (at_scan, _) = self.pose_at(message.times.used)?;
        let (scanner, _, _) = self.between_frames(
            &self.options.base_frame,
            &scan.header.frame_id,
            message.times.used,
        )?;
        let to_map = at_scan.then(&scanner);
        let mut hits: Vec<f64> = scan
            .returns
            .iter()
            .filter_map(|(angle, range)| {
                let p = to_map.apply([range * angle.cos(), range * angle.sin(), 0.0]);
                let (dx, dy) = (p[0] - camera[0], p[1] - camera[1]);
                let away = (dy.atan2(dx) - direction + std::f64::consts::PI)
                    .rem_euclid(std::f64::consts::TAU)
                    - std::f64::consts::PI;
                (away.abs() <= RAY_HALF_WIDTH.to_radians()).then(|| dx.hypot(dy))
            })
            .collect();
        hits.sort_by(f64::total_cmp);
        let distance = *hits
            .get(hits.len().saturating_sub(1) / 2)
            .ok_or("the laser has no return in that direction")?;
        Ok(Placed {
            point: [
                camera[0] + distance * direction.cos(),
                camera[1] + distance * direction.sin(),
            ],
            from: "laser",
            detail: json!({
                "topic": self.options.laser,
                "image_x": across,
                "distance_m": micro(distance),
                "returns": hits.len(),
                "scan_offset_seconds": micro(offset),
                "message_sha256": sha256_hex(&data),
            }),
        })
    }
}

/// Where across the whole picture `image_x` of the returned frame is.
fn across_picture(read: &ReadRecord, image_x: f64) -> Result<f64, String> {
    let render = read.render.as_ref().ok_or("the read has no frame size")?;
    if !(0.0..=1.0).contains(&image_x) {
        return Err("image_x is between 0 and 1".into());
    }
    let left = render.crop.map_or(0.0, |crop| crop.x);
    let pixel = (image_x * f64::from(render.width) - render.content_box[0]) / render.scale + left;
    let across = pixel / f64::from(render.reference[0]);
    if (0.0..=1.0).contains(&across) {
        Ok(across)
    } else {
        Err("image_x is beside the picture".into())
    }
}

/// Puts a model's findings about `log` on the drawing the map in the
/// folder `map` (written by [`spatial::build`]) was made from.
///
/// `drawing` describes that same drawing. The place is the robot's at the
/// finding's frame, or, with a laser topic, the camera's field of view and
/// an `image_x`, what the laser met in that direction. Nothing the model
/// says about a place is used. A finding without a returned frame, a pose or
/// a place on the drawing is kept in the report with the reason. Every
/// annotation needs a person's review.
///
/// # Errors
///
/// When the findings are about another log, or the map does not read back,
/// is in another frame than the poses or is of another drawing.
pub fn annotate_findings(
    log: &mut RobotLog,
    map: &Path,
    drawing: &DocumentManifest,
    findings: &Findings,
    reads: &[ReadRecord],
) -> Result<FindingsReport, LogError> {
    let invalid = |why: String| Err(LogError::Invalid(why));
    let video_id = log.source.video_id();
    let revision = log.source.revision();
    if findings.schema != FINDINGS_SCHEMA || findings.schema_version != SCHEMA_VERSION {
        return invalid(format!(
            "the findings are not {FINDINGS_SCHEMA} {SCHEMA_VERSION}"
        ));
    }
    if findings.video_id != video_id || findings.revision != revision {
        return invalid(format!(
            "the findings are about video {} (revision {}), and this log is {video_id} (revision {revision})",
            findings.video_id, findings.revision
        ));
    }
    let bad_map = |problem: crate::Error| LogError::Invalid(format!("the map: {problem}"));
    let readback = spatial::verify(map).map_err(bad_map)?;
    if !readback.passed {
        return invalid("the map does not read back as written; run docsvg spatial verify".into());
    }
    let plan = spatial::load_manifest(map).map_err(bad_map)?;
    if plan.source.sha256 != drawing.source_sha256 {
        return invalid(format!(
            "the map was made from another drawing (SHA-256 {}) than the one given ({})",
            plan.source.sha256, drawing.source_sha256
        ));
    }
    let Some(frame) = log.pose_frame.clone() else {
        return invalid("no topic with positions was given, so nothing can be placed".into());
    };
    if frame != plan.frame.frame_id.trim_start_matches('/') {
        return invalid(format!(
            "the poses are in frame {frame:?} and the map in {:?}",
            plan.frame.frame_id
        ));
    }
    let Some((page, to_page)) = drawing
        .pages
        .first()
        .and_then(|page| Some((page, page.source_space.as_ref()?.to_page)))
    else {
        return invalid("the drawing's own coordinates are not known on its page".into());
    };
    let current: Vec<&ReadRecord> = reads
        .iter()
        .filter(|read| read.revision == revision && read.video_id == video_id)
        .collect();
    let mut report = FindingsReport {
        video_id: video_id.clone(),
        revision: revision.clone(),
        placed: Vec::new(),
        unplaced: Vec::new(),
        reads_ignored: reads.len() - current.len(),
        annotations: AnnotationSet::new(drawing),
    };
    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    for finding in &findings.findings {
        let mut leave = |reason, message: String| {
            report.unplaced.push(UnplacedFinding {
                reason,
                message,
                finding: finding.clone(),
            });
        };
        let (start, end, shown) = (
            finding.start_seconds,
            finding.end_seconds,
            finding.frame_seconds,
        );
        if finding.id.trim().is_empty()
            || finding.text.trim().is_empty()
            || !(start.is_finite() && end.is_finite() && shown.is_finite())
            || start < 0.0
            || end <= start
        {
            leave(
                "invalid",
                "a finding needs an id, text and 0 <= start_seconds < end_seconds".into(),
            );
            continue;
        }
        if !seen.insert(finding.id.clone()) {
            leave("duplicate_id", "another finding has this id".into());
            continue;
        }
        if end > log.duration() + 1e-6 {
            leave(
                "outside_recording",
                format!("the recording is {} s long", log.duration()),
            );
            continue;
        }
        let returned = current.iter().find_map(|read| {
            read.frames
                .iter()
                .find(|frame| (frame.timestamp_seconds - shown).abs() < 0.000_5)
                .map(|frame| (*read, frame))
        });
        let Some((read, returned)) = returned.filter(|_| shown >= start && shown <= end) else {
            leave(
                "not_shown",
                format!("no frame at {shown} s was returned, or it is outside the finding's time"),
            );
            continue;
        };
        // From the log again: a record is a file someone can edit.
        let time = log.at(returned.timestamp_seconds);
        let Some(message) = nearest(&log.camera, time, |message| message.times.used)
            .map(|index| log.camera[index])
            .filter(|message| seconds_between(time, message.times.used).abs() < 0.000_01)
        else {
            leave("not_shown", format!("the log has no frame at {shown} s"));
            continue;
        };
        let time = message.times.used;
        let (robot, pose) = match log.pose_at(time) {
            Ok(found) => found,
            Err(why) => {
                leave("no_pose", why);
                continue;
            }
        };
        let laser = match finding.image_x {
            None => Err("the finding does not say where in the frame it is".to_owned()),
            Some(x) => across_picture(read, x).and_then(|x| log.laser_place(time, &robot, x)),
        };
        let placed = laser.unwrap_or_else(|why| Placed {
            point: [robot.position[0], robot.position[1]],
            from: "robot",
            detail: json!({"laser_not_used": why}),
        });
        let location = spatial::locate(map, placed.point).map_err(bad_map)?;
        let on_page = location.drawing_point.map(|[x, y]| {
            let m = to_page;
            [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]
        });
        let Some([x, y]) = on_page
            .filter(|[x, y]| (0.0..=page.width).contains(x) && (0.0..=page.height).contains(y))
        else {
            leave(
                "outside_drawing",
                format!(
                    "({}, {}) in frame {frame} is not on the drawing",
                    micro(placed.point[0]),
                    micro(placed.point[1])
                ),
            );
            continue;
        };
        report.placed.push(finding.id.clone());
        candidates.push(Annotation {
            schema_version: crate::sdk::SCHEMA_VERSION.into(),
            id: finding.id.clone(),
            target: Target {
                document_id: drawing.document_id.clone(),
                source_sha256: Some(drawing.source_sha256.clone()),
                rendition_id: Some(drawing.rendition_id.clone()),
                page_id: page.page_id.clone(),
                selectors: vec![Selector::Point(PointSelector {
                    frame: Frame::page(),
                    x: micro(x),
                    y: micro(y),
                })],
            },
            body: Body {
                kind: "comment".into(),
                label: finding.label.clone(),
                comment: Some(finding.text.clone()),
                value: Some(json!({
                    "place_from": placed.from,
                    "place": placed.detail,
                    "map_point": placed.point.map(micro),
                    "robot": pose,
                    "occupancy": location.occupancy,
                    "in_keepout": location.in_keepout,
                    "regions": location.regions.iter().map(|region| &region.id).collect::<Vec<_>>(),
                    "calibration_revision": plan.revision.calibration_revision,
                    "geometry_revision": plan.revision.geometry_revision,
                    "video_id": video_id,
                    "frame_seconds": returned.timestamp_seconds,
                })),
                taxonomy: None,
            },
            origin: Origin {
                origin_type: OriginType::Ai,
                author: None,
                provider: findings.origin.provider.clone(),
                model: findings.origin.model.clone(),
                run_id: findings.origin.run_id.clone(),
                rerun_of: None,
                prompt_version: findings.origin.prompt_version.clone(),
                confidence: finding.confidence,
                evidence: vec![
                    EvidenceRef {
                        kind: MEDIA_TIME_RANGE.into(),
                        media_sha256: Some(log.source.log_sha256.clone()),
                        start_seconds: Some(start),
                        end_seconds: Some(end),
                        note: Some(format!(
                            "seconds from the first message of {}",
                            log.source.camera
                        )),
                        ..Default::default()
                    },
                    EvidenceRef {
                        kind: "frame".into(),
                        note: Some(format!(
                            "frame at {} s, sha256 {}, message sha256 {}",
                            returned.timestamp_seconds, returned.sha256, returned.message_sha256
                        )),
                        ..Default::default()
                    },
                ],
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
    if !candidates.is_empty() {
        let at = report.annotations.revision;
        // Nothing else holds this set, so its revision cannot have moved on.
        let _ = crate::sdk::annotation::merge_candidates(&mut report.annotations, candidates, at);
    }
    Ok(report)
}
