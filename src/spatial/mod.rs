//! Calibrated drawings to robot maps: the regions of an SVG or DXF floor
//! plan, identified by element id, SVG group or DXF layer, become a Nav2
//! occupancy map (PGM and map_server YAML), a keepout filter mask and a
//! zones file, in metres in the map frame, with every cell traceable back
//! to the drawing element it came from.
//!
//! Nothing here guesses a size. A drawing becomes metres only through a
//! calibration: control points fitted with residuals, or the unit the
//! drawing declares times a stated drawing scale. SVG px, pt and unitless
//! lengths are never taken as metres. A missing, stale, insufficient or
//! inaccurate calibration, a unit that contradicts the drawing, an open
//! outline used as an area and a map too large to write are reported with
//! reasons before any map file is written.
//!
//! What each element is comes from the specification's rules, never from
//! its colour or stroke. Walls, obstacles, keepout and unknown areas mark
//! every cell they touch; floor and openings mark cells whose centre they
//! contain; an opening frees the wall cells it wholly covers. Keepout zones
//! go to a separate mask for the Nav2 keepout filter, not into the map.
//!
//! Every map written is read back by a parser that shares no code with the
//! writer: the YAML's resolution, origin and thresholds, the image size,
//! the number of free, occupied and unknown cells under map_server's own
//! rule, and one probe cell per region, located through the YAML and
//! traced back through the inverse transform into the drawing element.
//!
//! No ROS, Nav2 or robot is run. The files follow the map_server format;
//! loading them in a live Nav2 stack, planning and driving are outside
//! this crate and are not verified here.

pub mod calibration;
pub mod nav2;
mod overlay;
pub(crate) mod plan;
mod raster;
pub mod spec;
pub mod update;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::fabrication::{Drawing, Ignored, SourceFormat, SourceRef};
use crate::ir::Matrix;
use crate::sdk::geometry::apply;

pub use calibration::{Calibration, CalibrationStatus, PointResidual};
pub use nav2::Occupancy;
pub use overlay::{OverlayReport, OverlayStatus, PathCells, overlay};
pub use spec::{
    Anchor, CalibrationSpec, ControlPoint, FitModel, MapSpec, Method, Outside, RegionClass, Robot,
    Rule, SPEC_SCHEMA, Spec, TemporaryKeepout, load_spec, parse_spec,
};

use crate::digest::sha256_hex as sha256;
use raster::{Grid, Shape};

/// The `schema` value of the manifest, `spatial.json`.
pub const SCHEMA: &str = "document-svg/spatial";
/// The `schema` value of `zones.json`.
pub const ZONES_SCHEMA: &str = "document-svg/spatial-zones";
/// The `schema` value of a path brought back for drawing.
pub const PATH_SCHEMA: &str = "document-svg/spatial-path";
/// The version of every spatial document this build writes and reads.
pub const SCHEMA_VERSION: &str = "1.0";
/// Most cells in one map.
pub const MAX_CELLS: usize = 64 * 1024 * 1024;
/// Smallest and largest resolution accepted, in metres per cell.
pub const RESOLUTION_RANGE: (f64, f64) = (0.001, 10.0);

pub const MANIFEST_FILE: &str = "spatial.json";
pub const MAP_IMAGE: &str = "map.pgm";
pub const MAP_YAML: &str = "map.yaml";
pub const MASK_IMAGE: &str = "keepout_mask.pgm";
pub const MASK_YAML: &str = "keepout_mask.yaml";
pub const ZONES_FILE: &str = "zones.json";

/// The JSON Schema of every spatial document.
pub const JSON_SCHEMA: &str = include_str!("../../schemas/spatial-1.0.schema.json");

const FREE: u8 = 1;
const UNKNOWN: u8 = 2;
const WALL: u8 = 4;
const OPEN_CENTRE: u8 = 8;
const OPEN_COVER: u8 = 16;
const OBSTACLE: u8 = 32;
const KEEPOUT: u8 = 64;

/// How serious a finding is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Nothing is written.
    Error,
    Warning,
    Info,
}

/// A finding, with the region it concerns.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub code: String,
    pub severity: Severity,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
}

impl Check {
    fn new(code: &str, severity: Severity, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            severity,
            message: message.into(),
            region: None,
        }
    }

    pub(crate) fn error(code: &str, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Error, message)
    }

    pub(crate) fn warning(code: &str, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Warning, message)
    }

    pub(crate) fn info(code: &str, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Info, message)
    }

    fn at(mut self, region: &str) -> Self {
        self.region = Some(region.to_string());
        self
    }

    #[must_use]
    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

/// The outcome of a build.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    /// Every file was written and read back as meant.
    Ok,
    /// An error check stopped the map; only spatial.json was written.
    Refused,
    /// A file was written but did not read back as meant.
    ReadbackFailed,
}

/// The drawing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceInfo {
    pub path: String,
    pub format: SourceFormat,
    pub sha256: String,
    pub bytes: u64,
    /// `svg user unit` or `dxf drawing unit`.
    pub coordinate_unit: String,
    /// `down` for SVG, `up` for DXF.
    pub y_axis: String,
    pub declared_unit: Option<String>,
    pub declared_millimetres_per_unit: Option<f64>,
    pub unit_evidence: String,
    /// `[min_x, min_y, max_x, max_y]` in drawing units.
    pub bounds: Option<[f64; 4]>,
}

/// What a result belongs to. A path or result made against another
/// revision is not drawn as current.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    pub source_sha256: String,
    /// SHA-256 of the specification as read (rules, calibration, map).
    pub spec_sha256: String,
    pub calibration_revision: Option<String>,
    /// SHA-256 of the rules and the drawing geometry of every region.
    pub geometry_revision: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Axes {
    pub x: String,
    pub y: String,
    pub z: String,
}

/// The map frame and the transform into it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameInfo {
    pub frame_id: String,
    pub unit: String,
    pub axes: Axes,
    /// `[a, b, c, d, e, f]`: map x = a x + c y + e, map y = b x + d y + f,
    /// from drawing units to metres.
    pub drawing_to_map: Option<Matrix>,
    pub map_to_drawing: Option<Matrix>,
}

/// A pixel value and the occupancy map_server reads from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PixelValue {
    pub pixel: u8,
    pub occupancy: i8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PixelValues {
    pub free: PixelValue,
    pub occupied: PixelValue,
    pub unknown: PixelValue,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pub free: usize,
    pub occupied: usize,
    pub unknown: usize,
}

/// How the regions became cells.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RasterInfo {
    /// Metres per cell.
    pub resolution: f64,
    /// The lower left corner of the lower left cell, and yaw 0.
    pub origin: [f64; 3],
    pub width: usize,
    pub height: usize,
    /// `regions` (worked out, with padding) or `specification`.
    pub bounds_from: String,
    pub outside: Outside,
    /// How a cell is addressed.
    pub cells: String,
    /// The touch and centre rules.
    pub rules: Vec<String>,
    /// Later entries win.
    pub precedence: Vec<String>,
    pub values: PixelValues,
    pub counts: Counts,
    pub keepout_cells: usize,
}

/// The Nav2 costmap filter information a keepout mask needs.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterInfo {
    /// 0: keepout filter.
    #[serde(rename = "type")]
    pub kind: u8,
    pub base: f64,
    pub multiplier: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeepoutInfo {
    pub mask_yaml: String,
    pub image: String,
    pub filter_info: FilterInfo,
    /// Pixel for keepout cells (read as 100) and for the rest (read as 0).
    pub keepout: PixelValue,
    pub open: PixelValue,
}

/// What the files are for in Nav2, and what was not checked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Nav2Info {
    pub map_yaml: String,
    pub image: String,
    pub mode: String,
    pub negate: u8,
    pub occupied_thresh: f64,
    pub free_thresh: f64,
    pub keepout: Option<KeepoutInfo>,
    /// The map_server file format these follow.
    pub format: String,
    /// Always false: no ROS or Nav2 ran.
    pub verified_with_ros: bool,
    pub not_verified: Vec<String>,
}

/// A contour of a region, in drawing units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrawnContour {
    pub closed: bool,
    pub points: Vec<[f64; 2]>,
}

/// A cell checked when the map is read back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Probe {
    /// The cell's centre in the map frame, metres.
    pub point: [f64; 2],
    /// Column from the left and row from the top of the image.
    pub cell: [usize; 2],
    /// `free`, `occupied`, `unknown` or `keepout`.
    pub expected: String,
}

