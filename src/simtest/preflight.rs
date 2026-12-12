//! Checks made before anything runs.

use std::collections::BTreeSet;

use super::model::{
    Action, Capabilities, ConditionKind, Contract, Direction, ModelKind, Reading, Refusal, Trigger,
};
use super::{CONTRACT_FORMAT, VERSION};

/// The quantities the controller reads its position from.
pub(crate) const POSITION_X: &str = "position_x";
pub(crate) const POSITION_Y: &str = "position_y";
pub(crate) const HEADING: &str = "heading";

/// Refusals for a contract that does not hold together on its own: ids
/// used twice, references to conditions, channels or events that do not
/// exist or are of the wrong kind, numbers out of their range, readings in
/// another unit than their channel or outside its range, conditions not yet
/// bound to a drawing.
#[must_use]
pub fn validate(contract: &Contract) -> Vec<Refusal> {
    let mut refusals = Vec::new();
    let mut refuse = |code: &str, subject: &str, message: String| {
        refusals.push(Refusal::new(code, Some(subject), message));
    };
    if contract.format != CONTRACT_FORMAT {
        refuse(
            "invalid_contract",
            "format",
            format!("format must be {CONTRACT_FORMAT:?}"),
        );
    }
    if contract.version != VERSION {
        refuse(
            "invalid_contract",
            "version",
            format!("version must be {VERSION:?}"),
        );
    }
    let mut seen = BTreeSet::new();
    let ids = contract
        .conditions
        .iter()
        .map(|c| ("condition", c.id.as_str()))
        .chain(contract.channels.iter().map(|c| ("channel", c.id.as_str())))
        .chain(
            contract
                .scenario
                .events
                .iter()
                .map(|e| ("event", e.id.as_str())),
        )
        .chain(
            contract
                .expectations
                .iter()
                .map(|e| ("expectation", e.id())),
        );
    for (what, id) in ids {
        if id.is_empty() {
            refuse(
                "invalid_contract",
                what,
                format!("a {what} has an empty id"),
            );
        } else if !seen.insert((what, id)) {
            refuse(
                "invalid_contract",
                id,
                format!("{what} id {id:?} is used twice"),
            );
        }
    }

    let positive = |value: f64| value.is_finite() && value > 0.0;
    let non_negative = |value: f64| value.is_finite() && value >= 0.0;
    let run = &contract.run;
    for (name, value, ok) in [
        ("run.clock.step", run.clock.step, positive(run.clock.step)),
        (
            "run.clock.max_lag",
            run.clock.max_lag,
            non_negative(run.clock.max_lag),
        ),
        (
            "run.limits.duration",
            run.limits.duration,
            positive(run.limits.duration),
        ),
        ("run.tolerance", run.tolerance, non_negative(run.tolerance)),
        (
            "scenario.model.max_speed",
            contract.scenario.model.max_speed,
            positive(contract.scenario.model.max_speed),
        ),
        (
            "scenario.controller.speed",
            contract.scenario.controller.speed,
            positive(contract.scenario.controller.speed),
        ),
        (
            "scenario.controller.arrive_tolerance",
            contract.scenario.controller.arrive_tolerance,
            positive(contract.scenario.controller.arrive_tolerance),
        ),
    ] {
        if !ok {
            refuse(
                "invalid_contract",
                name,
                format!("{name} is {value}; it must be a positive number"),
            );
        }
    }
    if let Some(rate) = contract.scenario.model.max_turn_rate
        && !positive(rate)
    {
        refuse(
            "invalid_contract",
            "scenario.model.max_turn_rate",
            "max_turn_rate must be a positive number".into(),
        );
    }
    if run.limits.max_steps == 0 {
        refuse(
            "invalid_contract",
            "run.limits.max_steps",
            "max_steps must be at least 1".into(),
        );
    }
    if positive(run.clock.step)
        && positive(run.limits.duration)
        && run.limits.duration / run.clock.step > 1e9
    {
        refuse(
            "invalid_contract",
            "run.limits.duration",
            "the duration is more than 10^9 clock steps".into(),
        );
    }

    // Conditions.
    if contract.frame.scale.is_none() {
        refuse(
            "unbound",
            "frame.scale",
            "the frame has no scale; bind the contract to the drawing first".into(),
        );
    }
    for condition in &contract.conditions {
        if let Some(tolerance) = condition.tolerance
            && !non_negative(tolerance)
        {
            refuse(
                "invalid_contract",
                &condition.id,
                "a tolerance must be zero or more".into(),
            );
        }
        let Some(geometry) = &condition.geometry else {
            refuse(
                "unbound",
                &condition.id,
                format!(
                    "condition {:?} has no geometry yet; bind the contract to the drawing",
                    condition.id
                ),
            );
            continue;
        };
        use super::model::Geometry;
        let fits = match (condition.kind, geometry) {
            (ConditionKind::Region | ConditionKind::KeepOut, Geometry::Polygon { points }) => {
                points.len() >= 3
            }
            (ConditionKind::Path, Geometry::Polyline { points }) => points.len() >= 2,
            (ConditionKind::Target, Geometry::Point { .. }) => true,
            _ => false,
        };
        let finite = geometry
            .points()
            .iter()
            .all(|p| p[0].is_finite() && p[1].is_finite());
        if !fits || !finite {
            refuse(
                "invalid_contract",
                &condition.id,
                format!(
                    "a {} needs {} with finite coordinates",
                    condition.kind.name(),
                    match condition.kind {
                        ConditionKind::Region | ConditionKind::KeepOut =>
                            "a polygon of three or more points",
                        ConditionKind::Path => "a polyline of two or more points",
                        ConditionKind::Target => "a point",
                    }
                ),
            );
        }
    }

    // Channels.
    for channel in &contract.channels {
        let [low, high] = channel.range;
        if !(low.is_finite() && high.is_finite() && low < high) {
            refuse(
                "invalid_contract",
                &channel.id,
                "range must be two finite numbers, the smaller first".into(),
            );
        }
        if let Some(noise) = channel.noise
            && !non_negative(noise)
        {
            refuse(
                "invalid_contract",
                &channel.id,
                "noise must be zero or more".into(),
            );
        }
        let length_unit = contract.frame.unit.name();
        let expected = match channel.quantity.as_str() {
            POSITION_X | POSITION_Y => Some(length_unit),
            HEADING => Some("rad"),
            _ => None,
        };
        if let Some(expected) = expected
            && channel.unit != expected
        {
            refuse(
                "unit_mismatch",
                &channel.id,
                format!(
                    "{} is read in {}, but the frame's {} is in {expected}; readings are not converted",
                    channel.id, channel.unit, channel.quantity
                ),
            );
        }
    }

    // Scenario references.
    let scenario = &contract.scenario;
    let condition_of = |id: &str, kinds: &[ConditionKind]| -> Option<String> {
        match contract.condition(id) {
            None => Some(format!("there is no condition {id:?}")),
            Some(condition) if !kinds.contains(&condition.kind) => Some(format!(
                "condition {id:?} is a {}, not a {}",
                condition.kind.name(),
                kinds
                    .iter()
                    .map(|k| k.name())
                    .collect::<Vec<_>>()
                    .join(" or ")
            )),
            Some(_) => None,
        }
    };
    if let Some(problem) = condition_of(&scenario.controller.path, &[ConditionKind::Path]) {
        refuse("invalid_contract", "scenario.controller.path", problem);
    }
    match (&scenario.initial.at, &scenario.initial.position) {
        (Some(at), None) => {
            if let Some(problem) = condition_of(at, &[ConditionKind::Target, ConditionKind::Region])
            {
                refuse("invalid_contract", "scenario.initial.at", problem);
            }
        }
        (None, Some(position)) if position[0].is_finite() && position[1].is_finite() => {}
        _ => refuse(
            "invalid_contract",
            "scenario.initial",
            "give exactly one of at and position".into(),
        ),
    }
    if let Some(0) = scenario.controller.watchdog_samples {
        refuse(
            "invalid_contract",
            "scenario.controller.watchdog_samples",
            "watchdog_samples must be at least 1".into(),
        );
    }
    let mut quantities = BTreeSet::new();
    for id in &scenario.controller.sensors {
        match contract.channel(id) {
            Some(channel) if channel.direction == Direction::Sensor => {
                if !quantities.insert(channel.quantity.as_str()) {
                    refuse(
                        "invalid_contract",
                        id,
                        format!("the controller reads {} twice", channel.quantity),
                    );
                }
            }
            Some(_) => refuse(
                "invalid_contract",
                id,
                format!("{id:?} is an actuator, not a sensor"),
            ),
            None => refuse(
                "invalid_contract",
                id,
                format!("there is no channel {id:?}"),
            ),
        }
    }
    let mut needed = vec![POSITION_X, POSITION_Y];
    if scenario.model.kind == ModelKind::DifferentialDrive {
        needed.push(HEADING);
    }
    for quantity in needed {
        if !quantities.contains(quantity) {
            refuse(
                "invalid_contract",
                "scenario.controller.sensors",
                format!(
                    "the controller of a {} model needs a sensor channel for {quantity}",
                    scenario.model.kind.name()
                ),
            );
        }
    }

    for event in &scenario.events {
        match &event.trigger {
            Trigger::At { time } => {
                if !non_negative(*time) {
                    refuse(
                        "invalid_contract",
                        &event.id,
                        "a time trigger needs a time of zero or more".into(),
                    );
                }
            }
            Trigger::Enter { region } | Trigger::Exit { region } => {
                if let Some(problem) =
                    condition_of(region, &[ConditionKind::Region, ConditionKind::KeepOut])
                {
                    refuse("invalid_contract", &event.id, problem);
                }
            }
            Trigger::After {
                event: other,
                delay,
            } => {
                if other == &event.id || !scenario.events.iter().any(|e| &e.id == other) {
                    refuse(
                        "invalid_contract",
                        &event.id,
                        format!("there is no other event {other:?} to follow"),
                    );
                }
                if !non_negative(*delay) {
                    refuse(
                        "invalid_contract",
                        &event.id,
                        "delay must be zero or more".into(),
                    );
                }
            }
        }
        if event.actions.is_empty() {
            refuse(
                "invalid_contract",
                &event.id,
                "an event needs at least one action".into(),
            );
        }
        for action in &event.actions {
            let channel_id = match action {
                Action::SetSensor { channel, .. } | Action::DelayResponse { channel, .. } => {
                    channel
                }
                Action::Observe { .. } => continue,
            };
            let Some(channel) = contract.channel(channel_id) else {
                refuse(
                    "invalid_contract",
                    &event.id,
                    format!("there is no channel {channel_id:?}"),
                );
                continue;
            };
            if channel.direction != Direction::Sensor {
                refuse(
                    "invalid_contract",
                    &event.id,
                    format!("{channel_id:?} is not a sensor; only sensor inputs can be changed"),
                );
            }
            match action {
                Action::SetSensor {
                    reading, samples, ..
                } => {
                    if samples == &Some(0) {
                        refuse(
                            "invalid_contract",
                            &event.id,
                            "samples must be at least 1".into(),
                        );
                    }
                    match reading {
                        Reading::Missing { missing } => {
                            if !missing {
                                refuse(
                                    "invalid_contract",
                                    &event.id,
                                    "a reading is a value with a unit, or {\"missing\": true}"
                                        .into(),
                                );
                            }
                        }
                        Reading::Value { value, unit } => {
                            if unit != &channel.unit {
                                refuse(
                                    "unit_mismatch",
                                    &event.id,
                                    format!(
                                        "the reading is in {unit}, channel {channel_id:?} in {}",
                                        channel.unit
                                    ),
                                );
                            }
                            let [low, high] = channel.range;
                            if !(value.is_finite() && *value >= low && *value <= high) {
                                refuse(
                                    "out_of_range",
                                    &event.id,
                                    format!(
                                        "{value} is outside the range {low}..{high} of {channel_id:?}"
                                    ),
                                );
                            }
                        }
                    }
                }
                Action::DelayResponse { delay, samples, .. } => {
                    if !positive(*delay) {
                        refuse(
                            "invalid_contract",
                            &event.id,
                            "delay must be a positive number of seconds".into(),
                        );
                    }
                    if samples == &Some(0) {
                        refuse(
                            "invalid_contract",
                            &event.id,
                            "samples must be at least 1".into(),
                        );
                    }
                }
                Action::Observe { .. } => {}
            }
        }
    }

    for expectation in &contract.expectations {
        for (id, kinds) in expectation.conditions() {
            if let Some(problem) = condition_of(id, kinds) {
                refuse("invalid_contract", expectation.id(), problem);
            }
        }
        use super::model::Expectation;
        match expectation {
            Expectation::Reach {
                within, tolerance, ..
            } => {
                for value in [within, tolerance].into_iter().flatten() {
                    if !non_negative(*value) {
                        refuse(
                            "invalid_contract",
                            expectation.id(),
                            "within and tolerance must be zero or more".into(),
                        );
                    }
                }
            }
            Expectation::Avoid { clearance, .. } => {
                if let Some(value) = clearance
                    && !non_negative(*value)
                {
                    refuse(
                        "invalid_contract",
                        expectation.id(),
                        "clearance must be zero or more".into(),
                    );
                }
            }
            Expectation::Enter { within, .. } => {
                if let Some(value) = within
                    && !non_negative(*value)
                {
                    refuse(
                        "invalid_contract",
                        expectation.id(),
                        "within must be zero or more".into(),
                    );
                }
            }
            Expectation::Follow { tolerance, .. } => {
                if !non_negative(*tolerance) {
                    refuse(
                        "invalid_contract",
                        expectation.id(),
                        "tolerance must be zero or more".into(),
                    );
                }
            }
            Expectation::State {
                after,
                within,
                never,
                state,
                ..
            } => {
                if state.is_empty() {
                    refuse(
                        "invalid_contract",
                        expectation.id(),
                        "state must name a controller state".into(),
                    );
                }
                if let Some(after) = after
                    && !scenario.events.iter().any(|e| &e.id == after)
                {
                    refuse(
                        "invalid_contract",
                        expectation.id(),
                        format!("there is no event {after:?}"),
                    );
                }
                if let Some(value) = within
                    && !non_negative(*value)
                {
                    refuse(
                        "invalid_contract",
                        expectation.id(),
                        "within must be zero or more".into(),
                    );
                }
                if *never && (after.is_some() || within.is_some()) {
                    refuse(
                        "invalid_contract",
                        expectation.id(),
                        "never cannot be combined with after or within".into(),
                    );
                }
            }
            Expectation::StayWithin { .. } => {}
        }
    }
    refusals
}

