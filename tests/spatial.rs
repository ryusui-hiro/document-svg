//! Calibrated drawings to Nav2 maps (RFC #316), on one synthetic 12 m x 8 m
//! ground floor in tests/fixtures/spatial, drawn three ways: an SVG at 1:50
//! in mm (rotated 30 degrees on the map, origin moved), a DXF in metres
//! (declared unit, rotated -15 degrees) and an SVG in unitless px (scale
//! from control points only).
//!
//! The floor, in metres from its outer lower-left corner (x right, y up):
//! outer walls 0.2 thick around [0, 12] x [0, 8]; an inner wall 0.1 thick
//! at x = 6 with a door at y 3.5..4.5; a door in the bottom wall at
//! x 2.5..3.5; a 0.4 m column at (2.5..2.9, 5.5..5.9); a keepout zone at
//! (8.5..10.5, 1.0..2.5); an unsurveyed store at (9.5..11.5, 5.5..7.5); a
//! work cell at (7.0..8.5, 5.0..6.0); a dock at (1.5, 1.5) and a waypoint
//! from (4.5, 6.5) towards +x.
//!
//! Every map is read here with a PGM and YAML reader written for the test,
//! under Nav2 Jazzy's trinary rule written from its map_io.cpp, and cells
//! are looked up from points worked out from the floor's own dimensions,
//! not from the crate.

use std::path::{Path, PathBuf};
use std::process::Command;

use document_svg::spatial::{
    self, CalibrationStatus, Manifest, OverlayStatus, Severity, Spec, Status,
};
use serde_json::{Value, json};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/spatial")
        .join(name)
}

fn spec(name: &str) -> Spec {
    spatial::load_spec(&fixture(name)).unwrap()
}

fn spec_value(name: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(fixture(name)).unwrap()).unwrap()
}

fn spec_from(value: &Value) -> Spec {
    spatial::parse_spec(&value.to_string()).unwrap()
}

/// The floor's frame to the map frame: turn by `deg`, then move by `t`.
fn to_map(b: [f64; 2], deg: f64, t: [f64; 2]) -> [f64; 2] {
    let (s, c) = deg.to_radians().sin_cos();
    [c * b[0] - s * b[1] + t[0], s * b[0] + c * b[1] + t[1]]
}

/// A map read without the crate.
struct ReadMap {
    resolution: f64,
    origin: [f64; 2],
    width: usize,
    height: usize,
    pixels: Vec<u8>,
    negate: bool,
    occupied_thresh: f64,
    free_thresh: f64,
}

impl ReadMap {
    /// [`ReadMap::load`], also checking the YAML's `negate`.
    fn load_with_negate(dir: &Path, yaml: &str, negate: bool) -> Self {
        let map = Self::load(dir, yaml);
        assert_eq!(map.negate, negate, "{yaml} negate");
        map
    }

    fn load(dir: &Path, yaml: &str) -> Self {
        let text = std::fs::read_to_string(dir.join(yaml)).unwrap();
        let field = |key: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(&format!("{key}: ")))
                .unwrap_or_else(|| panic!("{key} missing in {text}"))
                .to_string()
        };
        let origin: Vec<f64> = field("origin")
            .trim_matches(|c| c == '[' || c == ']')
            .split(',')
            .map(|v| v.trim().parse().unwrap())
            .collect();
        assert_eq!(origin.len(), 3);
        assert_eq!(origin[2], 0.0);
        assert_eq!(field("mode"), "trinary");
        let negate = match field("negate").as_str() {
            "0" => false,
            "1" => true,
            other => panic!("negate {other}"),
        };
        let bytes = std::fs::read(dir.join(field("image"))).unwrap();
        // "P5\n<w> <h>\n255\n" then the pixels, top row first.
        let mut parts = bytes.splitn(4, |b| *b == b'\n');
        assert_eq!(parts.next().unwrap(), b"P5");
        let size = String::from_utf8(parts.next().unwrap().to_vec()).unwrap();
        let (w, h) = size.split_once(' ').unwrap();
        assert_eq!(parts.next().unwrap(), b"255");
        let pixels = parts.next().unwrap().to_vec();
        let (width, height) = (w.parse().unwrap(), h.parse().unwrap());
        assert_eq!(pixels.len(), width * height);
        Self {
            resolution: field("resolution").parse().unwrap(),
            origin: [origin[0], origin[1]],
            width,
            height,
            pixels,
            negate,
            occupied_thresh: field("occupied_thresh").parse().unwrap(),
            free_thresh: field("free_thresh").parse().unwrap(),
        }
    }

    /// Nav2 Jazzy map_server's trinary reading of the pixel under map
    /// point `p`.
    fn state(&self, p: [f64; 2]) -> &'static str {
        let col = ((p[0] - self.origin[0]) / self.resolution).floor();
        let up = ((p[1] - self.origin[1]) / self.resolution).floor();
        if col < 0.0 || up < 0.0 || col as usize >= self.width || up as usize >= self.height {
            return "outside";
        }
        let row = self.height - 1 - up as usize;
        jazzy_trinary(
            self.pixels[row * self.width + col as usize],
            self.negate,
            self.occupied_thresh,
            self.free_thresh,
        )
    }
}

/// nav2_map_server/src/map_io.cpp (Jazzy), `loadMapFromFile`, trinary
/// mode: the grey level over 255.0f in float, `1.0f - ` it unless negate,
/// occupied when `>= occupied_thresh`, then free when `<= free_thresh`
/// (applied last), unknown otherwise. The thresholds are compared as float.
fn jazzy_trinary(v: u8, negate: bool, occupied_thresh: f64, free_thresh: f64) -> &'static str {
    let mut normalized = f32::from(v) / 255.0f32;
    if !negate {
        normalized = 1.0f32 - normalized;
    }
    let mut state = "unknown";
    if normalized >= occupied_thresh as f32 {
        state = "occupied";
    }
    if normalized <= free_thresh as f32 {
        state = "free";
    }
    state
}

/// nav2_map_server/src/map_io.cpp (Humble), `loadMapFromFile`, trinary
/// mode: `occ` is the grey level over 255.0 in double, `1.0 - ` it unless
/// negate, occupied when `occupied_thresh < occ`, free when
/// `occ < free_thresh`, unknown otherwise.
fn humble_trinary(v: u8, negate: bool, occupied_thresh: f64, free_thresh: f64) -> &'static str {
    let shade = f64::from(v) / 255.0;
    let occ = if negate { shade } else { 1.0 - shade };
    if occupied_thresh < occ {
        "occupied"
    } else if occ < free_thresh {
        "free"
    } else {
        "unknown"
    }
}