/// One drawing element and what it means.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    /// The element id, or `KIND-INDEX` when it has none.
    pub id: String,
    pub class: RegionClass,
    /// The rule that matched, from 0.
    pub rule: usize,
    pub source: SourceRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness_m: Option<f64>,
    pub contours: Vec<DrawnContour>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area_m2: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<Probe>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// A drawn element no rule took: it is in neither map nor zones.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unassigned {
    pub id: String,
    pub source: SourceRef,
}

/// A file written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputFile {
    pub path: String,
    pub kind: String,
    pub sha256: String,
    pub bytes: u64,
}

/// One comparison made on reading back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    pub name: String,
    pub expected: String,
    pub actual: String,
    pub passed: bool,
}

/// The read-back check of the written files.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Readback {
    pub passed: bool,
    pub comparisons: Vec<Comparison>,
}

impl Readback {
    fn compare(&mut self, name: impl Into<String>, expected: impl ToString, actual: impl ToString) {
        let (expected, actual) = (expected.to_string(), actual.to_string());
        let passed = expected == actual;
        self.comparisons.push(Comparison {
            name: name.into(),
            expected,
            actual,
            passed,
        });
    }

    fn require(&mut self, name: impl Into<String>, expected: &str, actual: String, passed: bool) {
        self.comparisons.push(Comparison {
            name: name.into(),
            expected: expected.to_string(),
            actual,
            passed,
        });
    }

    fn finish(mut self) -> Self {
        self.passed = !self.comparisons.is_empty() && self.comparisons.iter().all(|c| c.passed);
        self
    }

    /// The comparisons that failed.
    #[must_use]
    pub fn failures(&self) -> Vec<&Comparison> {
        self.comparisons.iter().filter(|c| !c.passed).collect()
    }
}

/// `spatial.json`: everything about one build.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: String,
    pub schema_version: String,
    pub status: Status,
    pub reasons: Vec<String>,
    pub source: SourceInfo,
    pub revision: Revision,
    pub frame: FrameInfo,
    pub calibration: Calibration,
    pub raster: Option<RasterInfo>,
    pub nav2: Option<Nav2Info>,
    pub robot: Option<Robot>,
    pub rules: Vec<Rule>,
    pub regions: Vec<Region>,
    pub unassigned: Vec<Unassigned>,
    pub ignored: Vec<Ignored>,
    pub checks: Vec<Check>,
    pub files: Vec<OutputFile>,
    pub readback: Option<Readback>,
}

/// An area in the map frame, in `zones.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Zone {
    pub id: String,
    pub class: RegionClass,
    pub source: SourceRef,
    /// Rings in metres, combined by the even-odd rule.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub polygons: Vec<Vec<[f64; 2]>>,
    /// Centrelines in metres, for walls and obstacles given a thickness.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub centrelines: Vec<DrawnContour>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness_m: Option<f64>,
    pub area_m2: f64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, Value>,
}

/// A dock or waypoint in the map frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pose {
    pub id: String,
    pub class: RegionClass,
    pub source: SourceRef,
    /// Metres in the map frame.
    pub position: [f64; 2],
    /// Radians, counter-clockwise from the map's +x; null when the
    /// drawing and the rule give none.
    pub yaw: Option<f64>,
    /// `rule`, `drawn-direction` or `unspecified`.
    pub yaw_source: String,
    /// Column and row (from the top) in map.pgm, if inside the map.
    pub cell: Option<[usize; 2]>,
    pub occupancy: Option<String>,
    pub in_keepout: bool,
    /// Whether every cell under the robot footprint is free and outside
    /// keepout zones at this pose. Only this static check: it says nothing
    /// about reaching the pose.
    pub footprint_clear: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footprint_note: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, Value>,
}

/// `zones.json`: zones, work cells and poses in the map frame, each with
/// the drawing element it came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Zones {
    pub schema: String,
    pub schema_version: String,
    pub frame_id: String,
    pub unit: String,
    pub revision: Revision,
    pub map_yaml: String,
    pub zones: Vec<Zone>,
    pub work_cells: Vec<Zone>,
    pub poses: Vec<Pose>,
}