/// Every refusal before running `contract` on an adapter with these
/// capabilities: [`validate`], then the adapter (name and version), the
/// frame (unit, direction of +y, id), the calibration, the model and
/// controller kinds, each channel (quantity, direction, unit, interface),
/// trigger and action, the clock and the limits.
#[must_use]
pub fn preflight(contract: &Contract, capabilities: &Capabilities) -> Vec<Refusal> {
    let mut refusals = validate(contract);
    let mut refuse = |code: &str, subject: &str, message: String| {
        refusals.push(Refusal::new(code, Some(subject), message));
    };
    let simulator = &contract.simulator;
    if simulator.adapter != capabilities.adapter {
        refuse(
            "unsupported_adapter",
            "simulator.adapter",
            format!(
                "the contract asks for adapter {:?}, this is {:?}",
                simulator.adapter, capabilities.adapter
            ),
        );
    }
    if let Some(version) = &simulator.version
        && *version != capabilities.version
    {
        refuse(
            "unsupported_adapter",
            "simulator.version",
            format!(
                "the contract asks for {} version {version}, this is version {}",
                capabilities.adapter, capabilities.version
            ),
        );
    }
    let frame = &contract.frame;
    if !capabilities
        .units
        .iter()
        .any(|unit| unit == frame.unit.name())
    {
        refuse(
            "unit_mismatch",
            "frame.unit",
            format!(
                "the conditions are in {}, the adapter takes {}; lengths are not converted",
                frame.unit.name(),
                capabilities.units.join(", ")
            ),
        );
    }
    if !capabilities
        .y_axes
        .iter()
        .any(|axis| axis == frame.y_axis.name())
    {
        refuse(
            "frame_mismatch",
            "frame.y_axis",
            format!(
                "the frame's +y points {}, the adapter's {}",
                frame.y_axis.name(),
                capabilities.y_axes.join(" or ")
            ),
        );
    }
    if !capabilities.frames.is_empty() && !capabilities.frames.contains(&frame.id) {
        refuse(
            "frame_mismatch",
            "frame.id",
            format!(
                "the conditions are in frame {:?}, the adapter works in {}",
                frame.id,
                capabilities.frames.join(", ")
            ),
        );
    }
    if let Some(wanted) = &frame.calibration
        && capabilities.calibration.as_ref() != Some(wanted)
    {
        refuse(
            "calibration_mismatch",
            "frame.calibration",
            format!(
                "the conditions assume calibration {} version {}, the adapter's model is {}",
                wanted.id,
                wanted.version,
                capabilities
                    .calibration
                    .as_ref()
                    .map(|c| format!("calibration {} version {}", c.id, c.version))
                    .unwrap_or_else(|| "not calibrated".into())
            ),
        );
    }
    let model = contract.scenario.model.kind.name();
    if !capabilities.models.iter().any(|m| m == model) {
        refuse(
            "unsupported_model",
            "scenario.model.kind",
            format!(
                "the adapter has no {model} model; it has {}",
                capabilities.models.join(", ")
            ),
        );
    }
    let controller = &contract.scenario.controller.kind;
    if !capabilities.controllers.contains(controller) {
        refuse(
            "unsupported_controller",
            "scenario.controller.kind",
            format!(
                "the adapter has no {controller} controller; it has {}",
                capabilities.controllers.join(", ")
            ),
        );
    }
    for channel in &contract.channels {
        let support = capabilities
            .channels
            .iter()
            .find(|s| s.quantity == channel.quantity && s.direction == channel.direction);
        match support {
            None => refuse(
                "unsupported_channel",
                &channel.id,
                format!(
                    "the adapter has no {} {}",
                    match channel.direction {
                        Direction::Sensor => "sensor for",
                        Direction::Actuator => "actuator for",
                    },
                    channel.quantity
                ),
            ),
            Some(support) => {
                if !support.units.contains(&channel.unit) {
                    refuse(
                        "unit_mismatch",
                        &channel.id,
                        format!(
                            "the adapter reports {} in {}, not {}",
                            channel.quantity,
                            support.units.join(", "),
                            channel.unit
                        ),
                    );
                }
                if !support.interfaces.contains(&channel.interface) {
                    refuse(
                        "unsupported_channel",
                        &channel.id,
                        format!(
                            "the adapter has no interface {:?} for {}; it has {}",
                            channel.interface,
                            channel.quantity,
                            support.interfaces.join(", ")
                        ),
                    );
                }
            }
        }
    }
    let mut triggers = BTreeSet::new();
    let mut actions = BTreeSet::new();
    for event in &contract.scenario.events {
        triggers.insert(event.trigger.name());
        for action in &event.actions {
            actions.insert(action.name());
        }
    }
    for trigger in triggers {
        if !capabilities.triggers.iter().any(|t| t == trigger) {
            refuse(
                "unsupported_trigger",
                trigger,
                format!("the adapter cannot fire events on {trigger}"),
            );
        }
    }
    for action in actions {
        if !capabilities.actions.iter().any(|a| a == action) {
            refuse(
                "unsupported_action",
                action,
                format!("the adapter cannot {action}"),
            );
        }
    }
    let clock = &contract.run.clock;
    if clock.kind != capabilities.clock || clock.kind != "virtual" {
        refuse(
            "unsupported_clock",
            "run.clock.kind",
            format!(
                "only a virtual clock is run here, not {:?}; host time and hardware measurements are other kinds of result",
                clock.kind
            ),
        );
    }
    if clock.unit != "s" {
        refuse(
            "unit_mismatch",
            "run.clock.unit",
            format!("virtual time is in s, not {}", clock.unit),
        );
    }
    if clock.step.is_finite() && clock.step < capabilities.min_step {
        refuse(
            "out_of_range",
            "run.clock.step",
            format!(
                "the step {} s is shorter than the adapter's smallest, {} s",
                clock.step, capabilities.min_step
            ),
        );
    }
    if contract.run.limits.max_steps > capabilities.max_steps {
        refuse(
            "out_of_range",
            "run.limits.max_steps",
            format!("the adapter runs at most {} steps", capabilities.max_steps),
        );
    }
    if !simulator.faults.is_empty() && !capabilities.fault_injection {
        refuse(
            "unsupported_capability",
            "simulator.faults",
            "the adapter cannot inject faults".into(),
        );
    }
    refusals
}
