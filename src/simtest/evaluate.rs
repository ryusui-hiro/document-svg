//! Reading a trace in simulation order and judging it against a contract.

use std::collections::BTreeMap;

use super::adapter::boundaries;
use super::geometry::{anchor, distance_to, distance_to_polyline, segment_distance_to};
use super::model::{
    AssertionResult, Contract, Evidence, Expectation, FiredEvent, Geometry, Measured, Measurement,
    Moment, Point, Refusal, Reproducibility, RunStatus, RunSummary, SourceEvidence, Summary,
    TestResult, TraceChecks, TraceFrame, TraceHeader, TraceRecord, Verdict,
};
use super::{RESULT_FORMAT, TRACE_FORMAT, VERSION, contract_sha256};
use crate::sdk::manifest::sha256_hex;

/// A trace in simulation order: the last epoch only, repeats dropped.
#[derive(Clone, Debug)]
pub struct Trace {
    pub header: TraceHeader,
    pub records: Vec<TraceRecord>,
    pub checks: TraceChecks,
    /// SHA-256 of the trace's bytes.
    pub sha256: String,
}

const STAMP_KEYS: [&str; 6] = ["run_id", "stream", "epoch", "sequence", "step", "t"];

fn allowed_keys(kind: &str) -> Option<Vec<&'static str>> {
    let own: &[&str] = match kind {
        "header" => {
            return Some(vec![
                "record",
                "format",
                "version",
                "run_id",
                "contract_id",
                "contract_sha256",
                "seed",
                "clock",
                "frame",
                "adapter",
            ]);
        }
        "sample" => &["pose", "state", "readings", "command"],
        "event" => &["event", "action", "channel", "label"],
        "fault" => &["participant", "kind", "message"],
        "end" => &["status", "reason"],
        _ => return None,
    };
    let mut keys = vec!["record"];
    keys.extend(STAMP_KEYS);
    keys.extend(own);
    Some(keys)
}