/// The distinct pixel values of a binary PGM written as "P5\n<w> <h>\n255\n".
fn pgm_values(path: &Path) -> Vec<u8> {
    let bytes = std::fs::read(path).unwrap();
    let mut parts = bytes.splitn(4, |b| *b == b'\n');
    assert_eq!(parts.next().unwrap(), b"P5");
    parts.next().unwrap();
    assert_eq!(parts.next().unwrap(), b"255");
    let mut values = parts.next().unwrap().to_vec();
    values.sort_unstable();
    values.dedup();
    values
}

fn build(drawing: &str, spec: &Spec, output: &Path) -> Manifest {
    spatial::build(&fixture(drawing), spec, output).unwrap()
}

fn codes(manifest: &Manifest, severity: Severity) -> Vec<String> {
    manifest
        .checks
        .iter()
        .filter(|c| c.severity == severity)
        .map(|c| c.code.clone())
        .collect()
}

/// The states a floor plan must have at known places, whatever the frame.
fn check_floor(map: &ReadMap, mask: &ReadMap, place: impl Fn([f64; 2]) -> [f64; 2]) {
    let expect = [
        ("room A", [3.0, 2.0], "free"),
        ("room B", [8.0, 4.0], "free"),
        ("outer wall", [0.1, 4.0], "occupied"),
        ("outer wall, top", [6.5, 7.9], "occupied"),
        ("inner wall", [6.0, 2.0], "occupied"),
        ("inner wall beside the door", [6.0, 3.3], "occupied"),
        ("inner door", [6.0, 4.0], "free"),
        ("outer door", [3.0, 0.1], "free"),
        ("column (island)", [2.7, 5.7], "occupied"),
        ("store (unknown area)", [10.5, 6.5], "unknown"),
        ("outside the building", [-0.3, 4.0], "unknown"),
        ("keepout zone: free on the map", [9.5, 1.75], "free"),
        ("work cell: free on the map", [7.75, 5.5], "free"),
    ];
    for (name, b, state) in expect {
        assert_eq!(map.state(place(b)), state, "{name} at {b:?}");
    }
    assert_eq!(
        mask.state(place([9.5, 1.75])),
        "occupied",
        "keepout in mask"
    );
    assert_eq!(mask.state(place([3.0, 2.0])), "free", "room A in mask");
    // Through the inner door every cell is free; across the wall, not.
    let line = |y: f64| {
        (0..=60)
            .map(|k| map.state(place([5.7 + k as f64 * 0.01, y])))
            .collect::<Vec<_>>()
    };
    assert!(line(4.0).iter().all(|s| *s == "free"), "{:?}", line(4.0));
    assert!(line(2.0).contains(&"occupied"));
    // The walls are closed: walking round the inside of the outer wall
    // 0.05 m from its face never finds a free cell inside the wall.
    for k in 0..=120 {
        let x = 0.25 + k as f64 * 0.095;
        assert_eq!(map.state(place([x, 7.9])), "occupied", "top wall at {x}");
    }
}

#[test]
fn svg_at_1_to_50_rotated_reads_back_in_world_coordinates() {
    let folder = tempfile::tempdir().unwrap();
    let manifest = build("floor-mm.svg", &spec("floor-mm.spec.json"), folder.path());
    assert_eq!(manifest.status, Status::Ok, "{:#?}", manifest.checks);
    assert!(
        codes(&manifest, Severity::Warning).is_empty(),
        "{:?}",
        manifest.checks
    );
    let calibration = &manifest.calibration;
    assert_eq!(calibration.status, CalibrationStatus::Measured);
    assert!((calibration.scale_m_per_unit.unwrap() - 0.05).abs() < 1e-8);
    assert!((calibration.rotation_deg.unwrap() - 30.0).abs() < 1e-6);
    assert!((calibration.implied_drawing_scale.unwrap() - 50.0).abs() < 1e-5);
    assert!(calibration.max_residual_m.unwrap() < 1e-5);
    // World coordinates of drawing points, read back through the recorded
    // transform: every corner of the floor within 1e-5 m.
    let matrix = manifest.frame.drawing_to_map.unwrap();
    for (drawing, floor) in [
        ([10.0, 170.0], [0.0, 0.0]),
        ([250.0, 170.0], [12.0, 0.0]),
        ([250.0, 10.0], [12.0, 8.0]),
        ([130.0, 90.0], [6.0, 4.0]),
    ] {
        let [a, b, c, d, e, f] = matrix;
        let got = [
            a * drawing[0] + c * drawing[1] + e,
            b * drawing[0] + d * drawing[1] + f,
        ];
        let want = to_map(floor, 30.0, [2.0, -3.0]);
        assert!(
            (got[0] - want[0]).hypot(got[1] - want[1]) < 1e-5,
            "{drawing:?}: {got:?} vs {want:?}"
        );
    }
    let map = ReadMap::load(folder.path(), "map.yaml");
    let mask = ReadMap::load(folder.path(), "keepout_mask.yaml");
    assert_eq!(map.resolution, 0.05);
    assert_eq!((mask.width, mask.height), (map.width, map.height));
    assert_eq!(mask.origin, map.origin);
    // The origin lies on the resolution grid, half a metre of padding out.
    let raster = manifest.raster.as_ref().unwrap();
    assert_eq!(raster.origin, [map.origin[0], map.origin[1], 0.0]);
    check_floor(&map, &mask, |b| to_map(b, 30.0, [2.0, -3.0]));
    // The image's top row is the map's largest y: the floor's upper-right
    // corner (turned 30 degrees) is in the top part of the image.
    let corner = to_map([12.0, 8.0], 30.0, [2.0, -3.0]);
    let up = ((corner[1] - map.origin[1]) / map.resolution).floor() as usize;
    assert!(
        map.height - 1 - up < 20,
        "row from the top {}",
        map.height - 1 - up
    );
    let readback = manifest.readback.as_ref().unwrap();
    assert!(readback.passed, "{:#?}", readback.failures());
    assert!(
        readback
            .comparisons
            .iter()
            .any(|c| c.name == "probe door-1: back in the drawing element")
    );
    // Regions keep their element ids and the drawn element no rule took
    // is listed, not mapped.
    let ids: Vec<&str> = manifest.regions.iter().map(|r| r.id.as_str()).collect();
    for id in [
        "floor-main",
        "wall-outer",
        "wall-inner",
        "door-1",
        "door-2",
        "column-1",
        "keepout-1",
        "storage",
        "cell-A",
        "dock-1",
        "wp-1",
    ] {
        assert!(ids.contains(&id), "{id} in {ids:?}");
    }
    assert_eq!(manifest.unassigned.len(), 1);
    assert_eq!(manifest.unassigned[0].id, "title-block");
}

