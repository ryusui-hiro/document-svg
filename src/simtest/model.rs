//! The data of a test contract, a trace and a result, as they are written
//! in JSON. `schemas/simtest-1.0.schema.json` describes the same shapes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::fabrication::Unit;

/// A point in the contract's frame: `[x, y]`.
pub type Point = [f64; 2];

/// The test contract: SVG-derived conditions, a scenario, what is expected
/// of it, which simulator may run it and how.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Always [`super::CONTRACT_FORMAT`].
    pub format: String,
    /// Always [`super::VERSION`].
    pub version: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub source: SourceRevision,
    pub frame: Frame,
    pub conditions: Vec<Condition>,
    #[serde(default)]
    pub channels: Vec<Channel>,
    pub scenario: Scenario,
    pub expectations: Vec<Expectation>,
    pub simulator: Simulator,
    pub run: RunSettings,
}

impl Contract {
    /// The condition with this id.
    #[must_use]
    pub fn condition(&self, id: &str) -> Option<&Condition> {
        self.conditions.iter().find(|condition| condition.id == id)
    }

    /// The channel with this id.
    #[must_use]
    pub fn channel(&self, id: &str) -> Option<&Channel> {
        self.channels.iter().find(|channel| channel.id == id)
    }

    /// The contract as pretty JSON with a final newline: the bytes its
    /// hash is taken of.
    ///
    /// # Errors
    ///
    /// Never in practice; serialisation of these types cannot fail.
    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self).map(|mut text| {
            text.push('\n');
            text
        })
    }
}

/// Which drawing the conditions were taken from, by revision.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceRevision {
    /// The drawing's file name as given; informational.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The document revision: SHA-256 of the SVG bytes, lower-case hex.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The display revision: the SDK rendition id of the drawing (source,
    /// converter version and options), as `docsvg manifest` reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendition: Option<String>,
}

/// Which way +y points in the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum YAxis {
    /// As in the SVG: +y points down the drawing.
    Down,
    /// Mirrored: +y points up the drawing (frame y = -SVG y × scale).
    Up,
}

impl YAxis {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Down => "down",
            Self::Up => "up",
        }
    }
}

/// Where the scale between drawing units and the frame unit came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScaleStatus {
    /// The SVG root declares a physical size (mm, cm or in).
    Declared,
    /// A person gave the scale.
    Specified,
}

/// A calibration of the physical model, by id and version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Calibration {
    pub id: String,
    pub version: String,
}

/// The coordinate frame every length in the contract is written in: the
/// SVG's user space scaled to `unit`, origin at the SVG origin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    /// A name for the frame, such as `drawing`. A trace or adapter in
    /// another frame is refused.
    pub id: String,
    pub unit: Unit,
    pub y_axis: YAxis,
    /// Frame units per SVG user unit. Unset in a draft; `bind` sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_status: Option<ScaleStatus>,
    /// The calibration the conditions assume; an adapter or trace with
    /// another one is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<Calibration>,
}

/// What a condition means for the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConditionKind {
    /// A closed area to enter or stay in.
    Region,
    /// A closed area never to enter.
    KeepOut,
    /// A point to reach: a circle's centre or a closed shape's centroid.
    Target,
    /// A line to follow.
    Path,
}

impl ConditionKind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Region => "region",
            Self::KeepOut => "keep_out",
            Self::Target => "target",
            Self::Path => "path",
        }
    }
}

/// One condition taken from an SVG element.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    pub id: String,
    pub kind: ConditionKind,
    pub source: ConditionSource,
    /// The geometry in frame units, as `bind` read it from the element.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<Geometry>,
    /// How close counts, in frame units. Default `run.tolerance`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// The SVG element a condition refers to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConditionSource {
    /// The element's `id` in the SVG.
    pub element_id: String,
    /// An SDK selector for the same geometry in the drawing's source space
    /// (`schemas/1.0/selector.schema.json`), so annotation tools can resolve
    /// it on the drawing's manifest. Written by `bind`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<serde_json::Value>,
}

/// Geometry in frame units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Geometry {
    /// A closed ring, without repeating the first point.
    Polygon {
        points: Vec<Point>,
    },
    Polyline {
        points: Vec<Point>,
    },
    Point {
        point: Point,
    },
}

impl Geometry {
    /// Every vertex.
    #[must_use]
    pub fn points(&self) -> Vec<Point> {
        match self {
            Self::Polygon { points } | Self::Polyline { points } => points.clone(),
            Self::Point { point } => vec![*point],
        }
    }
}

