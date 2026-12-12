//! From sketch coordinates to a physical frame, through an adapter that
//! is given depth, intrinsics, extrinsics, distortion, time, unit and
//! handedness. A frame name alone resolves nothing.

use serde::{Deserialize, Serialize};

use super::model::{PrimitiveKind, RobotSketch, SpaceKind};
use crate::sdk::geometry::apply;
use crate::spatial::{CalibrationStatus, Manifest as SpatialManifest};

/// The `format` of a physical resolution.
pub const RESOLUTION_FORMAT: &str = "document-svg/robot-sketch-resolution";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResolutionStatus {
    Resolved,
    /// More than one place fits, or the model's conditions do not hold
    /// there (off the calibrated plane, a region on a plane model).
    Ambiguous,
    MissingDepth,
    StaleCalibration,
    Unsupported,
}

impl ResolutionStatus {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ResolutionStatus::Resolved => "resolved",
            ResolutionStatus::Ambiguous => "ambiguous",
            ResolutionStatus::MissingDepth => "missing-depth",
            ResolutionStatus::StaleCalibration => "stale-calibration",
            ResolutionStatus::Unsupported => "unsupported",
        }
    }
}

/// What a frame adapter is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameAdapterInfo {
    pub adapter_id: String,
    /// `planar`, `pinhole-depth` or `drawing-map`.
    pub kind: String,
    pub frame_id: String,
    pub unit: String,
    pub handedness: String,
    pub calibration_id: String,
    pub calibration_revision: String,
    /// 2 for a map plane, 3 for space.
    pub dimensions: u8,
}

/// One resolved (or not) place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PointResolution {
    pub primitive_id: String,
    /// `point`, `box-centre`, `arrow-from`, `arrow-to`, `path-N`, `cue-centre`.
    pub role: String,
    pub sketch_xy: [f64; 2],
    pub status: ResolutionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_xy: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_z: Option<f64>,
    pub basis: String,
}

/// Whether an intent for a Cartesian executor could be assembled.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CartesianIntent {
    /// `assembled` or `refused`.
    pub status: String,
    pub reasons: Vec<String>,
}

/// The result of [`resolve_physical`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhysicalResolution {
    pub format: String,
    pub sketch_id: String,
    pub plan_revision: u64,
    pub content_hash: String,
    pub adapter: FrameAdapterInfo,
    /// The worst status of any place.
    pub status: ResolutionStatus,
    pub points: Vec<PointResolution>,
    pub cartesian_intent: CartesianIntent,
    pub notes: Vec<String>,
}

/// Resolves sketch coordinates in a physical frame.
pub trait FrameResolutionAdapter {
    fn info(&self) -> FrameAdapterInfo;
    /// Whether the adapter can be used for this sketch at all: its space,
    /// source, camera and calibration revision.
    fn check(&self, sketch: &RobotSketch) -> Option<(ResolutionStatus, String)>;
    /// Whether a box's centre stands for a place (a map region, a surface
    /// point with depth), rather than an object of unknown height.
    fn resolves_regions(&self) -> bool;
    /// One place: status, frame x/y, frame z, and the basis in words.
    fn resolve_point(
        &self,
        sketch: &RobotSketch,
        xy: [f64; 2],
    ) -> (ResolutionStatus, Option<[f64; 2]>, Option<f64>, String);
}

/// A plane calibrated in the image: a homography from image pixels to
/// metres on the plane, valid inside `validRegion`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanarCalibration {
    pub calibration_id: String,
    pub revision: String,
    pub camera_id: String,
    pub image_width: f64,
    pub image_height: f64,
    pub frame_id: String,
    pub unit: String,
    pub handedness: String,
    /// Row-major 3 x 3, image `[u, v, 1]` to plane `[x, y, w]`.
    pub homography: [f64; 9],
    /// Height of the plane in the frame, in `unit`.
    pub plane_z: f64,
    /// `[x0, y0, x1, y1]` in image pixels where the plane is seen.
    pub valid_region: [f64; 4],
}

