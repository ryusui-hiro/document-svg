//! The opt-in GLB of `docsvg fabricate` (#424) on a small synthetic plate
//! that is not symmetric and has an off-centre through hole. Each GLB is read
//! here without the crate: first the container, chunks, buffers, views and
//! accessors against the glTF 2.0 rules a test can check without the Khronos
//! validator, then the triangles are turned back into the part's frame from
//! the axes and scale the file itself declares and compared with the drawing:
//! outline, hole centre and radius, which way every face points, volume and
//! the float32 error, in millimetres and in inches. Regeneration with another
//! thickness must keep the part reference and leave the source and the recipe
//! alone.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use sha2::{Digest, Sha256};

/// The plate in the part frame, millimetres, +y up from the drawing's bottom
/// left: the top right corner is cut 20 × 15 mm.
const PLATE: [[f64; 2]; 5] = [
    [0.0, 0.0],
    [120.0, 0.0],
    [120.0, 45.0],
    [100.0, 60.0],
    [0.0, 60.0],
];
/// Where the cut corner would be if the part were mirrored or turned.
const NOT_CORNERS: [[f64; 2]; 3] = [[120.0, 60.0], [0.0, 45.0], [20.0, 60.0]];
const HOLE: [f64; 2] = [30.0, 22.0];
const RADIUS: f64 = 5.0;
/// The recipe's default tolerance (outline flattening and read-back), mm.
const TOLERANCE: f64 = 0.01;
/// float32 at 0.12 m is about 7.5e-6 mm; the outline is stored to 1e-4 mm.
const FLOAT: f64 = 2e-4;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fabrication/plate-asymmetric.svg")
}

fn docsvg() -> Command {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
}

fn u32_at(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
}

fn index(value: &Value) -> usize {
    usize::try_from(value.as_u64().expect("a glTF index")).unwrap()
}

/// What the test decoded from one GLB.
struct Glb {
    root: Value,
    json: String,
    positions: Vec<[f32; 3]>,
    triangles: Vec<[usize; 3]>,
}

fn walk_keys(value: &Value, at: &str, found: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                found.push(format!("{at}/{key}"));
                walk_keys(child, &format!("{at}/{key}"), found);
            }
        }
        Value::Array(items) => {
            for (i, child) in items.iter().enumerate() {
                walk_keys(child, &format!("{at}/{i}"), found);
            }
        }
        _ => {}
    }
}

/// The bytes of one accessor, after checking its view, alignment and bounds.
fn accessor_bytes<'a>(
    root: &Value,
    bin: &'a [u8],
    accessor: usize,
    component_type: u64,
    kind: &str,
    target: u64,
) -> (&'a [u8], usize) {
    let accessor = &root["accessors"][accessor];
    assert_eq!(accessor["componentType"], component_type);
    assert_eq!(accessor["type"], kind);
    assert!(accessor.get("sparse").is_none() && accessor.get("normalized").is_none());
    let component = 4; // FLOAT and UNSIGNED_INT
    let width = match kind {
        "SCALAR" => 1,
        "VEC3" => 3,
        other => panic!("unexpected accessor type {other}"),
    };
    let view = &root["bufferViews"][index(&accessor["bufferView"])];
    assert_eq!(view["target"], target);
    let view_offset = view.get("byteOffset").map_or(0, index);
    let view_length = index(&view["byteLength"]);
    let offset = accessor.get("byteOffset").map_or(0, index);
    // Accessor offsets are multiples of the component size, from the
    // buffer's start too; elements are tightly packed (no byteStride).
    assert_eq!(offset % component, 0);
    assert_eq!((view_offset + offset) % component, 0);
    let count = index(&accessor["count"]);
    assert!(count >= 1);
    let size = count * component * width;
    assert!(offset + size <= view_length, "accessor past its bufferView");
    let start = view_offset + offset;
    (&bin[start..start + size], count)
}