/// Whether the simulator reads a channel or the controller drives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Sensor,
    Actuator,
}

/// One input or output of the controller, with its unit and range.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Channel {
    pub id: String,
    /// What it measures, such as `position_x`, `position_y` or `heading`.
    pub quantity: String,
    /// Its unit, such as `mm` or `rad`.
    pub unit: String,
    /// The smallest and largest value it can report.
    pub range: [f64; 2],
    /// Where the controller sees it, such as `adc0` or `encoder1`.
    pub interface: String,
    pub direction: Direction,
    /// Standard deviation of the seeded noise added to each reading, in
    /// `unit`. Default 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise: Option<f64>,
}

/// A reading: a value with its unit, or explicitly missing. A missing
/// reading is never written as 0.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Reading {
    Value { value: f64, unit: String },
    Missing { missing: bool },
}

impl Reading {
    #[must_use]
    pub fn value(&self) -> Option<f64> {
        match self {
            Self::Value { value, .. } => Some(*value),
            Self::Missing { .. } => None,
        }
    }
}

/// The scenario: the model, the controller, where it starts and what
/// happens on the way.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub model: PlantModel,
    pub controller: ControllerSpec,
    pub initial: Initial,
    #[serde(default)]
    pub events: Vec<Event>,
}

/// The kind of physical model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    /// A point that moves in any direction at up to `max_speed`.
    Point,
    /// A two-wheeled robot: speed along its heading and a turn rate.
    DifferentialDrive,
}

impl ModelKind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Point => "point",
            Self::DifferentialDrive => "differential_drive",
        }
    }
}

/// The physical model and its version.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlantModel {
    pub kind: ModelKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Frame units per second.
    pub max_speed: f64,
    /// Radians per second, for `differential_drive`. Default 4.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_turn_rate: Option<f64>,
}

/// The firmware under test, by name and build.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Firmware {
    pub name: String,
    pub build: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// The controller (the firmware's behaviour) and its settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControllerSpec {
    /// The controller kind an adapter must offer, such as
    /// `waypoint_follower`.
    pub kind: String,
    pub firmware: Firmware,
    /// The `path` condition to follow.
    pub path: String,
    /// Cruising speed, frame units per second.
    pub speed: f64,
    /// A waypoint counts as reached within this distance, frame units.
    pub arrive_tolerance: f64,
    /// The sensor channels the controller reads its position from.
    pub sensors: Vec<String>,
    /// Consecutive missing readings after which the controller stops.
    /// Default 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watchdog_samples: Option<u32>,
}

/// Where the model starts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Initial {
    /// A `target` or `region` condition to start on (its point or
    /// centroid), or none to use `position`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Point>,
    /// Radians from +x towards +y of the frame. Default 0.
    #[serde(default)]
    pub heading: f64,
}

/// A trigger and the inputs it changes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub id: String,
    pub trigger: Trigger,
    pub actions: Vec<Action>,
    /// Events firing at the same boundary apply in ascending priority, then
    /// in the order they are listed. Default 0.
    #[serde(default)]
    pub priority: i32,
}

/// When an event fires. Triggers are checked at the synchronisation
/// boundaries of virtual time only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Trigger {
    /// At the first boundary at or after `time` seconds of virtual time.
    At { time: f64 },
    /// At the first boundary where the model is inside the region (its
    /// edge counts as inside) after being outside it.
    Enter { region: String },
    /// At the first boundary where the model is outside the region after
    /// being inside it.
    Exit { region: String },
    /// At the first boundary `delay` seconds or more after another event.
    After { event: String, delay: f64 },
}

impl Trigger {
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::At { .. } => "at",
            Self::Enter { .. } => "enter",
            Self::Exit { .. } => "exit",
            Self::After { .. } => "after",
        }
    }
}

/// A typed change of the controller's inputs, or an observation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// Replace a sensor's reading for `samples` boundaries (default 1).
    SetSensor {
        channel: String,
        reading: Reading,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        samples: Option<u32>,
    },
    /// Deliver a sensor's readings `delay` seconds late for `samples`
    /// boundaries (default: until the end).
    DelayResponse {
        channel: String,
        delay: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        samples: Option<u32>,
    },
    /// Record the model's state and the readings under a label.
    Observe { label: String },
}

impl Action {
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::SetSensor { .. } => "set_sensor",
            Self::DelayResponse { .. } => "delay_response",
            Self::Observe { .. } => "observe",
        }
    }
}