/// Reads a trace (JSON Lines, header first) and puts its records in
/// simulation order: by `epoch`, then `sequence`, never by the order of the
/// lines. Only the last epoch (after the last restart) is kept; identical
/// repeats of a record are dropped and counted.
///
/// # Errors
///
/// `invalid_trace` when a line is not a record of this version, has fields
/// it should not have, belongs to another run, repeats a sequence number
/// with different content, or has a time that is not the virtual time of
/// its boundary.
pub fn read_trace(text: &str) -> Result<Trace, Vec<Refusal>> {
    let invalid = |line: usize, message: String| {
        vec![Refusal::new(
            "invalid_trace",
            Some(&format!("line {line}")),
            message,
        )]
    };
    if text.len() > super::MAX_DOCUMENT_BYTES {
        return Err(invalid(
            0,
            format!(
                "the trace is larger than {} bytes",
                super::MAX_DOCUMENT_BYTES
            ),
        ));
    }
    let mut header = None;
    let mut records = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        if line.trim().is_empty() {
            continue;
        }
        let value: serde_json::Value =
            serde_json::from_str(line).map_err(|error| invalid(number, error.to_string()))?;
        let kind = value["record"].as_str().unwrap_or_default().to_string();
        let Some(keys) = allowed_keys(&kind) else {
            return Err(invalid(
                number,
                format!("{:?} is not a record kind", value["record"]),
            ));
        };
        if let Some(object) = value.as_object()
            && let Some(extra) = object.keys().find(|key| !keys.contains(&key.as_str()))
        {
            return Err(invalid(
                number,
                format!("a {kind} record has no field {extra:?}"),
            ));
        }
        let record: TraceRecord =
            serde_json::from_value(value).map_err(|error| invalid(number, error.to_string()))?;
        match record {
            TraceRecord::Header(found) => {
                if header.is_some() || !records.is_empty() {
                    return Err(invalid(
                        number,
                        "the header must be the first line, and only once".into(),
                    ));
                }
                if found.format != TRACE_FORMAT || found.version != VERSION {
                    return Err(invalid(
                        number,
                        format!(
                            "this is not a {TRACE_FORMAT} {VERSION} trace but {} {}",
                            found.format, found.version
                        ),
                    ));
                }
                header = Some(*found);
            }
            other => {
                if header.is_none() {
                    return Err(invalid(number, "the first line must be the header".into()));
                }
                records.push((number, other));
            }
        }
    }
    let Some(header) = header else {
        return Err(invalid(0, "the trace is empty".into()));
    };
    let mut checks = TraceChecks {
        records: records.len(),
        ..TraceChecks::default()
    };
    for (number, record) in &records {
        let stamp = record.stamp().expect("non-header records have a stamp");
        if stamp.run_id != header.run_id {
            return Err(invalid(
                *number,
                format!(
                    "the record belongs to run {}, the trace to {}",
                    stamp.run_id, header.run_id
                ),
            ));
        }
    }
    let epoch = records
        .iter()
        .filter_map(|(_, r)| r.stamp().map(|s| s.epoch))
        .max()
        .unwrap_or(0);
    checks.epoch = epoch;
    let mut kept: BTreeMap<u64, (usize, TraceRecord)> = BTreeMap::new();
    let mut highest: Option<u64> = None;
    for (number, record) in records {
        let stamp = record.stamp().expect("non-header records have a stamp");
        if stamp.epoch != epoch {
            checks.discarded_epochs += 1;
            continue;
        }
        let sequence = stamp.sequence;
        if let Some(existing) = kept.get(&sequence) {
            if existing.1 == record {
                checks.duplicates += 1;
                continue;
            }
            return Err(invalid(
                number,
                format!(
                    "sequence {sequence} of epoch {epoch} is also line {} with other content",
                    existing.0
                ),
            ));
        }
        if highest.is_some_and(|h| sequence < h) {
            checks.reordered += 1;
        }
        highest = Some(highest.map_or(sequence, |h| h.max(sequence)));
        kept.insert(sequence, (number, record));
    }
    let step = header.clock.step;
    let mut last_step = 0;
    let mut ordered = Vec::with_capacity(kept.len());
    for (_, (number, record)) in kept {
        let stamp = record.stamp().expect("non-header records have a stamp");
        let expected = stamp.step as f64 * step;
        if !stamp.t.is_finite() || (stamp.t - expected).abs() > 1e-9 * expected.abs().max(1.0) {
            return Err(invalid(
                number,
                format!(
                    "t = {} is not the virtual time of step {} ({expected} s); host time is not read",
                    stamp.t, stamp.step
                ),
            ));
        }
        if stamp.step < last_step {
            return Err(invalid(
                number,
                format!(
                    "step {} comes after step {last_step} in sequence order",
                    stamp.step
                ),
            ));
        }
        last_step = stamp.step;
        ordered.push(record);
    }
    Ok(Trace {
        header,
        records: ordered,
        checks,
        sha256: sha256_hex(text.as_bytes()),
    })
}

/// Refusals when a trace was not made from this contract in its frame.
fn header_refusals(contract: &Contract, header: &TraceHeader) -> Vec<Refusal> {
    let mut refusals = Vec::new();
    let mut refuse = |code: &str, subject: &str, message: String| {
        refusals.push(Refusal::new(code, Some(subject), message));
    };
    if header.contract_id != contract.id {
        refuse(
            "trace_mismatch",
            "contract_id",
            format!(
                "the trace was made for contract {:?}, not {:?}",
                header.contract_id, contract.id
            ),
        );
    }
    let sha = contract_sha256(contract);
    if header.contract_sha256 != sha {
        refuse(
            "trace_mismatch",
            "contract_sha256",
            "the trace was made from another revision of the contract; run it again".into(),
        );
    }
    if header.seed != contract.run.seed {
        refuse(
            "trace_mismatch",
            "seed",
            format!(
                "the trace used seed {}, the contract says {}",
                header.seed, contract.run.seed
            ),
        );
    }
    if header.clock.kind != "virtual" {
        refuse(
            "unsupported_clock",
            "clock.kind",
            format!(
                "the trace's clock is {:?}; only virtual time is judged here, host time and hardware measurements are other kinds of result",
                header.clock.kind
            ),
        );
    }
    if header.clock.unit != "s" || header.clock.step != contract.run.clock.step {
        refuse(
            "trace_mismatch",
            "clock",
            format!(
                "the trace steps {} {}, the contract {} s",
                header.clock.step, header.clock.unit, contract.run.clock.step
            ),
        );
    }
    let frame = &contract.frame;
    if header.frame.unit != frame.unit.name() {
        refuse(
            "unit_mismatch",
            "frame.unit",
            format!(
                "the trace is in {}, the conditions in {}; lengths are not converted",
                header.frame.unit,
                frame.unit.name()
            ),
        );
    }
    if header.frame.id != frame.id || header.frame.y_axis != frame.y_axis.name() {
        refuse(
            "frame_mismatch",
            "frame",
            format!(
                "the trace is in frame {:?} with +y {}, the conditions in {:?} with +y {}",
                header.frame.id,
                header.frame.y_axis,
                frame.id,
                frame.y_axis.name()
            ),
        );
    }
    if let Some(wanted) = &frame.calibration
        && header.frame.calibration.as_ref() != Some(wanted)
    {
        refuse(
            "calibration_mismatch",
            "frame.calibration",
            format!(
                "the conditions assume calibration {} version {}; the trace records {}",
                wanted.id,
                wanted.version,
                header
                    .frame
                    .calibration
                    .as_ref()
                    .map(|c| format!("{} version {}", c.id, c.version))
                    .unwrap_or_else(|| "none".into())
            ),
        );
    }
    refusals
}