/// Pinhole intrinsics, extrinsics and depth samples for one observation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PinholeCalibration {
    pub calibration_id: String,
    pub revision: String,
    pub camera_id: String,
    pub image_width: f64,
    pub image_height: f64,
    pub fx: f64,
    pub fy: f64,
    pub cx: f64,
    pub cy: f64,
    /// Distortion coefficients; any that is not zero is unsupported here.
    #[serde(default)]
    pub distortion: Vec<f64>,
    /// Row-major 4 x 4 from the optical frame (x right, y down, z ahead)
    /// to `frameId`.
    pub camera_to_frame: [f64; 16],
    pub frame_id: String,
    pub unit: String,
    pub handedness: String,
    /// The observation the depth belongs to.
    pub depth_observation_id: String,
    pub depth: Vec<DepthSample>,
    /// How far from a sample a pixel may be to use it.
    pub sample_radius_px: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DepthSample {
    pub xy: [f64; 2],
    /// Along the optical axis, in `unit`. Absent or not positive: no
    /// reading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<f64>,
}

fn common_checks(
    sketch: &RobotSketch,
    calibration_id: &str,
    revision: &str,
    camera: &str,
    size: [f64; 2],
    unit: &str,
    handedness: &str,
) -> Option<(ResolutionStatus, String)> {
    if sketch.space.kind != SpaceKind::ImagePixel {
        return Some((
            ResolutionStatus::Unsupported,
            format!(
                "a camera calibration resolves image-pixel sketches, not {}",
                sketch.space.kind.name()
            ),
        ));
    }
    if unit != "m" {
        return Some((
            ResolutionStatus::Unsupported,
            format!("the calibration is in {unit:?}; frames are resolved in metres"),
        ));
    }
    if handedness != "right" {
        return Some((
            ResolutionStatus::Unsupported,
            format!("the frame is {handedness}-handed; only right-handed frames are resolved"),
        ));
    }
    if sketch.observation.camera_id.as_deref() != Some(camera) {
        return Some((
            ResolutionStatus::StaleCalibration,
            format!(
                "the calibration is for camera {camera:?}, the observation from {:?}",
                sketch.observation.camera_id
            ),
        ));
    }
    let named = (
        sketch.observation.calibration_id.as_deref(),
        sketch
            .observation
            .calibration_revision
            .as_ref()
            .map(|r| r.text()),
    );
    if named != (Some(calibration_id), Some(revision.to_string())) {
        return Some((
            ResolutionStatus::StaleCalibration,
            format!(
                "the observation names calibration {:?}@{:?}, this is {calibration_id}@{revision}",
                named.0, named.1
            ),
        ));
    }
    if (sketch.observation.width, sketch.observation.height) != (size[0], size[1]) {
        return Some((
            ResolutionStatus::Unsupported,
            format!(
                "the calibration is for {} x {} pixels, the observation is {} x {}",
                size[0], size[1], sketch.observation.width, sketch.observation.height
            ),
        ));
    }
    None
}

/// A plane model. It holds only on the calibrated plane: a box (an object
/// that may stand above the plane) is never resolved by it.
#[derive(Clone, Debug)]
pub struct PlanarFrameAdapter {
    pub calibration: PlanarCalibration,
}

impl FrameResolutionAdapter for PlanarFrameAdapter {
    fn info(&self) -> FrameAdapterInfo {
        let c = &self.calibration;
        FrameAdapterInfo {
            adapter_id: format!("planar:{}", c.calibration_id),
            kind: "planar".into(),
            frame_id: c.frame_id.clone(),
            unit: c.unit.clone(),
            handedness: c.handedness.clone(),
            calibration_id: c.calibration_id.clone(),
            calibration_revision: c.revision.clone(),
            dimensions: 3,
        }
    }

    fn check(&self, sketch: &RobotSketch) -> Option<(ResolutionStatus, String)> {
        let c = &self.calibration;
        common_checks(
            sketch,
            &c.calibration_id,
            &c.revision,
            &c.camera_id,
            [c.image_width, c.image_height],
            &c.unit,
            &c.handedness,
        )
    }

