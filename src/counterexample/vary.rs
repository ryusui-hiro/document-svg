//! Parameters resolved against the base contract, the contract of a case,
//! how it differs from the base, and the placement checks a case must pass
//! before it runs.

use serde_json::Value;

use super::PARAMETER_KINDS;
use super::model::{
    Axis, Change, Constraint, OnViolation, Parameter, ParameterInfo, Provenance, Spec,
};
use crate::fabrication::geometry::{centroid, segment_distance};
use crate::sdk::geometry::point_in_polygon;
use crate::simtest::{
    Action, ConditionKind, Contract, Direction, Event, Expectation, Geometry, Point, Reading,
    Refusal, Trigger,
};

/// Largest integer value a seed or sample count may take, so it is exact
/// as a JSON number.
const MAX_INTEGER: f64 = 9_007_199_254_740_992.0;

/// A parameter with what it needs from the base contract.
#[derive(Clone, Debug)]
pub(crate) struct Resolved {
    pub parameter: Parameter,
    pub info: ParameterInfo,
    pub provenance: Vec<Provenance>,
    /// For `gap`: +1 when the moved condition lies after `from` along the
    /// axis, -1 when before.
    pub direction: f64,
}

impl Resolved {
    pub fn base(&self) -> f64 {
        self.info.base
    }

    /// `value` on the parameter's grid, inside its range.
    pub fn snap(&self, value: f64) -> f64 {
        let [low, high] = self.info.range;
        let step = self.info.resolution;
        let k = ((value - low) / step).round();
        tidy((low + k * step).clamp(low, high))
    }

    /// Number of grid steps across the range.
    pub fn grid_size(&self) -> u64 {
        let [low, high] = self.info.range;
        ((high - low) / self.info.resolution).round().max(0.0) as u64
    }

    pub fn grid(&self, k: u64) -> f64 {
        let [low, high] = self.info.range;
        tidy((low + k as f64 * self.info.resolution).clamp(low, high))
    }
}

/// Rounds away binary noise below 10⁻⁹, with exactly rounded operations
/// only, so a value prints the same everywhere.
pub(crate) fn tidy(value: f64) -> f64 {
    let rounded = (value * 1e9).round() / 1e9;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn effect(kind: &str) -> &'static str {
    match kind {
        "translate" | "gap" | "initial_offset" => "geometry",
        "sensor_dropout" | "sensor_noise" | "sensor_delay" => "sensing",
        "controller_speed" => "timing",
        _ => "seed",
    }
}

fn integer(kind: &str) -> bool {
    matches!(kind, "sensor_dropout" | "run_seed")
}

/// The axis-aligned extent of a geometry along an axis.
fn extent(geometry: &Geometry, axis: Axis) -> (f64, f64) {
    let index = axis.index();
    geometry
        .points()
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), p| {
            (low.min(p[index]), high.max(p[index]))
        })
}

/// The point a geometry stands for: a point, a polygon's centroid, a
/// line's first point (as `docsvg simtest` takes it).
pub(crate) fn anchor(geometry: &Geometry) -> Point {
    match geometry {
        Geometry::Point { point } => *point,
        Geometry::Polygon { points } => centroid(points),
        Geometry::Polyline { points } => points.first().copied().unwrap_or([0.0, 0.0]),
    }
}

/// Where the model starts in a contract.
pub(crate) fn start(contract: &Contract) -> Point {
    let initial = &contract.scenario.initial;
    initial
        .at
        .as_deref()
        .and_then(|id| contract.condition(id))
        .and_then(|c| c.geometry.as_ref())
        .map(anchor)
        .or(initial.position)
        .unwrap_or([0.0, 0.0])
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !id.starts_with('.')
}

pub(crate) fn check_id(what: &str, id: &str, refusals: &mut Vec<Refusal>) {
    if !safe_id(id) {
        refusals.push(Refusal::new(
            "invalid_spec",
            Some(id),
            format!(
                "{what} id {id:?} must be 1 to 64 letters, digits, '-', '_' or '.', not starting with '.'"
            ),
        ));
    }
}

/// The event id a sensing parameter adds to the contract.
pub(crate) fn event_id(parameter: &str) -> String {
    format!("counterexample-{parameter}")
}