fn measurement(step: f64) -> Measurement {
    Measurement {
        clock: "virtual".into(),
        step,
        unit: "s".into(),
        host_time: false,
        hardware: false,
        note: "Times are virtual time at the clock step: not host time, and not a worst-case execution time on hardware.".into(),
    }
}

fn contract_frame(contract: &Contract) -> TraceFrame {
    TraceFrame {
        id: contract.frame.id.clone(),
        unit: contract.frame.unit.name().into(),
        y_axis: contract.frame.y_axis.name().into(),
        calibration: contract.frame.calibration.clone(),
    }
}

/// The result of a contract that was refused before running or judging.
pub(crate) fn refused(contract: &Contract, refusals: Vec<Refusal>) -> TestResult {
    TestResult {
        format: RESULT_FORMAT.into(),
        version: VERSION.into(),
        contract_id: contract.id.clone(),
        contract_sha256: contract_sha256(contract),
        source: contract.source.clone(),
        source_check: "not_checked".into(),
        frame: contract_frame(contract),
        run: RunSummary {
            run_id: None,
            status: RunStatus::Refused,
            reason: Some("refused before running; see refusals".into()),
            seed: contract.run.seed,
            steps: 0,
            end_time: 0.0,
            adapter: None,
            trace_sha256: None,
        },
        measurement: measurement(contract.run.clock.step),
        summary: Summary::default(),
        assertions: Vec::new(),
        events: Vec::new(),
        faults: Vec::new(),
        trace_checks: TraceChecks::default(),
        reproducibility: Reproducibility {
            replayable: false,
            requires: Vec::new(),
            limits: vec!["nothing ran".into()],
        },
        refusals,
    }
}

#[derive(Clone, Debug)]
struct Sample {
    step: u64,
    t: f64,
    sequence: u64,
    position: Point,
    state: String,
}

impl Sample {
    fn moment(&self) -> Moment {
        Moment {
            step: self.step,
            t: self.t,
            sequence: self.sequence,
            position: self.position,
        }
    }
}

struct Context<'a> {
    contract: &'a Contract,
    samples: Vec<Sample>,
    complete: bool,
    end_time: f64,
    events: &'a [FiredEvent],
    unit: &'a str,
}

