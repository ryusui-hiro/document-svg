//! The spatial specification a person writes: how the drawing is
//! calibrated to the map frame, which drawing elements mean what, and how
//! the map is rasterised.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};

/// The `schema` value of a spatial specification.
pub const SPEC_SCHEMA: &str = "document-svg/spatial-spec";
/// Largest specification or path file read, in bytes.
pub const MAX_SPEC_BYTES: u64 = 16 * 1024 * 1024;

/// What a person says about a drawing before it becomes a map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub schema: String,
    pub schema_version: String,
    /// The ROS frame the map is in. Default `map`.
    #[serde(default = "default_frame")]
    pub frame_id: String,
    /// How drawing coordinates become map coordinates. Without it nothing
    /// is written: the result says `calibration-missing`.
    #[serde(default)]
    pub calibration: Option<CalibrationSpec>,
    /// Which elements are walls, openings, zones and poses, tried in order;
    /// the first rule that matches an element decides its class.
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub map: MapSpec,
    /// The robot the map is prepared for. Recorded, and used only for a
    /// static footprint check at each dock and waypoint.
    #[serde(default)]
    pub robot: Option<Robot>,
    /// Keepout zones that hold for a time and are not on the drawing, such
    /// as a pallet a robot met.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub temporary_keepouts: Vec<TemporaryKeepout>,
}

impl Spec {
    /// Takes out the temporary keepouts that have expired at `time`, and
    /// gives their ids. Nothing else here knows what time it is: a map is
    /// the same whenever it is built.
    pub fn drop_expired(&mut self, time: chrono::DateTime<chrono::Utc>) -> Vec<String> {
        let (held, expired) = std::mem::take(&mut self.temporary_keepouts)
            .into_iter()
            .partition(|zone| {
                // One without a readable time is kept, and refused when built.
                chrono::DateTime::parse_from_rfc3339(&zone.expires).map_or(true, |at| at > time)
            });
        self.temporary_keepouts = held;
        expired
            .into_iter()
            .map(|zone: TemporaryKeepout| zone.id)
            .collect()
    }
}

/// A keepout zone given in metres rather than drawn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemporaryKeepout {
    pub id: String,
    /// The corners, in metres in the map frame.
    pub polygon: Vec<[f64; 2]>,
    /// When it ends (RFC 3339, with an offset).
    pub expires: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

fn default_frame() -> String {
    "map".to_string()
}

/// How the calibration is obtained.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    /// Fitted to pairs of drawing and map points, with residuals.
    #[default]
    ControlPoints,
    /// The unit the drawing declares, times a stated drawing scale, placed
    /// by one anchor point and a rotation. Nothing is measured.
    Declared,
}