#[test]
fn dxf_in_metres_with_a_declared_unit_reads_back() {
    let folder = tempfile::tempdir().unwrap();
    let manifest = build("floor-m.dxf", &spec("floor-m.spec.json"), folder.path());
    assert_eq!(manifest.status, Status::Ok, "{:#?}", manifest.checks);
    assert_eq!(manifest.calibration.status, CalibrationStatus::Unverified);
    assert!(codes(&manifest, Severity::Warning).contains(&"calibration-unverified".to_string()));
    let map = ReadMap::load(folder.path(), "map.yaml");
    let mask = ReadMap::load(folder.path(), "keepout_mask.yaml");
    assert_eq!(map.resolution, 0.1);
    check_floor(&map, &mask, |b| to_map(b, -15.0, [-4.0, 1.5]));
    // The walls are chained only within their layer: the outer wall is one
    // closed chain of four lines.
    let outer = manifest
        .regions
        .iter()
        .find(|r| r.source.layer.as_deref() == Some("WALLS"))
        .unwrap();
    assert_eq!(outer.source.kind, "dxf-chain");
    assert_eq!(outer.source.entities.len(), 4);
    assert!(outer.contours[0].closed);
    // Text is listed as not used.
    assert!(
        manifest
            .ignored
            .iter()
            .any(|i| i.source.layer.as_deref() == Some("NOTES"))
    );
}

#[test]
fn px_drawings_get_a_size_only_from_control_points() {
    let folder = tempfile::tempdir().unwrap();
    let manifest = build(
        "floor-px.svg",
        &spec("floor-px.spec.json"),
        folder.path().join("ok").as_path(),
    );
    assert_eq!(manifest.status, Status::Ok, "{:#?}", manifest.checks);
    assert!(codes(&manifest, Severity::Info).contains(&"scale-from-control-points".to_string()));
    assert!((manifest.calibration.scale_m_per_unit.unwrap() - 0.01).abs() < 1e-9);
    let map = ReadMap::load(&folder.path().join("ok"), "map.yaml");
    assert_eq!(map.state([3.0, 2.0]), "free");
    assert_eq!(map.state([6.0, 2.0]), "occupied");
    assert_eq!(map.state([6.0, 4.0]), "free");
    // The declared method has nothing to declare: px are not metres.
    let mut value = spec_value("floor-px.spec.json");
    value["calibration"] = json!({"revision": "px", "method": "declared", "drawing_scale": 1,
                                  "anchor": {"drawing": [0, 0], "map": [0, 0]}});
    let out = folder.path().join("declared");
    let refused = build("floor-px.svg", &spec_from(&value), &out);
    assert_eq!(refused.status, Status::Refused);
    assert!(codes(&refused, Severity::Error).contains(&"scale-unknown".to_string()));
    assert!(
        refused.reasons.iter().any(|r| r.contains("px")),
        "{:?}",
        refused.reasons
    );
    assert!(!out.join("map.pgm").exists());
    assert!(out.join("spatial.json").exists());
}

#[test]
fn bad_calibrations_and_regions_are_refused_with_reasons() {
    let base = spec_value("floor-mm.spec.json");
    type Edit = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(&str, Edit)> = vec![
        (
            "calibration-missing",
            Box::new(|v| v["calibration"] = Value::Null),
        ),
        (
            "calibration-insufficient",
            Box::new(|v| {
                let first = v["calibration"]["control_points"][0].clone();
                v["calibration"]["control_points"] = json!([first]);
            }),
        ),
        (
            "calibration-residual",
            Box::new(|v| {
                let x = v["calibration"]["control_points"][4]["map"][0]
                    .as_f64()
                    .unwrap();
                v["calibration"]["control_points"][4]["map"][0] = json!(x + 0.5);
            }),
        ),
        (
            "unit-mismatch",
            Box::new(|v| v["calibration"]["map_unit"] = json!("mm")),
        ),
        (
            "unit-mismatch",
            Box::new(|v| v["calibration"]["drawing_unit"] = json!("in")),
        ),
        (
            "unit-mismatch",
            Box::new(|v| v["calibration"]["drawing_scale"] = json!(100)),
        ),
        (
            "calibration-stale",
            Box::new(|v| v["calibration"]["source_sha256"] = json!("0".repeat(64))),
        ),
        (
            "calibration-mirrored",
            Box::new(|v| {
                v["calibration"]["model"] = json!("affine");
                for k in 0..5 {
                    let y = v["calibration"]["control_points"][k]["map"][1]
                        .as_f64()
                        .unwrap();
                    v["calibration"]["control_points"][k]["map"][1] = json!(-y);
                }
                v["calibration"]
                    .as_object_mut()
                    .unwrap()
                    .remove("drawing_scale");
            }),
        ),
        (
            "calibration-insufficient",
            Box::new(|v| {
                v["calibration"]["model"] = json!("affine");
                v["calibration"]["control_points"] = json!([
                    {"id": "a", "drawing": [0, 0], "map": [0, 0]},
                    {"id": "b", "drawing": [10, 10], "map": [1, 1]},
                    {"id": "c", "drawing": [20, 20], "map": [2, 2]}
                ]);
            }),
        ),
        (
            "map-too-large",
            Box::new(|v| v["map"]["resolution"] = json!(0.001)),
        ),
        (
            "out-of-range",
            Box::new(|v| v["map"]["resolution"] = json!(0.0)),
        ),
        (
            "out-of-range",
            Box::new(|v| v["map"]["free_thresh"] = json!(0.9)),
        ),
        (
            "out-of-range",
            Box::new(|v| {
                // 51/255 is in the legacy band, but the two limits round
                // to the same float in Jazzy. No unknown pixel exists.
                v["map"]["negate"] = json!(1);
                v["map"]["free_thresh"] = json!(0.2);
                v["map"]["occupied_thresh"] = json!(0.200000001);
            }),
        ),
        (
            "open-region",
            Box::new(|v| v["rules"] = json!([{"class": "keepout", "ids": ["wp-1"]}])),
        ),
        (
            "thickness-required",
            Box::new(|v| v["rules"] = json!([{"class": "wall", "ids": ["wp-1"]}])),
        ),
        (
            "rule-invalid",
            Box::new(|v| v["rules"] = json!([{"class": "free"}])),
        ),
    ];
    let folder = tempfile::tempdir().unwrap();
    for (index, (code, edit)) in cases.into_iter().enumerate() {
        let mut value = base.clone();
        edit(&mut value);
        let out = folder.path().join(index.to_string());
        let manifest = spatial::build(&fixture("floor-mm.svg"), &spec_from(&value), &out).unwrap();
        assert_eq!(
            manifest.status,
            Status::Refused,
            "{code}: {:#?}",
            manifest.checks
        );
        assert!(
            codes(&manifest, Severity::Error).contains(&code.to_string()),
            "{code}: {:#?}",
            manifest.checks
        );
        assert!(
            manifest.reasons.iter().any(|r| r.starts_with(code)),
            "{code}: {:?}",
            manifest.reasons
        );
        assert!(!out.join("map.pgm").exists(), "{code}: a map was written");
        assert!(!out.join("map.yaml").exists());
        let written = spatial::load_manifest(&out).unwrap();
        assert_eq!(written, manifest);
    }
}