/// Resolves every parameter against the bound base contract: its base
/// value, levels, unit and provenance.
///
/// # Errors
///
/// Every refusal: an unknown kind (`unsupported_parameter`), a missing or
/// wrong condition or channel, a unit other than the one the kind takes
/// (`unit_mismatch`), a range, level, step or resolution that does not fit.
pub(crate) fn resolve(spec: &Spec, base: &Contract) -> Result<Vec<Resolved>, Vec<Refusal>> {
    let mut refusals = Vec::new();
    let mut resolved = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for parameter in &spec.parameters {
        check_id("parameter", &parameter.id, &mut refusals);
        if !seen.insert(parameter.id.as_str()) {
            refusals.push(Refusal::new(
                "invalid_spec",
                Some(&parameter.id),
                format!("parameter id {:?} is used twice", parameter.id),
            ));
        }
        match resolve_one(parameter, base) {
            Ok(one) => resolved.push(one),
            Err(more) => refusals.extend(more),
        }
    }
    if spec.parameters.is_empty() && spec.proposals.is_empty() {
        refusals.push(Refusal::new(
            "invalid_spec",
            Some("parameters"),
            "there is nothing to vary: give at least one parameter",
        ));
    }
    if refusals.is_empty() {
        Ok(resolved)
    } else {
        Err(refusals)
    }
}