    fn resolves_regions(&self) -> bool {
        false
    }

    fn resolve_point(
        &self,
        _sketch: &RobotSketch,
        [u, v]: [f64; 2],
    ) -> (ResolutionStatus, Option<[f64; 2]>, Option<f64>, String) {
        let [x0, y0, x1, y1] = self.calibration.valid_region;
        if !(u >= x0 && u <= x1 && v >= y0 && v <= y1) {
            return (
                ResolutionStatus::Ambiguous,
                None,
                None,
                "outside the region where the calibrated plane is seen".into(),
            );
        }
        let h = self.calibration.homography;
        let w = h[6] * u + h[7] * v + h[8];
        if !w.is_finite() || w.abs() < 1e-12 {
            return (
                ResolutionStatus::Ambiguous,
                None,
                None,
                "the homography is singular here".into(),
            );
        }
        let x = (h[0] * u + h[1] * v + h[2]) / w;
        let y = (h[3] * u + h[4] * v + h[5]) / w;
        (
            ResolutionStatus::Resolved,
            Some([x, y]),
            Some(self.calibration.plane_z),
            "on the calibrated plane (homography)".into(),
        )
    }
}

/// A pinhole camera with depth samples of one observation.
#[derive(Clone, Debug)]
pub struct PinholeDepthAdapter {
    pub calibration: PinholeCalibration,
}

impl FrameResolutionAdapter for PinholeDepthAdapter {
    fn info(&self) -> FrameAdapterInfo {
        let c = &self.calibration;
        FrameAdapterInfo {
            adapter_id: format!("pinhole:{}", c.calibration_id),
            kind: "pinhole-depth".into(),
            frame_id: c.frame_id.clone(),
            unit: c.unit.clone(),
            handedness: c.handedness.clone(),
            calibration_id: c.calibration_id.clone(),
            calibration_revision: c.revision.clone(),
            dimensions: 3,
        }
    }

    fn check(&self, sketch: &RobotSketch) -> Option<(ResolutionStatus, String)> {
        let c = &self.calibration;
        if c.distortion.iter().any(|k| *k != 0.0) {
            return Some((
                ResolutionStatus::Unsupported,
                "the calibration has lens distortion; this adapter applies no distortion model"
                    .into(),
            ));
        }
        if let Some(found) = common_checks(
            sketch,
            &c.calibration_id,
            &c.revision,
            &c.camera_id,
            [c.image_width, c.image_height],
            &c.unit,
            &c.handedness,
        ) {
            return Some(found);
        }
        if !(c.fx > 0.0 && c.fy > 0.0) {
            return Some((
                ResolutionStatus::Unsupported,
                "fx and fy must be positive".into(),
            ));
        }
        None
    }

    fn resolves_regions(&self) -> bool {
        true
    }

    fn resolve_point(
        &self,
        sketch: &RobotSketch,
        [u, v]: [f64; 2],
    ) -> (ResolutionStatus, Option<[f64; 2]>, Option<f64>, String) {
        let c = &self.calibration;
        if c.depth_observation_id != sketch.reference_observation_id {
            return (
                ResolutionStatus::MissingDepth,
                None,
                None,
                format!(
                    "the depth belongs to observation {:?}, the plan to {:?}",
                    c.depth_observation_id, sketch.reference_observation_id
                ),
            );
        }
        let nearest = c
            .depth
            .iter()
            .map(|sample| ((sample.xy[0] - u).hypot(sample.xy[1] - v), sample))
            .filter(|(distance, _)| *distance <= c.sample_radius_px)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, sample)) = nearest else {
            return (
                ResolutionStatus::MissingDepth,
                None,
                None,
                "no depth sample near this pixel".into(),
            );
        };
        let Some(depth) = sample.depth.filter(|d| d.is_finite() && *d > 0.0) else {
            return (
                ResolutionStatus::MissingDepth,
                None,
                None,
                "the depth sample here has no reading".into(),
            );
        };
        let camera = [(u - c.cx) / c.fx * depth, (v - c.cy) / c.fy * depth, depth];
        let m = c.camera_to_frame;
        let row = |r: usize| {
            m[r * 4] * camera[0]
                + m[r * 4 + 1] * camera[1]
                + m[r * 4 + 2] * camera[2]
                + m[r * 4 + 3]
        };
        (
            ResolutionStatus::Resolved,
            Some([row(0), row(1)]),
            Some(row(2)),
            "back-projected with depth and extrinsics".into(),
        )
    }
}