#[test]
fn geometry_that_cannot_be_read_stops_the_map_only_when_selected() {
    // A SOLID fill on the obstacle layer: drawn, but not an outline.
    let text = std::fs::read_to_string(fixture("floor-m.dxf")).unwrap();
    let solid = "0\nSOLID\n8\nOBSTACLES\n10\n104\n20\n203\n11\n105\n21\n203\n12\n104\n22\n204\n13\n105\n23\n204\n";
    let with_solid = text.replace("0\nENDSEC\n0\nEOF", &format!("{solid}0\nENDSEC\n0\nEOF"));
    assert_ne!(with_solid, text);
    let folder = tempfile::tempdir().unwrap();
    let drawing = folder.path().join("with-solid.dxf");
    std::fs::write(&drawing, with_solid).unwrap();
    let mut value = spec_value("floor-m.spec.json");
    value["calibration"]
        .as_object_mut()
        .unwrap()
        .remove("source_sha256");
    let manifest = spatial::build(&drawing, &spec_from(&value), &folder.path().join("a")).unwrap();
    assert_eq!(manifest.status, Status::Refused);
    assert!(codes(&manifest, Severity::Error).contains(&"unsupported-geometry".to_string()));
    // On a layer no rule selects, it is listed and the map is made.
    let moved = std::fs::read_to_string(&drawing)
        .unwrap()
        .replace("SOLID\n8\nOBSTACLES", "SOLID\n8\nHATCHING");
    std::fs::write(&drawing, moved).unwrap();
    let manifest = spatial::build(&drawing, &spec_from(&value), &folder.path().join("b")).unwrap();
    assert_eq!(manifest.status, Status::Ok, "{:#?}", manifest.checks);
    assert!(
        manifest
            .ignored
            .iter()
            .any(|i| i.source.layer.as_deref() == Some("HATCHING") && i.accepted)
    );
}

#[test]
fn warnings_do_not_stop_the_map() {
    let mut value = spec_value("floor-mm.spec.json");
    value["calibration"]
        .as_object_mut()
        .unwrap()
        .remove("source_sha256");
    value["rules"]
        .as_array_mut()
        .unwrap()
        .push(json!({"class": "obstacle", "ids": ["no-such-element"]}));
    value["rules"]
        .as_array_mut()
        .unwrap()
        .push(json!({"class": "obstacle", "ids": ["storage"]}));
    // Two control points fix a similarity exactly.
    let points = value["calibration"]["control_points"].as_array().unwrap()[..2].to_vec();
    value["calibration"]["control_points"] = Value::Array(points);
    let folder = tempfile::tempdir().unwrap();
    let manifest = build("floor-mm.svg", &spec_from(&value), folder.path());
    assert_eq!(manifest.status, Status::Ok);
    let warnings = codes(&manifest, Severity::Warning);
    for code in [
        "calibration-unbound",
        "rule-unmatched",
        "rule-overlap",
        "calibration-unverified",
    ] {
        assert!(warnings.contains(&code.to_string()), "{code}: {warnings:?}");
    }
    assert_eq!(manifest.calibration.status, CalibrationStatus::Unverified);
}

#[test]
fn output_is_byte_for_byte_deterministic() {
    let folder = tempfile::tempdir().unwrap();
    for (drawing, spec_name) in [
        ("floor-mm.svg", "floor-mm.spec.json"),
        ("floor-m.dxf", "floor-m.spec.json"),
    ] {
        let (a, b) = (
            folder.path().join(format!("{drawing}-a")),
            folder.path().join(format!("{drawing}-b")),
        );
        let manifest = build(drawing, &spec(spec_name), &a);
        build(drawing, &spec(spec_name), &b);
        // spatial.json reads back as the same values.
        assert_eq!(spatial::load_manifest(&a).unwrap(), manifest);
        let mut names: Vec<_> = std::fs::read_dir(&a)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        assert!(names.len() >= 5);
        for name in names {
            assert_eq!(
                std::fs::read(a.join(&name)).unwrap(),
                std::fs::read(b.join(&name)).unwrap(),
                "{name:?} differs"
            );
        }
    }
}

/// floor-mm.spec.json with other map_server settings.
fn with_thresholds(negate: u8, occupied_thresh: f64, free_thresh: f64) -> Spec {
    let mut value = spec_value("floor-mm.spec.json");
    value["map"]["negate"] = json!(negate);
    value["map"]["occupied_thresh"] = json!(occupied_thresh);
    value["map"]["free_thresh"] = json!(free_thresh);
    spec_from(&value)
}

#[test]
fn custom_thresholds_read_back_under_nav2_jazzy_rules() {
    let folder = tempfile::tempdir().unwrap();
    // (negate, occupied_thresh, free_thresh, map greys, mask greys)
    type Case = (u8, f64, f64, &'static [u8], &'static [u8]);
    let cases: [Case; 5] = [
        // #422: 51 = 0.2 x 255 is free under Jazzy, not unknown.
        (1, 0.65, 0.2, &[0, 52, 254], &[0, 254]),
        // 153 = (1 - 0.4) x 255 is free under Jazzy.
        (0, 0.65, 0.4, &[0, 152, 254], &[0, 254]),
        // 50 with negate is occupied under Jazzy at 50/255.
        (1, 50.0 / 255.0, 0.1, &[0, 49, 254], &[0, 254]),
        // 254 with negate is occupied at 254/255 under Jazzy, but Humble
        // needs more than 254/255: occupied is 255, in the mask as well.
        (1, 254.0 / 255.0, 0.1, &[0, 50, 255], &[0, 255]),
        (0, 0.8, 0.2, &[0, 203, 254], &[0, 254]),
    ];
    for (index, (negate, occupied, free, map_values, mask_values)) in cases.into_iter().enumerate()
    {
        let at = format!("negate {negate} occupied_thresh {occupied} free_thresh {free}");
        let out = folder.path().join(index.to_string());
        let manifest = build(
            "floor-mm.svg",
            &with_thresholds(negate, occupied, free),
            &out,
        );
        assert_eq!(manifest.status, Status::Ok, "{at}: {:#?}", manifest.checks);
        assert_eq!(pgm_values(&out.join("map.pgm")), map_values, "{at}");
        assert_eq!(
            pgm_values(&out.join("keepout_mask.pgm")),
            mask_values,
            "{at}"
        );
        let values = manifest.raster.as_ref().unwrap().values;
        for (pixel, want) in [
            (values.free.pixel, "free"),
            (values.occupied.pixel, "occupied"),
            (values.unknown.pixel, "unknown"),
        ] {
            assert_eq!(
                jazzy_trinary(pixel, negate == 1, occupied, free),
                want,
                "{at}: {pixel}"
            );
            assert_eq!(
                humble_trinary(pixel, negate == 1, occupied, free),
                want,
                "Humble {at}: {pixel}"
            );
        }
        let map = ReadMap::load(&out, "map.yaml");
        let mask = ReadMap::load(&out, "keepout_mask.yaml");
        assert_eq!(map.negate, negate == 1);
        check_floor(&map, &mask, |b| to_map(b, 30.0, [2.0, -3.0]));
        assert!(
            manifest.readback.as_ref().unwrap().passed,
            "{at}: {:#?}",
            manifest.readback.as_ref().unwrap().failures()
        );
        assert!(spatial::verify(&out).unwrap().passed, "{at}");
    }
}

