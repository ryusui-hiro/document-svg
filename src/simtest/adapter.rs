//! The adapter seam, the built-in fake adapter and the coordinator that
//! advances virtual time.
//!
//! One coordinator ([`run`]) owns virtual time. At each synchronisation
//! boundary `k` (time `k × step`) it, in this order:
//!
//! 1. fires the events that are due, in ascending `priority`, then in the
//!    order the contract lists them; events made due by another event at
//!    the same boundary (`after` with no delay) come after it. The order
//!    a host receives anything in is never used;
//! 2. reads the plant's sensors, adds seeded noise, applies delays and then
//!    replacements (`set_sensor`) to give the readings of boundary `k`;
//! 3. asks the controller to process the readings and step to `k + 1`, and
//!    then the plant to apply the controller's command and step to `k + 1`.
//!
//! The next boundary starts only after both confirmed `k + 1`. A
//! participant that stops, times out or reports a clock further behind than
//! `max_lag` ends the run as partial, with a fault record naming it; a run
//! where only one side stepped is never reported complete.

use std::collections::BTreeMap;

use super::geometry::{anchor, inside, length};
use super::model::{
    Action, Calibration, Capabilities, ChannelSupport, Command, Contract, Direction, FaultKind,
    InjectedFault, ModelKind, ParticipantInfo, Point, Pose, Reading, Refusal, Role, RunStatus,
    Stamp, TraceAdapter, TraceFrame, TraceHeader, TraceRecord, Trigger,
};
use super::preflight::{HEADING, POSITION_X, POSITION_Y, preflight};
use super::{TRACE_FORMAT, VERSION, contract_sha256};
use crate::sdk::manifest::sha256_hex;

/// Why a participant did not confirm a boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    /// `stopped`, `timeout`, `unsupported` or another word the adapter
    /// chooses.
    pub kind: String,
    pub message: String,
}

/// What the controller did at a boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct ControllerStep {
    pub command: Command,
    /// The controller's state after reading, such as `running`, `arrived`
    /// or `stopped`.
    pub state: String,
    /// The controller's virtual time after the step, seconds.
    pub time: f64,
}

/// The virtual MCU side: firmware that reads sensors and drives the model.
///
/// An adapter for a virtual MCU (such as Renode through its External
/// Control API) would write `readings` to the peripherals named by each
/// channel's interface, advance the machine's virtual time to `to`, and
/// read the command back from the actuators.
pub trait Controller {
    /// Processes the readings of boundary `step` and runs to virtual time
    /// `to`.
    ///
    /// # Errors
    ///
    /// When the controller stops, times out or meets an input it does not
    /// support.
    fn step(
        &mut self,
        step: u64,
        readings: &BTreeMap<String, Reading>,
        to: f64,
    ) -> Result<ControllerStep, Fault>;
    /// The state it is in now.
    fn state(&self) -> String;
}

/// The physical side: a model of the machine and its surroundings.
///
/// An adapter for a physics engine would apply the command, step the
/// engine to `to` and report the pose it reached.
pub trait Plant {
    /// The true pose now.
    fn pose(&self) -> Pose;
    /// Applies `command` and steps to virtual time `to`. Returns the
    /// plant's virtual time after the step.
    ///
    /// # Errors
    ///
    /// When the plant stops or times out.
    fn step(&mut self, step: u64, command: &Command, to: f64) -> Result<f64, Fault>;
}

/// The two sides of one run.
pub struct Participants {
    pub controller: Box<dyn Controller>,
    pub plant: Box<dyn Plant>,
}

/// A simulator that can run contracts: it declares what it can do before
/// anything runs, and sets up a controller and a plant for one contract.
pub trait SimAdapter {
    fn capabilities(&self) -> Capabilities;
    /// Sets up a controller and a plant at the contract's initial state.
    ///
    /// # Errors
    ///
    /// When the contract needs something [`Self::capabilities`] did not
    /// show, which [`super::preflight`] should have refused.
    fn instantiate(&self, contract: &Contract, initial: Pose) -> Result<Participants, Refusal>;
}