/// A coordinate in metres rounded to a nanometre, so files do not carry
/// the last bits of floating point.
pub(crate) fn round(value: f64) -> f64 {
    let rounded = (value * 1e9).round() / 1e9;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn round_point(p: [f64; 2]) -> [f64; 2] {
    [round(p[0]), round(p[1])]
}

fn matches(rule: &Rule, source: &SourceRef) -> bool {
    let id = source.element_id.as_deref();
    id.is_some_and(|id| rule.ids.iter().any(|x| x == id))
        || id.is_some_and(|id| rule.id_prefixes.iter().any(|p| id.starts_with(p.as_str())))
        || source.groups.iter().any(|g| rule.groups.contains(g))
        || source
            .layer
            .as_ref()
            .is_some_and(|layer| rule.layers.contains(layer))
}

fn validate_spec(spec: &Spec, checks: &mut Vec<Check>) {
    let map = &spec.map;
    if spec.frame_id.trim().is_empty() {
        checks.push(Check::error("spec-invalid", "frame_id is empty"));
    }
    let (lo, hi) = RESOLUTION_RANGE;
    if !(map.resolution >= lo && map.resolution <= hi) {
        checks.push(Check::error(
            "out-of-range",
            format!(
                "map.resolution {} m is outside {lo}..{hi} m per cell",
                map.resolution
            ),
        ));
    }
    if !(map.padding_m >= 0.0 && map.padding_m.is_finite()) {
        checks.push(Check::error(
            "out-of-range",
            "map.padding_m must be zero or more metres",
        ));
    }
    if !(0.0..=1.0).contains(&map.free_thresh)
        || !(0.0..=1.0).contains(&map.occupied_thresh)
        || map.free_thresh >= map.occupied_thresh
    {
        checks.push(Check::error(
            "out-of-range",
            format!(
                "thresholds need 0 <= free_thresh < occupied_thresh <= 1; got {} and {}",
                map.free_thresh, map.occupied_thresh
            ),
        ));
    } else if let Err(state) = nav2::pixels(map.negate == 1, map.occupied_thresh, map.free_thresh) {
        checks.push(Check::error(
            "out-of-range",
            format!(
                "no 8-bit pixel reads as {} under both Nav2 Jazzy's and Humble's map_server with free_thresh {}, occupied_thresh {} and negate {}: Jazzy compares the pixel's occupancy (v / 255 as a float, 1 - that unless negate) with the thresholds as floats, occupied when >= occupied_thresh and free when <= free_thresh; Humble compares it as a double, occupied when > occupied_thresh and free when < free_thresh",
                state.name(),
                map.free_thresh,
                map.occupied_thresh,
                map.negate
            ),
        ));
    }
    if map.negate > 1 {
        checks.push(Check::error("out-of-range", "map.negate is 0 or 1"));
    }
    match (map.origin, map.size_m) {
        (Some(_), None) | (None, Some(_)) => checks.push(Check::error(
            "spec-invalid",
            "map.origin and map.size_m go together",
        )),
        (_, Some([w, h])) if !(w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite()) => {
            checks.push(Check::error("out-of-range", "map.size_m must be positive"))
        }
        _ => {}
    }
    if spec.rules.is_empty() {
        checks.push(Check::error(
            "spec-invalid",
            "there are no rules: say which elements are walls, floor, openings, zones and poses",
        ));
    }
    for (index, rule) in spec.rules.iter().enumerate() {
        let name = format!("rules[{index}] ({})", rule.class.name());
        if !rule.has_selector() {
            checks.push(Check::error(
                "rule-invalid",
                format!("{name} selects nothing: give ids, id_prefixes, groups or layers"),
            ));
        }
        if let Some(t) = rule.thickness_m {
            if !matches!(rule.class, RegionClass::Wall | RegionClass::Obstacle) {
                checks.push(Check::error(
                    "rule-invalid",
                    format!("{name}: thickness_m applies to walls and obstacles only"),
                ));
            } else if !(t > 0.0 && t.is_finite()) {
                checks.push(Check::error(
                    "out-of-range",
                    format!("{name}: thickness_m must be a positive number of metres"),
                ));
            }
        }
        if rule.yaw_deg.is_some() && !rule.class.is_pose() {
            checks.push(Check::error(
                "rule-invalid",
                format!("{name}: yaw_deg applies to docks and waypoints only"),
            ));
        }
    }
    let mut zone_ids = std::collections::BTreeSet::new();
    for zone in &spec.temporary_keepouts {
        let mut bad = |why: String| {
            checks.push(Check::error("temporary-keepout", why).at(&zone.id));
        };
        if zone.id.trim().is_empty() || !zone_ids.insert(&zone.id) {
            bad("a temporary keepout needs an id of its own".into());
        }
        if chrono::DateTime::parse_from_rfc3339(&zone.expires).is_err() {
            bad(format!(
                "expires is {:?}, not a time with an offset such as 2026-12-24T18:00:00+09:00",
                zone.expires
            ));
        }
        if zone.polygon.len() < 3
            || zone.polygon.iter().flatten().any(|v| !v.is_finite())
            || raster::signed_area(&zone.polygon).abs() < 1e-9
        {
            bad("polygon needs three or more points enclosing an area".into());
        }
    }
    if let Some(robot) = &spec.robot {
        if let Some(r) = robot.footprint_radius_m
            && !(r > 0.0 && r.is_finite())
        {
            checks.push(Check::error(
                "out-of-range",
                "robot.footprint_radius_m must be positive",
            ));
        }
        if robot
            .footprint
            .as_ref()
            .is_some_and(|f| f.len() < 3 || raster::signed_area(f).abs() == 0.0)
        {
            checks.push(Check::error(
                "out-of-range",
                "robot.footprint needs three or more points enclosing an area",
            ));
        }
        if robot.footprint.is_some() && robot.footprint_radius_m.is_some() {
            checks.push(Check::error(
                "spec-invalid",
                "give robot.footprint or robot.footprint_radius_m, not both",
            ));
        }
    }
}

fn transform_points(matrix: Matrix, points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    points.iter().map(|p| apply(matrix, *p)).collect()
}

/// The map-frame shapes of an area, wall or obstacle region.
fn region_shapes(region: &Region, matrix: Matrix) -> Vec<Shape> {
    if let Some(thickness) = region.thickness_m {
        region
            .contours
            .iter()
            .flat_map(|c| {
                raster::thick_polyline(&transform_points(matrix, &c.points), c.closed, thickness)
            })
            .collect()
    } else {
        vec![Shape::new(
            region
                .contours
                .iter()
                .filter(|c| c.closed && c.points.len() >= 3)
                .map(|c| transform_points(matrix, &c.points))
                .collect(),
        )]
    }
}

/// Whether a drawing point belongs to the region's drawn geometry.
fn drawing_contains(region: &Region, point: [f64; 2], scale: f64) -> bool {
    use crate::fabrication::geometry::point_segment_distance;
    if let Some(thickness) = region.thickness_m {
        let reach = thickness / 2.0 / scale * (1.0 + 1e-6) + 1e-9;
        region.contours.iter().any(|c| {
            let n = c.points.len();
            if n == 1 {
                return (c.points[0][0] - point[0]).abs() <= reach
                    && (c.points[0][1] - point[1]).abs() <= reach;
            }
            let count = if c.closed { n } else { n - 1 };
            // Within the rectangle of a segment, including its end caps.
            (0..count).any(|k| {
                let (a, b) = (c.points[k], c.points[(k + 1) % n]);
                point_segment_distance(point, a, b) <= reach * std::f64::consts::SQRT_2
            })
        })
    } else {
        Shape::new(
            region
                .contours
                .iter()
                .filter(|c| c.closed)
                .map(|c| c.points.clone())
                .collect(),
        )
        .contains(point)
    }
}

/// How each state is written.
fn pixel_values(map: &MapSpec) -> PixelValues {
    let [free, occupied, unknown] =
        nav2::pixels(map.negate == 1, map.occupied_thresh, map.free_thresh)
            .unwrap_or([254, 0, 205]);
    PixelValues {
        free: PixelValue {
            pixel: free,
            occupancy: 0,
        },
        occupied: PixelValue {
            pixel: occupied,
            occupancy: 100,
        },
        unknown: PixelValue {
            pixel: unknown,
            occupancy: -1,
        },
    }
}

fn final_state(flags: u8, outside: Outside) -> Occupancy {
    let mut state = match outside {
        Outside::Unknown => Occupancy::Unknown,
        Outside::Free => Occupancy::Free,
    };
    if flags & FREE != 0 {
        state = Occupancy::Free;
    }
    if flags & UNKNOWN != 0 {
        state = Occupancy::Unknown;
    }
    if flags & OPEN_CENTRE != 0 {
        state = Occupancy::Free;
    }
    if flags & WALL != 0 && flags & OPEN_COVER == 0 {
        state = Occupancy::Occupied;
    }
    if flags & OBSTACLE != 0 {
        state = Occupancy::Occupied;
    }
    state
}

fn write_file(output: &Path, name: &str, kind: &str, bytes: &[u8]) -> Result<OutputFile> {
    std::fs::write(output.join(name), bytes)?;
    Ok(OutputFile {
        path: name.to_string(),
        kind: kind.to_string(),
        sha256: sha256(bytes),
        bytes: bytes.len() as u64,
    })
}

fn pretty<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut text = serde_json::to_vec_pretty(value)
        .map_err(|problem| Error::InvalidInput(format!("JSON: {problem}")))?;
    text.push(b'\n');
    Ok(text)
}