fn resolve_one(parameter: &Parameter, base: &Contract) -> Result<Resolved, Vec<Refusal>> {
    let id = parameter.id.as_str();
    let kind = parameter.kind.as_str();
    let mut refusals = Vec::new();
    let mut refuse = |code: &str, message: String| {
        refusals.push(Refusal::new(code, Some(id), message));
    };
    if !PARAMETER_KINDS.contains(&kind) {
        refuse(
            "unsupported_parameter",
            format!(
                "kind {kind:?} is not one this generator varies ({}); physical properties such as friction or mass are not modelled by the simtest adapters",
                PARAMETER_KINDS.join(", ")
            ),
        );
        return Err(refusals);
    }
    let frame_unit = base.frame.unit.name();
    let need = |field: &str, present: bool, refuse: &mut dyn FnMut(&str, String)| {
        if !present {
            refuse("invalid_spec", format!("a {kind} parameter needs {field}"));
        }
    };
    let condition = |name: &Option<String>, refuse: &mut dyn FnMut(&str, String)| {
        let name = name.as_deref()?;
        let Some(found) = base.condition(name) else {
            refuse(
                "missing_condition",
                format!("the base contract has no condition {name:?}"),
            );
            return None;
        };
        if found.geometry.is_none() {
            refuse(
                "unbound",
                format!("condition {name:?} has no geometry; bind the contract first"),
            );
            return None;
        }
        Some(found)
    };
    let mut provenance = Vec::new();
    let mut direction = 1.0;
    let (unit, base_value) = match kind {
        "translate" | "gap" => {
            need("condition", parameter.condition.is_some(), &mut refuse);
            need("axis", parameter.axis.is_some(), &mut refuse);
            let moved = condition(&parameter.condition, &mut refuse);
            if let Some(moved) = moved {
                if moved.kind == ConditionKind::Path {
                    refuse(
                        "unsupported_parameter",
                        format!(
                            "{kind} does not move path {:?}: it is the plan the controller follows, not the scene",
                            moved.id
                        ),
                    );
                }
                provenance.push(Provenance {
                    parameter: id.into(),
                    target: "condition".into(),
                    id: moved.id.clone(),
                    element_id: Some(moved.source.element_id.clone()),
                    selector: moved.source.selector.clone(),
                });
            }
            let mut base_value = 0.0;
            if kind == "gap" {
                need("from", parameter.from.is_some(), &mut refuse);
                let from = condition(&parameter.from, &mut refuse);
                if let (Some(moved), Some(from), Some(axis)) = (moved, from, parameter.axis) {
                    for side in [moved, from] {
                        if side.kind == ConditionKind::Path {
                            refuse(
                                "unsupported_parameter",
                                format!("gap is measured between areas, not path {:?}", side.id),
                            );
                        }
                    }
                    let (a_low, a_high) = extent(
                        from.geometry
                            .as_ref()
                            .unwrap_or(&Geometry::Point { point: [0.0, 0.0] }),
                        axis,
                    );
                    let (b_low, b_high) = extent(
                        moved
                            .geometry
                            .as_ref()
                            .unwrap_or(&Geometry::Point { point: [0.0, 0.0] }),
                        axis,
                    );
                    if b_low >= a_high {
                        base_value = tidy(b_low - a_high);
                    } else if a_low >= b_high {
                        base_value = tidy(a_low - b_high);
                        direction = -1.0;
                    } else {
                        refuse(
                            "invalid_spec",
                            format!(
                                "{:?} and {:?} overlap along {}, so there is no gap between them to vary",
                                moved.id,
                                from.id,
                                axis.name()
                            ),
                        );
                    }
                    if moved.id == from.id {
                        refuse(
                            "invalid_spec",
                            "a gap needs two different conditions".into(),
                        );
                    }
                    provenance.push(Provenance {
                        parameter: id.into(),
                        target: "condition".into(),
                        id: from.id.clone(),
                        element_id: Some(from.source.element_id.clone()),
                        selector: from.source.selector.clone(),
                    });
                }
            }
            (frame_unit.to_string(), base_value)
        }
        "initial_offset" => {
            need("axis", parameter.axis.is_some(), &mut refuse);
            let initial = &base.scenario.initial;
            let at = initial.at.as_deref().and_then(|name| base.condition(name));
            provenance.push(Provenance {
                parameter: id.into(),
                target: "initial".into(),
                id: initial.at.clone().unwrap_or_else(|| "position".into()),
                element_id: at.map(|c| c.source.element_id.clone()),
                selector: at.and_then(|c| c.source.selector.clone()),
            });
            (frame_unit.to_string(), 0.0)
        }
        "sensor_dropout" | "sensor_noise" | "sensor_delay" => {
            need("channel", parameter.channel.is_some(), &mut refuse);
            let mut base_value = 0.0;
            let mut unit = match kind {
                "sensor_dropout" => "samples".to_string(),
                "sensor_delay" => "s".to_string(),
                _ => String::new(),
            };
            if let Some(name) = &parameter.channel {
                match base.channel(name) {
                    None => refuse(
                        "missing_channel",
                        format!("the base contract has no channel {name:?}"),
                    ),
                    Some(channel) if channel.direction != Direction::Sensor => {
                        refuse("invalid_spec", format!("{name:?} is not a sensor channel"))
                    }
                    Some(channel) => {
                        if kind == "sensor_noise" {
                            base_value = channel.noise.unwrap_or(0.0);
                            unit = channel.unit.clone();
                        }
                        provenance.push(Provenance {
                            parameter: id.into(),
                            target: "channel".into(),
                            id: channel.id.clone(),
                            element_id: None,
                            selector: None,
                        });
                    }
                }
            }
            if kind != "sensor_noise" {
                let event = event_id(id);
                if base.scenario.events.iter().any(|e| e.id == event) {
                    refuse(
                        "invalid_spec",
                        format!("the base contract already has an event {event:?}"),
                    );
                }
                if let Some(at) = parameter.at
                    && !(at.is_finite() && at >= 0.0)
                {
                    refuse("invalid_spec", "at must be zero or more seconds".into());
                }
            }
            (unit, base_value)
        }
        "controller_speed" => {
            provenance.push(Provenance {
                parameter: id.into(),
                target: "controller".into(),
                id: "scenario.controller.speed".into(),
                element_id: None,
                selector: None,
            });
            (format!("{frame_unit}/s"), base.scenario.controller.speed)
        }
        _ => {
            provenance.push(Provenance {
                parameter: id.into(),
                target: "run".into(),
                id: "run.seed".into(),
                element_id: None,
                selector: None,
            });
            ("1".to_string(), base.run.seed as f64)
        }
    };
    if let Some(given) = &parameter.unit
        && *given != unit
    {
        refuse(
            "unit_mismatch",
            format!(
                "{kind} values are in {unit} here (the frame is in {frame_unit}), not {given}; convert them, the generator does not"
            ),
        );
    }
    let is_integer = integer(kind);
    let [low, high] = parameter.range;
    let floor = match kind {
        "sensor_dropout" | "sensor_noise" | "sensor_delay" | "run_seed" => Some(0.0),
        _ => None,
    };
    if !(low.is_finite() && high.is_finite() && low <= high) {
        refuse(
            "invalid_spec",
            "range must be two finite numbers, the smaller first".into(),
        );
    } else {
        if let Some(floor) = floor
            && low < floor
        {
            refuse("invalid_spec", format!("a {kind} cannot be negative"));
        }
        if kind == "controller_speed" && low <= 0.0 {
            refuse("invalid_spec", "a speed must be positive".into());
        }
        if is_integer && (low.fract() != 0.0 || high.fract() != 0.0 || high > MAX_INTEGER) {
            refuse(
                "invalid_spec",
                format!("a {kind} range is whole numbers up to 2^53"),
            );
        }
    }
    let resolution = match parameter.resolution {
        Some(value) if !(value.is_finite() && value > 0.0) => {
            refuse("invalid_spec", "resolution must be positive".into());
            1.0
        }
        Some(value) if is_integer && value.fract() != 0.0 => {
            refuse(
                "invalid_spec",
                format!("a {kind} resolution is a whole number"),
            );
            1.0
        }
        Some(value) => value,
        None if is_integer => 1.0,
        None if high > low => tidy((high - low) / 1000.0).max(f64::MIN_POSITIVE),
        None => 1.0,
    };
    if high > low && (high - low) / resolution > 1e9 {
        refuse(
            "invalid_spec",
            "the range is more than 10^9 resolution steps".into(),
        );
    }
    let mut levels = match (&parameter.levels, parameter.steps) {
        (Some(_), Some(_)) => {
            refuse("invalid_spec", "give levels or steps, not both".into());
            Vec::new()
        }
        (Some(levels), None) => levels.clone(),
        (None, steps) => {
            let steps = steps.unwrap_or(5);
            if steps == 0 || steps > 10_000 {
                refuse("invalid_spec", "steps must be 1 to 10000".into());
                Vec::new()
            } else if steps == 1 || high <= low {
                vec![low]
            } else {
                (0..steps)
                    .map(|i| tidy(low + (high - low) * f64::from(i) / f64::from(steps - 1)))
                    .collect()
            }
        }
    };
    if is_integer {
        for level in &mut levels {
            *level = level.round();
        }
    }
    levels.dedup();
    for level in &levels {
        if !(level.is_finite() && *level >= low && *level <= high) {
            refuse(
                "invalid_spec",
                format!("level {level} is outside the range {low}..{high}"),
            );
        }
    }
    if parameter.levels.as_ref().is_some_and(Vec::is_empty) {
        refuse("invalid_spec", "levels is empty".into());
    }
    if !refusals.is_empty() {
        return Err(refusals);
    }
    Ok(Resolved {
        parameter: parameter.clone(),
        info: ParameterInfo {
            id: id.into(),
            kind: kind.into(),
            effect: effect(kind).into(),
            unit,
            base: tidy(base_value),
            range: parameter.range,
            levels,
            resolution,
            integer: is_integer,
        },
        provenance,
        direction,
    })
}