/// The built-in fake adapter: a waypoint-following controller (the
/// "firmware") and a kinematic point or differential-drive model. It is
/// deterministic: the same contract and seed give the same trace. It is not
/// a virtual MCU and not a physics engine.
#[derive(Clone, Debug, Default)]
pub struct KinematicAdapter {
    calibration: Option<Calibration>,
}

impl KinematicAdapter {
    pub const NAME: &'static str = "kinematic";
    pub const VERSION: &'static str = "1";
    /// Interfaces its sensors can be read on.
    pub const INTERFACES: [&'static str; 6] =
        ["adc0", "adc1", "encoder0", "encoder1", "imu0", "spi0"];

    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The same adapter with its model calibrated as `calibration`.
    #[must_use]
    pub fn with_calibration(calibration: Calibration) -> Self {
        Self {
            calibration: Some(calibration),
        }
    }
}

impl SimAdapter for KinematicAdapter {
    fn capabilities(&self) -> Capabilities {
        let lengths: Vec<String> = crate::fabrication::Unit::NAMES
            .iter()
            .map(|u| u.to_string())
            .collect();
        let interfaces: Vec<String> = Self::INTERFACES.iter().map(|i| i.to_string()).collect();
        let sensor = |quantity: &str, units: Vec<String>| ChannelSupport {
            quantity: quantity.into(),
            direction: Direction::Sensor,
            units,
            interfaces: interfaces.clone(),
        };
        let strings = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        Capabilities {
            adapter: Self::NAME.into(),
            version: Self::VERSION.into(),
            participants: participants(),
            models: strings(&["point", "differential_drive"]),
            controllers: strings(&["waypoint_follower"]),
            units: lengths.clone(),
            y_axes: strings(&["down", "up"]),
            frames: Vec::new(),
            calibration: self.calibration.clone(),
            channels: vec![
                sensor(POSITION_X, lengths.clone()),
                sensor(POSITION_Y, lengths),
                sensor(HEADING, vec!["rad".into()]),
            ],
            triggers: strings(&["at", "enter", "exit", "after"]),
            actions: strings(&["set_sensor", "delay_response", "observe"]),
            clock: "virtual".into(),
            min_step: 1e-6,
            max_steps: 10_000_000,
            deterministic: true,
            fault_injection: true,
            reproducibility_limits: vec![
                "the differential_drive model and its controller use sin, cos and atan2 from the platform's maths library, so another platform or build may differ in the last bits; the point model uses only exactly rounded operations".into(),
            ],
        }
    }