#[test]
fn default_thresholds_write_the_same_bytes_as_before() {
    // SHA-256 of what docsvg wrote before #422 (main at 4b06d934) for the
    // fixtures with the default thresholds: the Jazzy boundaries change no
    // default output.
    let folder = tempfile::tempdir().unwrap();
    for (drawing, spec_name, expected) in [
        (
            "floor-mm.svg",
            "floor-mm.spec.json",
            [
                (
                    "map.pgm",
                    "9bcc99fb611eb31cf5223d13dcb1ea8cf6823fd92c29fd5ba66204731aeeb817",
                ),
                (
                    "map.yaml",
                    "469481442199d2c785da181628f1681072f6d735e0b40139fb59e596248e4633",
                ),
                (
                    "keepout_mask.pgm",
                    "1357c595d5828b53db92f3ff8d5dbf856920e146f224a94a1f11fb850724b0c7",
                ),
                (
                    "keepout_mask.yaml",
                    "df50ba2bcfb05a50f7ef819c471526c6b4648da59034b03e0f09de5d5b4ea84f",
                ),
            ],
        ),
        (
            "floor-m.dxf",
            "floor-m.spec.json",
            [
                (
                    "map.pgm",
                    "053a93d762b03bf9b5c94a146bab1102b6d25d085da5846d12f19f61031dda23",
                ),
                (
                    "map.yaml",
                    "9a557b39a24a434a7e6690d9f20473bc3bc68cda6f7af0be577b969fbec851e6",
                ),
                (
                    "keepout_mask.pgm",
                    "e8816c105551508f2c2ed5db39b6fc47dacd3a73868afa630724b877a12f782e",
                ),
                (
                    "keepout_mask.yaml",
                    "34cf4abf7096754f238050bb228bc1f71f6ec00857acb7c5489bf236c030f6ca",
                ),
            ],
        ),
    ] {
        let out = folder.path().join(drawing);
        let manifest = build(drawing, &spec(spec_name), &out);
        assert_eq!(manifest.status, Status::Ok);
        for (name, sha256) in expected {
            let file = manifest.files.iter().find(|f| f.path == name).unwrap();
            assert_eq!(file.sha256, sha256, "{drawing} {name}");
        }
        assert_eq!(pgm_values(&out.join("map.pgm")), [0, 205, 254]);
        assert_eq!(pgm_values(&out.join("keepout_mask.pgm")), [0, 254]);
    }
    // With negate 1: map_saver's 0, 254 and 50.
    let out = folder.path().join("negate");
    let manifest = build("floor-mm.svg", &with_thresholds(1, 0.65, 0.196), &out);
    assert_eq!(manifest.status, Status::Ok);
    assert_eq!(pgm_values(&out.join("map.pgm")), [0, 50, 254]);
    assert_eq!(pgm_values(&out.join("keepout_mask.pgm")), [0, 254]);
    for (name, sha256) in [
        (
            "map.pgm",
            "b0c562c90dbc4dab2cb5c5cffffbacf4e7e1c13bd92c7229d5c8e1dd3825e5aa",
        ),
        (
            "keepout_mask.pgm",
            "fb3c52cd33d4cee34c10b2a2496e256c9533f2f165be55036cb93e2229157c64",
        ),
    ] {
        let file = manifest.files.iter().find(|f| f.path == name).unwrap();
        assert_eq!(file.sha256, sha256, "negate {name}");
    }
}

#[test]
fn verify_reads_a_grey_on_the_free_boundary_as_free() {
    // Before #422, negate 1 with free_thresh 0.2 wrote 51 for unknown.
    // Jazzy reads 51 as free, and so must the read-back.
    let folder = tempfile::tempdir().unwrap();
    build(
        "floor-mm.svg",
        &with_thresholds(1, 0.65, 0.2),
        folder.path(),
    );
    assert!(spatial::verify(folder.path()).unwrap().passed);
    let image = folder.path().join("map.pgm");
    let bytes = std::fs::read(&image).unwrap();
    let header = bytes.len() - bytes.splitn(4, |b| *b == b'\n').last().unwrap().len();
    let mut changed = bytes.clone();
    for v in &mut changed[header..] {
        if *v == 52 {
            *v = 51;
        }
    }
    assert_ne!(changed, bytes);
    std::fs::write(&image, changed).unwrap();
    let map = ReadMap::load(folder.path(), "map.yaml");
    let store = to_map([10.5, 6.5], 30.0, [2.0, -3.0]);
    assert_eq!(map.state(store), "free");
    let readback = spatial::verify(folder.path()).unwrap();
    assert!(!readback.passed);
    let failed: Vec<&str> = readback
        .failures()
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert!(failed.contains(&"probe storage: state"), "{failed:?}");
}

#[test]
fn thresholds_no_grey_can_meet_after_float_rounding_are_refused() {
    let folder = tempfile::tempdir().unwrap();
    for (index, (negate, occupied, free, state)) in [
        // Apart as doubles, but the only grey between them, 51, is free
        // under Jazzy's float comparison.
        (1, 0.2000001, 0.2, "unknown"),
        // No grey lies strictly between 0.4 and 0.403.
        (0, 0.403, 0.4, "unknown"),
        // The ends: Jazzy reads 255 (0 with negate) as free at 0, but
        // Humble reads nothing as free below 0 or occupied above 1.
        (0, 1.0, 0.0, "free"),
        (1, 1.0, 0.0, "free"),
        (0, 1.0, 0.196, "occupied"),
    ]
    .into_iter()
    .enumerate()
    {
        let out = folder.path().join(index.to_string());
        let manifest = build(
            "floor-mm.svg",
            &with_thresholds(negate, occupied, free),
            &out,
        );
        assert_eq!(manifest.status, Status::Refused, "{:#?}", manifest.checks);
        let reason = manifest
            .reasons
            .iter()
            .find(|r| r.starts_with("out-of-range"))
            .unwrap_or_else(|| panic!("{:?}", manifest.reasons));
        assert!(reason.contains(state), "{reason}");
        assert!(reason.contains("Jazzy"), "{reason}");
        assert!(reason.contains("Humble"), "{reason}");
        assert!(!out.join("map.pgm").exists());
        assert!(!out.join("map.yaml").exists());
    }
}