fn shift(geometry: &mut Geometry, axis: Axis, by: f64) {
    let index = axis.index();
    match geometry {
        Geometry::Polygon { points } | Geometry::Polyline { points } => {
            for point in points {
                point[index] += by;
            }
        }
        Geometry::Point { point } => point[index] += by,
    }
}

/// The base contract with every parameter set to its value. A parameter
/// at its base value leaves the contract as it is, so the case with every
/// value at its base is the base contract byte for byte.
pub(crate) fn make_contract(base: &Contract, parameters: &[Resolved], values: &[f64]) -> Contract {
    let mut contract = base.clone();
    for (resolved, &value) in parameters.iter().zip(values) {
        if value == resolved.base() {
            continue;
        }
        let parameter = &resolved.parameter;
        let delta = value - resolved.base();
        match parameter.kind.as_str() {
            "translate" | "gap" => {
                let by = if parameter.kind == "gap" {
                    delta * resolved.direction
                } else {
                    delta
                };
                if let (Some(name), Some(axis)) = (&parameter.condition, parameter.axis)
                    && let Some(condition) = contract.conditions.iter_mut().find(|c| &c.id == name)
                    && let Some(geometry) = &mut condition.geometry
                {
                    shift(geometry, axis, by);
                }
            }
            "initial_offset" => {
                if let Some(axis) = parameter.axis {
                    let mut point = start(&contract);
                    point[axis.index()] += delta;
                    contract.scenario.initial.at = None;
                    contract.scenario.initial.position = Some(point);
                }
            }
            "sensor_noise" => {
                if let Some(name) = &parameter.channel
                    && let Some(channel) = contract.channels.iter_mut().find(|c| &c.id == name)
                {
                    channel.noise = Some(value);
                }
            }
            "sensor_dropout" | "sensor_delay" => {
                let Some(channel) = parameter.channel.clone() else {
                    continue;
                };
                let action = if parameter.kind == "sensor_dropout" {
                    Action::SetSensor {
                        channel,
                        reading: Reading::Missing { missing: true },
                        samples: Some(value as u32),
                    }
                } else {
                    Action::DelayResponse {
                        channel,
                        delay: value,
                        samples: None,
                    }
                };
                contract.scenario.events.push(Event {
                    id: event_id(&parameter.id),
                    trigger: Trigger::At {
                        time: parameter.at.unwrap_or(0.0),
                    },
                    actions: vec![action],
                    priority: 0,
                });
            }
            "controller_speed" => contract.scenario.controller.speed = value,
            "run_seed" => contract.run.seed = value as u64,
            _ => {}
        }
    }
    contract
}

