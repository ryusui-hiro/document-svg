//! From drawing coordinates to the map frame: a transform fitted to
//! control points (with residuals) or built from the unit the drawing
//! declares, and the checks that refuse a scale nobody established.

use serde::{Deserialize, Serialize};

use super::spec::{CalibrationSpec, FitModel, Method};
use super::{Check, round};
use crate::fabrication::{Drawing, SourceFormat};
use crate::ir::Matrix;
use crate::sdk::geometry::{apply, invert};

/// Largest residual accepted by default, in metres.
pub const DEFAULT_MAX_RESIDUAL_M: f64 = 0.02;
/// How far a fitted scale may differ from the declared unit times the
/// stated drawing scale before it is a unit mismatch.
pub const SCALE_AGREEMENT: f64 = 0.01;

/// How far the calibration can be trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CalibrationStatus {
    /// Fitted with more points than the model needs; every residual is
    /// within the limit.
    Measured,
    /// Exactly as many points as the model needs, or the declared unit:
    /// the transform is defined but nothing checks it.
    Unverified,
    /// Missing, stale, insufficient, out of tolerance or in the wrong unit.
    Refused,
}

/// One control point after the fit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointResidual {
    pub id: String,
    pub drawing: [f64; 2],
    pub map: [f64; 2],
    /// Where the transform puts the drawing point, in metres.
    pub fitted: [f64; 2],
    pub residual_m: f64,
}

/// The calibration as used.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Calibration {
    pub revision: Option<String>,
    pub method: Option<Method>,
    pub model: Option<FitModel>,
    pub status: CalibrationStatus,
    /// Where the transform came from, in words.
    pub basis: String,
    /// Metres per drawing unit (the square root of the determinant for an
    /// affine fit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_m_per_unit: Option<f64>,
    /// Largest over smallest stretch of an affine fit; 1 for a similarity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anisotropy: Option<f64>,
    /// Counter-clockwise turn of the drawing's +x in the map frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation_deg: Option<f64>,
    /// N in 1:N, when the drawing declares its unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implied_drawing_scale: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<PointResidual>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rms_residual_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_residual_m: Option<f64>,
    pub max_residual_allowed_m: f64,
}

/// A usable transform.
#[derive(Clone, Copy, Debug)]
pub(super) struct Solved {
    pub matrix: Matrix,
    pub inverse: Matrix,
    pub scale: f64,
}

fn unit_mm(name: &str) -> Option<f64> {
    Some(match name.to_ascii_lowercase().as_str() {
        "mm" => 1.0,
        "cm" => 10.0,
        "dm" => 100.0,
        "m" => 1000.0,
        "in" | "inch" => 25.4,
        "ft" => 304.8,
        "yd" => 914.4,
        _ => return None,
    })
}