#[test]
fn verify_catches_a_changed_file() {
    let folder = tempfile::tempdir().unwrap();
    build("floor-mm.svg", &spec("floor-mm.spec.json"), folder.path());
    assert!(spatial::verify(folder.path()).unwrap().passed);
    let yaml = folder.path().join("map.yaml");
    let text = std::fs::read_to_string(&yaml).unwrap();
    // Move the origin by one cell: the probes land on other cells.
    let moved = text.replace("origin: [-2.55,", "origin: [-2.5,");
    assert_ne!(moved, text);
    std::fs::write(&yaml, moved).unwrap();
    let readback = spatial::verify(folder.path()).unwrap();
    assert!(!readback.passed);
    let failed: Vec<&str> = readback
        .failures()
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert!(failed.contains(&"map.yaml origin"), "{failed:?}");
    assert!(failed.contains(&"map.yaml sha256"));
    assert!(
        failed
            .iter()
            .any(|n| n.starts_with("probe ") && n.ends_with(": cell")),
        "{failed:?}"
    );
}

#[test]
fn locate_traces_cells_to_drawing_elements() {
    let folder = tempfile::tempdir().unwrap();
    build("floor-mm.svg", &spec("floor-mm.spec.json"), folder.path());
    let place = |b: [f64; 2]| to_map(b, 30.0, [2.0, -3.0]);
    let ids = |b: [f64; 2]| {
        let location = spatial::locate(folder.path(), place(b)).unwrap();
        let ids: Vec<String> = location.regions.iter().map(|r| r.id.clone()).collect();
        (location, ids)
    };
    let (door, door_ids) = ids([6.0, 4.0]);
    assert_eq!(door.occupancy.as_deref(), Some("free"));
    assert!(
        door_ids.contains(&"door-1".to_string()) && door_ids.contains(&"wall-inner".to_string()),
        "{door_ids:?}"
    );
    let drawing = door.drawing_point.unwrap();
    assert!(
        (drawing[0] - 130.0).abs() < 1e-4 && (drawing[1] - 90.0).abs() < 1e-4,
        "{drawing:?}"
    );
    let (column, column_ids) = ids([2.7, 5.7]);
    assert_eq!(column.occupancy.as_deref(), Some("occupied"));
    assert!(column_ids.contains(&"column-1".to_string()));
    let (keepout, keepout_ids) = ids([9.5, 1.75]);
    assert_eq!(keepout.in_keepout, Some(true));
    assert!(keepout_ids.contains(&"keepout-1".to_string()));
    let (dock, dock_ids) = ids([1.5, 1.5]);
    assert_eq!(dock.occupancy.as_deref(), Some("free"));
    assert!(dock_ids.contains(&"dock-1".to_string()), "{dock_ids:?}");
    let (outside, _) = ids([-100.0, 0.0]);
    assert!(outside.cell.is_none());
}

#[test]
fn zones_keep_element_ids_poses_and_the_footprint_check() {
    let folder = tempfile::tempdir().unwrap();
    let manifest = build("floor-mm.svg", &spec("floor-mm.spec.json"), folder.path());
    let zones: Value =
        serde_json::from_str(&std::fs::read_to_string(folder.path().join("zones.json")).unwrap())
            .unwrap();
    assert_eq!(zones["revision"]["calibration_revision"], "floor1-2026-12");
    assert_eq!(zones["revision"]["source_sha256"], manifest.source.sha256);
    let cell = &zones["work_cells"][0];
    assert_eq!(cell["id"], "cell-A");
    assert_eq!(cell["properties"]["height_m"], 0.9);
    assert!((cell["area_m2"].as_f64().unwrap() - 1.5).abs() < 1e-6);
    let keepout = zones["zones"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["id"] == "keepout-1")
        .unwrap();
    assert_eq!(keepout["source"]["groups"], json!(["zones"]));
    let corner = keepout["polygons"][0][0].as_array().unwrap();
    let corners: Vec<[f64; 2]> = [[8.5, 2.5], [10.5, 2.5], [10.5, 1.0], [8.5, 1.0]]
        .iter()
        .map(|b| to_map(*b, 30.0, [2.0, -3.0]))
        .collect();
    assert!(corners.iter().any(|c| {
        (c[0] - corner[0].as_f64().unwrap()).hypot(c[1] - corner[1].as_f64().unwrap()) < 1e-5
    }));
    let poses = zones["poses"].as_array().unwrap();
    let dock = poses.iter().find(|p| p["id"] == "dock-1").unwrap();
    let want = to_map([1.5, 1.5], 30.0, [2.0, -3.0]);
    assert!((dock["position"][0].as_f64().unwrap() - want[0]).abs() < 1e-4);
    assert!((dock["yaw"].as_f64().unwrap() - 120f64.to_radians()).abs() < 1e-9);
    assert_eq!(dock["yaw_source"], "rule");
    assert_eq!(dock["footprint_clear"], true);
    let waypoint = poses.iter().find(|p| p["id"] == "wp-1").unwrap();
    assert_eq!(waypoint["yaw_source"], "drawn-direction");
    assert!((waypoint["yaw"].as_f64().unwrap() - 30f64.to_radians()).abs() < 1e-6);
    // A robot too wide for the spot: the static check says so.
    let mut value = spec_value("floor-mm.spec.json");
    value["robot"]["footprint_radius_m"] = json!(2.0);
    let wide = build(
        "floor-mm.svg",
        &spec_from(&value),
        &folder.path().join("wide"),
    );
    assert_eq!(wide.status, Status::Ok);
    assert!(codes(&wide, Severity::Warning).contains(&"footprint-blocked".to_string()));
}

fn path(revision: &str, status: &str, poses: &[[f64; 2]]) -> Value {
    let place = |b: &[f64; 2]| to_map(*b, 30.0, [2.0, -3.0]);
    json!({
        "schema": "document-svg/spatial-path",
        "frame_id": "map",
        "calibration_revision": revision,
        "status": status,
        "planner": "fixed test path",
        "poses": poses.iter().map(place).collect::<Vec<_>>(),
    })
}