/// Read a GLB as the glTF 2.0 specification lays it out, checking what can be
/// checked here: header, chunk order, lengths and padding, a single embedded
/// buffer, views inside it, accessors inside their views, POSITION bounds
/// equal to the data, indices in range, and nothing beyond a plain mesh.
fn read_glb(bytes: &[u8]) -> Glb {
    assert!(bytes.len() >= 12);
    assert_eq!(&bytes[..4], b"glTF", "magic");
    assert_eq!(u32_at(bytes, 4), 2, "container version");
    assert_eq!(u32_at(bytes, 8), bytes.len(), "header length");
    let mut chunks = Vec::new();
    let mut at = 12;
    while at < bytes.len() {
        assert_eq!(at % 4, 0, "chunks start on 4-byte boundaries");
        let length = u32_at(bytes, at);
        assert_eq!(length % 4, 0, "chunk lengths are multiples of 4");
        let kind: [u8; 4] = bytes[at + 4..at + 8].try_into().unwrap();
        assert!(at + 8 + length <= bytes.len(), "chunk past the end");
        chunks.push((kind, &bytes[at + 8..at + 8 + length]));
        at += 8 + length;
    }
    assert_eq!(at, bytes.len());
    assert_eq!(chunks.len(), 2, "one JSON and one BIN chunk");
    assert_eq!(&chunks[0].0, b"JSON");
    assert_eq!(&chunks[1].0, b"BIN\0");

    let text = std::str::from_utf8(chunks[0].1).expect("JSON chunk is UTF-8");
    assert!(!text.starts_with('\u{feff}'), "no byte order mark");
    let json = text.trim_end_matches(' ');
    assert!(text.len() - json.len() < 4, "padded with at most 3 spaces");
    let root: Value = serde_json::from_str(json).unwrap();
    assert_eq!(root["asset"]["version"], "2.0");
    assert!(root["asset"].get("minVersion").is_none());
    let top: Vec<_> = root.as_object().unwrap().keys().cloned().collect();
    for key in &top {
        assert!(
            [
                "asset",
                "scene",
                "scenes",
                "nodes",
                "meshes",
                "buffers",
                "bufferViews",
                "accessors"
            ]
            .contains(&key.as_str()),
            "unexpected top-level {key}"
        );
    }
    let mut keys = Vec::new();
    walk_keys(&root, "", &mut keys);
    for key in &keys {
        let last = key.rsplit('/').next().unwrap();
        assert!(
            !matches!(
                last,
                "uri"
                    | "extensions"
                    | "extensionsUsed"
                    | "extensionsRequired"
                    | "images"
                    | "textures"
                    | "materials"
                    | "samplers"
                    | "animations"
                    | "skins"
                    | "cameras"
                    | "material"
                    | "byteStride"
            ),
            "{key}: no external data, extensions, textures or materials"
        );
    }

    let bin = chunks[1].1;
    let buffers = root["buffers"].as_array().unwrap();
    assert_eq!(buffers.len(), 1);
    let buffer_length = index(&buffers[0]["byteLength"]);
    assert!(buffer_length >= 1 && buffer_length <= bin.len());
    assert!(
        bin.len() - buffer_length < 4,
        "BIN padded by at most 3 bytes"
    );
    assert!(bin[buffer_length..].iter().all(|&b| b == 0));
    for view in root["bufferViews"].as_array().unwrap() {
        assert_eq!(view["buffer"], 0);
        let offset = view.get("byteOffset").map_or(0, index);
        let length = index(&view["byteLength"]);
        assert!(length >= 1 && offset + length <= buffer_length);
    }

    let scenes = root["scenes"].as_array().unwrap();
    let scene = &scenes[index(&root["scene"])];
    let nodes = root["nodes"].as_array().unwrap();
    assert_eq!(scene["nodes"], serde_json::json!([0]));
    assert_eq!(nodes.len(), 1);
    let node = &nodes[0];
    for transform in ["matrix", "translation", "rotation", "scale", "children"] {
        assert!(node.get(transform).is_none(), "node {transform}");
    }
    assert!(node["extras"].is_object());
    let primitives = root["meshes"][index(&node["mesh"])]["primitives"]
        .as_array()
        .unwrap();
    assert_eq!(primitives.len(), 1);
    let primitive = &primitives[0];
    assert_eq!(primitive.get("mode").map_or(4, index), 4, "TRIANGLES");
    let attributes = primitive["attributes"].as_object().unwrap();
    assert_eq!(attributes.keys().collect::<Vec<_>>(), ["POSITION"]);

    let position = index(&attributes["POSITION"]);
    let (data, count) = accessor_bytes(&root, bin, position, 5126, "VEC3", 34962);
    let positions: Vec<[f32; 3]> = data
        .chunks_exact(12)
        .map(|p| [0, 4, 8].map(|k| f32::from_le_bytes(p[k..k + 4].try_into().unwrap())))
        .collect();
    assert_eq!(positions.len(), count);
    assert!(positions.iter().flatten().all(|v| v.is_finite()));
    // POSITION must carry min and max, and they must be the data's own.
    for (key, pick) in [("min", f32::min as fn(f32, f32) -> f32), ("max", f32::max)] {
        let bound = root["accessors"][position][key].as_array().unwrap();
        assert_eq!(bound.len(), 3);
        for k in 0..3 {
            let actual = positions.iter().map(|p| p[k]).reduce(pick).unwrap();
            assert_eq!(bound[k].as_f64().unwrap() as f32, actual, "{key}[{k}]");
        }
    }

    let indices = index(&primitive["indices"]);
    let (data, count) = accessor_bytes(&root, bin, indices, 5125, "SCALAR", 34963);
    assert_eq!(count % 3, 0);
    let indices: Vec<usize> = data
        .chunks_exact(4)
        .map(|i| u32::from_le_bytes(i.try_into().unwrap()) as usize)
        .collect();
    assert!(
        indices
            .iter()
            .all(|&i| i < positions.len() && i != u32::MAX as usize),
        "indices in range, no primitive restart value"
    );
    let triangles: Vec<[usize; 3]> = indices
        .chunks_exact(3)
        .map(|t| [t[0], t[1], t[2]])
        .collect();
    assert!(
        triangles
            .iter()
            .all(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2])
    );
    Glb {
        root,
        json: json.to_string(),
        positions,
        triangles,
    }
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn signed_volume(triangles: &[[[f64; 3]; 3]]) -> f64 {
    triangles
        .iter()
        .map(|[a, b, c]| dot(*a, cross(*b, *c)))
        .sum::<f64>()
        / 6.0
}