/// A drawing calibrated to a map frame by `docsvg spatial` (RFC #316):
/// drawing units to metres on the map plane, no height.
#[derive(Clone, Debug)]
pub struct DrawingFrameAdapter {
    pub manifest: SpatialManifest,
}

impl FrameResolutionAdapter for DrawingFrameAdapter {
    fn info(&self) -> FrameAdapterInfo {
        FrameAdapterInfo {
            adapter_id: "spatial-map".into(),
            kind: "drawing-map".into(),
            frame_id: self.manifest.frame.frame_id.clone(),
            unit: self.manifest.frame.unit.clone(),
            handedness: "right".into(),
            calibration_id: "spatial".into(),
            calibration_revision: self
                .manifest
                .calibration
                .revision
                .clone()
                .unwrap_or_default(),
            dimensions: 2,
        }
    }

    fn check(&self, sketch: &RobotSketch) -> Option<(ResolutionStatus, String)> {
        if sketch.space.kind != SpaceKind::DrawingUnit {
            return Some((
                ResolutionStatus::Unsupported,
                "a spatial calibration resolves drawing-unit sketches".into(),
            ));
        }
        let ours = sketch.source.content_hash.trim_start_matches("sha256:");
        if ours != self.manifest.source.sha256.trim_start_matches("sha256:") {
            return Some((
                ResolutionStatus::StaleCalibration,
                "the calibration was made for another revision of the drawing".into(),
            ));
        }
        if self.manifest.calibration.status == CalibrationStatus::Refused
            || self.manifest.frame.drawing_to_map.is_none()
        {
            return Some((
                ResolutionStatus::StaleCalibration,
                format!(
                    "the spatial calibration was refused: {}",
                    self.manifest.calibration.basis
                ),
            ));
        }
        if let Some(named) = &sketch.observation.calibration_revision
            && Some(named.text()) != self.manifest.calibration.revision
        {
            return Some((
                ResolutionStatus::StaleCalibration,
                format!(
                    "the sketch names calibration revision {:?}, the map was built with {:?}",
                    named.text(),
                    self.manifest.calibration.revision
                ),
            ));
        }
        None
    }

    fn resolves_regions(&self) -> bool {
        true
    }

    fn resolve_point(
        &self,
        _sketch: &RobotSketch,
        xy: [f64; 2],
    ) -> (ResolutionStatus, Option<[f64; 2]>, Option<f64>, String) {
        let Some(matrix) = self.manifest.frame.drawing_to_map else {
            return (
                ResolutionStatus::StaleCalibration,
                None,
                None,
                "no transform".into(),
            );
        };
        let basis = if self.manifest.calibration.status == CalibrationStatus::Unverified {
            "on the map plane through an unverified calibration (no redundant control points)"
        } else {
            "on the map plane through a measured calibration"
        };
        (
            ResolutionStatus::Resolved,
            Some(apply(matrix, xy)),
            None,
            basis.into(),
        )
    }
}