/// Work out the transform, adding a check for everything that stops or
/// weakens it.
pub(super) fn solve(
    spec: Option<&CalibrationSpec>,
    drawing: &Drawing,
    checks: &mut Vec<Check>,
) -> (Calibration, Option<Solved>) {
    let refused = |basis: String, allowed: f64| Calibration {
        revision: spec.map(|s| s.revision.clone()),
        method: spec.map(|s| s.method),
        model: spec.map(|s| s.model),
        status: CalibrationStatus::Refused,
        basis,
        scale_m_per_unit: None,
        anisotropy: None,
        rotation_deg: None,
        implied_drawing_scale: None,
        points: Vec::new(),
        rms_residual_m: None,
        max_residual_m: None,
        max_residual_allowed_m: allowed,
    };
    let Some(spec) = spec else {
        checks.push(Check::error(
            "calibration-missing",
            "the specification has no calibration: without control points or a declared unit and drawing scale the drawing has no size in metres, and no map is written",
        ));
        return (refused("missing".into(), DEFAULT_MAX_RESIDUAL_M), None);
    };
    let allowed = spec.max_residual_m.unwrap_or(DEFAULT_MAX_RESIDUAL_M);
    let errors_before = checks.iter().filter(|c| c.is_error()).count();
    if !(allowed.is_finite() && allowed > 0.0) {
        checks.push(Check::error(
            "calibration-invalid",
            "max_residual_m must be a positive number of metres",
        ));
    }
    if spec.revision.trim().is_empty() {
        checks.push(Check::error(
            "calibration-invalid",
            "calibration.revision is empty: name the calibration so results can be traced to it",
        ));
    }
    if spec.map_unit != "m" {
        checks.push(Check::error(
            "unit-mismatch",
            format!(
                "calibration.map_unit is {:?}: map coordinates are in metres (ROS REP 103); convert the control points to m",
                spec.map_unit
            ),
        ));
    }
    match &spec.source_sha256 {
        Some(hash) if !hash.eq_ignore_ascii_case(&drawing.sha256) => {
            checks.push(Check::error(
                "calibration-stale",
                format!(
                    "the calibration was made on a drawing with SHA-256 {hash}, but this drawing is {}: the drawing changed, so check the control points and update the calibration",
                    drawing.sha256
                ),
            ));
        }
        Some(_) => {}
        None => checks.push(Check::warning(
            "calibration-unbound",
            "calibration.source_sha256 is not given, so nothing shows the calibration belongs to this drawing; set it to the drawing's SHA-256",
        )),
    }
    let declared_mm = drawing.declared_millimetres_per_unit;
    if let Some(expected) = &spec.drawing_unit {
        match (unit_mm(expected), &drawing.declared_unit, declared_mm) {
            (None, _, _) => checks.push(Check::error(
                "unit-mismatch",
                format!("calibration.drawing_unit {expected:?} is not a length unit (mm, cm, m, in, ft)"),
            )),
            (Some(_), None, _) | (Some(_), _, None) => checks.push(Check::error(
                "unit-mismatch",
                format!(
                    "the specification expects a drawing in {expected}, but the drawing declares no unit: {}",
                    drawing.unit_evidence
                ),
            )),
            (Some(mm), Some(name), Some(declared)) => {
                if (mm - declared).abs() > 1e-9 * mm.max(declared) {
                    checks.push(Check::error(
                        "unit-mismatch",
                        format!(
                            "the specification expects a drawing in {expected}, but it declares {name} ({})",
                            drawing.unit_evidence
                        ),
                    ));
                }
            }
        }
    }
    if let Some(scale) = spec.drawing_scale
        && !(scale.is_finite() && scale > 0.0)
    {
        checks.push(Check::error(
            "calibration-invalid",
            "drawing_scale is N in 1:N and must be positive",
        ));
    }
    let flip = drawing.format == SourceFormat::Svg;
    let bounds = drawing.bounds;
    let extent = drawing.extent();

    let (matrix, mut calibration) = match spec.method {
        Method::ControlPoints => {
            let mut ids = std::collections::BTreeSet::new();
            for point in &spec.control_points {
                if !ids.insert(point.id.as_str()) {
                    checks.push(Check::error(
                        "calibration-invalid",
                        format!("control point id {:?} is used twice", point.id),
                    ));
                }
                if let Some([x0, y0, x1, y1]) = bounds {
                    let margin = 0.05 * extent;
                    let [x, y] = point.drawing;
                    if x < x0 - margin || x > x1 + margin || y < y0 - margin || y > y1 + margin {
                        checks.push(Check::warning(
                            "control-point-outside-drawing",
                            format!(
                                "control point {:?} at drawing ({x}, {y}) is outside the drawn geometry ({x0}, {y0})-({x1}, {y1}): check that it is in drawing units",
                                point.id
                            ),
                        ));
                    }
                }
            }
            let needed = match spec.model {
                FitModel::Similarity => 2,
                FitModel::Affine => 3,
            };
            if spec.control_points.len() < needed {
                checks.push(Check::error(
                    "calibration-insufficient",
                    format!(
                        "a {} fit needs at least {needed} control points and {} were given",
                        model_name(spec.model),
                        spec.control_points.len()
                    ),
                ));
                return (refused("insufficient control points".into(), allowed), None);
            }
            let drawing_points: Vec<[f64; 2]> =
                spec.control_points.iter().map(|p| p.drawing).collect();
            let map_points: Vec<[f64; 2]> = spec.control_points.iter().map(|p| p.map).collect();
            let fitted = match spec.model {
                FitModel::Similarity => similarity(&drawing_points, &map_points, flip),
                FitModel::Affine => affine(&drawing_points, &map_points),
            };
            let Some(matrix) = fitted.map(tidy) else {
                checks.push(Check::error(
                    "calibration-insufficient",
                    match spec.model {
                        FitModel::Similarity => "the control points coincide in the drawing: they fix no scale or direction",
                        FitModel::Affine => "the control points lie on one line in the drawing: an affine fit needs three not on a line",
                    },
                ));
                return (refused("degenerate control points".into(), allowed), None);
            };
            let mut points = Vec::new();
            let mut sum = 0.0;
            let mut worst: Option<(f64, &str)> = None;
            for point in &spec.control_points {
                let fitted = apply(matrix, point.drawing);
                let residual = (fitted[0] - point.map[0]).hypot(fitted[1] - point.map[1]);
                sum += residual * residual;
                if worst.is_none_or(|(w, _)| residual > w) {
                    worst = Some((residual, &point.id));
                }
                points.push(PointResidual {
                    id: point.id.clone(),
                    drawing: point.drawing,
                    map: point.map,
                    fitted: [round(fitted[0]), round(fitted[1])],
                    residual_m: round(residual),
                });
            }
            let rms = (sum / points.len() as f64).sqrt();
            let (max, worst_id) = worst.unwrap_or((0.0, ""));
            let redundant = spec.control_points.len() > needed;
            if max > allowed {
                checks.push(Check::error(
                    "calibration-residual",
                    format!(
                        "control point {worst_id:?} is {:.4} m from where the {} fit puts it (largest allowed {allowed} m): a point is misread, in the wrong unit, or the drawing is distorted",
                        max,
                        model_name(spec.model)
                    ),
                ));
            } else if !redundant {
                checks.push(Check::warning(
                    "calibration-unverified",
                    format!(
                        "{} control points fix a {} fit exactly, so the residuals are zero by construction; add another point to measure the error",
                        spec.control_points.len(),
                        model_name(spec.model)
                    ),
                ));
            }
            let calibration = Calibration {
                revision: Some(spec.revision.clone()),
                method: Some(spec.method),
                model: Some(spec.model),
                status: if redundant {
                    CalibrationStatus::Measured
                } else {
                    CalibrationStatus::Unverified
                },
                basis: format!(
                    "{} fit to {} control points{}",
                    model_name(spec.model),
                    spec.control_points.len(),
                    if flip {
                        "; the SVG's downward y is turned to the map's upward y"
                    } else {
                        ""
                    }
                ),
                scale_m_per_unit: None,
                anisotropy: None,
                rotation_deg: None,
                implied_drawing_scale: None,
                points,
                rms_residual_m: Some(round(rms)),
                max_residual_m: Some(round(max)),
                max_residual_allowed_m: allowed,
            };
            (matrix, calibration)
        }
        Method::Declared => {
            let Some(mm) = declared_mm else {
                checks.push(Check::error(
                    "scale-unknown",
                    format!(
                        "the declared method needs a drawing that declares its unit, and this one does not: {}. SVG px, pt and unitless lengths are not taken as metres; use control points instead",
                        drawing.unit_evidence
                    ),
                ));
                return (refused("no declared unit".into(), allowed), None);
            };
            let Some(drawing_scale) = spec.drawing_scale else {
                checks.push(Check::error(
                    "scale-unknown",
                    "the declared method needs calibration.drawing_scale, N in 1:N (1 for a drawing at full size)",
                ));
                return (refused("no drawing scale".into(), allowed), None);
            };
            let Some(anchor) = &spec.anchor else {
                checks.push(Check::error(
                    "calibration-insufficient",
                    "the declared method needs calibration.anchor: one drawing point and its map position",
                ));
                return (refused("no anchor".into(), allowed), None);
            };
            let rotation = spec.rotation_deg.unwrap_or(0.0);
            if !drawing_scale.is_finite() || drawing_scale <= 0.0 {
                return (refused("invalid drawing scale".into(), allowed), None);
            }
            let k = mm / 1000.0 * drawing_scale;
            let (sin, cos) = rotation.to_radians().sin_cos();
            let (alpha, beta) = (significant(k * cos), significant(k * sin));
            let fy = if flip { -1.0 } else { 1.0 };
            let mut matrix = [alpha, beta, -beta * fy, alpha * fy, 0.0, 0.0];
            let at = apply(matrix, anchor.drawing);
            matrix[4] = anchor.map[0] - at[0];
            matrix[5] = anchor.map[1] - at[1];
            let matrix = tidy(matrix);
            checks.push(Check::warning(
                "calibration-unverified",
                "the scale is the drawing's declared unit times the stated drawing scale; no control point measures it",
            ));
            let calibration = Calibration {
                revision: Some(spec.revision.clone()),
                method: Some(spec.method),
                model: None,
                status: CalibrationStatus::Unverified,
                basis: format!(
                    "declared: {}; drawn at 1:{drawing_scale}; rotated {rotation} degrees; anchored at drawing ({}, {}) = map ({}, {})",
                    drawing.unit_evidence,
                    anchor.drawing[0],
                    anchor.drawing[1],
                    anchor.map[0],
                    anchor.map[1]
                ),
                scale_m_per_unit: None,
                anisotropy: None,
                rotation_deg: None,
                implied_drawing_scale: None,
                points: Vec::new(),
                rms_residual_m: None,
                max_residual_m: None,
                max_residual_allowed_m: allowed,
            };
            (matrix, calibration)
        }
    };

    let [a, b, c, d, _, _] = matrix;
    let determinant = a * d - b * c;
    let scale = determinant.abs().sqrt();
    // Singular values of the linear part, for the anisotropy.
    let (p, q) = ((a + d) / 2.0, (a - d) / 2.0);
    let (r, s) = ((b + c) / 2.0, (b - c) / 2.0);
    let (h1, h2) = (p.hypot(s), q.hypot(r));
    let (big, small) = (h1 + h2, (h1 - h2).abs());
    let anisotropy = if small > 0.0 {
        big / small
    } else {
        f64::INFINITY
    };
    let finite = |v: f64| v.is_finite().then(|| round_sig(v));
    calibration.scale_m_per_unit = finite(scale).filter(|s| *s > 0.0);
    calibration.anisotropy = finite(anisotropy);
    // The direction of the drawing's +x on the map.
    calibration.rotation_deg = finite(b.atan2(a).to_degrees());
    let mirrored = (determinant < 0.0) != flip;
    if mirrored {
        checks.push(Check::error(
            "calibration-mirrored",
            "the fitted transform mirrors the drawing: control points are probably swapped, or a y axis was taken the wrong way",
        ));
    }
    if let Some(mm) = declared_mm {
        let implied = scale * 1000.0 / mm;
        calibration.implied_drawing_scale = Some(round_sig(implied));
        if spec.method == Method::ControlPoints {
            match spec.drawing_scale {
                Some(stated) if stated > 0.0 => {
                    if (implied - stated).abs() > SCALE_AGREEMENT * stated {
                        checks.push(Check::error(
                            "unit-mismatch",
                            format!(
                                "the control points put the drawing at 1:{} but the specification says 1:{stated} for a drawing in {}: a unit or a scale is wrong",
                                round_display(implied),
                                drawing.declared_unit.as_deref().unwrap_or("?")
                            ),
                        ));
                    }
                }
                _ => checks.push(Check::info(
                    "implied-scale",
                    format!(
                        "the drawing declares {} per unit and the control points make one unit {} m: the drawing is at 1:{}",
                        drawing.declared_unit.as_deref().unwrap_or("?"),
                        round_display(scale),
                        round_display(implied)
                    ),
                )),
            }
        }
    } else if spec.method == Method::ControlPoints {
        if spec.drawing_scale.is_some() {
            checks.push(Check::error(
                "unit-mismatch",
                format!(
                    "drawing_scale is given but the drawing declares no unit to apply it to: {}",
                    drawing.unit_evidence
                ),
            ));
        }
        checks.push(Check::info(
            "scale-from-control-points",
            format!(
                "the drawing declares no physical unit ({}); its size comes from the control points alone",
                drawing.unit_evidence
            ),
        ));
    }
    let failed = checks.iter().filter(|c| c.is_error()).count() > errors_before;
    let Some(inverse) = invert(matrix).map(tidy) else {
        calibration.status = CalibrationStatus::Refused;
        checks.push(Check::error(
            "calibration-insufficient",
            "the transform flattens the drawing",
        ));
        return (calibration, None);
    };
    if failed {
        calibration.status = CalibrationStatus::Refused;
        return (calibration, None);
    }
    (
        calibration,
        Some(Solved {
            matrix,
            inverse,
            scale,
        }),
    )
}