fn distance_to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

fn inside_polygon(p: [f64; 2], polygon: &[[f64; 2]]) -> bool {
    let mut inside = false;
    for (i, a) in polygon.iter().enumerate() {
        let b = polygon[(i + 1) % polygon.len()];
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
        {
            inside = !inside;
        }
    }
    inside
}

/// Least-squares circle through points (x² + y² + Dx + Ey + F = 0).
fn fit_circle(points: &[[f64; 2]]) -> ([f64; 2], f64) {
    let mut m = [[0.0; 3]; 3];
    let mut v = [0.0; 3];
    for &[x, y] in points {
        let row = [x, y, 1.0];
        let rhs = -(x * x + y * y);
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] += row[i] * row[j];
            }
            v[i] += row[i] * rhs;
        }
    }
    let det = |m: [[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let whole = det(m);
    let solve = |column: usize| {
        let mut replaced = m;
        for (row, value) in v.iter().enumerate() {
            replaced[row][column] = *value;
        }
        det(replaced) / whole
    };
    let (d, e, f) = (solve(0), solve(1), solve(2));
    let center = [-d / 2.0, -e / 2.0];
    (center, (center[0].powi(2) + center[1].powi(2) - f).sqrt())
}

/// The rotation the file declares, as rows: glTF axis i = ± placed axis.
fn declared_rotation(extras: &Value) -> [[f64; 3]; 3] {
    let axes = extras["placedAxes"].as_array().unwrap();
    assert_eq!(axes.len(), 3);
    let mut rows = [[0.0; 3]; 3];
    for (row, axis) in rows.iter_mut().zip(axes) {
        let axis = axis.as_str().unwrap();
        let (sign, name) = axis
            .strip_prefix('-')
            .map_or((1.0, axis), |name| (-1.0, name));
        let column = ["x", "y", "z"].iter().position(|a| *a == name).unwrap();
        row[column] = sign;
    }
    rows
}

/// Check one plate GLB against the drawing in the part's own frame, in the
/// recipe's unit, and return the node's extras.
fn check_plate(glb: &Glb, unit: &str, thickness_mm: f64) -> Value {
    let extras = glb.root["nodes"][0]["extras"].clone();
    assert_eq!(extras["frameUnit"], unit);
    let metres_per_unit = match unit {
        "mm" => 0.001,
        "in" => 0.0254,
        other => panic!("unexpected unit {other}"),
    };
    assert_eq!(extras["metresPerUnit"].as_f64().unwrap(), metres_per_unit);
    // Expected sizes in the recipe's unit.
    let k = 1.0 / (metres_per_unit * 1000.0);

    // The declared rotation is proper (determinant +1, orthonormal) and is the
    // documented one; its inverse is its transpose.
    let r = declared_rotation(&extras);
    assert_eq!(r, [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]]);
    assert_eq!(dot(r[0], cross(r[1], r[2])), 1.0);
    for i in 0..3 {
        for j in 0..3 {
            assert_eq!(dot(r[i], r[j]), f64::from(u8::from(i == j)));
        }
    }
    let to_part = |g: [f64; 3]| -> [f64; 3] {
        let mut p = [0.0; 3];
        for i in 0..3 {
            for j in 0..3 {
                p[j] += r[i][j] * g[i];
            }
        }
        p.map(|v| v / metres_per_unit)
    };
    let to_gltf = |p: [f64; 3]| -> [f64; 3] { r.map(|row| dot(row, p) * metres_per_unit) };
    let gltf: Vec<[f64; 3]> = glb.positions.iter().map(|p| p.map(f64::from)).collect();
    let part: Vec<[f64; 3]> = gltf.iter().map(|&g| to_part(g)).collect();
    for (g, p) in gltf.iter().zip(&part) {
        let again = to_gltf(*p);
        for k in 0..3 {
            assert!((again[k] - g[k]).abs() <= 1e-15, "inverse does not return");
        }
    }

    // Float32 bounds in metres, within one float32 rounding of the exact
    // value: no recentring, Y up, the drawing's +y towards glTF -Z.
    let thickness = thickness_mm * k;
    let (min, max) = (
        &glb.root["accessors"][0]["min"],
        &glb.root["accessors"][0]["max"],
    );
    for (bound, exact) in [
        (min, [0.0, 0.0, -0.060]),
        (max, [0.120, thickness_mm / 1000.0, 0.0]),
    ] {
        for axis in 0..3 {
            let stored = f64::from(bound[axis].as_f64().unwrap() as f32);
            assert!(
                (stored - exact[axis]).abs() <= f64::from(f32::EPSILON) * exact[axis].abs(),
                "bound {axis}: {stored} for {}",
                exact[axis]
            );
        }
    }

    // Outline: every vertex is on the plate's edge or the hole, at the bottom
    // or the top; every corner is there and no mirrored one is.
    let plate: Vec<[f64; 2]> = PLATE.iter().map(|p| p.map(|v| v * k)).collect();
    let hole = HOLE.map(|v| v * k);
    let radius = RADIUS * k;
    let mut on_hole = Vec::new();
    for p in &part {
        assert!(
            p[2].abs() <= FLOAT * k || (p[2] - thickness).abs() <= FLOAT * k,
            "{p:?} is off the faces"
        );
        let xy = [p[0], p[1]];
        let edge = (0..plate.len())
            .map(|i| distance_to_segment(xy, plate[i], plate[(i + 1) % plate.len()]))
            .fold(f64::INFINITY, f64::min);
        let off_circle = ((xy[0] - hole[0]).hypot(xy[1] - hole[1]) - radius).abs();
        if off_circle <= (TOLERANCE + FLOAT) * k {
            on_hole.push(xy);
        } else {
            assert!(
                edge <= FLOAT * k,
                "{p:?} is neither on the outline nor the hole"
            );
        }
    }
    for (corner, present) in plate
        .iter()
        .map(|c| (*c, true))
        .chain(NOT_CORNERS.iter().map(|c| (c.map(|v| v * k), false)))
    {
        for z in [0.0, thickness] {
            let near = part.iter().any(|p| {
                (p[0] - corner[0]).hypot(p[1] - corner[1]) <= FLOAT * k
                    && (p[2] - z).abs() <= FLOAT * k
            });
            assert_eq!(near, present, "corner {corner:?} at z {z}");
        }
    }

    // Hole: centre and radius from the vertices alone.
    assert!(on_hole.len() >= 16, "{} hole vertices", on_hole.len());
    let (center, fitted) = fit_circle(&on_hole);
    assert!(
        (center[0] - hole[0]).hypot(center[1] - hole[1]) <= TOLERANCE * k,
        "hole centre {center:?}, expected {hole:?}"
    );
    assert!((fitted - radius).abs() <= TOLERANCE * k);
    for p in &on_hole {
        let d = (p[0] - hole[0]).hypot(p[1] - hole[1]);
        assert!(d >= radius - (TOLERANCE + FLOAT) * k && d <= radius + FLOAT * k);
    }

    // Orientation: top faces point glTF +Y, bottom faces -Y, every wall
    // outwards from the material (out of the plate, into the hole).
    let material = |xy: [f64; 2]| {
        inside_polygon(xy, &plate) && (xy[0] - hole[0]).hypot(xy[1] - hole[1]) > radius
    };
    let (mut top_area, mut bottom_area, mut walls) = (0.0, 0.0, 0);
    let probe = 0.05 * k;
    for t in &glb.triangles {
        let g = t.map(|i| gltf[i]);
        let p = t.map(|i| part[i]);
        let n = cross(sub(g[1], g[0]), sub(g[2], g[0]));
        let length = dot(n, n).sqrt();
        assert!(length > 0.0, "degenerate triangle");
        let n = n.map(|v| v / length);
        let level = |z: f64| p.iter().all(|v| (v[2] - z).abs() <= FLOAT * k);
        let area = length / 2.0 / metres_per_unit.powi(2);
        if level(thickness) {
            assert!(n[1] > 1.0 - 1e-6, "top face normal {n:?}");
            top_area += area;
        } else if level(0.0) {
            assert!(n[1] < -1.0 + 1e-6, "bottom face normal {n:?}");
            bottom_area += area;
        } else {
            walls += 1;
            assert!(n[1].abs() <= 1e-6, "wall normal {n:?}");
            let np = to_part(n.map(|v| v * metres_per_unit));
            let h = np[0].hypot(np[1]);
            let u = [np[0] / h, np[1] / h];
            let c = [
                (p[0][0] + p[1][0] + p[2][0]) / 3.0,
                (p[0][1] + p[1][1] + p[2][1]) / 3.0,
            ];
            assert!(
                !material([c[0] + probe * u[0], c[1] + probe * u[1]]),
                "wall at {c:?} faces into the material"
            );
            assert!(
                material([c[0] - probe * u[0], c[1] - probe * u[1]]),
                "wall at {c:?} has no material behind it"
            );
        }
    }
    assert!(walls >= 2 * (PLATE.len() + 16));

    // Area and volume, with the hole flattened to the recipe's tolerance:
    // the chords leave at most perimeter × tolerance more material.
    let area = (7200.0 - 150.0 - std::f64::consts::PI * RADIUS * RADIUS) * k * k;
    // Stored coordinates may sit FLOAT outside the circle the other way.
    let perimeter = 2.0 * std::f64::consts::PI * RADIUS;
    let (below, slack) = (perimeter * FLOAT * k * k, perimeter * TOLERANCE * k * k);
    for face in [top_area, bottom_area] {
        assert!(
            face >= area - below && face <= area + slack,
            "{face} vs {area}"
        );
    }
    let triangles_part: Vec<[[f64; 3]; 3]> =
        glb.triangles.iter().map(|t| t.map(|i| part[i])).collect();
    let triangles_gltf: Vec<[[f64; 3]; 3]> =
        glb.triangles.iter().map(|t| t.map(|i| gltf[i])).collect();
    let volume = signed_volume(&triangles_part);
    let volume_gltf = signed_volume(&triangles_gltf) / metres_per_unit.powi(3);
    assert!(volume > 0.0 && volume_gltf > 0.0, "inside out or mirrored");
    assert!((volume - volume_gltf).abs() <= 1e-9 * volume);
    let expected = area * thickness;
    assert!(
        volume >= expected - below * thickness && volume <= expected + slack * thickness,
        "volume {volume} vs {expected}"
    );
    extras
}