impl Context<'_> {
    fn geometry(&self, id: &str) -> Option<&Geometry> {
        self.contract
            .condition(id)
            .and_then(|c| c.geometry.as_ref())
    }

    fn tolerance(&self, id: &str) -> f64 {
        self.contract
            .condition(id)
            .and_then(|c| c.tolerance)
            .unwrap_or(self.contract.run.tolerance)
    }

    fn sources(&self, ids: &[&str]) -> Vec<SourceEvidence> {
        ids.iter()
            .filter_map(|id| self.contract.condition(id))
            .map(|condition| SourceEvidence {
                condition: condition.id.clone(),
                element_id: condition.source.element_id.clone(),
                selector: condition.source.selector.clone(),
            })
            .collect()
    }

    fn distance(&self, value: f64) -> Measured {
        Measured {
            quantity: "distance".into(),
            value,
            unit: self.unit.into(),
        }
    }

    fn duration(value: f64) -> Measured {
        Measured {
            quantity: "time".into(),
            value,
            unit: "s".into(),
        }
    }

    fn stopped_at(&self) -> String {
        format!("the run stopped at {} s", num(self.end_time))
    }

    /// The first sample whose straight move from the previous one comes
    /// within `reach` of `geometry`, with that distance; and the closest.
    fn first_within(
        &self,
        geometry: &Geometry,
        reach: f64,
    ) -> (Option<Near<'_>>, Option<Near<'_>>) {
        let mut closest: Option<(&Sample, f64)> = None;
        let mut previous: Option<Point> = None;
        for sample in &self.samples {
            let distance = match previous {
                None => distance_to(geometry, sample.position),
                Some(from) => segment_distance_to(geometry, from, sample.position),
            };
            previous = Some(sample.position);
            if closest.is_none_or(|(_, best)| distance < best) {
                closest = Some((sample, distance));
            }
            if distance <= reach {
                return (Some((sample, distance)), closest);
            }
        }
        (None, closest)
    }

    fn judge(&self, expectation: &Expectation) -> AssertionResult {
        let (verdict, reason, evidence) = match expectation {
            Expectation::Reach {
                target,
                within,
                tolerance,
                ..
            } => {
                let sources = self.sources(&[target]);
                let Some(geometry) = self.geometry(target) else {
                    return unbound(expectation, sources);
                };
                let point = Geometry::Point {
                    point: anchor(geometry),
                };
                let reach = tolerance.unwrap_or_else(|| self.tolerance(target));
                self.timed(&point, reach, *within, sources, "reached", target)
            }
            Expectation::Enter { region, within, .. } => {
                let sources = self.sources(&[region]);
                let Some(geometry) = self.geometry(region) else {
                    return unbound(expectation, sources);
                };
                self.timed(
                    geometry,
                    self.tolerance(region),
                    *within,
                    sources,
                    "entered",
                    region,
                )
            }
            Expectation::Avoid {
                keep_out,
                clearance,
                ..
            } => {
                let sources = self.sources(&[keep_out]);
                let Some(geometry) = self.geometry(keep_out) else {
                    return unbound(expectation, sources);
                };
                let clearance = clearance.unwrap_or(0.0);
                let (hit, closest) = self.first_within(geometry, clearance);
                match hit {
                    Some((sample, distance)) => (
                        Verdict::Fail,
                        format!(
                            "came within {} {} of {keep_out} at {} s (clearance {})",
                            num(distance),
                            self.unit,
                            num(sample.t),
                            num(clearance)
                        ),
                        Evidence {
                            sources,
                            at: Some(sample.moment()),
                            measured: Some(self.distance(distance)),
                            events: Vec::new(),
                        },
                    ),
                    None => {
                        let evidence = Evidence {
                            sources,
                            at: closest.map(|(s, _)| s.moment()),
                            measured: closest.map(|(_, d)| self.distance(d)),
                            events: Vec::new(),
                        };
                        if self.complete {
                            (
                                Verdict::Pass,
                                format!("kept clear of {keep_out} for the whole run"),
                                evidence,
                            )
                        } else {
                            (
                                Verdict::Unknown,
                                format!(
                                    "kept clear of {keep_out} until {}, so the rest is not known",
                                    self.stopped_at()
                                ),
                                evidence,
                            )
                        }
                    }
                }
            }
            Expectation::StayWithin { region, .. } => {
                let sources = self.sources(&[region]);
                let Some(geometry) = self.geometry(region) else {
                    return unbound(expectation, sources);
                };
                let tolerance = self.tolerance(region);
                let outside = self
                    .samples
                    .iter()
                    .map(|s| (s, distance_to(geometry, s.position)))
                    .find(|(_, d)| *d > tolerance);
                match outside {
                    Some((sample, distance)) => (
                        Verdict::Fail,
                        format!(
                            "was {} {} outside {region} at {} s",
                            num(distance),
                            self.unit,
                            num(sample.t)
                        ),
                        Evidence {
                            sources,
                            at: Some(sample.moment()),
                            measured: Some(self.distance(distance)),
                            events: Vec::new(),
                        },
                    ),
                    None => {
                        let evidence = Evidence {
                            sources,
                            ..Evidence::default()
                        };
                        if self.complete {
                            (
                                Verdict::Pass,
                                format!("stayed within {region} at every boundary"),
                                evidence,
                            )
                        } else {
                            (
                                Verdict::Unknown,
                                format!("stayed within {region} until {}", self.stopped_at()),
                                evidence,
                            )
                        }
                    }
                }
            }
            Expectation::Follow {
                path, tolerance, ..
            } => {
                let sources = self.sources(&[path]);
                let Some(Geometry::Polyline { points }) = self.geometry(path) else {
                    return unbound(expectation, sources);
                };
                let mut worst: Option<(&Sample, f64)> = None;
                let mut first_over: Option<(&Sample, f64)> = None;
                for sample in &self.samples {
                    let deviation = distance_to_polyline(points, sample.position);
                    if worst.is_none_or(|(_, w)| deviation > w) {
                        worst = Some((sample, deviation));
                    }
                    if first_over.is_none() && deviation > *tolerance {
                        first_over = Some((sample, deviation));
                    }
                }
                let largest = worst.map_or(0.0, |(_, w)| w);
                match first_over {
                    Some((sample, deviation)) => (
                        Verdict::Fail,
                        format!(
                            "left {path} by {} {} at {} s, more than {}; the largest deviation was {}",
                            num(deviation),
                            self.unit,
                            num(sample.t),
                            num(*tolerance),
                            num(largest)
                        ),
                        Evidence {
                            sources,
                            at: Some(sample.moment()),
                            measured: Some(self.distance(largest)),
                            events: Vec::new(),
                        },
                    ),
                    None => {
                        let evidence = Evidence {
                            sources,
                            at: worst.map(|(s, _)| s.moment()),
                            measured: Some(self.distance(largest)),
                            events: Vec::new(),
                        };
                        if self.complete {
                            (
                                Verdict::Pass,
                                format!(
                                    "stayed within {} {} of {path}; the largest deviation was {}",
                                    num(*tolerance),
                                    self.unit,
                                    num(largest)
                                ),
                                evidence,
                            )
                        } else {
                            (
                                Verdict::Unknown,
                                format!(
                                    "stayed within {} of {path} until {}",
                                    num(*tolerance),
                                    self.stopped_at()
                                ),
                                evidence,
                            )
                        }
                    }
                }
            }
            Expectation::State {
                state,
                after,
                within,
                never,
                ..
            } => self.state(state, after.as_deref(), *within, *never),
        };
        AssertionResult {
            id: expectation.id().into(),
            kind: expectation.name().into(),
            verdict,
            reason,
            evidence,
        }
    }

    fn timed(
        &self,
        geometry: &Geometry,
        reach: f64,
        within: Option<f64>,
        sources: Vec<SourceEvidence>,
        verb: &str,
        name: &str,
    ) -> (Verdict, String, Evidence) {
        let eps = self.contract.run.clock.step * 1e-9;
        let (hit, closest) = self.first_within(geometry, reach);
        match hit {
            Some((sample, distance)) => {
                let evidence = Evidence {
                    sources,
                    at: Some(sample.moment()),
                    measured: Some(self.distance(distance)),
                    events: Vec::new(),
                };
                match within {
                    Some(limit) if sample.t > limit + eps => (
                        Verdict::Fail,
                        format!(
                            "{verb} {name} at {} s, later than {} s",
                            num(sample.t),
                            num(limit)
                        ),
                        evidence,
                    ),
                    _ => (
                        Verdict::Pass,
                        format!("{verb} {name} at {} s", num(sample.t)),
                        evidence,
                    ),
                }
            }
            None => {
                let evidence = Evidence {
                    sources,
                    at: closest.map(|(s, _)| s.moment()),
                    measured: closest.map(|(_, d)| self.distance(d)),
                    events: Vec::new(),
                };
                let closest_text = closest
                    .map(|(s, d)| {
                        format!(
                            "; the closest was {} {} at {} s",
                            num(d),
                            self.unit,
                            num(s.t)
                        )
                    })
                    .unwrap_or_default();
                let decided = self.complete || within.is_some_and(|w| self.end_time >= w - eps);
                if decided {
                    (
                        Verdict::Fail,
                        format!("never {verb} {name}{closest_text}"),
                        evidence,
                    )
                } else {
                    (
                        Verdict::Unknown,
                        format!(
                            "not {verb} {name} before {}{closest_text}",
                            self.stopped_at()
                        ),
                        evidence,
                    )
                }
            }
        }
    }

    fn state(
        &self,
        state: &str,
        after: Option<&str>,
        within: Option<f64>,
        never: bool,
    ) -> (Verdict, String, Evidence) {
        let eps = self.contract.run.clock.step * 1e-9;
        if never {
            return match self.samples.iter().find(|s| s.state == state) {
                Some(sample) => (
                    Verdict::Fail,
                    format!("the controller was in state {state} at {} s", num(sample.t)),
                    Evidence {
                        at: Some(sample.moment()),
                        ..Evidence::default()
                    },
                ),
                None if self.complete => (
                    Verdict::Pass,
                    format!("the controller was never in state {state}"),
                    Evidence::default(),
                ),
                None => (
                    Verdict::Unknown,
                    format!(
                        "the controller was not in state {state} until {}",
                        self.stopped_at()
                    ),
                    Evidence::default(),
                ),
            };
        }
        let start = match after {
            Some(event) => match self.events.iter().find(|e| e.event == event) {
                Some(fired) => Some((fired.t, vec![event.to_string()])),
                None => {
                    return (
                        Verdict::Unknown,
                        format!("event {event} never fired, so the window never opened"),
                        Evidence {
                            events: vec![event.to_string()],
                            ..Evidence::default()
                        },
                    );
                }
            },
            None => None,
        };
        let (from, events) = start.unwrap_or((0.0, Vec::new()));
        let found = self
            .samples
            .iter()
            .find(|s| s.t >= from - eps && s.state == state);
        match found {
            Some(sample) => {
                let delay = sample.t - from;
                let evidence = Evidence {
                    sources: Vec::new(),
                    at: Some(sample.moment()),
                    measured: Some(Self::duration(delay)),
                    events,
                };
                match within {
                    Some(limit) if delay > limit + eps => (
                        Verdict::Fail,
                        format!(
                            "the controller was in state {state} {} s after {}, later than {} s",
                            num(delay),
                            after.unwrap_or("the start"),
                            num(limit)
                        ),
                        evidence,
                    ),
                    _ => (
                        Verdict::Pass,
                        format!(
                            "the controller was in state {state} {} s after {} (virtual time)",
                            num(delay),
                            after.unwrap_or("the start")
                        ),
                        evidence,
                    ),
                }
            }
            None => {
                let evidence = Evidence {
                    events,
                    ..Evidence::default()
                };
                let decided =
                    self.complete || within.is_some_and(|w| self.end_time >= from + w - eps);
                if decided {
                    (
                        Verdict::Fail,
                        format!("the controller was never in state {state}"),
                        evidence,
                    )
                } else {
                    (
                        Verdict::Unknown,
                        format!(
                            "the controller was not in state {state} before {}",
                            self.stopped_at()
                        ),
                        evidence,
                    )
                }
            }
        }
    }
}