#[test]
fn paths_are_drawn_only_when_current_and_successful() {
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path().join("map");
    build("floor-mm.svg", &spec("floor-mm.spec.json"), &dir);
    let route = [[1.5, 1.5], [3.0, 1.5], [5.5, 4.0], [6.5, 4.0], [8.0, 3.5]];
    let out = folder.path().join("drawn.svg");
    let report = spatial::overlay(
        &dir,
        &path("floor1-2026-12", "succeeded", &route),
        Some(&fixture("floor-mm.svg")),
        &out,
    )
    .unwrap();
    assert_eq!(report.status, OverlayStatus::Drawn, "{:#?}", report.checks);
    assert!(report.checks.is_empty(), "{:#?}", report.checks);
    let cells = report.cells.unwrap();
    assert_eq!(
        (cells.occupied, cells.unknown, cells.keepout, cells.outside),
        (0, 0, 0, 0)
    );
    let svg = std::fs::read_to_string(&out).unwrap();
    assert!(svg.contains("id=\"docsvg-spatial-path\""));
    assert!(svg.contains("data-calibration-revision=\"floor1-2026-12\""));
    assert!(
        svg.contains("id=\"keepout-1\""),
        "drawn into the original drawing"
    );
    // Through the wall and the keepout zone: drawn, with warnings.
    let bad = [[3.0, 2.0], [9.5, 2.0], [9.5, 1.5]];
    let crossing = spatial::overlay(
        &dir,
        &path("floor1-2026-12", "succeeded", &bad),
        None,
        &folder.path().join("crossing.svg"),
    )
    .unwrap();
    assert_eq!(crossing.status, OverlayStatus::Drawn);
    let warnings: Vec<&str> = crossing.checks.iter().map(|c| c.code.as_str()).collect();
    assert!(
        warnings.contains(&"path-crosses-occupied") && warnings.contains(&"path-crosses-keepout"),
        "{warnings:?}"
    );
    // Refused: stale revision, other frame, no outcome, empty success,
    // a changed drawing.
    let refused = |value: Value, drawing: Option<PathBuf>, code: &str| {
        let out = folder.path().join(format!("{code}.svg"));
        let report = spatial::overlay(&dir, &value, drawing.as_deref(), &out).unwrap();
        assert_eq!(report.status, OverlayStatus::Refused, "{code}");
        assert!(
            report.checks.iter().any(|c| c.code == code),
            "{code}: {:#?}",
            report.checks
        );
        assert!(!out.exists(), "{code}: drawn anyway");
    };
    refused(
        path("floor1-2025-01", "succeeded", &route),
        None,
        "revision-mismatch",
    );
    let mut other = path("floor1-2026-12", "succeeded", &route);
    other["frame_id"] = json!("odom");
    refused(other, None, "frame-mismatch");
    let mut unbound = path("floor1-2026-12", "succeeded", &route);
    unbound
        .as_object_mut()
        .unwrap()
        .remove("calibration_revision");
    refused(unbound, None, "revision-missing");
    let mut silent = path("floor1-2026-12", "succeeded", &route);
    silent.as_object_mut().unwrap().remove("status");
    refused(silent, None, "status-missing");
    refused(path("floor1-2026-12", "succeeded", &[]), None, "empty-path");
    let changed = folder.path().join("changed.svg");
    std::fs::write(
        &changed,
        std::fs::read_to_string(fixture("floor-mm.svg"))
            .unwrap()
            .replace("Room A", "Room B"),
    )
    .unwrap();
    refused(
        path("floor1-2026-12", "succeeded", &route),
        Some(changed),
        "drawing-changed",
    );
    // A failed plan is a failure, not an empty path.
    let mut failed = path("floor1-2026-12", "failed", &[]);
    failed["reason"] = json!("goal in keepout zone");
    let out = folder.path().join("failed.svg");
    let report = spatial::overlay(&dir, &failed, None, &out).unwrap();
    assert_eq!(report.status, OverlayStatus::PlanningFailed);
    assert!(
        report
            .checks
            .iter()
            .any(|c| c.code == "planning-failed" && c.message.contains("goal in keepout zone"))
    );
    assert!(!out.exists());
    // A map file changed after the build stops drawing.
    std::fs::write(dir.join("map.pgm"), b"P5\n1 1\n255\n\0").unwrap();
    refused(
        path("floor1-2026-12", "succeeded", &route),
        None,
        "map-changed",
    );
}

// ---------------------------------------------------------------------------
// The JSON schema, with a small validator for the keywords it uses.

fn validate(schema: &Value, root: &Value, value: &Value, at: &str, problems: &mut Vec<String>) {
    if let Some(reference) = schema["$ref"].as_str() {
        let name = reference.trim_start_matches("#/$defs/");
        assert!(root["$defs"].get(name).is_some(), "no $defs/{name}");
        return validate(&root["$defs"][name], root, value, at, problems);
    }
    if let Some(options) = schema["oneOf"].as_array() {
        let matching = options
            .iter()
            .filter(|option| {
                let mut inner = Vec::new();
                validate(option, root, value, at, &mut inner);
                inner.is_empty()
            })
            .count();
        if matching != 1 {
            problems.push(format!("{at}: matches {matching} of oneOf"));
        }
        return;
    }
    if let Some(constant) = schema.get("const")
        && constant != value
    {
        problems.push(format!("{at}: is not {constant}"));
    }
    if let Some(options) = schema["enum"].as_array()
        && !options.contains(value)
    {
        problems.push(format!("{at}: {value} is not one of {options:?}"));
    }
    if let Some(kind) = schema.get("type") {
        let kinds: Vec<&str> = match kind {
            Value::String(k) => vec![k.as_str()],
            Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
            _ => vec![],
        };
        let fits = kinds.iter().any(|k| match *k {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            "number" => value.is_number(),
            "integer" => value.is_u64() || value.is_i64(),
            _ => false,
        });
        if !fits {
            problems.push(format!("{at}: {value} is not {kinds:?}"));
            return;
        }
    }
    if let (Some(minimum), Some(number)) = (schema["minimum"].as_f64(), value.as_f64())
        && number < minimum
    {
        problems.push(format!("{at}: {number} < {minimum}"));
    }
    if let (Some(minimum), Some(number)) = (schema["exclusiveMinimum"].as_f64(), value.as_f64())
        && number <= minimum
    {
        problems.push(format!("{at}: {number} <= {minimum}"));
    }
    if let Some(object) = value.as_object() {
        for key in schema["required"].as_array().into_iter().flatten() {
            if !object.contains_key(key.as_str().unwrap()) {
                problems.push(format!("{at}: {key} is required"));
            }
        }
        for (key, item) in object {
            let path = format!("{at}.{key}");
            if let Some(property) = schema["properties"].get(key) {
                validate(property, root, item, &path, problems);
            } else if let Some(Value::Bool(false)) = schema.get("additionalProperties")
                && schema.get("properties").is_some()
            {
                problems.push(format!("{path}: not allowed"));
            }
        }
    }
    if let Some(items) = value.as_array() {
        if let Some(minimum) = schema["minItems"].as_u64()
            && (items.len() as u64) < minimum
        {
            problems.push(format!("{at}: fewer than {minimum} items"));
        }
        if let Some(maximum) = schema["maxItems"].as_u64()
            && (items.len() as u64) > maximum
        {
            problems.push(format!("{at}: more than {maximum} items"));
        }
        if let Some(item_schema) = schema.get("items") {
            for (index, item) in items.iter().enumerate() {
                validate(item_schema, root, item, &format!("{at}[{index}]"), problems);
            }
        }
    }
}

