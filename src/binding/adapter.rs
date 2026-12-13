//! The seams to the field: where observations come from and who carries
//! out re-observation requests. This crate ships a recorded adapter (an
//! observation JSONL stream) and fakes for tests and demonstrations; a
//! robot, a camera, a reading model or a historian is an adapter written
//! outside it. None of them is a dependency of the drawing core.

use std::collections::BTreeMap;

use super::model::{
    Evidence, Observation, ObservationSource as SourceInfo, Provenance, ReadStatus,
    ReobserveRequest, ReobserveResult, ResultStatus,
};

/// Most lines one observation stream may hold.
pub const MAX_OBSERVATIONS: usize = 1_000_000;

/// A line of a JSONL stream that could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineError {
    /// 1-based.
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for LineError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "line {}: {}", self.line, self.message)
    }
}

/// Reads JSON Lines: one value per line, blank lines skipped. Lines that do
/// not parse are returned as errors beside the values that did.
pub fn read_jsonl<T: serde::de::DeserializeOwned>(text: &str) -> (Vec<T>, Vec<LineError>) {
    let mut values = Vec::new();
    let mut errors = Vec::new();
    for (number, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if values.len() >= MAX_OBSERVATIONS {
            errors.push(LineError {
                line: number + 1,
                message: format!("more than {MAX_OBSERVATIONS} lines"),
            });
            break;
        }
        match serde_json::from_str(line) {
            Ok(value) => values.push(value),
            Err(problem) => errors.push(LineError {
                line: number + 1,
                message: problem.to_string(),
            }),
        }
    }
    (values, errors)
}

/// Writes values as JSON Lines.
#[must_use]
pub fn write_jsonl<T: serde::Serialize>(values: &[T]) -> String {
    let mut text = String::new();
    for value in values {
        if let Ok(line) = serde_json::to_string(value) {
            text.push_str(&line);
            text.push('\n');
        }
    }
    text
}

/// Something observations come from.
pub trait ObservationSource {
    /// The adapter's name, recorded in each observation's `source`.
    fn name(&self) -> &str;
    /// The observations that arrived since the last call, in arrival order.
    ///
    /// # Errors
    ///
    /// When the source cannot be read.
    fn poll(&mut self) -> Result<Vec<Observation>, String>;
}

/// Observations recorded earlier, replayed in the order they were
/// recorded: everything on the first poll, nothing after.
#[derive(Clone, Debug, Default)]
pub struct RecordedObservations {
    observations: Vec<Observation>,
    done: bool,
}

impl RecordedObservations {
    #[must_use]
    pub fn new(observations: Vec<Observation>) -> Self {
        Self {
            observations,
            done: false,
        }
    }

    /// Reads an observation JSONL stream.
    ///
    /// # Errors
    ///
    /// The lines that are not observations.
    pub fn from_jsonl(text: &str) -> Result<Self, Vec<LineError>> {
        let (observations, errors) = read_jsonl(text);
        if errors.is_empty() {
            Ok(Self::new(observations))
        } else {
            Err(errors)
        }
    }
}

impl ObservationSource for RecordedObservations {
    fn name(&self) -> &str {
        "recorded"
    }

    fn poll(&mut self) -> Result<Vec<Observation>, String> {
        if self.done {
            return Ok(Vec::new());
        }
        self.done = true;
        Ok(self.observations.clone())
    }
}

/// One reading a fake source or executor makes.
#[derive(Clone, Debug, PartialEq)]
pub struct FakeReading {
    pub equipment_id: String,
    pub point_id: String,
    pub value: Option<serde_json::Value>,
    pub unit: Option<String>,
    pub status: ReadStatus,
    pub provenance: Provenance,
    /// Seconds after the fake's start the reading was taken.
    pub observed_after: i64,
    /// Seconds between taking it and its arrival; may be large, so arrivals
    /// can come out of order.
    pub delay: i64,
}