/// Resolves every place of a sketch with `adapter`, and says whether an
/// intent for a Cartesian executor could be assembled. It never can here
/// without a grasp pose, which no adapter in this crate gives: a 2D sketch
/// fixes no grasp, path, contact force or joint trajectory.
#[must_use]
pub fn resolve_physical(
    sketch: &RobotSketch,
    adapter: &dyn FrameResolutionAdapter,
) -> PhysicalResolution {
    let info = adapter.info();
    let refusal = adapter.check(sketch);
    let mut points = Vec::new();
    let place = |id: &str, role: String, xy: [f64; 2], points: &mut Vec<PointResolution>| {
        let (status, frame_xy, frame_z, basis) = match &refusal {
            Some((status, why)) => (*status, None, None, why.clone()),
            None => adapter.resolve_point(sketch, xy),
        };
        points.push(PointResolution {
            primitive_id: id.into(),
            role,
            sketch_xy: xy,
            status,
            frame_xy,
            frame_z,
            basis,
        });
    };
    for primitive in &sketch.primitives {
        let id = primitive.id.as_str();
        match primitive.kind {
            PrimitiveKind::Point => {
                if let Some(xy) = primitive.xy {
                    place(id, "point".into(), xy, &mut points);
                }
            }
            PrimitiveKind::Box => {
                if let Some([x0, y0, x1, y1]) = primitive.xyxy {
                    let centre = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
                    if adapter.resolves_regions() || refusal.is_some() {
                        place(id, "box-centre".into(), centre, &mut points);
                    } else {
                        points.push(PointResolution {
                            primitive_id: id.into(),
                            role: "box-centre".into(),
                            sketch_xy: centre,
                            status: ResolutionStatus::Ambiguous,
                            frame_xy: None,
                            frame_z: None,
                            basis: "a box is an object in the image; a plane model cannot tell how far above the plane it is".into(),
                        });
                    }
                }
            }
            PrimitiveKind::TranslationArrow => {
                if let Some((from, to)) = sketch.arrow_ends(primitive) {
                    place(id, "arrow-from".into(), from, &mut points);
                    place(id, "arrow-to".into(), to, &mut points);
                }
            }
            PrimitiveKind::Path => {
                for (index, point) in primitive.points.iter().flatten().enumerate() {
                    place(id, format!("path-{index}"), *point, &mut points);
                }
            }
            PrimitiveKind::RotationCue => {
                points.push(PointResolution {
                    primitive_id: id.into(),
                    role: "cue-centre".into(),
                    sketch_xy: sketch.cue_center(primitive).unwrap_or([0.0, 0.0]),
                    status: ResolutionStatus::Unsupported,
                    frame_xy: None,
                    frame_z: None,
                    basis: format!(
                        "a rotation about {:?} of frame {:?} is not mapped to {:?}: an image axis is never taken as a robot axis",
                        primitive.axis.map(|a| a.name()),
                        primitive.axis_frame,
                        info.frame_id
                    ),
                });
            }
        }
    }
    // A refused calibration is the reason for every point: say that, not
    // the worst point.
    let status = match &refusal {
        Some((status, _)) => *status,
        None => points
            .iter()
            .map(|p| p.status)
            .max()
            .unwrap_or(ResolutionStatus::Unsupported),
    };
    let mut reasons = Vec::new();
    match &sketch.intent {
        None => reasons.push("the sketch has no intent".to_string()),
        Some(intent) => {
            for (what, reference) in [
                ("target", &intent.target_ref),
                ("destination", &intent.destination_ref),
            ] {
                match reference {
                    None => reasons.push(format!("the intent names no {what}")),
                    Some(id) => {
                        if !points.iter().any(|p| &p.primitive_id == id)
                            || points
                                .iter()
                                .filter(|p| &p.primitive_id == id)
                                .any(|p| p.status != ResolutionStatus::Resolved)
                        {
                            reasons.push(format!("the {what} {id:?} is not resolved"));
                        }
                    }
                }
            }
        }
    }
    reasons.push("no grasp pose is resolved: a sketch fixes no grasp, path, contact force or joint trajectory, and no adapter here supplies one".into());
    PhysicalResolution {
        format: RESOLUTION_FORMAT.into(),
        sketch_id: sketch.sketch_id.clone(),
        plan_revision: sketch.plan_revision,
        content_hash: super::content_hash(sketch),
        adapter: info,
        status,
        points,
        cartesian_intent: CartesianIntent {
            status: "refused".into(),
            reasons,
        },
        notes: vec![
            "resolution is a step of the cartesian-intent path only; a policy-native-action profile does not need it".into(),
            "reachability, collisions and the machine's limits are checked by a planner and an executor, not here".into(),
        ],
    }
}