#[test]
fn documents_follow_the_schema() {
    let schema: Value = serde_json::from_str(spatial::JSON_SCHEMA).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let mut documents = Vec::new();
    for name in [
        "floor-mm.spec.json",
        "floor-m.spec.json",
        "floor-px.spec.json",
    ] {
        documents.push((name.to_string(), spec_value(name)));
    }
    let mut refused = spec_value("floor-mm.spec.json");
    refused["calibration"]["control_points"][0]["map"][0] = json!(40.0);
    let runs = [
        ("floor-mm.svg", spec_value("floor-mm.spec.json")),
        ("floor-m.dxf", spec_value("floor-m.spec.json")),
        ("floor-px.svg", spec_value("floor-px.spec.json")),
        ("floor-mm.svg", refused),
        (
            "floor-mm.svg",
            json!({"schema": "document-svg/spatial-spec", "schema_version": "1.0", "rules": []}),
        ),
    ];
    for (index, (drawing, value)) in runs.into_iter().enumerate() {
        let out = folder.path().join(index.to_string());
        build(drawing, &spec_from(&value), &out);
        for name in ["spatial.json", "zones.json"] {
            if let Ok(text) = std::fs::read_to_string(out.join(name)) {
                documents.push((
                    format!("{index}/{name}"),
                    serde_json::from_str(&text).unwrap(),
                ));
            }
        }
    }
    documents.push((
        "path".into(),
        path("floor1-2026-12", "succeeded", &[[0.0, 0.0], [1.0, 1.0]]),
    ));
    assert!(documents.len() >= 12);
    for (name, document) in &documents {
        let mut problems = Vec::new();
        validate(&schema, &schema, document, "$", &mut problems);
        assert!(problems.is_empty(), "{name}: {problems:#?}");
    }
    // The validator does reject what the schema forbids.
    let mut problems = Vec::new();
    let bad = json!({"schema": "document-svg/spatial-spec", "schema_version": "1.0", "calibration": {"revision": "r", "map_unit": "px"}});
    validate(&schema, &schema, &bad, "$", &mut problems);
    assert!(!problems.is_empty());
}

#[test]
fn command_line_keeps_unknown_cells_off_jazzy_thresholds() {
    // Expected bytes independently evaluated with Jazzy's Eigen masks.
    // Before: 153 and 51 read as free, 50 as occupied.
    for (negate, free, occupied, unknown) in [
        (false, 0.4, 0.65, 152),
        (true, 0.2, 0.65, 52),
        (true, 0.05, 50.0 / 255.0, 49),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let out = folder.path().join("map");
        let path = folder.path().join("custom.json");
        let mut value = spec_value("floor-mm.spec.json");
        value["map"]["negate"] = json!(u8::from(negate));
        value["map"]["free_thresh"] = json!(free);
        value["map"]["occupied_thresh"] = json!(occupied);
        std::fs::write(&path, value.to_string()).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
            .args(["spatial", "map"])
            .arg(fixture("floor-mm.svg"))
            .arg("--spec")
            .arg(path)
            .arg("--output")
            .arg(&out)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let map = ReadMap::load_with_negate(&out, "map.yaml", negate);
        let mask = ReadMap::load_with_negate(&out, "keepout_mask.yaml", negate);
        for image in [&map, &mask] {
            assert_eq!(image.free_thresh, free);
            assert!((image.occupied_thresh - occupied).abs() < f64::EPSILON);
        }
        // Check the entire palette as well as the floor's known world points.
        let palette = |image: &ReadMap| {
            let mut bytes = image.pixels.clone();
            bytes.sort_unstable();
            bytes.dedup();
            bytes
        };
        assert_eq!(palette(&map), [0, unknown, 254]);
        assert_eq!(palette(&mask), [0, 254]);
        // Every written grey means the same state under Jazzy and Humble.
        for v in palette(&map) {
            assert_eq!(
                jazzy_trinary(v, negate, occupied, free),
                humble_trinary(v, negate, occupied, free),
                "{v} negate {negate} occupied_thresh {occupied} free_thresh {free}"
            );
        }
        check_floor(&map, &mask, |b| to_map(b, 30.0, [2.0, -3.0]));
        let verify = Command::new(env!("CARGO_BIN_EXE_docsvg"))
            .args(["spatial", "verify"])
            .arg(&out)
            .output()
            .unwrap();
        assert!(verify.status.success(), "{verify:?}");
    }
}

#[test]
fn command_line_maps_verifies_and_refuses() {
    let folder = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_docsvg"))
            .arg("spatial")
            .args(args)
            .output()
            .unwrap()
    };
    let out = folder.path().join("map");
    let svg = fixture("floor-mm.svg");
    let spec = fixture("floor-mm.spec.json");
    let result = run(&[
        "map",
        svg.to_str().unwrap(),
        "--spec",
        spec.to_str().unwrap(),
        "--output",
        out.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let text = String::from_utf8(result.stdout).unwrap();
    assert!(text.contains("Status: ok"), "{text}");
    let verify = run(&["verify", out.to_str().unwrap()]);
    assert!(verify.status.success());
    assert!(String::from_utf8_lossy(&verify.stdout).contains("every comparison passed"));
    let locate = run(&[
        "locate",
        out.to_str().unwrap(),
        "--point",
        "-1.0,-1.0",
        "--json",
    ]);
    assert!(locate.status.success());
    let location: Value = serde_json::from_slice(&locate.stdout).unwrap();
    assert_eq!(location["occupancy"], "unknown");
    let schema = run(&["schema"]);
    let parsed: Value = serde_json::from_slice(&schema.stdout).unwrap();
    assert_eq!(
        parsed["$defs"]["spec"]["properties"]["schema"]["const"],
        "document-svg/spatial-spec"
    );
    // A refused map exits 1 and says why.
    let px = fixture("floor-px.svg");
    let refused = run(&[
        "map",
        px.to_str().unwrap(),
        "--spec",
        spec.to_str().unwrap(),
        "--output",
        folder.path().join("no").to_str().unwrap(),
    ]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stdout).contains("calibration-stale"));
}