fn make(args: &[&str], output: &Path) -> Value {
    let made = docsvg()
        .arg("fabricate")
        .args(args)
        .arg("--output")
        .arg(output)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let recipe: Value =
        serde_json::from_slice(&std::fs::read(output.join("fabrication.json")).unwrap()).unwrap();
    assert_eq!(recipe["result"]["status"], "ok");
    let outputs = recipe["result"]["outputs"].as_array().unwrap();
    let glb = outputs.iter().find(|o| o["format"] == "glb").unwrap();
    assert_eq!(glb["path"], "part.glb");
    assert_eq!(glb["readback"]["passed"], true);
    assert_eq!(glb["editable"], false);
    recipe
}

#[test]
fn an_asymmetric_plate_reads_back_from_glb_in_millimetres_and_inches() {
    let dir = tempfile::tempdir().unwrap();
    let source = fixture();
    let original = std::fs::read(&source).unwrap();
    let digest: String = Sha256::digest(&original)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut decoded = Vec::new();
    for (unit, thickness) in [("mm", 3.0), ("in", 3.0 / 25.4)] {
        let out = dir.path().join(unit);
        let recipe = make(
            &[
                source.to_str().unwrap(),
                "--unit",
                unit,
                "--thickness",
                &thickness.to_string(),
                "--formats",
                "glb",
            ],
            &out,
        );
        let glb = read_glb(&std::fs::read(out.join("part.glb")).unwrap());
        let extras = check_plate(&glb, unit, 3.0);

        // The part reference and its pointers into the recipe, nothing else.
        let mut keys: Vec<_> = extras.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "contours",
                "creationOperation",
                "frameUnit",
                "metresPerUnit",
                "operations",
                "origin",
                "partId",
                "placedAxes",
                "recipe",
                "sourceSha256"
            ]
        );
        assert_eq!(extras["partId"], format!("sha256:{digest}#part"));
        assert_eq!(extras["sourceSha256"], digest);
        assert_eq!(recipe["source"]["sha256"], digest);
        assert_eq!(extras["recipe"], "fabrication.json");
        assert_eq!(extras["origin"], recipe["frame"]["origin"]);
        let pointer = |key: &str| recipe.pointer(extras[key].as_str().unwrap()).unwrap();
        let contours = pointer("contours").as_array().unwrap();
        assert_eq!(contours.len(), 2, "outline and hole");
        assert!(contours.iter().all(|c| c["closed"] == true));
        assert!(pointer("operations").is_array());
        let creation = pointer("creationOperation");
        assert_eq!(creation["op"], "extrude");
        assert_eq!(creation["distance"]["param"], "thickness");
        // No paths or drawing in the shared file.
        for leak in [
            dir.path().to_str().unwrap(),
            env!("CARGO_MANIFEST_DIR"),
            "plate-asymmetric",
            "<svg",
            "<path",
            "file:",
            "data:",
            "\\",
        ] {
            assert!(!glb.json.contains(leak), "GLB JSON contains {leak}");
        }
        decoded.push(glb.positions);
    }
    // Both units describe the same part in metres, up to float32 rounding.
    assert_eq!(decoded[0].len(), decoded[1].len());
    for (a, b) in decoded[0].iter().zip(&decoded[1]) {
        for k in 0..3 {
            assert!((f64::from(a[k]) - f64::from(b[k])).abs() <= 1e-9);
        }
    }
    assert_eq!(original, std::fs::read(&source).unwrap());
}