/// One expected observation, judged pass, fail or unknown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Expectation {
    /// Come within `tolerance` of a target, by `within` seconds if given.
    Reach {
        id: String,
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        within: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tolerance: Option<f64>,
    },
    /// Never come within `clearance` of a keep-out area (or inside it).
    Avoid {
        id: String,
        keep_out: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clearance: Option<f64>,
    },
    /// Never leave a region.
    StayWithin { id: String, region: String },
    /// Enter a region, by `within` seconds if given.
    Enter {
        id: String,
        region: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        within: Option<f64>,
    },
    /// Stay within `tolerance` of a path.
    Follow {
        id: String,
        path: String,
        tolerance: f64,
    },
    /// The controller reaches `state` (within `within` seconds of the event
    /// `after`, if given), or with `never`, never does.
    State {
        id: String,
        state: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        within: Option<f64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        never: bool,
    },
}

impl Expectation {
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Reach { id, .. }
            | Self::Avoid { id, .. }
            | Self::StayWithin { id, .. }
            | Self::Enter { id, .. }
            | Self::Follow { id, .. }
            | Self::State { id, .. } => id,
        }
    }

    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Reach { .. } => "reach",
            Self::Avoid { .. } => "avoid",
            Self::StayWithin { .. } => "stay_within",
            Self::Enter { .. } => "enter",
            Self::Follow { .. } => "follow",
            Self::State { .. } => "state",
        }
    }

    /// The conditions it refers to, with the kinds they must have.
    #[must_use]
    pub fn conditions(&self) -> Vec<(&str, &'static [ConditionKind])> {
        const TARGET: &[ConditionKind] = &[ConditionKind::Target];
        const AREA: &[ConditionKind] = &[ConditionKind::Region, ConditionKind::KeepOut];
        const KEEP_OUT: &[ConditionKind] = &[ConditionKind::KeepOut, ConditionKind::Region];
        const PATH: &[ConditionKind] = &[ConditionKind::Path];
        match self {
            Self::Reach { target, .. } => vec![(target.as_str(), TARGET)],
            Self::Avoid { keep_out, .. } => vec![(keep_out.as_str(), KEEP_OUT)],
            Self::StayWithin { region, .. } | Self::Enter { region, .. } => {
                vec![(region.as_str(), AREA)]
            }
            Self::Follow { path, .. } => vec![(path.as_str(), PATH)],
            Self::State { .. } => Vec::new(),
        }
    }
}

/// Which adapter runs the contract, and the fake adapter's injected
/// faults.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Simulator {
    /// The adapter's name, such as `kinematic`.
    pub adapter: String,
    /// The adapter version required, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Faults the adapter injects, to test how runs that do not complete
    /// are recorded. Only adapters that declare `fault_injection` take them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub faults: Vec<InjectedFault>,
}

/// Which side of the co-simulation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// The virtual MCU and its firmware.
    Controller,
    /// The physical model.
    Plant,
}

impl Role {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Controller => "controller",
            Self::Plant => "plant",
        }
    }
}

/// What goes wrong with an injected fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaultKind {
    /// The participant stops answering; the other side may have stepped.
    Stop,
    /// The participant does not confirm the boundary in time.
    Timeout,
    /// The participant's clock falls behind the boundary.
    Lag,
}

impl FaultKind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Timeout => "timeout",
            Self::Lag => "lag",
        }
    }
}

/// A fault the fake adapter injects at a boundary.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InjectedFault {
    pub participant: Role,
    /// The boundary (step number) it happens at.
    pub step: u64,
    pub kind: FaultKind,
    /// For `lag`: seconds of virtual time the participant is behind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<f64>,
}

/// The virtual clock.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clock {
    /// Always `virtual`: host time and hardware measurements are other
    /// kinds of result.
    pub kind: String,
    /// Always `s`.
    pub unit: String,
    /// Seconds of virtual time between synchronisation boundaries.
    pub step: f64,
    /// How far behind a participant may report its clock at a boundary,
    /// seconds. Default 0.
    #[serde(default)]
    pub max_lag: f64,
}

/// Limits of a run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Seconds of virtual time the scenario lasts.
    pub duration: f64,
    /// Most boundaries run; reaching it first ends the run as partial.
    pub max_steps: u64,
}

/// Seed, clock, limits and the default tolerance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunSettings {
    pub seed: u64,
    pub clock: Clock,
    pub limits: Limits,
    /// Distances within this many frame units count as equal. Default for
    /// conditions without their own.
    pub tolerance: f64,
}