/// A deterministic stand-in for a patrol: each poll gives the next batch of
/// scripted readings as observations with ids `fake-0001`, `fake-0002`, …,
/// times counted from a fixed start and a fixed picture name per
/// observation. No clock, randomness, network or model is involved.
#[derive(Clone, Debug)]
pub struct FakeObservationSource {
    site: String,
    start: chrono::DateTime<chrono::Utc>,
    batches: Vec<Vec<FakeReading>>,
    next_batch: usize,
    counter: usize,
}

impl FakeObservationSource {
    /// `start` is an RFC 3339 time.
    ///
    /// # Errors
    ///
    /// When `start` does not parse.
    pub fn new(site: &str, start: &str, batches: Vec<Vec<FakeReading>>) -> Result<Self, String> {
        let start = chrono::DateTime::parse_from_rfc3339(start)
            .map_err(|problem| format!("start {start:?}: {problem}"))?
            .with_timezone(&chrono::Utc);
        Ok(Self {
            site: site.into(),
            start,
            batches,
            next_batch: 0,
            counter: 0,
        })
    }

    fn observation(&mut self, reading: &FakeReading, request_id: Option<&str>) -> Observation {
        self.counter += 1;
        let id = format!("fake-{:04}", self.counter);
        let observed = self.start + chrono::Duration::seconds(reading.observed_after);
        let received = observed + chrono::Duration::seconds(reading.delay);
        let time = |at: chrono::DateTime<chrono::Utc>| {
            at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        };
        Observation {
            observation_id: id.clone(),
            site: Some(self.site.clone()),
            equipment_id: reading.equipment_id.clone(),
            point_id: reading.point_id.clone(),
            observed_at: Some(time(observed)),
            received_at: time(received),
            clock: super::model::ClockStatus::Synced,
            frame_id: Some("fake-map".into()),
            camera_id: Some("fake-camera".into()),
            calibration_revision: None,
            evidence: if reading.status == ReadStatus::NoImage
                || reading.provenance == Provenance::DeviceReported
            {
                Vec::new()
            } else {
                vec![Evidence {
                    kind: "image".into(),
                    uri: format!("fake://images/{id}.jpg"),
                    sha256: None,
                    media_type: Some("image/jpeg".into()),
                    start_seconds: None,
                    end_seconds: None,
                }]
            },
            value: reading.value.clone(),
            unit: reading.unit.clone(),
            status: reading.status,
            provenance: reading.provenance,
            confidence: None,
            source: Some(SourceInfo {
                adapter: "fake".into(),
                device: Some("fake-patrol".into()),
                model: None,
                run_id: None,
            }),
            request_id: request_id.map(str::to_string),
            notes: Vec::new(),
        }
    }
}

impl ObservationSource for FakeObservationSource {
    fn name(&self) -> &str {
        "fake"
    }

    fn poll(&mut self) -> Result<Vec<Observation>, String> {
        let Some(batch) = self.batches.get(self.next_batch).cloned() else {
            return Ok(Vec::new());
        };
        self.next_batch += 1;
        let mut observations: Vec<Observation> = batch
            .iter()
            .map(|reading| self.observation(reading, None))
            .collect();
        // A patrol hands them over as they arrive.
        observations.sort_by(|a, b| {
            a.received_at
                .cmp(&b.received_at)
                .then_with(|| a.observation_id.cmp(&b.observation_id))
        });
        Ok(observations)
    }
}

/// Something that carries out re-observation requests: a robot, a person
/// with a camera, a polling job. It observes; it is never asked to operate
/// equipment.
pub trait ReobserveExecutor {
    /// The kinds of observation it can make, such as `gauge-photo`.
    fn capabilities(&self) -> Vec<String>;
    /// Carries out one request and reports the result and the observations
    /// it made.
    fn execute(&mut self, request: &ReobserveRequest) -> (ReobserveResult, Vec<Observation>);
}