fn unbound(expectation: &Expectation, sources: Vec<SourceEvidence>) -> AssertionResult {
    AssertionResult {
        id: expectation.id().into(),
        kind: expectation.name().into(),
        verdict: Verdict::Unknown,
        reason: "a condition it needs has no geometry".into(),
        evidence: Evidence {
            sources,
            ..Evidence::default()
        },
    }
}

/// Judges a trace against the contract. A trace from another contract
/// revision, seed, clock, unit, frame or calibration is refused, and so is
/// a malformed one ([`read_trace`]); the result then lists the refusals and
/// judges nothing. Otherwise every expectation is judged pass, fail or
/// unknown with evidence pointing back at the SVG elements; a run that did
/// not complete leaves unknown whatever its trace does not settle.
#[must_use]
pub fn evaluate(contract: &Contract, trace: &str) -> TestResult {
    let mut refusals = super::preflight::validate(contract);
    let trace = match read_trace(trace) {
        Ok(trace) => Some(trace),
        Err(more) => {
            refusals.extend(more);
            None
        }
    };
    if let Some(trace) = &trace {
        refusals.extend(header_refusals(contract, &trace.header));
    }
    let Some(trace) = trace.filter(|_| refusals.is_empty()) else {
        return refused(contract, refusals);
    };
    judge(contract, &trace)
}

