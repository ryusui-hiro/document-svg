//! External measurements: a JSON Lines trace written by a harness outside
//! docsvg (hardware counters, an emulator, a static analyser such as
//! llvm-mca), checked against the report and attached to its rows.
//!
//! The first line is the header:
//!
//! ```json
//! {"record":"header","format":"document-svg/kernel-trace","version":"1.0",
//!  "kind":"measured","kernel":"flatten.adaptive","kernel_version":"1",
//!  "build_id":"fw-2f9c","target":{"cpu":"cortex-m4","isa":"thumbv7em"},
//!  "clock":{"id":"dwt-cyccnt","hz":168000000},"instrument":"DWT CYCCNT",
//!  "code_size_bytes":1184,"metrics":[{"name":"cycles","unit":"cycles"}]}
//! ```
//!
//! and every other line one sample of one report row:
//!
//! ```json
//! {"record":"sample","case":"circle","case_sha256":"…","parameters":{"tolerance":0.05},
//!  "iteration":0,"warmup":false,"status":"ok","values":{"cycles":18234}}
//! ```

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::sdk::manifest::sha256_hex;

use super::evaluate::row_id;
use super::model::{
    Attribution, Clock, ElementEstimate, MeasurementSet, MetricDecl, MetricSummary, Refusal,
    Report, RowMeasurement, Target, Tool,
};
use super::{TRACE_FORMAT, VERSION};

/// Units an external metric may be in. Values are kept in their unit;
/// nothing is converted.
pub const METRIC_UNITS: &[&str] = &["cycles", "instructions", "ns", "us", "ms", "bytes"];