#[test]
fn another_thickness_keeps_the_part_reference_and_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    // A copy, so the test can tell the source was left alone.
    let source = dir.path().join("drawing.svg");
    std::fs::copy(fixture(), &source).unwrap();
    let original = std::fs::read(&source).unwrap();
    let first = dir.path().join("first");
    make(
        &[
            source.to_str().unwrap(),
            "--thickness",
            "3",
            "--formats",
            "glb",
        ],
        &first,
    );
    let recipe = first.join("fabrication.json");
    let saved = std::fs::read(&recipe).unwrap();
    let bytes = std::fs::read(first.join("part.glb")).unwrap();
    let extras = check_plate(&read_glb(&bytes), "mm", 3.0);

    let thicker = dir.path().join("thicker");
    let changed = make(
        &["--plan", recipe.to_str().unwrap(), "--set", "thickness=5"],
        &thicker,
    );
    assert_eq!(changed["parameters"]["thickness"], 5.0);
    let replay = std::fs::read(thicker.join("part.glb")).unwrap();
    assert_ne!(replay, bytes);
    assert_eq!(check_plate(&read_glb(&replay), "mm", 5.0), extras);
    assert_eq!(saved, std::fs::read(&recipe).unwrap(), "recipe untouched");

    // Back to 3 mm from the changed recipe: the same part, byte for byte.
    let back = dir.path().join("back");
    make(
        &[
            "--plan",
            thicker.join("fabrication.json").to_str().unwrap(),
            "--set",
            "thickness=3",
        ],
        &back,
    );
    assert_eq!(std::fs::read(back.join("part.glb")).unwrap(), bytes);
    assert_eq!(
        original,
        std::fs::read(&source).unwrap(),
        "source untouched"
    );
}

