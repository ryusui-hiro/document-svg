//! A model's timed findings about a robot's camera, put on the floor plan.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::cdr::{self, Transform};
use super::{
    FrameRecord, LogError, PoseRecord, ReadRecord, RobotLog, SCHEMA_VERSION, micro, nearest,
    seconds_between,
};
use crate::ir::Matrix;
use crate::motion::video::FindingsOrigin;
use crate::sdk::DocumentManifest;
use crate::sdk::annotation::{
    Annotation, AnnotationSet, Body, EvidenceRef, MEDIA_TIME_RANGE, Origin, OriginType, Review,
    ReviewStatus, Target,
};
use crate::sdk::geometry::apply;
use crate::sdk::manifest::PageManifest;
use crate::sdk::manifest::sha256_hex;
use crate::sdk::selector::{Frame, PointSelector, Selector};
use crate::spatial;
use crate::spatial::plan::Plan;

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

    /// The laser scan nearest to `time`, seen from the camera.
    pub(super) fn laser_view(&mut self, time: u64, robot: &Transform) -> Result<View, String> {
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
        let camera = robot.apply(mount);
        let ahead = robot.rotate([yaw.cos(), yaw.sin(), 0.0]);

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
        let flat = |p: [f64; 3]| [p[0], p[1]];
        Ok(View {
            camera: flat(camera),
            ahead: ahead[1].atan2(ahead[0]),
            half: (fov.to_radians() / 2.0).tan(),
            scanner: flat(to_map.position),
            returns: scan
                .returns
                .iter()
                .map(|(angle, range)| {
                    flat(to_map.apply([range * angle.cos(), range * angle.sin(), 0.0]))
                })
                .collect(),
            offset,
            topic: self.options.laser.clone().unwrap_or_default(),
            sha256: sha256_hex(&data),
        })
    }

    /// What the laser meets in the direction `across` (0 to 1) of the
    /// camera's picture at `time`.
    fn laser_place(&mut self, time: u64, robot: &Transform, across: f64) -> Result<Placed, String> {
        let view = self.laser_view(time, robot)?;
        let direction = view.direction(across);
        let mut hits: Vec<f64> = view
            .returns
            .iter()
            .filter(|p| turn(view.bearing(**p), direction).abs() <= RAY_HALF_WIDTH.to_radians())
            .map(|p| view.distance(*p))
            .collect();
        hits.sort_by(f64::total_cmp);
        let distance = *hits
            .get(hits.len().saturating_sub(1) / 2)
            .ok_or("the laser has no return in that direction")?;
        Ok(Placed {
            point: [
                view.camera[0] + distance * direction.cos(),
                view.camera[1] + distance * direction.sin(),
            ],
            from: "laser",
            detail: json!({
                "topic": view.topic,
                "image_x": across,
                "distance_m": micro(distance),
                "returns": hits.len(),
                "scan_offset_seconds": micro(view.offset),
                "message_sha256": view.sha256,
            }),
        })
    }
}

/// A laser scan on the map, with the camera that looks at the same time.
pub(super) struct View {
    camera: [f64; 2],
    /// The camera's direction, radians on the map.
    ahead: f64,
    /// Tangent of half its field of view.
    half: f64,
    pub scanner: [f64; 2],
    pub returns: Vec<[f64; 2]>,
    /// Seconds from the frame to the scan.
    pub offset: f64,
    pub topic: String,
    pub sha256: String,
}

/// From direction `b` to direction `a`, within half a turn.
pub(super) fn turn(a: f64, b: f64) -> f64 {
    use std::f64::consts::{PI, TAU};
    (a - b + PI).rem_euclid(TAU) - PI
}

impl View {
    /// The direction on the map of a place across the picture, 0 to 1.
    pub fn direction(&self, across: f64) -> f64 {
        self.ahead - ((2.0 * across - 1.0) * self.half).atan()
    }

    pub fn bearing(&self, p: [f64; 2]) -> f64 {
        (p[1] - self.camera[1]).atan2(p[0] - self.camera[0])
    }

    pub fn distance(&self, p: [f64; 2]) -> f64 {
        (p[0] - self.camera[0]).hypot(p[1] - self.camera[1])
    }
}

/// Where across the whole picture `image_x` of the returned frame is.
pub(super) fn across_picture(read: &ReadRecord, image_x: f64) -> Result<f64, String> {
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

/// A model's answer about the log at hand.
pub(super) struct Answer<'a> {
    pub schema: (&'a str, &'static str),
    pub schema_version: &'a str,
    pub video_id: &'a str,
    pub revision: &'a str,
}

/// The map and the reads an answer is placed with.
pub(super) struct Ground<'a> {
    pub plan: Plan,
    drawing: &'a DocumentManifest,
    page: &'a PageManifest,
    to_page: Matrix,
    pub frame: String,
    reads: Vec<&'a ReadRecord>,
    /// Reads of another log or revision.
    pub ignored: usize,
}

