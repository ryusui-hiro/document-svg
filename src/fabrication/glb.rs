//! A single mesh, already placed. Keep all editable data in fabrication.json.
use super::{FabricationDocument, Mesh};
use crate::error::{Error, Result};
use serde_json::json;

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
    let scale = document.frame.unit.millimetres() / 1000.0;
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut bin = Vec::new();
    for &[x, y, z] in &mesh.vertices {
        // Rotate -90° about X, determinant +1. Do not reverse triangle winding.
        for (axis, value) in [x, z, -y].into_iter().enumerate() {
            let v = (value * scale) as f32;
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
            "frameUnit":document.frame.unit,"origin":document.frame.origin,
            "placedAxes":["x","z","-y"],"metresPerUnit":scale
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