/// The transform fitted to control points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitModel {
    /// Rotation, one scale and translation; an SVG's downward y is turned
    /// up. Needs two points; three or more give residuals.
    #[default]
    Similarity,
    /// Any affine map (separate x and y scales, shear). Needs three points
    /// not on one line; four or more give residuals.
    Affine,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlPoint {
    pub id: String,
    /// In drawing units: SVG user units (y down) or DXF drawing units.
    pub drawing: [f64; 2],
    /// In the map frame, in `map_unit`.
    pub map: [f64; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    pub drawing: [f64; 2],
    pub map: [f64; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalibrationSpec {
    /// A name for this calibration. Paths and results carry it back; one
    /// made against another revision is not drawn as current.
    pub revision: String,
    /// SHA-256 of the drawing the calibration was made on. A different
    /// drawing stops the map (`calibration-stale`).
    #[serde(default)]
    pub source_sha256: Option<String>,
    #[serde(default)]
    pub method: Method,
    #[serde(default)]
    pub model: FitModel,
    /// Unit of the map coordinates. Only `m` is accepted (ROS REP 103).
    #[serde(default = "default_map_unit")]
    pub map_unit: String,
    #[serde(default)]
    pub control_points: Vec<ControlPoint>,
    /// Largest residual accepted, in metres. Default 0.02.
    #[serde(default)]
    pub max_residual_m: Option<f64>,
    /// The unit the drawing is expected to declare (`mm`, `cm`, `m`, `in`,
    /// `ft`). A drawing that declares another, or none, is refused.
    #[serde(default)]
    pub drawing_unit: Option<String>,
    /// The drawing's scale as N in 1:N (1 for full size). Required by
    /// `declared`; with control points it is checked against the fit.
    #[serde(default)]
    pub drawing_scale: Option<f64>,
    /// `declared` only: a drawing point and where it is on the map.
    #[serde(default)]
    pub anchor: Option<Anchor>,
    /// `declared` only: the drawing's +x turned this many degrees
    /// counter-clockwise in the map frame. Default 0.
    #[serde(default)]
    pub rotation_deg: Option<f64>,
}

fn default_map_unit() -> String {
    "m".to_string()
}

/// What an element of the drawing is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegionClass {
    /// Floor the robot may use.
    Free,
    /// Area whose state is not known (not surveyed, behind a door).
    Unknown,
    /// Occupied; drawn as a filled outline, or a centreline with
    /// `thickness_m`.
    Wall,
    /// A gap in a wall (door): wall cells it covers become free.
    Opening,
    /// Occupied, like a wall, and never cleared by an opening.
    Obstacle,
    /// Not in the occupancy map: a separate Nav2 keepout filter mask.
    Keepout,
    /// A work cell: kept with its properties in zones.json only.
    WorkCell,
    /// A docking pose.
    Dock,
    /// A named waypoint.
    Waypoint,
}

impl RegionClass {
    pub const NAMES: [&'static str; 9] = [
        "free",
        "unknown",
        "wall",
        "opening",
        "obstacle",
        "keepout",
        "work_cell",
        "dock",
        "waypoint",
    ];

    #[must_use]
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    /// Whether the element must be a closed area.
    #[must_use]
    pub fn is_area(self) -> bool {
        matches!(
            self,
            Self::Free | Self::Unknown | Self::Opening | Self::Keepout | Self::WorkCell
        )
    }

    /// Whether the element is a pose rather than an area.
    #[must_use]
    pub fn is_pose(self) -> bool {
        matches!(self, Self::Dock | Self::Waypoint)
    }
}

/// Which elements a rule takes. An element matches when its id is listed,
/// starts with a listed prefix, lies in a listed SVG group or on a listed
/// DXF layer. Colour, stroke and fill never decide a class.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub class: RegionClass,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub id_prefixes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<String>,
    /// Walls and obstacles: the elements are centrelines of this
    /// thickness, in metres. Without it they must be closed outlines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness_m: Option<f64>,
    /// Docks and waypoints: heading in the map frame, degrees
    /// counter-clockwise from +x.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yaw_deg: Option<f64>,
    /// Copied to zones.json unchanged (work cell height, URDF reference…).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, Value>,
}

impl Rule {
    pub(crate) fn has_selector(&self) -> bool {
        !(self.ids.is_empty()
            && self.id_prefixes.is_empty()
            && self.groups.is_empty()
            && self.layers.is_empty())
    }
}

/// What lies outside every drawn area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outside {
    #[default]
    Unknown,
    Free,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapSpec {
    /// Metres per cell. Default 0.05.
    #[serde(default = "default_resolution")]
    pub resolution: f64,
    /// Margin around the drawn regions, in metres. Default 0.5.
    #[serde(default = "default_padding")]
    pub padding_m: f64,
    #[serde(default)]
    pub outside: Outside,
    /// Nav2 map_server thresholds. Defaults 0.65 and 0.196.
    #[serde(default = "default_occupied")]
    pub occupied_thresh: f64,
    #[serde(default = "default_free")]
    pub free_thresh: f64,
    /// 0: white is free; 1: black is free.
    #[serde(default)]
    pub negate: u8,
    /// Lower left corner of the map, in metres. With `size_m`, replaces the
    /// bounds worked out from the regions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_m: Option<[f64; 2]>,
}

fn default_resolution() -> f64 {
    0.05
}
fn default_padding() -> f64 {
    0.5
}
fn default_occupied() -> f64 {
    0.65
}
fn default_free() -> f64 {
    0.196
}

impl Default for MapSpec {
    fn default() -> Self {
        Self {
            resolution: default_resolution(),
            padding_m: default_padding(),
            outside: Outside::Unknown,
            occupied_thresh: default_occupied(),
            free_thresh: default_free(),
            negate: 0,
            origin: None,
            size_m: None,
        }
    }
}

/// A robot's footprint, in its own base frame (metres, x forward).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Robot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default = "default_base_frame")]
    pub base_frame: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footprint_radius_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footprint: Option<Vec<[f64; 2]>>,
}

fn default_base_frame() -> String {
    "base_link".to_string()
}

/// Read a specification from a JSON file.
pub fn load_spec(path: &Path) -> Result<Spec> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() > MAX_SPEC_BYTES {
        return Err(Error::LimitExceeded(format!(
            "{} is {} bytes; the most read is {MAX_SPEC_BYTES}",
            path.display(),
            metadata.len()
        )));
    }
    let text = std::fs::read_to_string(path)?;
    parse_spec(&text)
}

/// Read a specification from JSON text.
pub fn parse_spec(text: &str) -> Result<Spec> {
    let spec: Spec = serde_json::from_str(text).map_err(|problem| {
        Error::InvalidInput(format!("not a spatial specification: {problem}"))
    })?;
    if spec.schema != SPEC_SCHEMA {
        return Err(Error::InvalidInput(format!(
            "schema is {:?}, not {SPEC_SCHEMA:?}",
            spec.schema
        )));
    }
    if spec.schema_version != super::SCHEMA_VERSION {
        return Err(Error::Unsupported(format!(
            "spatial specification version {} is not supported; this build reads {}",
            spec.schema_version,
            super::SCHEMA_VERSION
        )));
    }
    Ok(spec)
}
