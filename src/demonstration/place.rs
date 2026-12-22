//! Whether a sketch on a camera frame reaches a keepout area of the map.

use std::path::Path;

use super::model::{KeepoutCheck, PlaceStatus};
use super::{Refusal, Setup, refusal};
use crate::action_sketch::{
    FrameResolutionAdapter, PlanarCalibration, PlanarFrameAdapter, PrimitiveKind, ResolutionStatus,
    RobotSketch,
};
use crate::spatial::RegionClass;
use crate::spatial::plan::Plan;

/// Points along a box's side and along an arrow.
const SAMPLES: usize = 33;

/// The plane the camera sees and the map its keepout areas are on.
pub struct Ground {
    adapter: PlanarFrameAdapter,
    plan: Plan,
    clearance: f64,
}

/// What a sketch reaches.
pub(super) struct Place {
    pub status: PlaceStatus,
    pub keepouts: Vec<String>,
    /// Why it was not checked.
    pub why: Option<String>,
}

impl Ground {
    /// The calibration of the camera's plane and the folder `docsvg spatial
    /// map` wrote, in the same frame. `clearance` is kept from every
    /// keepout area, in metres.
    ///
    /// # Errors
    ///
    /// When the map does not read back as written, the two are in different
    /// frames, or the clearance is not 0 or more.
    pub fn open(
        calibration: PlanarCalibration,
        map: &Path,
        clearance: f64,
    ) -> Result<Self, Refusal> {
        if !(clearance.is_finite() && clearance >= 0.0) {
            return Err(refusal(
                "invalid_clearance",
                None,
                format!("the clearance is 0 metres or more, not {clearance}"),
            ));
        }
        let plan =
            Plan::open(map).map_err(|problem| refusal("invalid_map", None, problem.to_string()))?;
        let frame = &plan.manifest.frame.frame_id;
        if *frame != calibration.frame_id {
            return Err(refusal(
                "frame_mismatch",
                Some(&calibration.frame_id),
                format!(
                    "the calibration is to frame {:?}, the map is in {frame:?}",
                    calibration.frame_id
                ),
            ));
        }
        Ok(Self {
            adapter: PlanarFrameAdapter { calibration },
            plan,
            clearance,
        })
    }

    pub(super) fn check_setup(&self, setup: &Setup) -> Result<(), Refusal> {
        let camera = &self.adapter.calibration.camera_id;
        if *camera == setup.camera_id {
            return Ok(());
        }
        Err(refusal(
            "camera_mismatch",
            Some("camera_id"),
            format!(
                "the calibration is of camera {camera:?}, the demonstration was recorded with {:?}",
                setup.camera_id
            ),
        ))
    }

    pub(super) fn calibration(&self) -> &PlanarCalibration {
        &self.adapter.calibration
    }

    pub(super) fn describe(&self) -> KeepoutCheck {
        let calibration = self.calibration();
        KeepoutCheck {
            calibration_id: calibration.calibration_id.clone(),
            calibration_revision: calibration.revision.clone(),
            frame_id: calibration.frame_id.clone(),
            map_geometry_revision: self.plan.manifest.revision.geometry_revision.clone(),
            clearance: self.clearance,
            areas: self
                .plan
                .manifest
                .regions
                .iter()
                .filter(|region| region.class == RegionClass::Keepout)
                .map(|region| region.id.clone())
                .collect(),
        }
    }

    /// Every box and arrow of `sketch` laid on the plane, against every
    /// keepout area.
    pub(super) fn place(&self, sketch: &RobotSketch) -> Place {
        if let Some((_, why)) = self.adapter.check(sketch) {
            return Place {
                status: PlaceStatus::NotChecked,
                keepouts: Vec::new(),
                why: Some(why),
            };
        }
        let mut keepouts: Vec<String> = Vec::new();
        let mut why = None;
        for primitive in &sketch.primitives {
            let rows: Vec<Vec<[f64; 2]>> = match (primitive.kind, primitive.xyxy) {
                (PrimitiveKind::Box, Some([x0, y0, x1, y1])) => (0..SAMPLES)
                    .map(|j| {
                        let y = between(y0, y1, j);
                        (0..SAMPLES).map(|i| [between(x0, x1, i), y]).collect()
                    })
                    .collect(),
                _ => match sketch.arrow_ends(primitive) {
                    Some((a, b)) => vec![
                        (0..SAMPLES)
                            .map(|i| [between(a[0], b[0], i), between(a[1], b[1], i)])
                            .collect(),
                    ],
                    None => continue,
                },
            };
            let mut placed: Vec<Vec<Option<[f64; 2]>>> = Vec::new();
            for row in rows {
                let mut line = Vec::new();
                for point in row {
                    let (status, xy, _, basis) = self.adapter.resolve_point(sketch, point);
                    let xy = xy.filter(|_| status == ResolutionStatus::Resolved);
                    if xy.is_none() {
                        why.get_or_insert_with(|| format!("{}: {basis}", primitive.id));
                    }
                    line.push(xy);
                }
                placed.push(line);
            }
            // Nothing between two samples is further from one of them than
            // half the widest cell's diagonal.
            let mut gap: f64 = 0.0;
            for (j, line) in placed.iter().enumerate() {
                for (i, here) in line.iter().enumerate() {
                    for next in [(j, i + 1), (j + 1, i), (j + 1, i + 1)] {
                        if let (Some(a), Some(Some(b))) =
                            (here, placed.get(next.0).and_then(|row| row.get(next.1)))
                        {
                            gap = gap.max((a[0] - b[0]).hypot(a[1] - b[1]));
                        }
                    }
                }
            }
            for point in placed.iter().flatten().flatten() {
                for region in
                    self.plan
                        .regions_at(RegionClass::Keepout, *point, self.clearance + gap / 2.0)
                {
                    if !keepouts.contains(&region.id) {
                        keepouts.push(region.id.clone());
                    }
                }
            }
        }
        keepouts.sort();
        Place {
            status: if !keepouts.is_empty() {
                PlaceStatus::Keepout
            } else if why.is_some() {
                PlaceStatus::NotChecked
            } else {
                PlaceStatus::Clear
            },
            keepouts,
            why,
        }
    }
}

fn between(from: f64, to: f64, index: usize) -> f64 {
    from + (to - from) * index as f64 / (SAMPLES - 1) as f64
}
