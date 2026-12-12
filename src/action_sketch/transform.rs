//! The coordinate chain: canonical image pixels → preview view → device
//! pixels, and the explicit placement of an image on a page.
//!
//! Every step is an affine matrix; composing the recorded steps must give
//! the matrix the sketch records, and a round trip only loses what floating
//! point loses. CSS pixels, device pixels and the image's own pixels are
//! three spaces: a zoom, a pan or a device pixel ratio changes the second
//! map only and never the canonical coordinates.

use serde::{Deserialize, Serialize};

use super::model::{MirrorAxis, PrimitiveKind, RobotSketch, SpaceKind, ViewStep, ViewportState};
use crate::ir::{IDENTITY, Matrix};
use crate::sdk::geometry::{apply, invert, then};

/// How far a composed matrix may differ from the recorded one, per entry.
pub const MATRIX_TOLERANCE: f64 = 1e-6;
/// The round-trip tolerance, in canonical pixels, the fixtures hold to.
pub const ROUND_TRIP_TOLERANCE_PX: f64 = 1e-6;

/// The matrix and the size of the picture after `steps`, starting from a
/// `width` x `height` image.
///
/// # Errors
///
/// A step with a size that is not positive and finite, a crop outside the
/// picture, or a turn that is not whole quarter turns.
pub fn compose_steps(
    steps: &[ViewStep],
    width: f64,
    height: f64,
) -> Result<(Matrix, [f64; 2]), String> {
    let positive = |value: f64| value.is_finite() && value > 0.0;
    if !(positive(width) && positive(height)) {
        return Err("the image size must be positive".into());
    }
    let mut matrix = IDENTITY;
    let (mut w, mut h) = (width, height);
    for (index, step) in steps.iter().enumerate() {
        let (next, size) = match *step {
            ViewStep::Crop {
                x,
                y,
                width: cw,
                height: ch,
            } => {
                if !(x.is_finite() && y.is_finite() && positive(cw) && positive(ch)) {
                    return Err(format!(
                        "step {index}: the crop must be finite and positive"
                    ));
                }
                if x < 0.0 || y < 0.0 || x + cw > w + 1e-9 || y + ch > h + 1e-9 {
                    return Err(format!(
                        "step {index}: the crop leaves the {w} x {h} picture"
                    ));
                }
                ([1.0, 0.0, 0.0, 1.0, -x, -y], [cw, ch])
            }
            ViewStep::Resize {
                width: rw,
                height: rh,
            } => {
                if !(positive(rw) && positive(rh)) {
                    return Err(format!("step {index}: the size must be positive"));
                }
                ([rw / w, 0.0, 0.0, rh / h, 0.0, 0.0], [rw, rh])
            }
            ViewStep::Letterbox {
                width: lw,
                height: lh,
            } => {
                if !(positive(lw) && positive(lh)) {
                    return Err(format!("step {index}: the size must be positive"));
                }
                let scale = (lw / w).min(lh / h);
                (
                    [
                        scale,
                        0.0,
                        0.0,
                        scale,
                        (lw - w * scale) / 2.0,
                        (lh - h * scale) / 2.0,
                    ],
                    [lw, lh],
                )
            }
            ViewStep::Rotate { quarter_turns } => match quarter_turns.rem_euclid(4) {
                0 => (IDENTITY, [w, h]),
                // Clockwise as shown on a y-down screen.
                1 => ([0.0, 1.0, -1.0, 0.0, h, 0.0], [h, w]),
                2 => ([-1.0, 0.0, 0.0, -1.0, w, h], [w, h]),
                _ => ([0.0, -1.0, 1.0, 0.0, 0.0, w], [h, w]),
            },
            ViewStep::Mirror { axis } => match axis {
                MirrorAxis::Horizontal => ([-1.0, 0.0, 0.0, 1.0, w, 0.0], [w, h]),
                MirrorAxis::Vertical => ([1.0, 0.0, 0.0, -1.0, 0.0, h], [w, h]),
            },
        };
        matrix = then(matrix, next);
        (w, h) = (size[0], size[1]);
    }
    Ok((matrix, [w, h]))
}