/// One input or output an adapter offers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelSupport {
    pub quantity: String,
    pub direction: Direction,
    pub units: Vec<String>,
    pub interfaces: Vec<String>,
}

/// One participant of an adapter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParticipantInfo {
    pub role: Role,
    pub name: String,
    pub version: String,
}

/// What an adapter can run, declared before anything runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    pub adapter: String,
    pub version: String,
    pub participants: Vec<ParticipantInfo>,
    pub models: Vec<String>,
    pub controllers: Vec<String>,
    /// Frame units it takes.
    pub units: Vec<String>,
    pub y_axes: Vec<String>,
    /// Frame ids it takes; empty for any.
    #[serde(default)]
    pub frames: Vec<String>,
    /// The calibration its physical model is set up with, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<Calibration>,
    pub channels: Vec<ChannelSupport>,
    pub triggers: Vec<String>,
    pub actions: Vec<String>,
    /// Always `virtual` in this version.
    pub clock: String,
    pub min_step: f64,
    pub max_steps: u64,
    /// The same contract and seed always give the same trace.
    pub deterministic: bool,
    pub fault_injection: bool,
    /// What a replay cannot promise, in words.
    #[serde(default)]
    pub reproducibility_limits: Vec<String>,
}

/// The model's pose in the frame.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pose {
    pub x: f64,
    pub y: f64,
    pub heading: f64,
}

/// The controller's command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    /// Velocity in frame units per second, for `point`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub velocity: Option<Point>,
    /// Speed along the heading, for `differential_drive`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    /// Turn rate, radians per second, for `differential_drive`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_rate: Option<f64>,
}

/// The first line of a trace.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceHeader {
    /// Always [`super::TRACE_FORMAT`].
    pub format: String,
    pub version: String,
    pub run_id: String,
    pub contract_id: String,
    /// SHA-256 of the contract's JSON as [`Contract::to_json`] writes it.
    pub contract_sha256: String,
    pub seed: u64,
    pub clock: Clock,
    pub frame: TraceFrame,
    pub adapter: TraceAdapter,
}

/// The frame a trace's numbers are in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceFrame {
    pub id: String,
    pub unit: String,
    pub y_axis: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<Calibration>,
}

/// The adapter that made a trace.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceAdapter {
    pub name: String,
    pub version: String,
    pub participants: Vec<ParticipantInfo>,
    pub deterministic: bool,
    /// What a replay cannot promise, from the adapter's capabilities.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reproducibility_limits: Vec<String>,
}

/// Where a record sits in simulation order. Records are put in order by
/// `epoch` then `sequence`, never by the order a host received them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stamp {
    pub run_id: String,
    /// `scenario`, `controller`, `plant` or `coordinator`.
    pub stream: String,
    /// Raised by one each time the simulation restarts; only the last
    /// epoch counts.
    pub epoch: u32,
    /// Position in simulation order within the epoch, from 0.
    pub sequence: u64,
    /// The boundary number.
    pub step: u64,
    /// Virtual time of the boundary, seconds.
    pub t: f64,
}

/// One line of a trace after the header.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
// Unknown fields are refused by the trace reader, which checks the keys of
// each line itself: serde cannot deny them next to `flatten`.
#[serde(tag = "record", rename_all = "snake_case")]
pub enum TraceRecord {
    Header(Box<TraceHeader>),
    /// The state at a boundary: the true pose, what the controller read,
    /// its state and its command.
    Sample {
        #[serde(flatten)]
        stamp: Stamp,
        pose: Pose,
        state: String,
        #[serde(default)]
        readings: BTreeMap<String, Reading>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<Command>,
    },
    /// An event fired and one of its actions was applied.
    Event {
        #[serde(flatten)]
        stamp: Stamp,
        event: String,
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// A participant failed to confirm a boundary.
    Fault {
        #[serde(flatten)]
        stamp: Stamp,
        participant: Role,
        kind: String,
        message: String,
    },
    /// The end of the run.
    End {
        #[serde(flatten)]
        stamp: Stamp,
        status: RunStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

impl TraceRecord {
    /// The record's place in simulation order, if it has one.
    #[must_use]
    pub fn stamp(&self) -> Option<&Stamp> {
        match self {
            Self::Header(_) => None,
            Self::Sample { stamp, .. }
            | Self::Event { stamp, .. }
            | Self::Fault { stamp, .. }
            | Self::End { stamp, .. } => Some(stamp),
        }
    }
}

/// How far a run got.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// Every boundary to the scenario's duration was confirmed by both
    /// participants.
    Complete,
    /// The run stopped early: a fault, a lost synchronisation, the step
    /// limit, or a trace that ends without an end record.
    Partial,
    /// Refused before running.
    Refused,
}

/// A judgement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Fail,
    /// The trace does not settle it, for example because the run stopped.
    Unknown,
}

/// A reason nothing was run or evaluated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refusal {
    /// One of the codes in the schema's `refusal` definition, such as
    /// `invalid_contract`, `unbound`, `scale_required`, `missing_element`,
    /// `unit_mismatch`, `frame_mismatch`, `calibration_mismatch`,
    /// `stale_document`, `stale_display`, `stale_geometry`,
    /// `unsupported_channel`, `unsupported_clock`, `out_of_range`,
    /// `trace_mismatch` or `invalid_trace`.
    pub code: String,
    /// What it is about: a condition, channel, event or field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub message: String,
}