/// Read the drawing, apply the specification and write the map, the
/// keepout mask (when there are keepout zones), zones.json and
/// spatial.json into `output`. Problems with the drawing or the
/// specification are not errors here: they are checks in the manifest,
/// whose status is then `refused` and beside which no map is written.
pub fn build(input: &Path, spec: &Spec, output: &Path) -> Result<Manifest> {
    let drawing = Drawing::read(input)?;
    let mut checks = Vec::new();
    validate_spec(spec, &mut checks);
    let (calibration, solved) =
        calibration::solve(spec.calibration.as_ref(), &drawing, &mut checks);
    let extent = drawing.extent().max(f64::MIN_POSITIVE);
    let tolerance = match solved {
        Some(s) if spec.map.resolution > 0.0 => {
            (spec.map.resolution / 20.0 / s.scale).clamp(extent * 1e-7, extent * 1e-3)
        }
        _ => extent * 1e-5,
    };
    let outline = drawing.outline(tolerance);

    // One region per drawing element, in document order.
    let mut elements: Vec<(SourceRef, Vec<DrawnContour>)> = Vec::new();
    for contour in &outline.contours {
        let mut source = contour.source.clone();
        source.subpath = None;
        let drawn = DrawnContour {
            closed: contour.closed,
            points: contour.points.clone(),
        };
        match elements.last_mut() {
            Some((last, list)) if *last == source && source.kind == "svg-path" => list.push(drawn),
            _ => elements.push((source, vec![drawn])),
        }
    }
    let mut used_ids = std::collections::BTreeSet::new();
    let mut regions = Vec::new();
    let mut unassigned = Vec::new();
    let mut rule_hits = vec![0usize; spec.rules.len()];
    for (source, contours) in elements {
        let base = source
            .element_id
            .clone()
            .unwrap_or_else(|| format!("{}-{}", source.kind, source.index));
        let mut id = base.clone();
        let mut n = 2;
        while !used_ids.insert(id.clone()) {
            id = format!("{base}#{n}");
            n += 1;
        }
        let matched: Vec<usize> = spec
            .rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| matches(rule, &source))
            .map(|(k, _)| k)
            .collect();
        let Some(&first) = matched.first() else {
            unassigned.push(Unassigned { id, source });
            continue;
        };
        rule_hits[first] += 1;
        if matched.len() > 1 {
            let others: Vec<String> = matched[1..]
                .iter()
                .map(|k| format!("rules[{k}] ({})", spec.rules[*k].class.name()))
                .collect();
            checks.push(
                Check::warning(
                    "rule-overlap",
                    format!(
                        "also matched by {}; the first, rules[{first}] ({}), decides",
                        others.join(", "),
                        spec.rules[first].class.name()
                    ),
                )
                .at(&id),
            );
        }
        let rule = &spec.rules[first];
        let class = rule.class;
        let open = contours.iter().any(|c| !c.closed);
        let thickness = match class {
            RegionClass::Wall | RegionClass::Obstacle => rule.thickness_m,
            _ => None,
        };
        if class.is_area() && open {
            checks.push(
                Check::error(
                    "open-region",
                    format!(
                        "a {} must be a closed outline; this element has an open contour",
                        class.name()
                    ),
                )
                .at(&id),
            );
        }
        if matches!(class, RegionClass::Wall | RegionClass::Obstacle) && open && thickness.is_none()
        {
            checks.push(
                Check::error(
                    "thickness-required",
                    format!(
                        "this {} is an open line: give its rule thickness_m to draw it as a centreline of that width, or close the outline",
                        class.name()
                    ),
                )
                .at(&id),
            );
        }
        if class.is_area() || (thickness.is_none() && !class.is_pose()) {
            let area = Shape::new(
                contours
                    .iter()
                    .filter(|c| c.closed)
                    .map(|c| c.points.clone())
                    .collect(),
            )
            .area();
            if !open && area <= extent * extent * 1e-12 {
                checks.push(
                    Check::error("degenerate-region", "the outline encloses no area").at(&id),
                );
            }
        }
        if class == RegionClass::Opening
            && (contours.len() != 1 || !raster::is_convex(&contours[0].points))
        {
            checks.push(
                Check::warning(
                    "opening-not-convex",
                    "only a single convex opening clears the wall cells it covers; this one frees only cells whose centre it contains",
                )
                .at(&id),
            );
        }
        regions.push(Region {
            id,
            class,
            rule: first,
            source,
            thickness_m: thickness,
            contours,
            area_m2: None,
            probe: None,
            notes: Vec::new(),
        });
    }
    // Temporary keepouts become regions with a rule of their own, so that
    // the manifest, zones.json, the probes and `locate` know them too.
    let mut rules = spec.rules.clone();
    if let Some(solved) = solved {
        for (index, zone) in spec.temporary_keepouts.iter().enumerate() {
            if used_ids.contains(&zone.id) {
                checks.push(
                    Check::error(
                        "temporary-keepout",
                        "an element of the drawing has the id of this temporary keepout",
                    )
                    .at(&zone.id),
                );
                continue;
            }
            let mut properties = BTreeMap::from([
                ("temporary".to_string(), Value::Bool(true)),
                ("expires".to_string(), Value::from(zone.expires.as_str())),
            ]);
            if let Some(reason) = &zone.reason {
                properties.insert("reason".into(), Value::from(reason.as_str()));
            }
            regions.push(Region {
                id: zone.id.clone(),
                class: RegionClass::Keepout,
                rule: rules.len(),
                source: SourceRef {
                    kind: "spec-zone".into(),
                    index,
                    ..Default::default()
                },
                thickness_m: None,
                contours: vec![DrawnContour {
                    closed: true,
                    points: transform_points(solved.inverse, &zone.polygon),
                }],
                area_m2: None,
                probe: None,
                notes: vec![format!(
                    "from the specification, not the drawing; holds until {}",
                    zone.expires
                )],
            });
            rules.push(Rule {
                class: RegionClass::Keepout,
                ids: vec![zone.id.clone()],
                id_prefixes: Vec::new(),
                groups: Vec::new(),
                layers: Vec::new(),
                thickness_m: None,
                yaw_deg: None,
                properties,
            });
        }
    }
    for (k, hits) in rule_hits.iter().enumerate() {
        if *hits == 0 {
            checks.push(Check::warning(
                "rule-unmatched",
                format!(
                    "rules[{k}] ({}) matched no drawn element: check its ids, groups or layers",
                    spec.rules[k].class.name()
                ),
            ));
        }
    }
    let mut ignored = outline.ignored.clone();
    for item in &mut ignored {
        let selected = spec.rules.iter().any(|rule| matches(rule, &item.source));
        if !item.accepted && selected {
            checks.push(Check::error(
                "unsupported-geometry",
                format!(
                    "{} is selected by a rule but cannot be read: {}",
                    item.source.entity.as_deref().unwrap_or(&item.source.kind),
                    item.reason
                ),
            ));
        } else if !item.accepted {
            item.accepted = true;
            item.reason = format!("not selected by any rule: {}", item.reason);
        }
    }

    let flip = drawing.format == SourceFormat::Svg;
    let source = SourceInfo {
        path: input
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        format: drawing.format,
        sha256: drawing.sha256.clone(),
        bytes: drawing.bytes,
        coordinate_unit: if flip {
            "svg user unit"
        } else {
            "dxf drawing unit"
        }
        .to_string(),
        y_axis: if flip { "down" } else { "up" }.to_string(),
        declared_unit: drawing.declared_unit.clone(),
        declared_millimetres_per_unit: drawing.declared_millimetres_per_unit,
        unit_evidence: drawing.unit_evidence.clone(),
        bounds: drawing
            .bounds
            .map(|b| b.map(|v| (calibration::significant(v) * 1e6).round() / 1e6)),
    };
    let geometry: Vec<Value> = regions
        .iter()
        .map(|r| serde_json::json!([r.id, r.class, r.source, r.thickness_m, r.contours]))
        .collect();
    let revision = Revision {
        source_sha256: drawing.sha256.clone(),
        spec_sha256: sha256(&serde_json::to_vec(spec).unwrap_or_default()),
        calibration_revision: spec.calibration.as_ref().map(|c| c.revision.clone()),
        geometry_revision: sha256(
            &serde_json::to_vec(&serde_json::json!([rules, geometry])).unwrap_or_default(),
        ),
    };
    let frame = FrameInfo {
        frame_id: spec.frame_id.clone(),
        unit: "m".to_string(),
        axes: Axes {
            x: "+x of the map frame (ROS REP 103: x forward / east), metres".to_string(),
            y: format!(
                "+y of the map frame, 90 degrees counter-clockwise from +x; the {} y axis points {}",
                if flip { "SVG's" } else { "DXF's" },
                if flip {
                    "down and is turned up by the calibration"
                } else {
                    "up"
                }
            ),
            z: "+z up; the map is the plane z = 0".to_string(),
        },
        drawing_to_map: solved.map(|s| s.matrix),
        map_to_drawing: solved.map(|s| s.inverse),
    };
    let mut manifest = Manifest {
        schema: SCHEMA.to_string(),
        schema_version: SCHEMA_VERSION.to_string(),
        status: Status::Refused,
        reasons: Vec::new(),
        source,
        revision,
        frame,
        calibration,
        raster: None,
        nav2: None,
        robot: spec.robot.clone(),
        rules,
        regions,
        unassigned,
        ignored,
        checks,
        files: Vec::new(),
        readback: None,
    };
    std::fs::create_dir_all(output)?;
    let manifest_path = output.join(MANIFEST_FILE);
    let solved = match solved {
        Some(solved) if !manifest.checks.iter().any(Check::is_error) => solved,
        _ => {
            manifest.reasons = refusal_reasons(&manifest.checks);
            std::fs::write(&manifest_path, pretty(&manifest)?)?;
            return Ok(manifest);
        }
    };
    rasterise(spec, &mut manifest, solved.matrix, output)?;
    if manifest.status != Status::Refused {
        let readback = check_files(&manifest, output);
        manifest.status = if readback.passed {
            Status::Ok
        } else {
            manifest.reasons = readback
                .failures()
                .iter()
                .map(|c| format!("{}: expected {}, read {}", c.name, c.expected, c.actual))
                .collect();
            Status::ReadbackFailed
        };
        manifest.readback = Some(readback);
    }
    std::fs::write(&manifest_path, pretty(&manifest)?)?;
    Ok(manifest)
}

fn refusal_reasons(checks: &[Check]) -> Vec<String> {
    checks
        .iter()
        .filter(|c| c.is_error())
        .map(|c| match &c.region {
            Some(region) => format!("{} ({region}): {}", c.code, c.message),
            None => format!("{}: {}", c.code, c.message),
        })
        .collect()
}