/// Kinds of external numbers, kept apart.
pub const KINDS: &[&str] = &["measured", "virtual", "static_estimate"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    record: String,
    format: String,
    version: String,
    kind: String,
    kernel: String,
    kernel_version: String,
    build_id: String,
    #[serde(default)]
    plan_id: Option<String>,
    target: Target,
    #[serde(default)]
    clock: Option<Clock>,
    #[serde(default)]
    tool: Option<Tool>,
    #[serde(default)]
    instrument: Option<String>,
    #[serde(default)]
    code_size_bytes: Option<u64>,
    metrics: Vec<MetricDecl>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Sample {
    record: String,
    case: String,
    case_sha256: String,
    parameters: BTreeMap<String, f64>,
    iteration: u64,
    #[serde(default)]
    warmup: bool,
    status: String,
    #[serde(default)]
    values: BTreeMap<String, f64>,
}

/// What an import is checked against beyond the report.
#[derive(Clone, Debug, Default)]
pub struct ImportOptions {
    /// Refuse a trace of another build.
    pub expected_build: Option<String>,
}

/// Checks a trace against `report` and returns the report with the
/// measurements attached (and its digest renewed).
///
/// # Errors
///
/// The refusals: a malformed trace, a kernel, version, build, plan, case
/// revision or parameter point the report does not have, units that are not
/// known or differ from earlier imports, conflicting duplicate samples, or a
/// static estimate without its tool and CPU model. Nothing is attached then.
pub fn import_trace(
    report: &Report,
    trace: &str,
    options: &ImportOptions,
) -> Result<Report, Vec<Refusal>> {
    let mut refusals = Vec::new();
    let mut lines = trace
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty());
    let Some((_, first)) = lines.next() else {
        return Err(vec![Refusal::new(
            "invalid_trace",
            "line 1",
            "the trace is empty",
        )]);
    };
    let header: Header = match serde_json::from_str(first) {
        Ok(header) => header,
        Err(problem) => {
            return Err(vec![Refusal::new(
                "invalid_trace",
                "line 1",
                format!("the first line is not a trace header: {problem}"),
            )]);
        }
    };
    if header.record != "header" || header.format != TRACE_FORMAT || header.version != VERSION {
        refusals.push(Refusal::new(
            "invalid_trace",
            "line 1",
            format!(
                "the header must be record \"header\", format {TRACE_FORMAT:?}, version {VERSION:?}"
            ),
        ));
    }
    if !KINDS.contains(&header.kind.as_str()) {
        refusals.push(Refusal::new(
            "invalid_trace",
            "line 1.kind",
            format!("kind is one of {KINDS:?}, not {:?}", header.kind),
        ));
    }
    if header.target.cpu.trim().is_empty() {
        refusals.push(Refusal::new(
            "invalid_trace",
            "line 1.target.cpu",
            "name the CPU the numbers are for",
        ));
    }
    if let Some(plan) = &header.plan_id
        && *plan != report.plan_id
    {
        refusals.push(Refusal::new(
            "plan_mismatch",
            "line 1.plan_id",
            format!(
                "the trace is for plan {plan:?}, the report for {:?}",
                report.plan_id
            ),
        ));
    }
    match report.kernels.iter().find(|k| k.id == header.kernel) {
        None => refusals.push(Refusal::new(
            "unknown_kernel",
            "line 1.kernel",
            format!("the report has no kernel {:?}", header.kernel),
        )),
        Some(_)
            if !report
                .kernels
                .iter()
                .any(|k| k.id == header.kernel && k.version == header.kernel_version) =>
        {
            refusals.push(Refusal::new(
                "kernel_version_mismatch",
                "line 1.kernel_version",
                format!(
                    "the report has no version {:?} of {}",
                    header.kernel_version, header.kernel
                ),
            ));
        }
        Some(_) => {}
    }
    if let Some(expected) = &options.expected_build
        && *expected != header.build_id
    {
        refusals.push(Refusal::new(
            "build_mismatch",
            "line 1.build_id",
            format!(
                "the trace is of build {:?}, expected {expected:?}",
                header.build_id
            ),
        ));
    }
    for earlier in &report.measurements {
        if earlier.kernel == header.kernel
            && earlier.kernel_version == header.kernel_version
            && earlier.kind == header.kind
            && earlier.target == header.target
            && earlier.build_id != header.build_id
        {
            refusals.push(Refusal::new(
                "build_mismatch",
                "line 1.build_id",
                format!(
                    "the report already holds {} numbers of {}@{} on {} from build {:?}; build {:?} is not mixed in (compare two reports instead)",
                    header.kind,
                    header.kernel,
                    header.kernel_version,
                    header.target.cpu,
                    earlier.build_id,
                    header.build_id
                ),
            ));
        }
    }
    let mut units: BTreeMap<String, String> = BTreeMap::new();
    for (k, metric) in header.metrics.iter().enumerate() {
        if !METRIC_UNITS.contains(&metric.unit.as_str()) {
            refusals.push(Refusal::new(
                "unit_mismatch",
                format!("line 1.metrics[{k}].unit"),
                format!("{:?} is not one of {METRIC_UNITS:?}", metric.unit),
            ));
        }
        if units
            .insert(metric.name.clone(), metric.unit.clone())
            .is_some()
        {
            refusals.push(Refusal::new(
                "invalid_trace",
                format!("line 1.metrics[{k}]"),
                format!("metric {:?} is declared twice", metric.name),
            ));
        }
        if metric.unit == "cycles" && header.kind != "static_estimate" && header.clock.is_none() {
            refusals.push(Refusal::new(
                "invalid_trace",
                "line 1.clock",
                "cycles need the clock they were counted on (clock.id)",
            ));
        }
    }
    if header.metrics.is_empty() {
        refusals.push(Refusal::new(
            "invalid_trace",
            "line 1.metrics",
            "declare at least one metric",
        ));
    }
    let mut status = "ok".to_string();
    let mut reason = None;
    if header.kind == "static_estimate" {
        match &header.tool {
            Some(tool) if tool.cpu_model.is_some() && tool.model_supported.is_some() => {
                if tool.model_supported == Some(false) {
                    status = "unsupported".into();
                    reason = Some(format!(
                        "{} {} has no scheduling model for {}; no estimate is substituted from another CPU",
                        tool.name,
                        tool.version,
                        tool.cpu_model.clone().unwrap_or_default()
                    ));
                }
            }
            _ => refusals.push(Refusal::new(
                "invalid_trace",
                "line 1.tool",
                "a static estimate names its tool, version, cpu_model and whether model_supported",
            )),
        }
    }
    // Earlier imports fix the unit of a metric for a row.
    for earlier in &report.measurements {
        if earlier.kernel != header.kernel || earlier.kind != header.kind {
            continue;
        }
        for metric in &earlier.metrics {
            if let Some(unit) = units.get(&metric.name)
                && *unit != metric.unit
            {
                refusals.push(Refusal::new(
                    "unit_mismatch",
                    "line 1.metrics",
                    format!(
                        "{} is in {unit} here and in {} in an earlier {} import",
                        metric.name, metric.unit, header.kind
                    ),
                ));
            }
        }
    }
    let mut per_row: BTreeMap<String, BTreeMap<u64, Sample>> = BTreeMap::new();
    for (index, line) in lines {
        let at = format!("line {}", index + 1);
        let sample: Sample = match serde_json::from_str(line) {
            Ok(sample) => sample,
            Err(problem) => {
                refusals.push(Refusal::new("invalid_trace", at, problem.to_string()));
                continue;
            }
        };
        if sample.record != "sample" {
            refusals.push(Refusal::new(
                "invalid_trace",
                at,
                format!(
                    "record {:?} is not a sample (one header per trace)",
                    sample.record
                ),
            ));
            continue;
        }
        if !["ok", "failed", "timeout"].contains(&sample.status.as_str()) {
            refusals.push(Refusal::new(
                "invalid_trace",
                format!("{at}.status"),
                "status is ok, failed or timeout",
            ));
            continue;
        }
        let Some(case) = report.cases.iter().find(|c| c.id == sample.case) else {
            refusals.push(Refusal::new(
                "unknown_case",
                format!("{at}.case"),
                format!("the report has no case {:?}", sample.case),
            ));
            continue;
        };
        if !case.sha256.eq_ignore_ascii_case(&sample.case_sha256) {
            refusals.push(Refusal::new(
                "case_revision_mismatch",
                format!("{at}.case_sha256"),
                format!(
                    "the sample ran on revision {} of {:?}, the report on {}",
                    sample.case_sha256, sample.case, case.sha256
                ),
            ));
            continue;
        }
        let row = row_id(
            &header.kernel,
            &header.kernel_version,
            &sample.case,
            &sample.parameters,
        );
        if !report.rows.iter().any(|r| r.id == row) {
            refusals.push(Refusal::new(
                "parameters_mismatch",
                format!("{at}.parameters"),
                format!("the report has no row {row}"),
            ));
            continue;
        }
        for name in sample.values.keys() {
            if !units.contains_key(name) {
                refusals.push(Refusal::new(
                    "unit_mismatch",
                    format!("{at}.values.{name}"),
                    format!(
                        "metric {name:?} is not declared in the header, so its unit is unknown"
                    ),
                ));
            }
        }
        if sample.values.values().any(|v| !v.is_finite() || *v < 0.0) {
            refusals.push(Refusal::new(
                "invalid_trace",
                format!("{at}.values"),
                "values are finite numbers of 0 or more",
            ));
        }
        let samples = per_row.entry(row).or_default();
        match samples.get(&sample.iteration) {
            Some(existing) if *existing == sample => {}
            Some(_) => refusals.push(Refusal::new(
                "conflicting_duplicate",
                format!("{at}.iteration"),
                format!(
                    "iteration {} appears twice with other content",
                    sample.iteration
                ),
            )),
            None => {
                samples.insert(sample.iteration, sample);
            }
        }
    }
    if !refusals.is_empty() {
        return Err(refusals);
    }
    let minimum = if header.kind == "static_estimate" {
        1
    } else {
        u64::from(report.measurement.min_samples)
    };
    let mut rows = Vec::new();
    for (row, samples) in &per_row {
        let warmup = samples.values().filter(|s| s.warmup).count() as u64;
        let failed = samples
            .values()
            .filter(|s| !s.warmup && s.status == "failed")
            .count() as u64;
        let timeouts = samples
            .values()
            .filter(|s| !s.warmup && s.status == "timeout")
            .count() as u64;
        let good: Vec<&Sample> = samples
            .values()
            .filter(|s| !s.warmup && s.status == "ok")
            .collect();
        let mut metrics = BTreeMap::new();
        for (name, unit) in &units {
            let values: Vec<f64> = good
                .iter()
                .filter_map(|s| s.values.get(name).copied())
                .collect();
            metrics.insert(
                name.clone(),
                summarize(unit, values, report.measurement.outlier_mad),
            );
        }
        let count = metrics.values().map(|m| m.count).min().unwrap_or(0);
        let (row_status, row_reason) = if status != "ok" {
            (status.clone(), reason.clone())
        } else if count == 0 {
            (
                "failed".to_string(),
                Some(format!(
                    "no successful sample ({failed} failed, {timeouts} timed out)"
                )),
            )
        } else if count < minimum {
            (
                "insufficient".to_string(),
                Some(format!(
                    "{count} successful samples, the plan asks for {minimum}"
                )),
            )
        } else {
            ("ok".to_string(), None)
        };
        let (per_element, attribution) = attribute(report, row, &metrics);
        rows.push(RowMeasurement {
            row: row.clone(),
            status: row_status,
            reason: row_reason,
            warmup,
            failed,
            timeouts,
            metrics,
            per_element,
            attribution,
        });
    }
    let mut updated = report.clone();
    updated.measurements.push(MeasurementSet {
        kind: header.kind,
        trace_sha256: sha256_hex(trace.as_bytes()),
        kernel: header.kernel,
        kernel_version: header.kernel_version,
        build_id: header.build_id,
        target: header.target,
        clock: header.clock,
        tool: header.tool,
        instrument: header.instrument,
        code_size_bytes: header.code_size_bytes,
        metrics: header.metrics,
        status,
        reason,
        rows,
    });
    updated.digest = super::report_digest(&updated);
    Ok(updated)
}

