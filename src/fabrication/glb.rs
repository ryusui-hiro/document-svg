//! A single mesh, already placed. Keep all editable data in fabrication.json.
use super::{FabricationDocument, Mesh, Operation, Unit};
use crate::error::{Error, Result};
use serde_json::json;

/// The one map between the placed part frame and glTF's frame.
///
/// The part frame is right-handed with +z the extrusion, in the frame's unit;
/// glTF is right-handed, metres, +Y up. A placed point `(x, y, z)` becomes
/// `(x, z, -y)` scaled to metres: a rotation of -90° about X (determinant +1),
/// so triangle winding and outward normals carry over unchanged and nothing is
/// mirrored or recentred. The writer, the read-back and the capability note all
/// come from here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GltfFrame {
    unit: Unit,
}

impl GltfFrame {
    /// Where each glTF axis comes from in the placed part frame.
    pub(crate) const AXES: [&'static str; 3] = ["x", "z", "-y"];
    /// The rotation part of the map, row-major: glTF = R · placed · metres per unit.
    #[cfg(test)]
    const ROTATION: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]];
    pub(crate) const NOTE: &'static str = "GLB is a non-parametric mesh in metres, Y up: placed (x, y, z) maps to (x, z, -y) before unit conversion.";

    pub(crate) fn new(unit: Unit) -> Self {
        Self { unit }
    }

    pub(crate) fn metres_per_unit(self) -> f64 {
        self.unit.millimetres() / 1000.0
    }

    fn units_per_metre(self) -> f64 {
        1000.0 / self.unit.millimetres()
    }

    /// A placed point in the frame's unit to glTF metres.
    pub(crate) fn placed_to_gltf(self, [x, y, z]: [f64; 3]) -> [f64; 3] {
        let scale = self.metres_per_unit();
        [x, z, -y].map(|v| v * scale)
    }

    /// A glTF point in metres back to the placed frame's unit.
    pub(crate) fn gltf_to_placed(self, [x, y, z]: [f64; 3]) -> [f64; 3] {
        let scale = self.units_per_metre();
        [x, -z, y].map(|v| v * scale)
    }

    /// The same map as a glTF-style column-major 4×4 matrix.
    #[cfg(test)]
    fn matrix(self) -> [f64; 16] {
        let s = self.metres_per_unit();
        let mut m = [0.0; 16];
        for (row, values) in Self::ROTATION.iter().enumerate() {
            for (column, value) in values.iter().enumerate() {
                m[column * 4 + row] = value * s;
            }
        }
        m[15] = 1.0;
        m
    }
}

fn length(size: usize) -> Result<u32> {
    u32::try_from(size).map_err(|_| Error::LimitExceeded("GLB exceeds 32-bit limits".into()))
}