    fn instantiate(&self, contract: &Contract, initial: Pose) -> Result<Participants, Refusal> {
        let scenario = &contract.scenario;
        let spec = &scenario.controller;
        if spec.kind != "waypoint_follower" {
            return Err(Refusal::new(
                "unsupported_controller",
                Some("scenario.controller.kind"),
                format!("the kinematic adapter has no {} controller", spec.kind),
            ));
        }
        let waypoints = contract
            .condition(&spec.path)
            .and_then(|c| c.geometry.as_ref())
            .map(super::model::Geometry::points)
            .unwrap_or_default();
        let mut sensors = BTreeMap::new();
        for id in &spec.sensors {
            if let Some(channel) = contract.channel(id) {
                sensors.insert(channel.quantity.clone(), id.clone());
            }
        }
        let faults = |role: Role| -> Vec<InjectedFault> {
            contract
                .simulator
                .faults
                .iter()
                .filter(|fault| fault.participant == role)
                .cloned()
                .collect()
        };
        let max_turn_rate = scenario.model.max_turn_rate.unwrap_or(4.0);
        Ok(Participants {
            controller: Box::new(WaypointFollower {
                model: scenario.model.kind,
                waypoints,
                next: 0,
                speed: spec.speed,
                arrive_tolerance: spec.arrive_tolerance,
                watchdog: spec.watchdog_samples.unwrap_or(1),
                max_turn_rate,
                dt: contract.run.clock.step,
                sensors,
                missing: 0,
                state: "running".into(),
                last: Command::default(),
                faults: faults(Role::Controller),
                failed: None,
            }),
            plant: Box::new(Kinematic {
                model: scenario.model.kind,
                dt: contract.run.clock.step,
                pose: initial,
                max_speed: scenario.model.max_speed,
                max_turn_rate,
                faults: faults(Role::Plant),
                failed: None,
            }),
        })
    }
}

fn participants() -> Vec<ParticipantInfo> {
    vec![
        ParticipantInfo {
            role: Role::Controller,
            name: "fake-waypoint-follower".into(),
            version: KinematicAdapter::VERSION.into(),
        },
        ParticipantInfo {
            role: Role::Plant,
            name: "kinematic-2d".into(),
            version: KinematicAdapter::VERSION.into(),
        },
    ]
}

/// An injected fault due at `step`, if any; a stop or timeout lasts.
fn injected(
    faults: &[InjectedFault],
    failed: &mut Option<Fault>,
    step: u64,
    to: f64,
) -> Result<f64, Fault> {
    if let Some(fault) = failed {
        return Err(fault.clone());
    }
    let mut time = to;
    for fault in faults.iter().filter(|fault| fault.step == step) {
        match fault.kind {
            FaultKind::Stop => {
                let stopped = Fault {
                    kind: "stopped".into(),
                    message: format!("stopped at step {step} (injected)"),
                };
                *failed = Some(stopped.clone());
                return Err(stopped);
            }
            FaultKind::Timeout => {
                let timeout = Fault {
                    kind: "timeout".into(),
                    message: format!("did not confirm step {} in time (injected)", step + 1),
                };
                *failed = Some(timeout.clone());
                return Err(timeout);
            }
            FaultKind::Lag => time = to - fault.by.unwrap_or(0.0),
        }
    }
    Ok(time)
}

struct WaypointFollower {
    model: ModelKind,
    waypoints: Vec<Point>,
    next: usize,
    speed: f64,
    arrive_tolerance: f64,
    watchdog: u32,
    max_turn_rate: f64,
    dt: f64,
    /// Quantity to channel id.
    sensors: BTreeMap<String, String>,
    missing: u32,
    state: String,
    last: Command,
    faults: Vec<InjectedFault>,
    failed: Option<Fault>,
}

impl WaypointFollower {
    fn read(&self, readings: &BTreeMap<String, Reading>, quantity: &str) -> Option<f64> {
        let channel = self.sensors.get(quantity)?;
        readings.get(channel).and_then(Reading::value)
    }

    fn command_towards(&self, estimate: Pose, target: Point) -> Command {
        let (dx, dy) = (target[0] - estimate.x, target[1] - estimate.y);
        let distance = length(dx, dy);
        let speed = self.speed.min(distance / self.dt);
        match self.model {
            ModelKind::Point => {
                if distance <= 0.0 {
                    return stop(self.model);
                }
                Command {
                    velocity: Some([dx / distance * speed, dy / distance * speed]),
                    ..Command::default()
                }
            }
            ModelKind::DifferentialDrive => {
                let error = wrap(dy.atan2(dx) - estimate.heading);
                let turn = (4.0 * error).clamp(-self.max_turn_rate, self.max_turn_rate);
                Command {
                    speed: Some(speed * error.cos().max(0.0)),
                    turn_rate: Some(turn),
                    ..Command::default()
                }
            }
        }
    }
}

fn stop(model: ModelKind) -> Command {
    match model {
        ModelKind::Point => Command {
            velocity: Some([0.0, 0.0]),
            ..Command::default()
        },
        ModelKind::DifferentialDrive => Command {
            speed: Some(0.0),
            turn_rate: Some(0.0),
            ..Command::default()
        },
    }
}

/// `angle` in (-π, π].
fn wrap(angle: f64) -> f64 {
    let tau = std::f64::consts::TAU;
    let mut wrapped = angle % tau;
    if wrapped > std::f64::consts::PI {
        wrapped -= tau;
    } else if wrapped <= -std::f64::consts::PI {
        wrapped += tau;
    }
    wrapped
}

impl Controller for WaypointFollower {
    fn step(
        &mut self,
        step: u64,
        readings: &BTreeMap<String, Reading>,
        to: f64,
    ) -> Result<ControllerStep, Fault> {
        let time = injected(&self.faults, &mut self.failed, step, to)?;
        let x = self.read(readings, POSITION_X);
        let y = self.read(readings, POSITION_Y);
        let heading = match self.model {
            ModelKind::Point => Some(0.0),
            ModelKind::DifferentialDrive => self.read(readings, HEADING),
        };
        let command = if self.state == "stopped" || self.state == "arrived" {
            stop(self.model)
        } else if let (Some(x), Some(y), Some(heading)) = (x, y, heading) {
            self.missing = 0;
            let estimate = Pose { x, y, heading };
            while self.next < self.waypoints.len()
                && length(
                    self.waypoints[self.next][0] - x,
                    self.waypoints[self.next][1] - y,
                ) <= self.arrive_tolerance
            {
                self.next += 1;
            }
            if self.next >= self.waypoints.len() {
                self.state = "arrived".into();
                stop(self.model)
            } else {
                self.command_towards(estimate, self.waypoints[self.next])
            }
        } else {
            // A missing reading: keep the last command until the watchdog
            // trips, then stop and stay stopped.
            self.missing += 1;
            if self.missing >= self.watchdog {
                self.state = "stopped".into();
                stop(self.model)
            } else {
                self.last
            }
        };
        self.last = command;
        Ok(ControllerStep {
            command,
            state: self.state.clone(),
            time,
        })
    }