impl Refusal {
    pub(crate) fn new(code: &str, subject: Option<&str>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            subject: subject.map(str::to_string),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.subject {
            Some(subject) => write!(formatter, "{} ({subject}): {}", self.code, self.message),
            None => write!(formatter, "{}: {}", self.code, self.message),
        }
    }
}

/// The element an assertion's evidence points back to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceEvidence {
    pub condition: String,
    pub element_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<serde_json::Value>,
}

/// Where in the run the evidence is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Moment {
    pub step: u64,
    pub t: f64,
    pub sequence: u64,
    pub position: Point,
}

/// A measured value with its unit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measured {
    pub quantity: String,
    pub value: f64,
    pub unit: String,
}

/// Why an assertion was judged as it was.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub sources: Vec<SourceEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Moment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<Measured>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
}

/// One expectation, judged.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssertionResult {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub verdict: Verdict,
    pub reason: String,
    pub evidence: Evidence,
}

/// An event as it fired in the run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FiredEvent {
    pub event: String,
    pub action: String,
    pub step: u64,
    pub t: f64,
    pub sequence: u64,
    pub position: Point,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// What the trace's order looked like before it was put in simulation
/// order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceChecks {
    pub records: usize,
    /// Identical repeats of a record, dropped.
    pub duplicates: usize,
    /// Records that arrived out of simulation order, put back in order.
    pub reordered: usize,
    /// Records from an epoch before the last restart, not used.
    pub discarded_epochs: usize,
    /// The epoch that was evaluated.
    pub epoch: u32,
}

/// How the run was measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measurement {
    /// Always `virtual`.
    pub clock: String,
    pub step: f64,
    pub unit: String,
    /// Always false here: host time is not recorded or compared.
    pub host_time: bool,
    /// Always false here: nothing was measured on hardware.
    pub hardware: bool,
    pub note: String,
}

/// What a replay promises.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reproducibility {
    pub replayable: bool,
    /// What must be the same for a replay to give the same bytes.
    pub requires: Vec<String>,
    pub limits: Vec<String>,
}

/// The run as the result records it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunSummary {
    /// None when the run was refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub seed: u64,
    pub steps: u64,
    pub end_time: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<TraceAdapter>,
    /// SHA-256 of the trace's bytes, when the trace was read from bytes or
    /// written by this run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_sha256: Option<String>,
}

/// Counts of verdicts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub pass: usize,
    pub fail: usize,
    pub unknown: usize,
}

/// The result record of one run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestResult {
    /// Always [`super::RESULT_FORMAT`].
    pub format: String,
    pub version: String,
    pub contract_id: String,
    pub contract_sha256: String,
    pub source: SourceRevision,
    /// Whether the drawing was checked against the contract's revisions
    /// before running: `checked` or `not_checked`.
    pub source_check: String,
    pub frame: TraceFrame,
    pub run: RunSummary,
    pub measurement: Measurement,
    pub summary: Summary,
    pub assertions: Vec<AssertionResult>,
    pub events: Vec<FiredEvent>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub faults: Vec<String>,
    pub trace_checks: TraceChecks,
    pub reproducibility: Reproducibility,
    /// Refusals, when the run was refused; then nothing else was judged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refusals: Vec<Refusal>,
}

impl TestResult {
    /// The result as pretty JSON with a final newline.
    ///
    /// # Errors
    ///
    /// Never in practice.
    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self).map(|mut text| {
            text.push('\n');
            text
        })
    }

    /// True when the run completed and every assertion passed.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.run.status == RunStatus::Complete
            && self.summary.fail == 0
            && self.summary.unknown == 0
            && self.refusals.is_empty()
    }
}