pub(super) fn encode(mesh: &Mesh, document: &FabricationDocument) -> Result<Vec<u8>> {
    let hash = &document.source.sha256;
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::InvalidInput("GLB requires a source SHA-256".into()));
    }
    if mesh.vertices.is_empty() || mesh.triangles.is_empty() {
        return Err(Error::InvalidInput("GLB requires a nonempty mesh".into()));
    }
    let extrude = document
        .operations
        .iter()
        .position(|op| matches!(op, Operation::Extrude(_)))
        .ok_or_else(|| Error::InvalidInput("GLB requires an extrude operation".into()))?;
    let frame = GltfFrame::new(document.frame.unit);
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut bin = Vec::new();
    for &vertex in &mesh.vertices {
        for (axis, value) in frame.placed_to_gltf(vertex).into_iter().enumerate() {
            let v = value as f32;
            if !v.is_finite() {
                return Err(Error::InvalidInput(
                    "position outside GLB float range".into(),
                ));
            }
            min[axis] = min[axis].min(v);
            max[axis] = max[axis].max(v);
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    let offset = bin.len();
    for &i in mesh.triangles.iter().flatten() {
        bin.extend_from_slice(&length(i)?.to_le_bytes());
    }
    // Only fixed recipe references and typed fields: no filenames, user-defined
    // operation/contour names, source text, or proposal data in the shared file.
    let root = json!({
        "asset":{"version":"2.0","generator":"document-svg"},
        "scene":0,"scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0,"name":"part","extras":{
            "partId":format!("sha256:{hash}#part"),
            "sourceSha256":hash,"recipe":"fabrication.json",
            "contours":"/outline/contours","operations":"/operations",
            "creationOperation":format!("/operations/{extrude}"),
            "frameUnit":document.frame.unit,"origin":document.frame.origin,
            "placedAxes":GltfFrame::AXES,"metresPerUnit":frame.metres_per_unit()
        }}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1,"mode":4}]}],
        "buffers":[{"byteLength":bin.len()}],
        "bufferViews":[
            {"buffer":0,"byteLength":offset,"target":34962},
            {"buffer":0,"byteOffset":offset,"byteLength":bin.len()-offset,"target":34963}
        ],
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":mesh.vertices.len(),
             "type":"VEC3","min":min,"max":max},
            {"bufferView":1,"componentType":5125,"count":mesh.triangles.len()*3,"type":"SCALAR"}
        ]
    });
    let mut json = serde_json::to_vec(&root)?;
    json.resize(json.len().next_multiple_of(4), b' ');
    let size = length(json.len())?
        .checked_add(length(bin.len())?)
        .and_then(|n| n.checked_add(28))
        .ok_or_else(|| Error::LimitExceeded("GLB length overflow".into()))?;
    let mut bytes = Vec::with_capacity(size as usize);
    bytes.extend_from_slice(b"glTF");
    bytes.extend_from_slice(&2u32.to_le_bytes());
    bytes.extend_from_slice(&size.to_le_bytes());
    for (kind, data) in [(b"JSON", json), (b"BIN\0", bin)] {
        bytes.extend_from_slice(&length(data.len())?.to_le_bytes());
        bytes.extend_from_slice(kind);
        bytes.extend(data);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    }

    fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    }

    fn apply(m: &[f64; 16], p: [f64; 3]) -> [f64; 3] {
        let mut out = [0.0; 3];
        for (row, value) in out.iter_mut().enumerate() {
            *value = m[row] * p[0] + m[4 + row] * p[1] + m[8 + row] * p[2] + m[12 + row];
        }
        out
    }

    #[test]
    fn the_frame_is_a_proper_rotation_its_inverse_returns_and_the_matrix_agrees() {
        let r = GltfFrame::ROTATION;
        // det(R) = +1 and R·Rᵀ = I: no mirror, lengths kept up to the scale.
        let det = r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1])
            - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0])
            + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0]);
        assert_eq!(det, 1.0);
        for (i, a) in r.iter().enumerate() {
            for (j, b) in r.iter().enumerate() {
                let dot: f64 = a.iter().zip(b).map(|(x, y)| x * y).sum();
                assert_eq!(dot, f64::from(u8::from(i == j)));
            }
        }
        let points = [
            [0.0, 0.0, 0.0],
            [120.0, 60.0, 3.0],
            [100.0, 20.0, 1.5],
            [-7.25, 131_072.5, -0.001],
        ];
        for unit in [Unit::Mm, Unit::Cm, Unit::M, Unit::In] {
            let frame = GltfFrame::new(unit);
            let s = frame.metres_per_unit();
            assert_eq!(s, unit.millimetres() / 1000.0);
            let m = frame.matrix();
            for p in points {
                let g = frame.placed_to_gltf(p);
                let back = frame.gltf_to_placed(g);
                let via_matrix = apply(&m, p);
                for k in 0..3 {
                    assert!((back[k] - p[k]).abs() <= 1e-12 * p[k].abs().max(1.0));
                    assert!((via_matrix[k] - g[k]).abs() <= 1e-15 * g[k].abs().max(1.0));
                }
            }
            // The part's +z (extrusion) is glTF +Y (up); the part's +y is -Z.
            assert_eq!(frame.placed_to_gltf([1.0, 0.0, 0.0]), [s, 0.0, 0.0]);
            assert_eq!(frame.placed_to_gltf([0.0, 0.0, 1.0]), [0.0, s, 0.0]);
            assert_eq!(frame.placed_to_gltf([0.0, 1.0, 0.0]), [0.0, 0.0, -s]);
        }
        for (axis, column) in GltfFrame::AXES.iter().zip(0..3) {
            let named = match *axis {
                "x" => [1.0, 0.0, 0.0],
                "z" => [0.0, 0.0, 1.0],
                "-y" => [0.0, -1.0, 0.0],
                other => panic!("unexpected axis {other}"),
            };
            assert_eq!(r[column], named);
        }
    }

    #[test]
    fn winding_and_outward_normals_carry_over() {
        let frame = GltfFrame::new(Unit::Mm);
        // A top-face triangle, counter-clockwise seen from +z: normal +z.
        let top = [[0.0, 0.0, 3.0], [10.0, 0.0, 3.0], [0.0, 5.0, 3.0]];
        let g = top.map(|p| frame.placed_to_gltf(p));
        let n = cross(sub(g[1], g[0]), sub(g[2], g[0]));
        assert!(n[1] > 0.0 && n[0] == 0.0 && n[2] == 0.0, "{n:?}");
        // A side wall facing -y in the part faces +Z in glTF.
        let wall = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 0.0, 3.0]];
        let g = wall.map(|p| frame.placed_to_gltf(p));
        let n = cross(sub(g[1], g[0]), sub(g[2], g[0]));
        assert!(n[2] > 0.0 && n[0] == 0.0 && n[1] == 0.0, "{n:?}");
    }
}