    fn state(&self) -> String {
        self.state.clone()
    }
}

struct Kinematic {
    model: ModelKind,
    dt: f64,
    pose: Pose,
    max_speed: f64,
    max_turn_rate: f64,
    faults: Vec<InjectedFault>,
    failed: Option<Fault>,
}

impl Plant for Kinematic {
    fn pose(&self) -> Pose {
        self.pose
    }

    fn step(&mut self, step: u64, command: &Command, to: f64) -> Result<f64, Fault> {
        let time = injected(&self.faults, &mut self.failed, step, to)?;
        let dt = self.dt;
        match self.model {
            ModelKind::Point => {
                let [vx, vy] = command.velocity.unwrap_or([0.0, 0.0]);
                let speed = length(vx, vy);
                let factor = if speed > self.max_speed {
                    self.max_speed / speed
                } else {
                    1.0
                };
                self.pose.x += vx * factor * dt;
                self.pose.y += vy * factor * dt;
            }
            ModelKind::DifferentialDrive => {
                let speed = command
                    .speed
                    .unwrap_or(0.0)
                    .clamp(-self.max_speed, self.max_speed);
                let turn = command
                    .turn_rate
                    .unwrap_or(0.0)
                    .clamp(-self.max_turn_rate, self.max_turn_rate);
                self.pose.heading = wrap(self.pose.heading + turn * dt);
                self.pose.x += speed * self.pose.heading.cos() * dt;
                self.pose.y += speed * self.pose.heading.sin() * dt;
            }
        }
        Ok(time)
    }
}

/// A finished run: its id and the trace as JSON Lines.
#[derive(Clone, Debug)]
pub struct Run {
    pub run_id: String,
    pub status: RunStatus,
    /// The trace, one JSON record per line, header first.
    pub trace: String,
}

/// Deterministic pseudo-random numbers (SplitMix64), one stream per
/// channel, so noise does not depend on the order anything else happens in.
struct Noise(u64);

impl Noise {
    fn new(seed: u64, channel: &str) -> Self {
        // FNV-1a of the channel id, mixed into the seed.
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for byte in channel.bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
        Self(seed ^ hash)
    }

    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        (z >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Approximately normal with mean 0 and deviation 1: the sum of twelve
    /// uniform numbers less six, which needs only exactly rounded
    /// arithmetic.
    fn gaussian(&mut self) -> f64 {
        (0..12).map(|_| self.next()).sum::<f64>() - 6.0
    }
}

struct SensorState {
    noise: Noise,
    deviation: f64,
    range: [f64; 2],
    unit: String,
    quantity: String,
    history: Vec<f64>,
    /// Replacement reading and how many more boundaries it lasts.
    replaced: Option<(Reading, u32)>,
    /// Delay in boundaries and how many more it lasts (None: to the end).
    delayed: Option<(u64, Option<u32>)>,
}

/// The pose of the start: a condition's point or centroid, or a position.
pub(crate) fn initial_pose(contract: &Contract) -> Pose {
    let initial = &contract.scenario.initial;
    let [x, y] = initial
        .at
        .as_deref()
        .and_then(|id| contract.condition(id))
        .and_then(|c| c.geometry.as_ref())
        .map(anchor)
        .or(initial.position)
        .unwrap_or([0.0, 0.0]);
    Pose {
        x,
        y,
        heading: initial.heading,
    }
}

/// The run id: derived from the contract, the seed and the adapter, so a
/// replay has the same id.
fn run_id(contract_sha: &str, seed: u64, capabilities: &Capabilities) -> String {
    let text = format!(
        "{contract_sha}\n{seed}\n{}\n{}",
        capabilities.adapter, capabilities.version
    );
    format!("run-{}", &sha256_hex(text.as_bytes())[..16])
}

/// Number of boundaries after the first that the scenario lasts.
pub(crate) fn boundaries(duration: f64, step: f64) -> u64 {
    (duration / step + 1e-9).floor() as u64
}

/// Preflights `contract` against `adapter` and runs it.
///
/// # Errors
///
/// The refusals of [`preflight`], or the adapter's refusal to set up.
pub fn run(contract: &Contract, adapter: &dyn SimAdapter) -> Result<Run, Vec<Refusal>> {
    let capabilities = adapter.capabilities();
    let refusals = preflight(contract, &capabilities);
    if !refusals.is_empty() {
        return Err(refusals);
    }
    let initial = initial_pose(contract);
    let Participants {
        mut controller,
        mut plant,
    } = adapter
        .instantiate(contract, initial)
        .map_err(|refusal| vec![refusal])?;

    let contract_sha = contract_sha256(contract);
    let seed = contract.run.seed;
    let run_id = run_id(&contract_sha, seed, &capabilities);
    let dt = contract.run.clock.step;
    let total = boundaries(contract.run.limits.duration, dt);
    let limit = total.min(contract.run.limits.max_steps);
    let max_lag = contract.run.clock.max_lag;

    let mut lines = Vec::new();
    let mut push = |record: &TraceRecord| {
        lines.push(serde_json::to_string(record).unwrap_or_default());
    };
    push(&TraceRecord::Header(Box::new(TraceHeader {
        format: TRACE_FORMAT.into(),
        version: VERSION.into(),
        run_id: run_id.clone(),
        contract_id: contract.id.clone(),
        contract_sha256: contract_sha,
        seed,
        clock: contract.run.clock.clone(),
        frame: TraceFrame {
            id: contract.frame.id.clone(),
            unit: contract.frame.unit.name().into(),
            y_axis: contract.frame.y_axis.name().into(),
            calibration: capabilities.calibration.clone(),
        },
        adapter: TraceAdapter {
            name: capabilities.adapter.clone(),
            version: capabilities.version.clone(),
            participants: capabilities.participants.clone(),
            deterministic: capabilities.deterministic,
            reproducibility_limits: capabilities.reproducibility_limits.clone(),
        },
    })));

    let mut sensors: BTreeMap<String, SensorState> = contract
        .channels
        .iter()
        .filter(|channel| channel.direction == Direction::Sensor)
        .map(|channel| {
            (
                channel.id.clone(),
                SensorState {
                    noise: Noise::new(seed, &channel.id),
                    deviation: channel.noise.unwrap_or(0.0),
                    range: channel.range,
                    unit: channel.unit.clone(),
                    quantity: channel.quantity.clone(),
                    history: Vec::new(),
                    replaced: None,
                    delayed: None,
                },
            )
        })
        .collect();

    let events = &contract.scenario.events;
    let mut fired: Vec<Option<u64>> = vec![None; events.len()];
    let mut was_inside: Vec<Option<bool>> = vec![None; events.len()];
    let mut sequence = 0u64;
    let mut stamp = |stream: &str, step: u64| -> Stamp {
        let stamp = Stamp {
            run_id: run_id.clone(),
            stream: stream.into(),
            epoch: 0,
            sequence,
            step,
            t: step as f64 * dt,
        };
        sequence += 1;
        stamp
    };
    let tolerance = contract.run.tolerance;
    let mut status = RunStatus::Complete;
    let mut reason = None;
    let mut end_step = limit;

    for k in 0..=limit {
        let t = k as f64 * dt;
        let pose = plant.pose();
        let here = [pose.x, pose.y];

        // 1. Events.
        let mut due: Vec<usize> = Vec::new();
        for (index, event) in events.iter().enumerate() {
            let region_state = match &event.trigger {
                Trigger::Enter { region } | Trigger::Exit { region } => contract
                    .condition(region)
                    .and_then(|c| c.geometry.as_ref())
                    .map(|g| inside(g, here, tolerance)),
                _ => None,
            };
            let previous = was_inside[index];
            if region_state.is_some() {
                was_inside[index] = region_state;
            }
            if fired[index].is_some() {
                continue;
            }
            let now_due = match &event.trigger {
                Trigger::At { time } => t >= time - dt * 1e-9,
                Trigger::Enter { .. } => previous == Some(false) && region_state == Some(true),
                Trigger::Exit { .. } => previous == Some(true) && region_state == Some(false),
                Trigger::After {
                    event: other,
                    delay,
                } => events
                    .iter()
                    .position(|e| &e.id == other)
                    .and_then(|o| fired[o])
                    .is_some_and(|at| t >= at as f64 * dt + delay - dt * 1e-9),
            };
            if now_due {
                due.push(index);
            }
        }
        due.sort_by_key(|&index| (events[index].priority, index));
        let mut queue = due;
        while !queue.is_empty() {
            for &index in &queue {
                fired[index] = Some(k);
                let event = &events[index];
                for action in &event.actions {
                    let (channel, label) = match action {
                        Action::SetSensor {
                            channel,
                            reading,
                            samples,
                        } => {
                            if let Some(sensor) = sensors.get_mut(channel) {
                                sensor.replaced = Some((reading.clone(), samples.unwrap_or(1)));
                            }
                            (Some(channel.clone()), None)
                        }
                        Action::DelayResponse {
                            channel,
                            delay,
                            samples,
                        } => {
                            if let Some(sensor) = sensors.get_mut(channel) {
                                let steps = (delay / dt + 1e-9).round().max(1.0) as u64;
                                sensor.delayed = Some((steps, *samples));
                            }
                            (Some(channel.clone()), None)
                        }
                        Action::Observe { label } => (None, Some(label.clone())),
                    };
                    push(&TraceRecord::Event {
                        stamp: stamp("scenario", k),
                        event: event.id.clone(),
                        action: action.name().into(),
                        channel,
                        label,
                    });
                }
            }
            // Events that follow one fired now, with their delay elapsed.
            let mut next: Vec<usize> = events
                .iter()
                .enumerate()
                .filter(|(index, event)| {
                    fired[*index].is_none()
                        && matches!(&event.trigger, Trigger::After { event: other, delay }
                            if events.iter().position(|e| &e.id == other)
                                .and_then(|o| fired[o])
                                .is_some_and(|at| t >= at as f64 * dt + delay - dt * 1e-9))
                })
                .map(|(index, _)| index)
                .collect();
            next.sort_by_key(|&index| (events[index].priority, index));
            queue = next;
        }

        // 2. Readings.
        let mut readings = BTreeMap::new();
        for (id, sensor) in &mut sensors {
            let truth = match sensor.quantity.as_str() {
                POSITION_X => pose.x,
                POSITION_Y => pose.y,
                HEADING => pose.heading,
                _ => f64::NAN,
            };
            let noisy = if sensor.deviation > 0.0 {
                truth + sensor.noise.gaussian() * sensor.deviation
            } else {
                truth
            };
            let [low, high] = sensor.range;
            sensor.history.push(noisy.clamp(low, high));
            let mut reading_value = *sensor.history.last().unwrap_or(&noisy);
            if let Some((steps, remaining)) = &mut sensor.delayed {
                let index = (k as usize).saturating_sub(*steps as usize);
                reading_value = sensor.history[index];
                if let Some(left) = remaining {
                    *left -= 1;
                    if *left == 0 {
                        sensor.delayed = None;
                    }
                }
            }
            let mut reading = if reading_value.is_finite() {
                Reading::Value {
                    value: reading_value,
                    unit: sensor.unit.clone(),
                }
            } else {
                Reading::Missing { missing: true }
            };
            if let Some((replacement, left)) = &mut sensor.replaced {
                reading = replacement.clone();
                *left -= 1;
                if *left == 0 {
                    sensor.replaced = None;
                }
            }
            readings.insert(id.clone(), reading);
        }

        // 3. Step both sides to the next boundary.
        if k == limit {
            push(&TraceRecord::Sample {
                stamp: stamp("plant", k),
                pose,
                state: controller.state(),
                readings,
                command: None,
            });
            break;
        }
        let to = (k + 1) as f64 * dt;
        let decided = controller.step(k, &readings, to);
        let (command, state, controller_time) = match &decided {
            Ok(done) => (Some(done.command), done.state.clone(), Some(done.time)),
            Err(_) => (None, controller.state(), None),
        };
        push(&TraceRecord::Sample {
            stamp: stamp("plant", k),
            pose,
            state,
            readings,
            command,
        });
        let fault = |role: Role, fault: &Fault| -> (TraceRecord, String) {
            let message = format!(
                "the {} did not confirm step {}: {}",
                role.name(),
                k + 1,
                fault.message
            );
            (
                TraceRecord::Fault {
                    stamp: Stamp {
                        run_id: run_id.clone(),
                        stream: "coordinator".into(),
                        epoch: 0,
                        sequence: 0,
                        step: k,
                        t,
                    },
                    participant: role,
                    kind: fault.kind.clone(),
                    message: message.clone(),
                },
                message,
            )
        };
        let mut failure = None;
        match (decided, command) {
            (Err(problem), _) => failure = Some(fault(Role::Controller, &problem)),
            (Ok(_), Some(command)) => match plant.step(k, &command, to) {
                Err(problem) => {
                    let (record, message) = fault(Role::Plant, &problem);
                    failure = Some((
                        record,
                        format!(
                            "{message}; the controller had already stepped to {to} s, so only one side advanced"
                        ),
                    ));
                }
                Ok(plant_time) => {
                    for (role, time) in [
                        (Role::Controller, controller_time.unwrap_or(to)),
                        (Role::Plant, plant_time),
                    ] {
                        if to - time > max_lag + dt * 1e-9 {
                            failure = Some(fault(
                                role,
                                &Fault {
                                    kind: "sync_lag".into(),
                                    message: format!(
                                        "its clock is at {time} s, {} s behind, more than max_lag {max_lag} s",
                                        to - time
                                    ),
                                },
                            ));
                            break;
                        }
                    }
                }
            },
            (Ok(_), None) => {}
        }
        if let Some((mut record, message)) = failure {
            if let TraceRecord::Fault { stamp: s, .. } = &mut record {
                *s = stamp("coordinator", k);
            }
            push(&record);
            status = RunStatus::Partial;
            reason = Some(message);
            end_step = k;
            break;
        }
    }
    if status == RunStatus::Complete && limit < total {
        status = RunStatus::Partial;
        reason = Some(format!(
            "the step limit ({limit}) ended the run before the scenario's duration ({total} steps)"
        ));
    }
    push(&TraceRecord::End {
        stamp: stamp("coordinator", end_step),
        status,
        reason,
    });
    let mut trace = lines.join("\n");
    trace.push('\n');
    Ok(Run {
        run_id,
        status,
        trace,
    })
}
