//! An entity's object coordinate system: its extrusion direction, the
//! arbitrary-axis rule that turns it into X and Y axes, and projecting OCS
//! points and circles onto the world XY plane.

use super::Cursor;

pub(super) type Vec3 = (f64, f64, f64);

fn vec3_normalize(v: Vec3) -> Vec3 {
    let len = (v.0 * v.0 + v.1 * v.1 + v.2 * v.2).sqrt();
    if len > 1e-10 {
        (v.0 / len, v.1 / len, v.2 / len)
    } else {
        // Degenerate/zero extrusion vector in the file; fall back to the
        // WCS-aligned default rather than propagating a NaN.
        (0.0, 0.0, 1.0)
    }
}

fn vec3_cross(a: Vec3, b: Vec3) -> Vec3 {
    (
        a.1 * b.2 - a.2 * b.1,
        a.2 * b.0 - a.0 * b.2,
        a.0 * b.1 - a.1 * b.0,
    )
}

/// True when `v` is close enough to the default WCS-aligned `(0,0,1)`
/// extrusion that the OCS-to-WCS transform is the identity. Used both as a
/// fast path and to keep untouched entities free of floating-point noise.
pub(super) fn is_default_extrusion(v: Vec3) -> bool {
    v.0.abs() < 1e-9 && v.1.abs() < 1e-9 && (v.2 - 1.0).abs() < 1e-9
}

/// AutoCAD's "Arbitrary Axis Algorithm": derives an Object Coordinate
/// System's X/Y/Z basis (as WCS vectors) from just an entity's extrusion
/// (normal) vector — the same construction AutoCAD itself uses, since a
/// single normal vector alone doesn't pin down a rotation about it.
pub(super) fn arbitrary_axis(extrusion: Vec3) -> (Vec3, Vec3, Vec3) {
    let n = vec3_normalize(extrusion);
    const LIMIT: f64 = 1.0 / 64.0;
    let world_ref = if n.0.abs() < LIMIT && n.1.abs() < LIMIT {
        (0.0, 1.0, 0.0)
    } else {
        (0.0, 0.0, 1.0)
    };
    let ax = vec3_normalize(vec3_cross(world_ref, n));
    let ay = vec3_cross(n, ax);
    (ax, ay, n)
}

/// Converts one Object Coordinate System point `(x, y, z)` under
/// `extrusion` (`None` meaning the WCS-aligned default) to its position in
/// World coordinates, keeping only (X, Y): every DWG/DXF entity this
/// reader draws is a flat X/Y plan view, so world Z is computed (it
/// affects X/Y whenever the OCS is tilted) and then dropped.
pub(super) fn ocs_point_to_world_xy(x: f64, y: f64, z: f64, extrusion: Option<Vec3>) -> (f64, f64) {
    let extrusion = match extrusion {
        Some(v) => v,
        None => return (x, y),
    };
    if is_default_extrusion(extrusion) {
        return (x, y);
    }
    let (ax, ay, n) = arbitrary_axis(extrusion);
    let wx = x * ax.0 + y * ay.0 + z * n.0;
    let wy = x * ax.1 + y * ay.1 + z * n.1;
    (wx, wy)
}

/// Reads a `point_3d` extrusion vector (3 little-endian `f64`s).
pub(super) fn read_extrusion(cur: &mut Cursor) -> Option<Vec3> {
    Some((cur.f64()?, cur.f64()?, cur.f64()?))
}

/// Projects a CIRCLE of the given `radius`, defined in an OCS with basis
/// vectors `ax`/`ay` (from [`arbitrary_axis`]), onto the flat WCS X/Y plan
/// view. A circle in a tilted OCS generally foreshortens into an ellipse
/// when flattened this way; this returns the projected major-axis vector
/// and axis ratio via a closed-form 2x2 SVD of the `[ax_xy | ay_xy]`
/// basis (the two columns being the WCS X/Y components of the OCS's own
/// X/Y unit axes). When the OCS plane is parallel to WCS X/Y (untilted,
/// only rotated/mirrored about Z), this naturally reduces to
/// `axis_ratio == 1.0` — a true circle, no foreshortening.
pub(super) fn project_ocs_circle(radius: f64, ax: Vec3, ay: Vec3) -> ((f64, f64), f64) {
    // M = [ax_xy | ay_xy]; M^T*M is symmetric, its eigenvalues are the
    // squared singular values (semi-axis lengths, before scaling by
    // `radius`) and its eigenvectors are M's input-space (V) directions.
    let e = ax.0 * ax.0 + ax.1 * ax.1;
    let f = ax.0 * ay.0 + ax.1 * ay.1;
    let g = ay.0 * ay.0 + ay.1 * ay.1;
    let mid = (e + g) / 2.0;
    let half_diff = ((e - g) * (e - g) / 4.0 + f * f).max(0.0).sqrt();
    let sigma1 = (mid + half_diff).max(0.0).sqrt();
    let sigma2 = (mid - half_diff).max(0.0).sqrt();

    // Eigenvector of [[e,f],[f,g]] for the larger eigenvalue (mid+half_diff).
    let v1 = if f.abs() > 1e-12 {
        let (vx, vy) = (f, mid + half_diff - e);
        let len = (vx * vx + vy * vy).sqrt();
        if len > 1e-12 {
            (vx / len, vy / len)
        } else {
            (1.0, 0.0)
        }
    } else if e >= g {
        (1.0, 0.0)
    } else {
        (0.0, 1.0)
    };

    // Output-space (major axis) direction: u1 = M*v1, normalized.
    let u1_raw = (ax.0 * v1.0 + ay.0 * v1.1, ax.1 * v1.0 + ay.1 * v1.1);
    let u1_len = (u1_raw.0 * u1_raw.0 + u1_raw.1 * u1_raw.1).sqrt();
    let u1 = if u1_len > 1e-12 {
        (u1_raw.0 / u1_len, u1_raw.1 / u1_len)
    } else {
        (1.0, 0.0)
    };

    let major_axis = (radius * sigma1 * u1.0, radius * sigma1 * u1.1);
    let axis_ratio = if sigma1 > 1e-12 {
        (sigma2 / sigma1).clamp(0.0, 1.0)
    } else {
        1.0
    };
    (major_axis, axis_ratio)
}