fn model_name(model: FitModel) -> &'static str {
    match model {
        FitModel::Similarity => "similarity",
        FitModel::Affine => "affine",
    }
}

/// Least-squares rotation, uniform scale and translation from drawing to
/// map points; with `flip` the drawing's y is negated first (SVG).
pub(super) fn similarity(drawing: &[[f64; 2]], map: &[[f64; 2]], flip: bool) -> Option<Matrix> {
    let n = drawing.len() as f64;
    let fy = if flip { -1.0 } else { 1.0 };
    let p: Vec<[f64; 2]> = drawing.iter().map(|d| [d[0], fy * d[1]]).collect();
    let mean = |points: &[[f64; 2]]| {
        let (sx, sy) = points
            .iter()
            .fold((0.0, 0.0), |(x, y), q| (x + q[0], y + q[1]));
        [sx / n, sy / n]
    };
    let (pm, qm) = (mean(&p), mean(map));
    let (mut sxx, mut sxy, mut spp) = (0.0, 0.0, 0.0);
    for (pi, qi) in p.iter().zip(map) {
        let (px, py) = (pi[0] - pm[0], pi[1] - pm[1]);
        let (qx, qy) = (qi[0] - qm[0], qi[1] - qm[1]);
        sxx += px * qx + py * qy;
        sxy += px * qy - py * qx;
        spp += px * px + py * py;
    }
    let spread = p
        .iter()
        .map(|q| q[0].abs().max(q[1].abs()))
        .fold(0.0, f64::max);
    if spp.is_nan() || spp <= 1e-18 * spread * spread * n || spp == 0.0 {
        return None;
    }
    let (alpha, beta) = (sxx / spp, sxy / spp);
    let tx = qm[0] - (alpha * pm[0] - beta * pm[1]);
    let ty = qm[1] - (beta * pm[0] + alpha * pm[1]);
    let matrix = [alpha, beta, -beta * fy, alpha * fy, tx, ty];
    matrix.iter().all(|v| v.is_finite()).then_some(matrix)
}

