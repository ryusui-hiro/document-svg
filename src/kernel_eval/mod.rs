//! Output quality against instruction cost for small geometry kernels.
//!
//! A plan (`schemas/kernel-eval-1.0.schema.json`, [`Plan`]) names SVG cases
//! pinned to their revision (SHA-256), kernels with their version, the
//! values of their parameters to sweep (a flattening tolerance, a
//! simplification epsilon, a decimal precision, a raster pitch), the
//! reference every output is judged against and the quality a row must
//! reach. [`evaluate`] reads every case in the plan's physical unit, runs
//! every kernel at every parameter point and returns a [`Report`]:
//!
//! - **quality**, computed by docsvg against an independent reference (a
//!   de Casteljau flattening within the reference tolerance): Hausdorff
//!   distance and largest vertex deviation in the plan's unit, area and
//!   length error, point and segment counts, topology changes (a ring that
//!   collapses, flips or starts crossing itself, a subpath lost), raster IoU
//!   against the reference at the reference pitch, non-finite coordinates,
//!   per element so the worst ones are not averaged away;
//! - **cost**, counted deterministically by docsvg: points and segments in
//!   and out, bytes, pixels, and for instrumented kernels abstract
//!   instructions and Vec growth counted by a twin of the kernel whose
//!   output is checked bit for bit against the kernel's own on every run;
//! - the **Pareto front** of quality against cost per kernel family and
//!   case (and over all cases), with the cheapest row that passes.
//!
//! [`import_trace`] attaches numbers measured outside docsvg (hardware
//! counters, an emulator, or a static analyser such as llvm-mca) from a
//! documented JSON Lines trace, keeping `measured`, `virtual` and
//! `static_estimate` apart, every raw sample with its spread and outliers,
//! and refusing a trace of another kernel version, build, plan, case
//! revision or unit. [`compare`] judges a candidate kernel against a
//! baseline on the same cases: quality first, so a candidate that is
//! cheaper only by losing quality is rejected.
//!
//! The built-in kernels are code docsvg already runs: the fabrication
//! reader's adaptive flattening, the SVG reader's fixed-step Bézier
//! samplers, the work IR's flattening to a physical tolerance, the raster tracer's Douglas-Peucker simplification, the SVG
//! writer's path data compaction and the resvg renderer. Other kernels plug
//! in through [`Kernel`]. No CPU is measured here: abstract instructions
//! are not cycles, and the same plan gives the same report bytes with the
//! same build.

mod case;
mod chart;
mod compare;
mod evaluate;
mod import;
mod kernels;
mod model;
mod quality;
#[cfg(test)]
mod tests;

pub use case::{CaseElement, LoadedCase};
pub use chart::chart;
pub use compare::compare;
pub use evaluate::{
    MAX_CASES, MAX_ROWS, MAX_SWEEP_VALUES, evaluate, evaluate_with, load_cases, parse_plan,
    validate,
};
pub use import::{ImportOptions, KINDS, METRIC_UNITS, import_trace};
pub use kernels::{
    CompactPathData, ElementOutput, FlattenAdaptive, FlattenUniform, FlattenWorkIr, Kernel,
    KernelDescriptor, KernelInput, KernelOutput, KernelRun, RasterMask, RasterResvg, SimplifyRdp,
    builtin_build_id, builtin_kernels,
};
pub use model::*;

use crate::sdk::manifest::sha256_hex;

/// The `format` of a plan.
pub const PLAN_FORMAT: &str = "document-svg/kernel-eval-plan";
/// The `format` of a report.
pub const REPORT_FORMAT: &str = "document-svg/kernel-eval-report";
/// The `format` of a comparison.
pub const COMPARISON_FORMAT: &str = "document-svg/kernel-eval-comparison";
/// The `format` of an external measurement trace's header.
pub const TRACE_FORMAT: &str = "document-svg/kernel-trace";
/// The version of every document above.
pub const VERSION: &str = "1.0";
/// The abstract instruction model the counters follow.
pub const COUNTER_MODEL: &str = "docsvg-abstract-ops-1";
/// The JSON Schema of plans, reports, comparisons and trace lines.
pub const SCHEMA: &str = include_str!("../../schemas/kernel-eval-1.0.schema.json");
/// Largest plan, report or trace read, in bytes.
pub const MAX_DOCUMENT_BYTES: usize = 64 * 1024 * 1024;