fn judge(contract: &Contract, trace: &Trace) -> TestResult {
    let mut samples = Vec::new();
    let mut events = Vec::new();
    let mut faults = Vec::new();
    let mut end = None;
    for record in &trace.records {
        match record {
            TraceRecord::Sample {
                stamp, pose, state, ..
            } => samples.push(Sample {
                step: stamp.step,
                t: stamp.t,
                sequence: stamp.sequence,
                position: [pose.x, pose.y],
                state: state.clone(),
            }),
            TraceRecord::Event {
                stamp,
                event,
                action,
                label,
                ..
            } => events.push(FiredEvent {
                event: event.clone(),
                action: action.clone(),
                step: stamp.step,
                t: stamp.t,
                sequence: stamp.sequence,
                position: [f64::NAN, f64::NAN],
                label: label.clone(),
            }),
            TraceRecord::Fault {
                stamp,
                participant,
                kind,
                message,
            } => faults.push(format!(
                "{} {kind} at {} s: {message}",
                participant.name(),
                stamp.t
            )),
            TraceRecord::End { status, reason, .. } => end = Some((*status, reason.clone())),
            TraceRecord::Header(_) => {}
        }
    }
    for event in &mut events {
        // Where the model was when the event fired: the sample of the same
        // boundary, or the last one before it.
        event.position = samples
            .iter()
            .rev()
            .find(|s| s.step <= event.step)
            .or(samples.first())
            .map_or([0.0, 0.0], |s| s.position);
    }
    let total = boundaries(contract.run.limits.duration, contract.run.clock.step);
    let last = samples.last().map_or(0, |s| s.step);
    let end_time = samples.last().map_or(0.0, |s| s.t);
    let (status, reason) = match end {
        None => (
            RunStatus::Partial,
            Some("the trace ends without an end record".to_string()),
        ),
        Some((RunStatus::Complete, _)) if last < total => (
            RunStatus::Partial,
            Some(format!(
                "the trace says complete but its last sample is step {last} of {total}"
            )),
        ),
        Some((RunStatus::Refused, reason)) => (RunStatus::Partial, reason),
        Some(other) => other,
    };
    let unit = contract.frame.unit.name();
    let context = Context {
        contract,
        samples,
        complete: status == RunStatus::Complete,
        end_time,
        events: &events,
        unit,
    };
    let assertions: Vec<AssertionResult> = contract
        .expectations
        .iter()
        .map(|expectation| context.judge(expectation))
        .collect();
    let mut summary = Summary::default();
    for assertion in &assertions {
        match assertion.verdict {
            Verdict::Pass => summary.pass += 1,
            Verdict::Fail => summary.fail += 1,
            Verdict::Unknown => summary.unknown += 1,
        }
    }
    let header = &trace.header;
    let mut limits = header.adapter.reproducibility_limits.clone();
    if !header.adapter.deterministic {
        limits.insert(
            0,
            "the adapter does not declare its runs deterministic, so a replay may differ".into(),
        );
    }
    TestResult {
        format: RESULT_FORMAT.into(),
        version: VERSION.into(),
        contract_id: contract.id.clone(),
        contract_sha256: header.contract_sha256.clone(),
        source: contract.source.clone(),
        source_check: "not_checked".into(),
        frame: header.frame.clone(),
        run: RunSummary {
            run_id: Some(header.run_id.clone()),
            status,
            reason,
            seed: header.seed,
            steps: last,
            end_time,
            adapter: Some(header.adapter.clone()),
            trace_sha256: Some(trace.sha256.clone()),
        },
        measurement: measurement(header.clock.step),
        summary,
        assertions,
        events,
        faults,
        trace_checks: trace.checks.clone(),
        reproducibility: Reproducibility {
            replayable: header.adapter.deterministic,
            requires: vec![
                format!("the same contract (sha256 {})", header.contract_sha256),
                format!("the same seed ({})", header.seed),
                format!(
                    "the same adapter ({} {})",
                    header.adapter.name, header.adapter.version
                ),
                format!("the same docsvg build ({})", env!("CARGO_PKG_VERSION")),
            ],
            limits,
        },
        refusals: Vec::new(),
    }
}

/// A sample and its distance from a condition.
type Near<'a> = (&'a Sample, f64);

/// A number for a message: at most four decimals, without trailing zeros.
fn num(value: f64) -> String {
    let text = format!("{value:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}