#[test]
fn the_reader_here_rejects_reversed_faces_wrong_bounds_and_stray_indices() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    make(
        &[
            fixture().to_str().unwrap(),
            "--thickness",
            "3",
            "--formats",
            "glb",
        ],
        &out,
    );
    let bytes = std::fs::read(out.join("part.glb")).unwrap();
    let glb = read_glb(&bytes);
    check_plate(&glb, "mm", 3.0);
    let json_end = 20 + u32_at(&bytes, 12);
    let bin = json_end + 8;
    let indices = bin + index(&glb.root["bufferViews"][1]["byteOffset"]);
    let fails = |bytes: Vec<u8>, what: &str| {
        let caught = std::panic::catch_unwind(|| check_plate(&read_glb(&bytes), "mm", 3.0));
        assert!(caught.is_err(), "{what} was not caught");
    };

    // Every triangle wound the other way: the faces point into the plate.
    let mut reversed = bytes.clone();
    for t in (indices..reversed.len()).step_by(12) {
        let (a, b) = reversed[t + 4..t + 12].split_at_mut(4);
        a.swap_with_slice(b);
    }
    fails(reversed, "reversed winding");

    // A vertex moved outside the stored POSITION bounds.
    let mut moved = bytes.clone();
    let x = f32::from_le_bytes(moved[bin..bin + 4].try_into().unwrap());
    moved[bin..bin + 4].copy_from_slice(&(x - 0.001).to_le_bytes());
    fails(moved, "a stale POSITION min");

    // An index past the last vertex.
    let mut stray = bytes.clone();
    stray[indices..indices + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    fails(stray, "an index out of range");

    // A BIN chunk length that is not a multiple of 4.
    let mut misaligned = bytes;
    let length = u32_at(&misaligned, json_end) as u32 - 1;
    misaligned[json_end..json_end + 4].copy_from_slice(&length.to_le_bytes());
    fails(misaligned, "a misaligned chunk");
}