pub(super) fn bad_map(problem: crate::Error) -> LogError {
    LogError::Invalid(format!("the map: {problem}"))
}

impl<'a> Ground<'a> {
    pub fn new(
        log: &RobotLog,
        map: &Path,
        drawing: &'a DocumentManifest,
        answer: &Answer,
        reads: &'a [ReadRecord],
    ) -> Result<Self, LogError> {
        let invalid = |why: String| Err(LogError::Invalid(why));
        let video_id = log.source.video_id();
        let revision = log.source.revision();
        let (schema, wanted) = answer.schema;
        if schema != wanted || answer.schema_version != SCHEMA_VERSION {
            return invalid(format!("the findings are not {wanted} {SCHEMA_VERSION}"));
        }
        if answer.video_id != video_id || answer.revision != revision {
            return invalid(format!(
                "the findings are about video {} (revision {}), and this log is {video_id} (revision {revision})",
                answer.video_id, answer.revision
            ));
        }
        let plan = Plan::open(map).map_err(bad_map)?;
        let source = &plan.manifest.source.sha256;
        if *source != drawing.source_sha256 {
            return invalid(format!(
                "the map was made from another drawing (SHA-256 {source}) than the one given ({})",
                drawing.source_sha256
            ));
        }
        let Some(frame) = log.pose_frame.clone() else {
            return invalid("no topic with positions was given, so nothing can be placed".into());
        };
        let map_frame = &plan.manifest.frame.frame_id;
        if frame != map_frame.trim_start_matches('/') {
            return invalid(format!(
                "the poses are in frame {frame:?} and the map in {map_frame:?}"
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
        Ok(Self {
            plan,
            drawing,
            page,
            to_page,
            frame,
            ignored: reads.len() - current.len(),
            reads: current,
        })
    }

    /// A point of the map on the drawing's page, or why it is not on it.
    pub fn on_page(&self, point: [f64; 2]) -> Result<[f64; 2], (&'static str, String)> {
        self.plan
            .manifest
            .frame
            .map_to_drawing
            .map(|inverse| apply(self.to_page, apply(inverse, point)))
            .filter(|[x, y]| {
                (0.0..=self.page.width).contains(x) && (0.0..=self.page.height).contains(y)
            })
            .map(|p| p.map(micro))
            .ok_or_else(|| {
                (
                    "outside_drawing",
                    format!(
                        "({}, {}) in frame {} is not on the drawing",
                        micro(point[0]),
                        micro(point[1]),
                        self.frame
                    ),
                )
            })
    }

    /// The frame a claim is about and where the robot was then.
    pub fn sight(
        &self,
        log: &RobotLog,
        claim: &Claim,
        seen: &mut HashSet<String>,
    ) -> Result<Sight<'a>, (&'static str, String)> {
        let Claim {
            id,
            text,
            start,
            end,
            shown,
            ..
        } = *claim;
        if id.trim().is_empty()
            || text.trim().is_empty()
            || !(start.is_finite() && end.is_finite() && shown.is_finite())
            || start < 0.0
            || end <= start
        {
            return Err((
                "invalid",
                "a finding needs an id, text and 0 <= start_seconds < end_seconds".into(),
            ));
        }
        if !seen.insert(id.to_owned()) {
            return Err(("duplicate_id", "another finding has this id".into()));
        }
        if end > log.duration() + 1e-6 {
            return Err((
                "outside_recording",
                format!("the recording is {} s long", log.duration()),
            ));
        }
        let returned = self.reads.iter().find_map(|read| {
            read.frames
                .iter()
                .find(|frame| (frame.timestamp_seconds - shown).abs() < 0.000_5)
                .map(|frame| (*read, frame))
        });
        let Some((read, returned)) = returned.filter(|_| shown >= start && shown <= end) else {
            return Err((
                "not_shown",
                format!("no frame at {shown} s was returned, or it is outside the finding's time"),
            ));
        };
        // From the log again: a record is a file someone can edit.
        let time = log.at(returned.timestamp_seconds);
        let Some(message) = nearest(&log.camera, time, |message| message.times.used)
            .map(|index| log.camera[index])
            .filter(|message| seconds_between(time, message.times.used).abs() < 0.000_01)
        else {
            return Err(("not_shown", format!("the log has no frame at {shown} s")));
        };
        let time = message.times.used;
        let (robot, pose) = log.pose_at(time).map_err(|why| ("no_pose", why))?;
        Ok(Sight {
            time,
            robot,
            pose,
            read,
            returned,
        })
    }

    /// A claim as an annotation for a person to review.
    pub fn annotation(
        &self,
        log: &RobotLog,
        origin: &FindingsOrigin,
        claim: &Claim,
        sight: &Sight,
        selector: Selector,
        value: Value,
    ) -> Annotation {
        let returned = sight.returned;
        Annotation {
            schema_version: crate::sdk::SCHEMA_VERSION.into(),
            id: claim.id.to_owned(),
            target: Target {
                document_id: self.drawing.document_id.clone(),
                source_sha256: Some(self.drawing.source_sha256.clone()),
                rendition_id: Some(self.drawing.rendition_id.clone()),
                page_id: self.page.page_id.clone(),
                selectors: vec![selector],
            },
            body: Body {
                kind: "comment".into(),
                label: claim.label.map(str::to_owned),
                comment: Some(claim.text.to_owned()),
                value: Some(value),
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
                confidence: claim.confidence,
                evidence: vec![
                    EvidenceRef {
                        kind: MEDIA_TIME_RANGE.into(),
                        media_sha256: Some(log.source.log_sha256.clone()),
                        start_seconds: Some(claim.start),
                        end_seconds: Some(claim.end),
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
        }
    }

    /// The candidates as a sidecar on the drawing.
    pub fn sidecar(&self, candidates: Vec<Annotation>) -> AnnotationSet {
        let mut set = AnnotationSet::new(self.drawing);
        if !candidates.is_empty() {
            let at = set.revision;
            // Nothing else holds this set, so its revision cannot have moved on.
            let _ = crate::sdk::annotation::merge_candidates(&mut set, candidates, at);
        }
        set
    }
}

/// What a model said it saw, and when.
#[derive(Clone, Copy)]
pub(super) struct Claim<'a> {
    pub id: &'a str,
    pub text: &'a str,
    pub label: Option<&'a str>,
    pub start: f64,
    pub end: f64,
    pub shown: f64,
    pub confidence: Option<f64>,
}

/// The returned frame that shows a claim, and the robot then.
pub(super) struct Sight<'a> {
    pub time: u64,
    pub robot: Transform,
    pub pose: PoseRecord,
    pub read: &'a ReadRecord,
    pub returned: &'a FrameRecord,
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
    let ground = Ground::new(
        log,
        map,
        drawing,
        &Answer {
            schema: (&findings.schema, FINDINGS_SCHEMA),
            schema_version: &findings.schema_version,
            video_id: &findings.video_id,
            revision: &findings.revision,
        },
        reads,
    )?;
    let mut unplaced = Vec::new();
    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    for finding in &findings.findings {
        match place(log, map, &ground, findings, finding, &mut seen)? {
            Ok(annotation) => candidates.push(annotation),
            Err((reason, message)) => unplaced.push(UnplacedFinding {
                reason,
                message,
                finding: finding.clone(),
            }),
        }
    }
    Ok(FindingsReport {
        video_id: log.source.video_id(),
        revision: log.source.revision(),
        placed: candidates.iter().map(|note| note.id.clone()).collect(),
        unplaced,
        reads_ignored: ground.ignored,
        annotations: ground.sidecar(candidates),
    })
}

/// One finding on the drawing, or why it has no place there.
fn place(
    log: &mut RobotLog,
    map: &Path,
    ground: &Ground,
    findings: &Findings,
    finding: &Finding,
    seen: &mut HashSet<String>,
) -> Result<Result<Annotation, (&'static str, String)>, LogError> {
    let claim = Claim {
        id: &finding.id,
        text: &finding.text,
        label: finding.label.as_deref(),
        start: finding.start_seconds,
        end: finding.end_seconds,
        shown: finding.frame_seconds,
        confidence: finding.confidence,
    };
    let sight = match ground.sight(log, &claim, seen) {
        Ok(sight) => sight,
        Err(why) => return Ok(Err(why)),
    };
    let robot = sight.robot;
    let laser = match finding.image_x {
        None => Err("the finding does not say where in the frame it is".to_owned()),
        Some(x) => {
            across_picture(sight.read, x).and_then(|x| log.laser_place(sight.time, &robot, x))
        }
    };
    let placed = laser.unwrap_or_else(|why| Placed {
        point: [robot.position[0], robot.position[1]],
        from: "robot",
        detail: json!({"laser_not_used": why}),
    });
    let [x, y] = match ground.on_page(placed.point) {
        Ok(point) => point,
        Err(why) => return Ok(Err(why)),
    };
    let location = spatial::locate(map, placed.point).map_err(bad_map)?;
    let revision = &ground.plan.manifest.revision;
    let value = json!({
        "place_from": placed.from,
        "place": placed.detail,
        "map_point": placed.point.map(micro),
        "robot": sight.pose,
        "occupancy": location.occupancy,
        "in_keepout": location.in_keepout,
        "regions": location.regions.iter().map(|region| &region.id).collect::<Vec<_>>(),
        "calibration_revision": revision.calibration_revision,
        "geometry_revision": revision.geometry_revision,
        "video_id": log.source.video_id(),
        "frame_seconds": sight.returned.timestamp_seconds,
    });
    let selector = Selector::Point(PointSelector {
        frame: Frame::page(),
        x,
        y,
    });
    Ok(Ok(ground.annotation(
        log,
        &findings.origin,
        &claim,
        &sight,
        selector,
        value,
    )))
}