fn summarize(unit: &str, samples: Vec<f64>, outlier_mad: f64) -> MetricSummary {
    let mut sorted = samples.clone();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    let median = (n > 0).then(|| {
        if n % 2 == 1 {
            sorted[n / 2]
        } else {
            (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
        }
    });
    let mad = median.map(|m| {
        let mut deviations: Vec<f64> = sorted.iter().map(|v| (v - m).abs()).collect();
        deviations.sort_by(f64::total_cmp);
        if n % 2 == 1 {
            deviations[n / 2]
        } else {
            (deviations[n / 2 - 1] + deviations[n / 2]) / 2.0
        }
    });
    let outliers = match (median, mad) {
        (Some(m), Some(mad)) => samples
            .iter()
            .enumerate()
            .filter(|(_, v)| {
                if mad > 0.0 {
                    (*v - m).abs() > outlier_mad * mad
                } else {
                    **v != m
                }
            })
            .map(|(k, _)| k)
            .collect(),
        _ => Vec::new(),
    };
    MetricSummary {
        unit: unit.into(),
        count: n as u64,
        min: sorted.first().copied(),
        median,
        // Nearest rank.
        p90: (n > 0).then(|| sorted[((0.9 * n as f64).ceil() as usize).clamp(1, n) - 1]),
        max: sorted.last().copied(),
        mad,
        outliers,
        samples,
    }
}

/// Splits a whole-call measurement over the row's elements by their share
/// of the counted work.
fn attribute(
    report: &Report,
    row: &str,
    metrics: &BTreeMap<String, MetricSummary>,
) -> (Vec<ElementEstimate>, Option<Attribution>) {
    let Some(row) = report.rows.iter().find(|r| r.id == row) else {
        return (Vec::new(), None);
    };
    let Some((name, metric)) = metrics.iter().next() else {
        return (Vec::new(), None);
    };
    let (Some(median), Some(min), Some(max)) = (metric.median, metric.min, metric.max) else {
        return (Vec::new(), None);
    };
    if row.cost.attribution != "exact" || row.cost.per_element.len() < 2 {
        return (Vec::new(), None);
    }
    let by_ops = row.cost.per_element.iter().all(|e| e.ops_total.is_some());
    let total: f64 = row
        .cost
        .per_element
        .iter()
        .map(|e| {
            if by_ops {
                e.ops_total.unwrap_or(0) as f64
            } else {
                e.points_out as f64
            }
        })
        .sum();
    if total <= 0.0 {
        return (Vec::new(), None);
    }
    let estimates = row
        .cost
        .per_element
        .iter()
        .map(|e| {
            let share = if by_ops {
                e.ops_total.unwrap_or(0) as f64
            } else {
                e.points_out as f64
            } / total;
            ElementEstimate {
                element: e.element.clone(),
                share,
                median: median * share,
                low: min * share,
                high: max * share,
            }
        })
        .collect();
    (
        estimates,
        Some(Attribution {
            method: if by_ops {
                "abstract_ops_share"
            } else {
                "points_out_share"
            }
            .into(),
            metric: name.clone(),
            note: "An estimate: the whole call was measured and split by each element's share of the counted work. Caches, branches, memory and fixed per-call overhead are not apportioned; low and high follow the measured minimum and maximum.".into(),
        }),
    )
}