/// Least-squares affine map from drawing to map points.
pub(super) fn affine(drawing: &[[f64; 2]], map: &[[f64; 2]]) -> Option<Matrix> {
    let n = drawing.len() as f64;
    let mean = |points: &[[f64; 2]]| {
        let (sx, sy) = points
            .iter()
            .fold((0.0, 0.0), |(x, y), q| (x + q[0], y + q[1]));
        [sx / n, sy / n]
    };
    let (pm, qm) = (mean(drawing), mean(map));
    let (mut sxx, mut sxy, mut syy) = (0.0, 0.0, 0.0);
    let (mut sxu, mut syu, mut sxv, mut syv) = (0.0, 0.0, 0.0, 0.0);
    for (pi, qi) in drawing.iter().zip(map) {
        let (x, y) = (pi[0] - pm[0], pi[1] - pm[1]);
        let (u, v) = (qi[0] - qm[0], qi[1] - qm[1]);
        sxx += x * x;
        sxy += x * y;
        syy += y * y;
        sxu += x * u;
        syu += y * u;
        sxv += x * v;
        syv += y * v;
    }
    let det = sxx * syy - sxy * sxy;
    if det.is_nan() || det <= 1e-12 * (sxx * syy).max(f64::MIN_POSITIVE) {
        return None;
    }
    // [a c] solves [sxx sxy; sxy syy] [a; c] = [sxu; syu], and likewise b, d.
    let a = (sxu * syy - syu * sxy) / det;
    let c = (syu * sxx - sxu * sxy) / det;
    let b = (sxv * syy - syv * sxy) / det;
    let d = (syv * sxx - sxv * sxy) / det;
    let e = qm[0] - (a * pm[0] + c * pm[1]);
    let f = qm[1] - (b * pm[0] + d * pm[1]);
    let matrix = [a, b, c, d, e, f];
    matrix.iter().all(|v| v.is_finite()).then_some(matrix)
}