/// A pose's map position, heading and where the heading came from.
type PlacedPose = ([f64; 2], Option<f64>, &'static str);

fn rasterise(spec: &Spec, manifest: &mut Manifest, matrix: Matrix, output: &Path) -> Result<()> {
    let map = &spec.map;
    let resolution = map.resolution;
    // Shapes in the map frame.
    let shapes: Vec<Vec<Shape>> = manifest
        .regions
        .iter()
        .map(|region| {
            if region.class.is_pose() {
                Vec::new()
            } else {
                region_shapes(region, matrix)
            }
        })
        .collect();
    let positions: Vec<Option<PlacedPose>> = manifest
        .regions
        .iter()
        .map(|region| {
            if !region.class.is_pose() {
                return None;
            }
            let rule = &manifest.rules[region.rule];
            let contour = region
                .contours
                .iter()
                .filter(|c| c.closed && c.points.len() >= 3)
                .max_by(|a, b| {
                    raster::signed_area(&a.points)
                        .abs()
                        .total_cmp(&raster::signed_area(&b.points).abs())
                });
            let (position, drawn_yaw) = match contour {
                Some(c) => (apply(matrix, raster::centroid(&c.points)), None),
                None => {
                    let line = &region.contours[0].points;
                    let start = apply(matrix, line[0]);
                    let yaw = line.get(1).map(|next| {
                        let next = apply(matrix, *next);
                        (next[1] - start[1]).atan2(next[0] - start[0])
                    });
                    (start, yaw)
                }
            };
            Some(match (rule.yaw_deg, drawn_yaw) {
                (Some(deg), _) => (position, Some(deg.to_radians()), "rule"),
                (None, Some(yaw)) => (position, Some(yaw), "drawn-direction"),
                (None, None) => (position, None, "unspecified"),
            })
        })
        .collect();

    let mut bounds = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for shape in shapes.iter().flatten() {
        bounds[0] = bounds[0].min(shape.bounds[0]);
        bounds[1] = bounds[1].min(shape.bounds[1]);
        bounds[2] = bounds[2].max(shape.bounds[2]);
        bounds[3] = bounds[3].max(shape.bounds[3]);
    }
    for (p, _, _) in positions.iter().flatten() {
        bounds[0] = bounds[0].min(p[0]);
        bounds[1] = bounds[1].min(p[1]);
        bounds[2] = bounds[2].max(p[0]);
        bounds[3] = bounds[3].max(p[1]);
    }
    if !bounds.iter().all(|v| v.is_finite()) {
        manifest.checks.push(Check::error(
            "nothing-to-map",
            "no rule selected any drawn region",
        ));
        manifest.reasons = refusal_reasons(&manifest.checks);
        return Ok(());
    }
    let span = (bounds[2] - bounds[0]).max(bounds[3] - bounds[1]);
    if span > 10_000.0 {
        manifest.checks.push(Check::warning(
            "implausible-size",
            format!(
                "the mapped regions span {span:.1} m: check the calibration (a drawing unit taken as a metre looks like this)"
            ),
        ));
    } else if span < 0.1 {
        manifest.checks.push(Check::warning(
            "implausible-size",
            format!("the mapped regions span only {span:.4} m: check the calibration"),
        ));
    }
    let (origin, width, height, bounds_from) = match (map.origin, map.size_m) {
        (Some(origin), Some(size)) => (
            origin,
            (size[0] / resolution).ceil(),
            (size[1] / resolution).ceil(),
            "specification",
        ),
        _ => {
            let pad = map.padding_m;
            let ox = round(((bounds[0] - pad) / resolution).floor() * resolution);
            let oy = round(((bounds[1] - pad) / resolution).floor() * resolution);
            (
                [ox, oy],
                ((bounds[2] + pad - ox) / resolution).ceil(),
                ((bounds[3] + pad - oy) / resolution).ceil(),
                "regions",
            )
        }
    };
    if !(width >= 1.0 && height >= 1.0) || width * height > MAX_CELLS as f64 {
        manifest.checks.push(Check::error(
            "map-too-large",
            format!(
                "the map would be {width} x {height} cells at {resolution} m; the most written is {MAX_CELLS} cells: raise map.resolution or check the calibration"
            ),
        ));
        manifest.reasons = refusal_reasons(&manifest.checks);
        return Ok(());
    }
    let grid = Grid {
        origin,
        resolution,
        width: width as usize,
        height: height as usize,
    };
    let top = [
        origin[0] + grid.width as f64 * resolution,
        origin[1] + grid.height as f64 * resolution,
    ];
    if bounds_from == "specification" {
        for (region, list) in manifest.regions.iter().zip(&shapes) {
            if list.iter().any(|s| {
                s.bounds[0] < origin[0]
                    || s.bounds[1] < origin[1]
                    || s.bounds[2] > top[0]
                    || s.bounds[3] > top[1]
            }) {
                manifest.checks.push(
                    Check::warning(
                        "region-outside-map",
                        "part of this region is outside map.origin and map.size_m and is cut off",
                    )
                    .at(&region.id),
                );
            }
        }
    }

    let mut flags = vec![0u8; grid.width * grid.height];
    let set = |shape: &Shape, bit: u8, touch: bool, flags: &mut Vec<u8>| {
        let mut visit = |i: usize, j: usize| flags[grid.index(i, j)] |= bit;
        if touch {
            raster::for_each_touch(&grid, shape, &mut visit);
        } else {
            raster::for_each_centre(&grid, shape, &mut visit);
        }
    };
    for (region, list) in manifest.regions.iter().zip(&shapes) {
        let (bit, touch) = match region.class {
            RegionClass::Free => (FREE, false),
            RegionClass::Unknown => (UNKNOWN, true),
            RegionClass::Wall => (WALL, true),
            RegionClass::Obstacle => (OBSTACLE, true),
            RegionClass::Keepout => (KEEPOUT, true),
            RegionClass::Opening => (OPEN_CENTRE, false),
            _ => continue,
        };
        for shape in list {
            set(shape, bit, touch, &mut flags);
        }
    }
    // Openings free the wall cells they wholly cover.
    let walls: Vec<&Shape> = manifest
        .regions
        .iter()
        .zip(&shapes)
        .filter(|(r, _)| r.class == RegionClass::Wall)
        .flat_map(|(_, list)| list.iter())
        .collect();
    for (region, list) in manifest.regions.iter().zip(&shapes) {
        if region.class != RegionClass::Opening || list.len() != 1 || list[0].rings.len() != 1 {
            continue;
        }
        if !raster::is_convex(&list[0].rings[0]) {
            continue;
        }
        let ring = raster::counter_clockwise(list[0].rings[0].clone());
        let mut cells = Vec::new();
        raster::for_each_touch(&grid, &list[0], |i, j| cells.push((i, j)));
        cells.sort_unstable();
        cells.dedup();
        for (i, j) in cells {
            let index = grid.index(i, j);
            if flags[index] & WALL != 0 && raster::opening_covers(&grid, &ring, &walls, i, j) {
                flags[index] |= OPEN_COVER;
            }
        }
    }

    let values = pixel_values(map);
    let state_at = |i: usize, j: usize| final_state(flags[grid.index(i, j)], map.outside);
    let mut counts = Counts::default();
    let mut keepout_cells = 0;
    let mut image = Vec::with_capacity(grid.width * grid.height);
    let mut mask = Vec::with_capacity(grid.width * grid.height);
    for row in 0..grid.height {
        let j = grid.height - 1 - row;
        for i in 0..grid.width {
            let state = state_at(i, j);
            image.push(match state {
                Occupancy::Free => {
                    counts.free += 1;
                    values.free.pixel
                }
                Occupancy::Occupied => {
                    counts.occupied += 1;
                    values.occupied.pixel
                }
                Occupancy::Unknown => {
                    counts.unknown += 1;
                    values.unknown.pixel
                }
            });
            let keepout = flags[grid.index(i, j)] & KEEPOUT != 0;
            keepout_cells += usize::from(keepout);
            mask.push(if keepout {
                values.occupied.pixel
            } else {
                values.free.pixel
            });
        }
    }

    // Probes and areas.
    for (k, region) in manifest.regions.iter_mut().enumerate() {
        let list = &shapes[k];
        if list.is_empty() {
            continue;
        }
        region.area_m2 = Some(round(match region.thickness_m {
            Some(_) => list.iter().map(Shape::area).sum::<f64>(),
            None => list[0].area(),
        }));
        let expected = match region.class {
            RegionClass::Free | RegionClass::Opening => Some(Occupancy::Free),
            RegionClass::Unknown => Some(Occupancy::Unknown),
            RegionClass::Wall | RegionClass::Obstacle => Some(Occupancy::Occupied),
            _ => None,
        };
        let keepout = region.class == RegionClass::Keepout;
        if expected.is_none() && !keepout {
            continue;
        }
        let first = list[0]
            .rings
            .iter()
            .max_by(|a, b| {
                raster::signed_area(a)
                    .abs()
                    .total_cmp(&raster::signed_area(b).abs())
            })
            .map(|ring| raster::centroid(ring))
            .unwrap_or([list[0].bounds[0], list[0].bounds[1]]);
        let found = raster::probe(&grid, list, first, |i, j| {
            if keepout {
                flags[grid.index(i, j)] & KEEPOUT != 0
            } else {
                Some(state_at(i, j)) == expected
            }
        });
        match found {
            Some((i, j)) => {
                region.probe = Some(Probe {
                    point: round_point(grid.centre(i, j)),
                    cell: [i, grid.height - 1 - j],
                    expected: if keepout {
                        "keepout".to_string()
                    } else {
                        expected.map(|e| e.name()).unwrap_or_default().to_string()
                    },
                });
            }
            None => region.notes.push(
                "no cell lies wholly inside this region with its own state (thinner than a cell, or covered by other regions); it is not probed on read-back"
                    .to_string(),
            ),
        }
    }

    // Poses and the footprint check.
    let mut poses = Vec::new();
    let footprint = spec.robot.as_ref();
    for (region, position) in manifest.regions.iter().zip(&positions) {
        let Some((position, yaw, yaw_source)) = position else {
            continue;
        };
        let cell = grid.cell_of(*position);
        let occupancy = cell.map(|(i, j)| state_at(i, j));
        let in_keepout = cell.is_some_and(|(i, j)| flags[grid.index(i, j)] & KEEPOUT != 0);
        if occupancy != Some(Occupancy::Free) || in_keepout {
            manifest.checks.push(
                Check::warning(
                    "pose-blocked",
                    format!(
                        "this {} is on a cell that is {}{}",
                        region.class.name(),
                        occupancy.map_or("outside the map", |o| o.name()),
                        if in_keepout {
                            " and in a keepout zone"
                        } else {
                            ""
                        }
                    ),
                )
                .at(&region.id),
            );
        }
        let mut footprint_note = None;
        let ring: Option<Vec<[f64; 2]>> = match footprint {
            Some(Robot {
                footprint_radius_m: Some(r),
                ..
            }) => {
                let sides = 32;
                let outer = r / (std::f64::consts::PI / sides as f64).cos();
                Some(
                    (0..sides)
                        .map(|k| {
                            let a = std::f64::consts::TAU * k as f64 / sides as f64;
                            [position[0] + outer * a.cos(), position[1] + outer * a.sin()]
                        })
                        .collect(),
                )
            }
            Some(Robot {
                footprint: Some(points),
                ..
            }) => match yaw {
                Some(yaw) => {
                    let (s, c) = yaw.sin_cos();
                    Some(
                        points
                            .iter()
                            .map(|p| {
                                [
                                    position[0] + c * p[0] - s * p[1],
                                    position[1] + s * p[0] + c * p[1],
                                ]
                            })
                            .collect(),
                    )
                }
                None => {
                    footprint_note = Some(
                        "the footprint is a polygon and this pose has no heading: not checked"
                            .to_string(),
                    );
                    None
                }
            },
            _ => None,
        };
        let footprint_clear = ring.map(|ring| {
            let shape = Shape::new(vec![ring]);
            let inside_map = shape.bounds[0] >= origin[0]
                && shape.bounds[1] >= origin[1]
                && shape.bounds[2] <= top[0]
                && shape.bounds[3] <= top[1];
            let mut clear = inside_map;
            raster::for_each_touch(&grid, &shape, |i, j| {
                if state_at(i, j) != Occupancy::Free || flags[grid.index(i, j)] & KEEPOUT != 0 {
                    clear = false;
                }
            });
            if footprint_note.is_none() {
                footprint_note = Some(
                    "static check at this pose only: every cell under the footprint is free and outside keepout zones, or not; it says nothing about reaching the pose".to_string(),
                );
            }
            clear
        });
        if footprint_clear == Some(false) {
            manifest.checks.push(
                Check::warning(
                    "footprint-blocked",
                    "the robot footprint at this pose covers cells that are not free or are in a keepout zone",
                )
                .at(&region.id),
            );
        }
        poses.push(Pose {
            id: region.id.clone(),
            class: region.class,
            source: region.source.clone(),
            position: round_point(*position),
            yaw: yaw.map(round),
            yaw_source: yaw_source.to_string(),
            cell: cell.map(|(i, j)| [i, grid.height - 1 - j]),
            occupancy: occupancy.map(|o| o.name().to_string()),
            in_keepout,
            footprint_clear,
            footprint_note,
            properties: manifest.rules[region.rule].properties.clone(),
        });
    }

    let negate = map.negate == 1;
    let has_keepout = manifest
        .regions
        .iter()
        .any(|r| r.class == RegionClass::Keepout);
    let mut files = Vec::new();
    files.push(write_file(
        output,
        MAP_IMAGE,
        "nav2-map-image",
        &nav2::pgm(grid.width, grid.height, &image),
    )?);
    files.push(write_file(
        output,
        MAP_YAML,
        "nav2-map-yaml",
        nav2::yaml(
            MAP_IMAGE,
            resolution,
            origin,
            negate,
            map.occupied_thresh,
            map.free_thresh,
        )
        .as_bytes(),
    )?);
    if has_keepout {
        files.push(write_file(
            output,
            MASK_IMAGE,
            "nav2-keepout-mask-image",
            &nav2::pgm(grid.width, grid.height, &mask),
        )?);
        files.push(write_file(
            output,
            MASK_YAML,
            "nav2-keepout-mask-yaml",
            nav2::yaml(
                MASK_IMAGE,
                resolution,
                origin,
                negate,
                map.occupied_thresh,
                map.free_thresh,
            )
            .as_bytes(),
        )?);
    }
    let zone = |region: &Region| Zone {
        id: region.id.clone(),
        class: region.class,
        source: region.source.clone(),
        polygons: if region.thickness_m.is_none() {
            region
                .contours
                .iter()
                .filter(|c| c.closed)
                .map(|c| {
                    transform_points(matrix, &c.points)
                        .into_iter()
                        .map(round_point)
                        .collect()
                })
                .collect()
        } else {
            Vec::new()
        },
        centrelines: if region.thickness_m.is_some() {
            region
                .contours
                .iter()
                .map(|c| DrawnContour {
                    closed: c.closed,
                    points: transform_points(matrix, &c.points)
                        .into_iter()
                        .map(round_point)
                        .collect(),
                })
                .collect()
        } else {
            Vec::new()
        },
        thickness_m: region.thickness_m,
        area_m2: region.area_m2.unwrap_or(0.0),
        properties: manifest.rules[region.rule].properties.clone(),
    };
    let zones = Zones {
        schema: ZONES_SCHEMA.to_string(),
        schema_version: SCHEMA_VERSION.to_string(),
        frame_id: spec.frame_id.clone(),
        unit: "m".to_string(),
        revision: manifest.revision.clone(),
        map_yaml: MAP_YAML.to_string(),
        zones: manifest
            .regions
            .iter()
            .filter(|r| !r.class.is_pose() && r.class != RegionClass::WorkCell)
            .map(zone)
            .collect(),
        work_cells: manifest
            .regions
            .iter()
            .filter(|r| r.class == RegionClass::WorkCell)
            .map(zone)
            .collect(),
        poses,
    };
    files.push(write_file(output, ZONES_FILE, "zones", &pretty(&zones)?)?);

    manifest.raster = Some(RasterInfo {
        resolution,
        origin: [origin[0], origin[1], 0.0],
        width: grid.width,
        height: grid.height,
        bounds_from: bounds_from.to_string(),
        outside: map.outside,
        cells: "cell [col, row]: col from the left, row from the top of map.pgm; its centre is x = origin_x + (col + 0.5) * resolution, y = origin_y + (height - row - 0.5) * resolution, in metres in the map frame (+y up, so the image's top row is the largest y)".to_string(),
        rules: vec![
            "touch (wall, obstacle, keepout, unknown): a cell is marked when the region overlaps its inside at all, so a wall thinner than a cell still blocks it".to_string(),
            "centre (free, opening): a cell is marked when its centre is inside the region; a region's rings combine by the even-odd rule, so a ring inside another is a hole".to_string(),
            "a convex opening frees the wall cells whose wall parts all lie inside it".to_string(),
            "walls and obstacles given thickness_m are their centrelines widened by the thickness, with square ends".to_string(),
        ],
        precedence: vec![
            format!("outside every region: {}", match map.outside { Outside::Unknown => "unknown", Outside::Free => "free" }),
            "free".to_string(),
            "unknown".to_string(),
            "opening (free)".to_string(),
            "wall (occupied, unless an opening covers it)".to_string(),
            "obstacle (occupied)".to_string(),
        ],
        values,
        counts,
        keepout_cells,
    });
    manifest.nav2 = Some(Nav2Info {
        map_yaml: MAP_YAML.to_string(),
        image: MAP_IMAGE.to_string(),
        mode: "trinary".to_string(),
        negate: map.negate,
        occupied_thresh: map.occupied_thresh,
        free_thresh: map.free_thresh,
        keepout: has_keepout.then(|| KeepoutInfo {
            mask_yaml: MASK_YAML.to_string(),
            image: MASK_IMAGE.to_string(),
            filter_info: FilterInfo {
                kind: 0,
                base: 0.0,
                multiplier: 1.0,
            },
            keepout: PixelValue {
                pixel: values.occupied.pixel,
                occupancy: 100,
            },
            open: PixelValue {
                pixel: values.free.pixel,
                occupancy: 0,
            },
        }),
        format: "nav2_map_server map YAML (image, mode, resolution, origin [x, y, yaw], negate, occupied_thresh, free_thresh) with an 8-bit binary PGM".to_string(),
        verified_with_ros: false,
        not_verified: vec![
            "loading the files in a running map_server or costmap filter".to_string(),
            "planning or driving with any robot, simulated or real".to_string(),
            "whether the robot fits through openings and corridors along a route (only a static footprint check at docks and waypoints is made)".to_string(),
        ],
    });
    manifest.files = files;
    manifest.status = Status::Ok;
    Ok(())
}

/// Read the written files back with parsers that share nothing with the
/// writers, and compare them with the manifest.
fn check_files(manifest: &Manifest, dir: &Path) -> Readback {
    let mut readback = Readback::default();
    let (Some(raster), Some(nav)) = (&manifest.raster, &manifest.nav2) else {
        readback.require("map written", "a map", "none".into(), false);
        return readback.finish();
    };
    for file in &manifest.files {
        match std::fs::read(dir.join(&file.path)) {
            Ok(bytes) => readback.compare(
                format!("{} sha256", file.path),
                &file.sha256,
                sha256(&bytes),
            ),
            Err(problem) => readback.require(
                format!("{} present", file.path),
                "readable",
                problem.to_string(),
                false,
            ),
        }
    }
    let read_map = |yaml_name: &str| -> std::result::Result<(nav2::MapYaml, nav2::Image), String> {
        let text = std::fs::read_to_string(dir.join(yaml_name)).map_err(|e| e.to_string())?;
        let yaml = nav2::read_yaml(&text)?;
        let bytes = std::fs::read(dir.join(&yaml.image)).map_err(|e| e.to_string())?;
        let image = nav2::read_pgm(&bytes)?;
        Ok((yaml, image))
    };
    let check_yaml = |readback: &mut Readback,
                      name: &str,
                      yaml: &nav2::MapYaml,
                      image: &nav2::Image,
                      want_image: &str| {
        readback.compare(format!("{name} image"), want_image, &yaml.image);
        readback.compare(format!("{name} mode"), "trinary", &yaml.mode);
        readback.compare(
            format!("{name} resolution"),
            raster.resolution,
            yaml.resolution,
        );
        readback.compare(
            format!("{name} origin"),
            format!("{:?}", raster.origin),
            format!("{:?}", yaml.origin),
        );
        readback.compare(format!("{name} negate"), nav.negate == 1, yaml.negate);
        readback.compare(
            format!("{name} occupied_thresh"),
            nav.occupied_thresh,
            yaml.occupied_thresh,
        );
        readback.compare(
            format!("{name} free_thresh"),
            nav.free_thresh,
            yaml.free_thresh,
        );
        readback.compare(
            format!("{name} size"),
            format!("{} x {}", raster.width, raster.height),
            format!("{} x {}", image.width, image.height),
        );
    };
    let map = match read_map(MAP_YAML) {
        Ok(read) => read,
        Err(problem) => {
            readback.require("map.yaml and map.pgm", "readable", problem, false);
            return readback.finish();
        }
    };
    let (yaml, image) = &map;
    check_yaml(&mut readback, MAP_YAML, yaml, image, MAP_IMAGE);
    let mut counts = Counts::default();
    for &v in &image.pixels {
        match nav2::decode(v, yaml.negate, yaml.occupied_thresh, yaml.free_thresh) {
            Occupancy::Free => counts.free += 1,
            Occupancy::Occupied => counts.occupied += 1,
            Occupancy::Unknown => counts.unknown += 1,
        }
    }
    let show = |c: &Counts| {
        format!(
            "{} free, {} occupied, {} unknown",
            c.free, c.occupied, c.unknown
        )
    };
    readback.compare(
        "cells by state (map_server trinary rule)",
        show(&raster.counts),
        show(&counts),
    );
    let mask = match &nav.keepout {
        Some(keepout) => match read_map(&keepout.mask_yaml) {
            Ok(read) => {
                check_yaml(
                    &mut readback,
                    &keepout.mask_yaml,
                    &read.0,
                    &read.1,
                    &keepout.image,
                );
                let cells = read
                    .1
                    .pixels
                    .iter()
                    .filter(|&&v| {
                        nav2::decode(v, read.0.negate, read.0.occupied_thresh, read.0.free_thresh)
                            == Occupancy::Occupied
                    })
                    .count();
                readback.compare("keepout cells", raster.keepout_cells, cells);
                Some(read)
            }
            Err(problem) => {
                readback.require("keepout mask", "readable", problem, false);
                None
            }
        },
        None => None,
    };
    let inverse = manifest.frame.map_to_drawing;
    let scale = manifest.calibration.scale_m_per_unit.unwrap_or(1.0);
    for region in &manifest.regions {
        let Some(probe) = &region.probe else {
            continue;
        };
        let (got_cell, got_state) = if probe.expected == "keepout" {
            match &mask {
                Some((y, i)) => (
                    y.pixel_of(i, probe.point),
                    y.occupancy_at(i, probe.point).map(|o| {
                        if o == Occupancy::Occupied {
                            "keepout"
                        } else {
                            "open"
                        }
                    }),
                ),
                None => (None, None),
            }
        } else {
            (
                yaml.pixel_of(image, probe.point),
                yaml.occupancy_at(image, probe.point).map(Occupancy::name),
            )
        };
        readback.compare(
            format!("probe {}: cell", region.id),
            format!("{:?}", probe.cell),
            got_cell.map_or("outside".to_string(), |(c, r)| format!("{:?}", [c, r])),
        );
        readback.compare(
            format!("probe {}: state", region.id),
            &probe.expected,
            got_state.unwrap_or("outside"),
        );
        if let Some(inverse) = inverse {
            let back = apply(inverse, probe.point);
            readback.require(
                format!("probe {}: back in the drawing element", region.id),
                "inside",
                format!("drawing ({:.6}, {:.6})", back[0], back[1]),
                drawing_contains(region, back, scale),
            );
        }
    }
    if let Some(matrix) = manifest.frame.drawing_to_map {
        for point in &manifest.calibration.points {
            let fitted = apply(matrix, point.drawing);
            let error = (fitted[0] - point.fitted[0]).hypot(fitted[1] - point.fitted[1]);
            readback.require(
                format!("control point {}", point.id),
                "transform reproduces the recorded fit",
                format!("{error:.3e} m apart"),
                error < 1e-6,
            );
        }
        if raster.bounds_from == "regions" {
            let low = [raster.origin[0], raster.origin[1]];
            let high = [
                low[0] + raster.width as f64 * raster.resolution,
                low[1] + raster.height as f64 * raster.resolution,
            ];
            let mut outside = Vec::new();
            for region in &manifest.regions {
                if region.class.is_pose() {
                    continue;
                }
                for shape in region_shapes(region, matrix) {
                    if shape.bounds[0] < low[0]
                        || shape.bounds[1] < low[1]
                        || shape.bounds[2] > high[0]
                        || shape.bounds[3] > high[1]
                    {
                        outside.push(region.id.clone());
                        break;
                    }
                }
            }
            readback.require(
                "every region inside the map",
                "none outside",
                if outside.is_empty() {
                    "none outside".to_string()
                } else {
                    outside.join(", ")
                },
                outside.is_empty(),
            );
        }
    }
    match std::fs::read(dir.join(ZONES_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Zones>(&bytes).ok())
    {
        Some(zones) => {
            readback.compare(
                "zones.json revision",
                format!("{:?}", manifest.revision),
                format!("{:?}", zones.revision),
            );
        }
        None => readback.require("zones.json", "readable", "unreadable".into(), false),
    }
    readback.finish()
}

/// The path of `spatial.json` in an output folder, or the path itself
/// when it names a file.
#[must_use]
pub fn manifest_path(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.join(MANIFEST_FILE)
    } else {
        path.to_path_buf()
    }
}

/// Read a `spatial.json`.
pub fn load_manifest(path: &Path) -> Result<Manifest> {
    let path = manifest_path(path);
    let metadata = std::fs::metadata(&path)?;
    if metadata.len() > spec::MAX_SPEC_BYTES * 4 {
        return Err(Error::LimitExceeded(format!(
            "{} is {} bytes",
            path.display(),
            metadata.len()
        )));
    }
    let manifest: Manifest = serde_json::from_slice(&std::fs::read(&path)?).map_err(|problem| {
        Error::InvalidInput(format!(
            "{} is not a spatial manifest: {problem}",
            path.display()
        ))
    })?;
    if manifest.schema != SCHEMA || manifest.schema_version != SCHEMA_VERSION {
        return Err(Error::Unsupported(format!(
            "{} is {} {}, not {SCHEMA} {SCHEMA_VERSION}",
            path.display(),
            manifest.schema,
            manifest.schema_version
        )));
    }
    Ok(manifest)
}

/// Read a build folder (or its `spatial.json`) back and compare every file
/// with the manifest: hashes, the YAML fields, the image size, the cells by
/// state and each region's probe cell, traced back into the drawing.
pub fn verify(path: &Path) -> Result<Readback> {
    let manifest = load_manifest(path)?;
    let dir = manifest_path(path)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    if manifest.status == Status::Refused {
        let mut readback = Readback::default();
        readback.require(
            "map",
            "written",
            format!("refused: {}", manifest.reasons.join("; ")),
            false,
        );
        return Ok(readback.finish());
    }
    Ok(check_files(&manifest, &dir))
}

/// A map point traced to its cell, its state in the written files and the
/// drawing elements that mark it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Location {
    pub point: [f64; 2],
    /// Column and row (from the top) in map.pgm.
    pub cell: Option<[usize; 2]>,
    /// As map_server reads the pixel.
    pub occupancy: Option<String>,
    pub in_keepout: Option<bool>,
    /// The same point in drawing units.
    pub drawing_point: Option<[f64; 2]>,
    pub regions: Vec<LocatedRegion>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LocatedRegion {
    pub id: String,
    pub class: RegionClass,
    pub source: SourceRef,
}

/// Which cell holds the map point `point`, what the written map says about
/// it, and which drawing elements mark that cell (by the touch rule; for
/// docks and waypoints, the one whose position is in it).
pub fn locate(path: &Path, point: [f64; 2]) -> Result<Location> {
    let manifest = load_manifest(path)?;
    let dir = manifest_path(path)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let (Some(raster), Some(matrix)) = (&manifest.raster, manifest.frame.drawing_to_map) else {
        return Err(Error::InvalidInput(format!(
            "no map was written: {}",
            manifest.reasons.join("; ")
        )));
    };
    let text = std::fs::read_to_string(dir.join(MAP_YAML))?;
    let yaml = nav2::read_yaml(&text).map_err(Error::InvalidInput)?;
    let image =
        nav2::read_pgm(&std::fs::read(dir.join(&yaml.image))?).map_err(Error::InvalidInput)?;
    let pixel = yaml.pixel_of(&image, point);
    let occupancy = yaml
        .occupancy_at(&image, point)
        .map(|o| o.name().to_string());
    let in_keepout = match manifest.nav2.as_ref().and_then(|n| n.keepout.as_ref()) {
        Some(keepout) => {
            let text = std::fs::read_to_string(dir.join(&keepout.mask_yaml))?;
            let mask_yaml = nav2::read_yaml(&text).map_err(Error::InvalidInput)?;
            let mask = nav2::read_pgm(&std::fs::read(dir.join(&mask_yaml.image))?)
                .map_err(Error::InvalidInput)?;
            mask_yaml
                .occupancy_at(&mask, point)
                .map(|o| o == Occupancy::Occupied)
        }
        None => pixel.map(|_| false),
    };
    let grid = Grid {
        origin: [raster.origin[0], raster.origin[1]],
        resolution: raster.resolution,
        width: raster.width,
        height: raster.height,
    };
    let mut regions = Vec::new();
    if let Some((i, j)) = grid.cell_of(point) {
        for region in &manifest.regions {
            let hit = if region.class.is_pose() {
                false
            } else {
                region_shapes(region, matrix)
                    .iter()
                    .any(|shape| match region.class {
                        RegionClass::Free | RegionClass::Opening => {
                            shape.contains(grid.centre(i, j))
                        }
                        _ => raster::touches_cell(&grid, shape, i, j),
                    })
            };
            if hit {
                regions.push(LocatedRegion {
                    id: region.id.clone(),
                    class: region.class,
                    source: region.source.clone(),
                });
            }
        }
        if let Ok(bytes) = std::fs::read(dir.join(ZONES_FILE))
            && let Ok(zones) = serde_json::from_slice::<Zones>(&bytes)
        {
            for pose in zones.poses {
                if grid.cell_of(pose.position) == Some((i, j)) {
                    regions.push(LocatedRegion {
                        id: pose.id,
                        class: pose.class,
                        source: pose.source,
                    });
                }
            }
        }
    }
    Ok(Location {
        point,
        cell: pixel.map(|(c, r)| [c, r]),
        occupancy,
        in_keepout,
        drawing_point: manifest
            .frame
            .map_to_drawing
            .map(|m| round_point(apply(m, point))),
        regions,
    })
}

/// A short account of a build, one line per point.
#[must_use]
pub fn describe(manifest: &Manifest) -> String {
    let mut lines = Vec::new();
    let calibration = &manifest.calibration;
    lines.push(format!(
        "Source: {} ({}), sha256 {}",
        manifest.source.path,
        match manifest.source.format {
            SourceFormat::Svg => "SVG",
            SourceFormat::Dxf => "DXF",
        },
        manifest.source.sha256
    ));
    lines.push(format!(
        "Calibration {}: {}{}{}",
        calibration.revision.as_deref().unwrap_or("(none)"),
        serde_json::to_value(calibration.status)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
        calibration
            .scale_m_per_unit
            .map(|s| format!(", {s} m per drawing unit"))
            .unwrap_or_default(),
        calibration
            .max_residual_m
            .map(|r| format!(", largest residual {r} m"))
            .unwrap_or_default()
    ));
    if let Some(raster) = &manifest.raster {
        lines.push(format!(
            "Map: {} x {} cells at {} m, origin ({}, {}) in frame {}: {} free, {} occupied, {} unknown; {} keepout cells",
            raster.width,
            raster.height,
            raster.resolution,
            raster.origin[0],
            raster.origin[1],
            manifest.frame.frame_id,
            raster.counts.free,
            raster.counts.occupied,
            raster.counts.unknown,
            raster.keepout_cells
        ));
    }
    let mut by_class: BTreeMap<&str, usize> = BTreeMap::new();
    for region in &manifest.regions {
        *by_class.entry(region.class.name()).or_default() += 1;
    }
    if !by_class.is_empty() {
        lines.push(format!(
            "Regions: {}; {} drawn element(s) not selected by any rule",
            by_class
                .iter()
                .map(|(k, v)| format!("{v} {k}"))
                .collect::<Vec<_>>()
                .join(", "),
            manifest.unassigned.len()
        ));
    }
    for check in &manifest.checks {
        if check.severity != Severity::Info {
            lines.push(format!(
                "{}: {}{}: {}",
                match check.severity {
                    Severity::Error => "Error",
                    Severity::Warning => "Warning",
                    Severity::Info => "Note",
                },
                check.code,
                check
                    .region
                    .as_ref()
                    .map(|r| format!(" ({r})"))
                    .unwrap_or_default(),
                check.message
            ));
        }
    }
    for file in &manifest.files {
        lines.push(format!("Wrote {} ({})", file.path, file.kind));
    }
    if let Some(readback) = &manifest.readback {
        let failed = readback.failures().len();
        lines.push(format!(
            "Read back: {} of {} comparisons passed",
            readback.comparisons.len() - failed,
            readback.comparisons.len()
        ));
    }
    lines.push(match manifest.status {
        Status::Ok => "Status: ok (not loaded in ROS or Nav2)".to_string(),
        Status::Refused => format!("Status: refused: {}", manifest.reasons.join("; ")),
        Status::ReadbackFailed => {
            format!("Status: readback failed: {}", manifest.reasons.join("; "))
        }
    });
    lines.join("\n")
}