/// What a [`FakeExecutor`] does for a point.
#[derive(Clone, Debug, PartialEq)]
pub enum FakeOutcome {
    /// Observe and return this reading.
    Observe(FakeReading),
    /// Report this status with no observation.
    Fail(ResultStatus, String),
}

/// A deterministic executor for tests: it answers each request from a
/// table keyed by point id, refuses capabilities it was not given, and can
/// be told to report every result twice, as a flaky link would.
#[derive(Clone, Debug)]
pub struct FakeExecutor {
    source: FakeObservationSource,
    capabilities: Vec<String>,
    outcomes: BTreeMap<String, FakeOutcome>,
    /// Report every result twice.
    pub duplicate_results: bool,
    reports: usize,
}

impl FakeExecutor {
    /// # Errors
    ///
    /// When `start` does not parse.
    pub fn new(
        site: &str,
        start: &str,
        capabilities: Vec<String>,
        outcomes: BTreeMap<String, FakeOutcome>,
    ) -> Result<Self, String> {
        Ok(Self {
            source: FakeObservationSource::new(site, start, Vec::new())?,
            capabilities,
            outcomes,
            duplicate_results: false,
            reports: 0,
        })
    }

    /// Carries out every request and returns the results (each twice when
    /// `duplicate_results`) and the observations.
    pub fn run(
        &mut self,
        requests: &[&ReobserveRequest],
    ) -> (Vec<ReobserveResult>, Vec<Observation>) {
        let mut results = Vec::new();
        let mut observations = Vec::new();
        for request in requests {
            let (result, made) = self.execute(request);
            if self.duplicate_results {
                results.push(result.clone());
            }
            results.push(result);
            observations.extend(made);
        }
        (results, observations)
    }
}

impl ReobserveExecutor for FakeExecutor {
    fn capabilities(&self) -> Vec<String> {
        self.capabilities.clone()
    }

    fn execute(&mut self, request: &ReobserveRequest) -> (ReobserveResult, Vec<Observation>) {
        self.reports += 1;
        let result_id = format!("fake-result-{:04}", self.reports);
        let base = ReobserveResult {
            request_id: request.request_id.clone(),
            result_id: Some(result_id),
            status: ResultStatus::Completed,
            observation_ids: Vec::new(),
            reported_at: String::new(),
            binding_revision: Some(request.expected_binding_revision),
            reason: None,
            executor: Some("fake".into()),
        };
        let reported = |seconds: i64, source: &FakeObservationSource| {
            (source.start + chrono::Duration::seconds(seconds))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        };
        if let Some(needed) = &request.needed.capability
            && !self.capabilities.contains(needed)
        {
            return (
                ReobserveResult {
                    status: ResultStatus::CapabilityUnavailable,
                    reported_at: reported(0, &self.source),
                    reason: Some(format!("cannot make a {needed} observation")),
                    ..base
                },
                Vec::new(),
            );
        }
        match self.outcomes.get(&request.point_id).cloned() {
            Some(FakeOutcome::Observe(reading)) => {
                let observation = self.source.observation(&reading, Some(&request.request_id));
                let at = reading.observed_after + reading.delay;
                (
                    ReobserveResult {
                        observation_ids: vec![observation.observation_id.clone()],
                        reported_at: reported(at, &self.source),
                        ..base
                    },
                    vec![observation],
                )
            }
            Some(FakeOutcome::Fail(status, reason)) => (
                ReobserveResult {
                    status,
                    reported_at: reported(0, &self.source),
                    reason: Some(reason),
                    ..base
                },
                Vec::new(),
            ),
            None => (
                ReobserveResult {
                    status: ResultStatus::TargetNotFound,
                    reported_at: reported(0, &self.source),
                    reason: Some("the fake has no reading for this point".into()),
                    ..base
                },
                Vec::new(),
            ),
        }
    }
}