/// SHA-256 of a report as docsvg writes it ([`to_json`]) with its
/// `digest` empty.
#[must_use]
pub fn report_digest(report: &Report) -> String {
    let mut copy = report.clone();
    copy.digest = String::new();
    sha256_hex(to_json(&copy).as_bytes())
}

/// A report or comparison as the JSON docsvg writes: pretty, with a final
/// newline. The same value gives the same bytes.
#[must_use]
pub fn to_json<T: serde::Serialize>(value: &T) -> String {
    let mut text = serde_json::to_string_pretty(value).unwrap_or_default();
    text.push('\n');
    text
}

/// Reads a report.
///
/// # Errors
///
/// A refusal when the text is not a report of this format and version, or
/// its digest does not match its content.
pub fn parse_report(text: &str) -> Result<Report, Refusal> {
    let report: Report = serde_json::from_str(text)
        .map_err(|problem| Refusal::new("invalid_report", "$", problem.to_string()))?;
    if report.format != REPORT_FORMAT || report.version != VERSION {
        return Err(Refusal::new(
            "invalid_report",
            "format",
            format!("not a {REPORT_FORMAT} {VERSION} document"),
        ));
    }
    // Checked on the bytes as written: numbers are not re-printed.
    let written = format!("\"digest\": \"{}\"", report.digest);
    let unchanged = text.rfind(&written).is_some_and(|at| {
        let blank = format!(
            "{}\"digest\": \"\"{}",
            &text[..at],
            &text[at + written.len()..]
        );
        sha256_hex(blank.as_bytes()) == report.digest
    });
    if !unchanged {
        return Err(Refusal::new(
            "invalid_report",
            "digest",
            "the report was changed after it was written (its digest does not match)",
        ));
    }
    Ok(report)
}

fn cell(value: Option<f64>) -> String {
    value.map_or_else(|| "-".into(), |v| format!("{v:.6}"))
}

/// The quality-versus-cost table of a report as aligned text, one row per
/// line, with the fronts and recommendations after it.
#[must_use]
pub fn table(report: &Report) -> String {
    let mut lines = vec![vec![
        "row".to_string(),
        "status".into(),
        "accept".into(),
        format!("hausdorff_{}", report.unit),
        "area_err".into(),
        "iou".into(),
        "topo".into(),
        "points".into(),
        "ops".into(),
        "bytes".into(),
        "pixels".into(),
    ]];
    for row in &report.rows {
        lines.push(vec![
            row.id.clone(),
            row.status.clone(),
            row.acceptance.status.clone(),
            cell(row.quality.hausdorff),
            cell(row.quality.area_error_ratio),
            cell(row.quality.raster_iou),
            row.quality.topology_changes.to_string(),
            row.quality.point_count.to_string(),
            row.cost
                .counters
                .ops
                .map_or_else(|| "-".into(), |ops| ops.total.to_string()),
            row.cost.counters.bytes_out.to_string(),
            row.cost.counters.pixels.to_string(),
        ]);
    }
    let widths: Vec<usize> = (0..lines[0].len())
        .map(|k| lines.iter().map(|line| line[k].len()).max().unwrap_or(0))
        .collect();
    let mut text = String::new();
    for line in &lines {
        let cells: Vec<String> = line
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        text.push_str(cells.join("  ").trim_end());
        text.push('\n');
    }
    for front in &report.fronts {
        let points: Vec<String> = front.points.iter().map(|p| p.rows.join("+")).collect();
        text.push_str(&format!(
            "front {} / {}: {}\n",
            front.family,
            front.case.as_deref().unwrap_or("all cases"),
            points.join(", ")
        ));
        text.push_str(&format!(
            "  recommended: {}\n",
            front
                .recommended
                .as_deref()
                .unwrap_or("none passes acceptance")
        ));
    }
    text
}