/// A transform with every entry to 12 significant digits and the linear
/// entries that are noise next to the others set to zero, so it is written
/// and read back as the same numbers.
pub(super) fn tidy(matrix: Matrix) -> Matrix {
    let largest = matrix[..4].iter().fold(0.0f64, |m, v| m.max(v.abs()));
    let mut out = matrix.map(significant);
    for v in &mut out[..4] {
        if v.abs() < largest * 1e-12 {
            *v = 0.0;
        }
    }
    out
}

/// `value` to 12 significant digits.
pub(super) fn significant(value: f64) -> f64 {
    if value == 0.0 || !value.is_finite() {
        return value;
    }
    let scale = 10f64.powi(11 - value.abs().log10().floor() as i32);
    let rounded = (value * scale).round() / scale;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn round_sig(value: f64) -> f64 {
    significant(value)
}

fn round_display(value: f64) -> f64 {
    let rounded = significant(value);
    (rounded * 1e6).round() / 1e6
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_recovers_rotation_scale_and_flip() {
        // Drawing (SVG, y down) at 1 unit = 0.02 m, turned 30 degrees, moved.
        let (s, c) = 30f64.to_radians().sin_cos();
        let truth = |p: [f64; 2]| {
            let (x, y) = (p[0] * 0.02, -p[1] * 0.02);
            [c * x - s * y + 3.0, s * x + c * y - 1.5]
        };
        let drawing = [[0.0, 0.0], [500.0, 0.0], [500.0, 400.0], [0.0, 400.0]];
        let map: Vec<_> = drawing.iter().map(|p| truth(*p)).collect();
        let matrix = similarity(&drawing, &map, true).unwrap();
        for p in drawing {
            let (got, want) = (apply(matrix, p), truth(p));
            assert!((got[0] - want[0]).abs() < 1e-9 && (got[1] - want[1]).abs() < 1e-9);
        }
        let affine = affine(&drawing, &map).unwrap();
        for (x, y) in matrix.iter().zip(affine.iter()) {
            assert!((x - y).abs() < 1e-9);
        }
    }

    #[test]
    fn degenerate_points_are_refused() {
        assert!(similarity(&[[1.0, 1.0], [1.0, 1.0]], &[[0.0, 0.0], [1.0, 0.0]], false).is_none());
        assert!(
            affine(
                &[[0.0, 0.0], [1.0, 1.0], [2.0, 2.0]],
                &[[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]]
            )
            .is_none()
        );
    }
}