/// The differences between two JSON values, as JSON Pointers in document
/// order.
pub(crate) fn diff(from: &Value, to: &Value) -> Vec<Change> {
    let mut changes = Vec::new();
    walk("", from, to, &mut changes);
    changes
}

fn escape_pointer(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn walk(path: &str, from: &Value, to: &Value, changes: &mut Vec<Change>) {
    if from == to {
        return;
    }
    match (from, to) {
        (Value::Object(a), Value::Object(b)) => {
            let keys: std::collections::BTreeSet<&String> = a.keys().chain(b.keys()).collect();
            for key in keys {
                let here = format!("{path}/{}", escape_pointer(key));
                match (a.get(key), b.get(key)) {
                    (Some(x), Some(y)) => walk(&here, x, y, changes),
                    (x, y) => changes.push(Change {
                        path: here,
                        from: x.cloned(),
                        to: y.cloned(),
                    }),
                }
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            for index in 0..a.len().max(b.len()) {
                let here = format!("{path}/{index}");
                match (a.get(index), b.get(index)) {
                    (Some(x), Some(y)) => walk(&here, x, y, changes),
                    (x, y) => changes.push(Change {
                        path: here,
                        from: x.cloned(),
                        to: y.cloned(),
                    }),
                }
            }
        }
        _ => changes.push(Change {
            path: path.into(),
            from: Some(from.clone()),
            to: Some(to.clone()),
        }),
    }
}

fn segments(geometry: &Geometry) -> Vec<(Point, Point)> {
    match geometry {
        Geometry::Polygon { points } => (0..points.len())
            .map(|i| (points[i], points[(i + 1) % points.len()]))
            .collect(),
        Geometry::Polyline { points } => {
            if points.len() == 1 {
                vec![(points[0], points[0])]
            } else {
                points.windows(2).map(|w| (w[0], w[1])).collect()
            }
        }
        Geometry::Point { point } => vec![(*point, *point)],
    }
}

fn inside_polygon(geometry: &Geometry, point: Point) -> bool {
    match geometry {
        Geometry::Polygon { points } => point_in_polygon(point, points, 0.0),
        _ => false,
    }
}

/// The distance between two geometries: 0 when they touch or one is
/// inside the other.
pub(crate) fn geometry_distance(a: &Geometry, b: &Geometry) -> f64 {
    if a.points().iter().any(|p| inside_polygon(b, *p))
        || b.points().iter().any(|p| inside_polygon(a, *p))
    {
        return 0.0;
    }
    let (sa, sb) = (segments(a), segments(b));
    sa.iter()
        .flat_map(|&(p, q)| sb.iter().map(move |&(r, s)| segment_distance(p, q, r, s)))
        .fold(f64::INFINITY, f64::min)
}

fn cross(o: Point, a: Point, b: Point) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

fn properly_cross(a: Point, b: Point, c: Point, d: Point) -> bool {
    let d1 = cross(a, b, c);
    let d2 = cross(a, b, d);
    let d3 = cross(c, d, a);
    let d4 = cross(c, d, b);
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

/// Whether `inner` lies wholly in the polygon `outer`, its edge counting
/// as inside: every vertex inside and no edge crossing the boundary.
pub(crate) fn lies_inside(inner: &Geometry, outer: &Geometry) -> bool {
    if !inner.points().iter().all(|p| inside_polygon(outer, *p)) {
        return false;
    }
    let boundary = segments(outer);
    !segments(inner)
        .iter()
        .any(|&(p, q)| boundary.iter().any(|&(r, s)| properly_cross(p, q, r, s)))
}

/// Checks the constraints refer to bound conditions of a usable kind.
pub(crate) fn check_constraints(spec: &Spec, base: &Contract) -> Vec<Refusal> {
    let mut refusals = Vec::new();
    for constraint in &spec.constraints {
        let names: Vec<(&str, bool)> = match constraint {
            Constraint::Inside {
                condition, region, ..
            } => vec![(condition.as_str(), false), (region.as_str(), true)],
            Constraint::Clear {
                condition, of, min, ..
            } => {
                if !(min.is_finite() && *min >= 0.0) {
                    refusals.push(Refusal::new(
                        "invalid_spec",
                        Some(condition),
                        "a clear constraint's min must be zero or more",
                    ));
                }
                vec![(condition.as_str(), false), (of.as_str(), false)]
            }
        };
        for (name, area) in names {
            match base.condition(name).and_then(|c| c.geometry.as_ref()) {
                None => refusals.push(Refusal::new(
                    "missing_condition",
                    Some(name),
                    format!(
                        "a constraint names {name:?}, which the base contract does not have bound"
                    ),
                )),
                Some(geometry) if area && !matches!(geometry, Geometry::Polygon { .. }) => {
                    refusals.push(Refusal::new(
                        "invalid_spec",
                        Some(name),
                        format!("{name:?} is not an area, so nothing can lie inside it"),
                    ));
                }
                Some(_) => {}
            }
        }
    }
    refusals
}

/// The placement checks of a case's contract: violations that make it
/// invalid, and ones that exclude it.
pub(crate) fn placement(
    contract: &Contract,
    constraints: &[Constraint],
) -> (Vec<Refusal>, Vec<Refusal>) {
    let (mut invalid, mut excluded) = (Vec::new(), Vec::new());
    let geometry = |name: &str| contract.condition(name).and_then(|c| c.geometry.as_ref());
    for constraint in constraints {
        let violation = match constraint {
            Constraint::Inside {
                condition, region, ..
            } => match (geometry(condition), geometry(region)) {
                (Some(inner), Some(outer)) if !lies_inside(inner, outer) => Some(Refusal::new(
                    "constraint_inside",
                    Some(condition),
                    format!("{condition} does not lie inside {region}"),
                )),
                _ => None,
            },
            Constraint::Clear {
                condition, of, min, ..
            } => match (geometry(condition), geometry(of)) {
                (Some(a), Some(b)) => {
                    let distance = geometry_distance(a, b);
                    (distance < *min).then(|| {
                        Refusal::new(
                            "constraint_clear",
                            Some(condition),
                            format!(
                                "{condition} is {} {} from {of}, less than {min}",
                                tidy(distance),
                                contract.frame.unit.name()
                            ),
                        )
                    })
                }
                _ => None,
            },
        };
        if let Some(violation) = violation {
            match constraint.on_violation() {
                OnViolation::Invalid => invalid.push(violation),
                OnViolation::Exclude => excluded.push(violation),
            }
        }
    }
    // A scene in which the task is impossible by construction is not a
    // failure of the controller.
    let keep_outs: Vec<(&str, &Geometry)> = contract
        .conditions
        .iter()
        .filter(|c| c.kind == ConditionKind::KeepOut)
        .filter_map(|c| c.geometry.as_ref().map(|g| (c.id.as_str(), g)))
        .collect();
    let from = start(contract);
    for (name, area) in &keep_outs {
        if inside_polygon(area, from) {
            invalid.push(Refusal::new(
                "start_in_keep_out",
                Some(name),
                format!("the start position lies inside keep-out {name}"),
            ));
        }
    }
    for expectation in &contract.expectations {
        if let Expectation::Reach { target, .. } = expectation
            && let Some(point) = geometry(target).map(anchor)
        {
            for (name, area) in &keep_outs {
                if inside_polygon(area, point) {
                    invalid.push(Refusal::new(
                        "target_in_keep_out",
                        Some(name),
                        format!("target {target} lies inside keep-out {name}"),
                    ));
                }
            }
        }
    }
    let finite = contract
        .conditions
        .iter()
        .filter_map(|c| c.geometry.as_ref())
        .flat_map(Geometry::points)
        .all(|p| p[0].is_finite() && p[1].is_finite());
    if !finite {
        invalid.push(Refusal::new(
            "invalid_placement",
            None,
            "a varied condition has coordinates that are not finite",
        ));
    }
    (invalid, excluded)
}