/// The matrix from view (CSS) pixels to device pixels.
///
/// # Errors
///
/// A zoom or device pixel ratio that is not positive and finite.
pub fn viewport_matrix(viewport: &ViewportState) -> Result<Matrix, String> {
    let positive = |value: f64| value.is_finite() && value > 0.0;
    if !(positive(viewport.zoom)
        && positive(viewport.device_pixel_ratio)
        && viewport.pan.iter().all(|value| value.is_finite()))
    {
        return Err("zoom and devicePixelRatio must be positive and pan finite".into());
    }
    let (z, r) = (viewport.zoom, viewport.device_pixel_ratio);
    Ok([
        z * r,
        0.0,
        0.0,
        z * r,
        -viewport.pan[0] * r,
        -viewport.pan[1] * r,
    ])
}

/// Whether two matrices agree within [`MATRIX_TOLERANCE`] (relative to the
/// larger entries).
#[must_use]
pub fn matrices_agree(a: Matrix, b: Matrix) -> bool {
    a.iter()
        .zip(b.iter())
        .all(|(x, y)| (x - y).abs() <= MATRIX_TOLERANCE * (1.0 + x.abs().max(y.abs())))
}

/// Where a page shows the image: the rectangle `[x, y, width, height]` in
/// page points. The scale is explicit; nothing is inferred from a DPI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PagePlacement {
    pub page_id: String,
    pub rect: [f64; 4],
}

/// The spaces a sketch's coordinates can be shown in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Target {
    /// The canonical space itself.
    Canonical,
    /// View (CSS) pixels of the preview, through `imageToView`.
    View,
    /// Device pixels, through `imageToView` and the viewport.
    Device,
    /// Page points, through an explicit [`PagePlacement`].
    Page,
}

impl Target {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Target::Canonical => "canonical",
            Target::View => "view",
            Target::Device => "device",
            Target::Page => "page",
        }
    }
}

/// One primitive's coordinates in another space, beside the canonical ones.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedPrimitive {
    pub id: String,
    pub kind: PrimitiveKind,
    /// The canonical coordinates, unchanged: a box's two corners, a
    /// point, an arrow's ends, a path's points, a cue's centre.
    pub canonical: Vec<[f64; 2]>,
    /// The same points in the target space. A box turned by the transform
    /// keeps all four corners here.
    pub projected: Vec<[f64; 2]>,
}

/// A sketch shown in another space. It is a view of the sketch, not a
/// sketch: it cannot be validated, patched or sent to a policy, and it
/// names the canonical revision it was made from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SketchProjection {
    pub sketch_id: String,
    pub plan_revision: u64,
    pub content_hash: String,
    pub from_space: SpaceKind,
    pub to: Target,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    pub unit: String,
    pub matrix: Matrix,
    pub display_asset_revision: u64,
    pub viewport_revision: u64,
    pub primitives: Vec<ProjectedPrimitive>,
}

/// The canonical points of every primitive, in the order
/// [`ProjectedPrimitive::canonical`] lists them.
#[must_use]
pub fn canonical_points(sketch: &RobotSketch) -> Vec<(String, PrimitiveKind, Vec<[f64; 2]>)> {
    sketch
        .primitives
        .iter()
        .map(|primitive| {
            let points = match primitive.kind {
                PrimitiveKind::Box => primitive
                    .xyxy
                    .map(|[x0, y0, x1, y1]| vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]])
                    .unwrap_or_default(),
                PrimitiveKind::Point => primitive.xy.into_iter().collect(),
                PrimitiveKind::TranslationArrow => sketch
                    .arrow_ends(primitive)
                    .map(|(from, to)| vec![from, to])
                    .unwrap_or_default(),
                PrimitiveKind::Path => primitive.points.clone().unwrap_or_default(),
                PrimitiveKind::RotationCue => sketch.cue_center(primitive).into_iter().collect(),
            };
            (primitive.id.clone(), primitive.kind, points)
        })
        .collect()
}

/// The matrix from the sketch's space to `target`.
///
/// # Errors
///
/// A page target without a placement or for a sketch not in image pixels,
/// a device target without a viewport, or a matrix that is not usable.
pub fn target_matrix(
    sketch: &RobotSketch,
    target: Target,
    placement: Option<&PagePlacement>,
) -> Result<Matrix, String> {
    let view = sketch.display.image_to_view;
    if invert(view).is_none() {
        return Err("display.imageToView cannot be inverted".into());
    }
    match target {
        Target::Canonical => Ok(IDENTITY),
        Target::View => Ok(view),
        Target::Device => {
            let viewport = sketch
                .display
                .viewport
                .as_ref()
                .ok_or("device pixels need display.viewport")?;
            Ok(then(view, viewport_matrix(viewport)?))
        }
        Target::Page => {
            if sketch.space.kind != SpaceKind::ImagePixel {
                return Err(format!(
                    "a {} sketch is already in document coordinates; only image-pixel sketches are placed on a page",
                    sketch.space.kind.name()
                ));
            }
            let placement = placement.ok_or("page points need a placement: the page id and the rectangle the image fills, in pt")?;
            let [x, y, w, h] = placement.rect;
            if !(x.is_finite()
                && y.is_finite()
                && w.is_finite()
                && h.is_finite()
                && w > 0.0
                && h > 0.0)
            {
                return Err("the placement rectangle must be finite with a positive size".into());
            }
            let (iw, ih) = (sketch.observation.width, sketch.observation.height);
            if !(iw > 0.0 && ih > 0.0) {
                return Err("the observation size must be positive".into());
            }
            Ok([w / iw, 0.0, 0.0, h / ih, x, y])
        }
    }
}

/// The sketch's coordinates in `target`, beside the canonical ones.
///
/// # Errors
///
/// As [`target_matrix`].
pub fn project(
    sketch: &RobotSketch,
    target: Target,
    placement: Option<&PagePlacement>,
) -> Result<SketchProjection, String> {
    let matrix = target_matrix(sketch, target, placement)?;
    let primitives = canonical_points(sketch)
        .into_iter()
        .map(|(id, kind, canonical)| ProjectedPrimitive {
            id,
            kind,
            projected: canonical
                .iter()
                .map(|point| apply(matrix, *point))
                .collect(),
            canonical,
        })
        .collect();
    let unit = match target {
        Target::Canonical => sketch.space.kind.unit(),
        Target::View => "css-px",
        Target::Device => "device-px",
        Target::Page => "pt",
    };
    Ok(SketchProjection {
        sketch_id: sketch.sketch_id.clone(),
        plan_revision: sketch.plan_revision,
        content_hash: super::content_hash(sketch),
        from_space: sketch.space.kind,
        to: target,
        page_id: (target == Target::Page)
            .then(|| placement.map(|placement| placement.page_id.clone()))
            .flatten(),
        unit: unit.into(),
        matrix,
        display_asset_revision: sketch.display.display_asset_revision,
        viewport_revision: sketch.display.viewport_revision,
        primitives,
    })
}

/// A point in `target` taken back to the sketch's space.
///
/// # Errors
///
/// As [`target_matrix`], or when the matrix cannot be inverted.
pub fn unproject(
    sketch: &RobotSketch,
    target: Target,
    placement: Option<&PagePlacement>,
    point: [f64; 2],
) -> Result<[f64; 2], String> {
    let matrix = target_matrix(sketch, target, placement)?;
    let inverse = invert(matrix).ok_or("the transform cannot be inverted")?;
    Ok(apply(inverse, point))
}

/// The largest distance between each canonical point and the same point
/// taken to `target` and back: the round-trip error, in the sketch's unit.
///
/// # Errors
///
/// As [`project`].
pub fn round_trip_error(
    sketch: &RobotSketch,
    target: Target,
    placement: Option<&PagePlacement>,
) -> Result<f64, String> {
    let projection = project(sketch, target, placement)?;
    let inverse = invert(projection.matrix).ok_or("the transform cannot be inverted")?;
    let mut worst: f64 = 0.0;
    for primitive in &projection.primitives {
        for (canonical, projected) in primitive.canonical.iter().zip(&primitive.projected) {
            let back = apply(inverse, *projected);
            worst = worst.max((back[0] - canonical[0]).hypot(back[1] - canonical[1]));
        }
    }
    Ok(worst)
}
