//! Regression comparison of a candidate kernel with a baseline on the same
//! cases. Quality is judged first: a candidate that loses quality is
//! rejected whatever it saves.

use std::collections::BTreeMap;

use super::evaluate::{cost_value, quality_value};
use super::model::{
    ComparedSide, Comparison, CostMetric, Delta, KernelInfo, MeasuredDelta, MeasurementSet,
    Objective, Pair, QualityMetric, Refusal, Report, Row,
};
use super::{COMPARISON_FORMAT, VERSION};

fn pick<'r>(
    report: &'r Report,
    wanted: Option<&str>,
    side: &str,
) -> Result<&'r KernelInfo, Refusal> {
    let matches: Vec<&KernelInfo> = match wanted {
        None => report.kernels.iter().collect(),
        Some(text) => {
            let (id, version) = match text.split_once('@') {
                Some((id, version)) => (id, Some(version)),
                None => (text, None),
            };
            report
                .kernels
                .iter()
                .filter(|k| k.id == id && version.is_none_or(|v| v == k.version))
                .collect()
        }
    };
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(Refusal::new(
            "unknown_kernel",
            side,
            format!(
                "the {side} report has no kernel {}",
                wanted.unwrap_or("at all")
            ),
        )),
        _ => Err(Refusal::new(
            "unknown_kernel",
            side,
            format!("the {side} report has several kernels; name one as ID@VERSION"),
        )),
    }
}

/// Compares `candidate_kernel` of `candidate` with `base_kernel` of `base`
/// (each `ID@VERSION` or `ID`; may be left out when a report has one
/// kernel). Both reports may be the same.
///
/// # Errors
///
/// The refusals when the two sides are not comparable: other units, other
/// reference settings, another counter model, another revision of a case,
/// kernels of different families or no case in common.
pub fn compare(
    base: &Report,
    candidate: &Report,
    base_kernel: Option<&str>,
    candidate_kernel: Option<&str>,
) -> Result<Comparison, Vec<Refusal>> {
    let mut refusals = Vec::new();
    let base_info = pick(base, base_kernel, "base");
    let candidate_info = pick(candidate, candidate_kernel, "candidate");
    let (base_info, candidate_info) = match (base_info, candidate_info) {
        (Ok(b), Ok(c)) => (b, c),
        (b, c) => {
            refusals.extend(b.err());
            refusals.extend(c.err());
            return Err(refusals);
        }
    };
    if base.unit != candidate.unit {
        refusals.push(Refusal::new(
            "unit_mismatch",
            "unit",
            format!(
                "the base is in {}, the candidate in {}",
                base.unit, candidate.unit
            ),
        ));
    }
    if base.reference != candidate.reference {
        refusals.push(Refusal::new(
            "reference_mismatch",
            "reference",
            "the two reports were judged against different references; their qualities are not comparable",
        ));
    }
    if base.generator.counter_model != candidate.generator.counter_model {
        refusals.push(Refusal::new(
            "counter_model_mismatch",
            "generator.counter_model",
            format!(
                "abstract instructions follow {} in the base and {} in the candidate",
                base.generator.counter_model, candidate.generator.counter_model
            ),
        ));
    }
    if base_info.family != candidate_info.family {
        refusals.push(Refusal::new(
            "family_mismatch",
            "kernel",
            format!(
                "{} is a {} kernel, {} a {} kernel",
                base_info.id, base_info.family, candidate_info.id, candidate_info.family
            ),
        ));
    }
    let mut common = Vec::new();
    for case in &base.cases {
        if let Some(other) = candidate.cases.iter().find(|c| c.id == case.id) {
            if other.sha256 != case.sha256 || other.scale != case.scale {
                refusals.push(Refusal::new(
                    "case_revision_mismatch",
                    format!("cases.{}", case.id),
                    format!(
                        "case {:?} is revision {} at scale {} in the base and {} at scale {} in the candidate",
                        case.id, case.sha256, case.scale, other.sha256, other.scale
                    ),
                ));
            } else {
                common.push(case.id.clone());
            }
        }
    }
    if common.is_empty() && refusals.is_empty() {
        refusals.push(Refusal::new(
            "no_common_case",
            "cases",
            "the reports share no case",
        ));
    }
    if !refusals.is_empty() {
        return Err(refusals);
    }
    let objective = base_info.objective.clone();
    let names = |info: &KernelInfo| -> Vec<String> {
        info.parameters.iter().map(|p| p.name.clone()).collect()
    };
    let paired = names(base_info) == names(candidate_info);
    let rows_of = |report: &'_ Report, info: &KernelInfo, case: &str| -> Vec<Row> {
        report
            .rows
            .iter()
            .filter(|r| r.kernel == info.id && r.kernel_version == info.version && r.case == case)
            .cloned()
            .collect()
    };
    let mut pairs = Vec::new();
    let mut reasons = Vec::new();
    if base.acceptance != candidate.acceptance {
        reasons.push("the reports have different acceptance limits; the base's are used".into());
    }
    for case in &common {
        let base_rows = rows_of(base, base_info, case);
        let candidate_rows = rows_of(candidate, candidate_info, case);
        for b in &base_rows {
            let chosen = if paired {
                candidate_rows.iter().find(|c| {
                    c.parameters.len() == b.parameters.len()
                        && c.parameters.iter().all(|(k, v)| {
                            b.parameters
                                .get(k)
                                .is_some_and(|w| w.to_bits() == v.to_bits())
                        })
                })
            } else {
                // The cheapest candidate row at least as good as the base row.
                let base_quality = quality_value(&b.quality, objective.quality);
                candidate_rows
                    .iter()
                    .filter(|c| c.status == "ok" && c.acceptance.status != "fail")
                    .filter(|c| {
                        c.quality.topology_changes <= b.quality.topology_changes
                            && c.quality.non_finite <= b.quality.non_finite
                    })
                    .filter(|c| {
                        match (base_quality, quality_value(&c.quality, objective.quality)) {
                            (Some(bq), Some(cq)) => cq <= bq,
                            _ => false,
                        }
                    })
                    .filter_map(|c| cost_value(&c.cost.counters, objective.cost).map(|v| (v, c)))
                    .min_by(|(a, x), (b, y)| a.total_cmp(b).then(x.id.cmp(&y.id)))
                    .map(|(_, c)| c)
            };
            pairs.push(pair(base, candidate, b, chosen, &objective, paired));
        }
    }
    let verdicts: Vec<&str> = pairs.iter().map(|p| p.verdict.as_str()).collect();
    let rejecting = [
        "lower_quality",
        "faster_but_lower_quality",
        "fails_acceptance",
        "no_candidate_at_this_quality",
        "costlier",
        "unpaired",
    ];
    let status = if verdicts.iter().any(|v| rejecting.contains(v)) {
        for verdict in rejecting {
            let count = verdicts.iter().filter(|v| **v == verdict).count();
            if count > 0 {
                reasons.push(format!("{count} row(s) {}", describe(verdict)));
            }
        }
        "rejected"
    } else if verdicts.contains(&"improved") {
        reasons.push(format!(
            "{} row(s) cheaper at no loss of quality",
            verdicts.iter().filter(|v| **v == "improved").count()
        ));
        "accepted"
    } else {
        reasons.push("the same quality at the same cost".into());
        "no_change"
    };
    Ok(Comparison {
        format: COMPARISON_FORMAT.into(),
        version: VERSION.into(),
        base: side(base, base_info),
        candidate: side(candidate, candidate_info),
        mode: if paired { "paired" } else { "at_equal_quality" }.into(),
        status: status.into(),
        reasons,
        pairs,
    })
}

fn describe(verdict: &str) -> &'static str {
    match verdict {
        "lower_quality" => "lose output quality",
        "faster_but_lower_quality" => "are cheaper only by losing output quality",
        "fails_acceptance" => "fail the acceptance limits the base passes",
        "no_candidate_at_this_quality" => "have no candidate row as good as the base",
        "costlier" => "cost more at the same quality",
        _ => "have no candidate row at the same parameters",
    }
}

fn side(report: &Report, info: &KernelInfo) -> ComparedSide {
    ComparedSide {
        report_digest: report.digest.clone(),
        kernel: info.id.clone(),
        kernel_version: info.version.clone(),
        build_id: info.build_id.clone(),
    }
}

/// Whether `c` is worse than `b` in any quality measure (beyond rounding at
/// the reference's resolution).
/// With `only`, just that measure (and topology and finiteness) counts, for
/// kernels that trade one measure against another.
fn quality_worse(b: &Row, c: &Row, resolution: f64, only: Option<QualityMetric>) -> bool {
    if let Some(metric) = only {
        let worse = match (
            quality_value(&b.quality, metric),
            quality_value(&c.quality, metric),
        ) {
            (Some(x), Some(y)) => y > x + 1e-9 * x.abs().max(resolution),
            (Some(_), None) => true,
            _ => false,
        };
        return c.status != "ok"
            || worse
            || c.quality.topology_changes > b.quality.topology_changes
            || c.quality.non_finite > b.quality.non_finite;
    }
    let slack = |value: f64| 1e-9 * value.abs().max(resolution);
    let larger = |x: Option<f64>, y: Option<f64>| match (x, y) {
        (Some(x), Some(y)) => y > x + slack(x),
        (Some(_), None) => true,
        _ => false,
    };
    let iou_lower = match (b.quality.raster_iou, c.quality.raster_iou) {
        (Some(x), Some(y)) => y < x - 1e-12,
        (Some(_), None) => true,
        _ => false,
    };
    c.status != "ok"
        || larger(b.quality.hausdorff, c.quality.hausdorff)
        || larger(b.quality.area_error_ratio, c.quality.area_error_ratio)
        || larger(b.quality.length_error_ratio, c.quality.length_error_ratio)
        || iou_lower
        || c.quality.topology_changes > b.quality.topology_changes
        || c.quality.non_finite > b.quality.non_finite
}

fn delta(base: Option<f64>, candidate: Option<f64>) -> Delta {
    Delta {
        base,
        candidate,
        ratio: base
            .zip(candidate)
            .filter(|(b, _)| *b != 0.0)
            .map(|(b, c)| c / b),
    }
}

fn pair(
    base: &Report,
    candidate: &Report,
    b: &Row,
    c: Option<&Row>,
    objective: &Objective,
    paired: bool,
) -> Pair {
    let cost_metric = objective.cost;
    let Some(c) = c else {
        return Pair {
            case: b.case.clone(),
            base_row: b.id.clone(),
            candidate_row: None,
            verdict: if paired {
                "unpaired"
            } else {
                "no_candidate_at_this_quality"
            }
            .into(),
            quality: BTreeMap::new(),
            cost: BTreeMap::new(),
            measured: Vec::new(),
        };
    };
    let mut quality = BTreeMap::new();
    quality.insert(
        "hausdorff".into(),
        delta(b.quality.hausdorff, c.quality.hausdorff),
    );
    quality.insert(
        "area_error_ratio".into(),
        delta(b.quality.area_error_ratio, c.quality.area_error_ratio),
    );
    quality.insert(
        "length_error_ratio".into(),
        delta(b.quality.length_error_ratio, c.quality.length_error_ratio),
    );
    quality.insert(
        "raster_iou".into(),
        delta(b.quality.raster_iou, c.quality.raster_iou),
    );
    quality.insert(
        "topology_changes".into(),
        delta(
            Some(f64::from(b.quality.topology_changes)),
            Some(f64::from(c.quality.topology_changes)),
        ),
    );
    quality.insert(
        "point_count".into(),
        delta(
            Some(b.quality.point_count as f64),
            Some(c.quality.point_count as f64),
        ),
    );
    let mut cost = BTreeMap::new();
    for (name, metric) in [
        ("abstract_ops", CostMetric::AbstractOps),
        ("points_out", CostMetric::PointsOut),
        ("segments_out", CostMetric::SegmentsOut),
        ("bytes_out", CostMetric::BytesOut),
        ("pixels", CostMetric::Pixels),
    ] {
        cost.insert(
            name.to_string(),
            delta(
                cost_value(&b.cost.counters, metric),
                cost_value(&c.cost.counters, metric),
            ),
        );
    }
    cost.insert(
        "allocations".into(),
        delta(
            b.cost.counters.allocations.map(|v| v as f64),
            c.cost.counters.allocations.map(|v| v as f64),
        ),
    );
    let worse = quality_worse(
        b,
        c,
        base.reference.flatten_tolerance.value,
        (!paired).then_some(objective.quality),
    );
    let (bc, cc) = (
        cost_value(&b.cost.counters, cost_metric),
        cost_value(&c.cost.counters, cost_metric),
    );
    let cheaper = matches!((bc, cc), (Some(x), Some(y)) if y < x);
    let costlier =
        matches!((bc, cc), (Some(x), Some(y)) if y > x) || (bc.is_some() && cc.is_none());
    let verdict = if c.acceptance.status == "fail" && b.acceptance.status != "fail" {
        "fails_acceptance"
    } else if worse && cheaper {
        "faster_but_lower_quality"
    } else if worse {
        "lower_quality"
    } else if cheaper {
        "improved"
    } else if costlier {
        "costlier"
    } else {
        "unchanged"
    };
    Pair {
        case: b.case.clone(),
        base_row: b.id.clone(),
        candidate_row: Some(c.id.clone()),
        verdict: verdict.into(),
        quality,
        cost,
        measured: measured(base, candidate, &b.id, &c.id),
    }
}

/// External numbers of both rows, ranked only when they come from the same
/// kind of source on the same target, clock and tool.
fn measured(base: &Report, candidate: &Report, b: &str, c: &str) -> Vec<MeasuredDelta> {
    let mut out = Vec::new();
    for bs in &base.measurements {
        let Some(bm) = bs.rows.iter().find(|r| r.row == b) else {
            continue;
        };
        for cs in candidate.measurements.iter().filter(|s| s.kind == bs.kind) {
            let Some(cm) = cs.rows.iter().find(|r| r.row == c) else {
                continue;
            };
            for (name, bsum) in &bm.metrics {
                let Some(csum) = cm.metrics.get(name) else {
                    continue;
                };
                let mut reason = incomparable(bs, cs);
                if reason.is_none() && bsum.unit != csum.unit {
                    reason = Some(format!("{} against {}", bsum.unit, csum.unit));
                }
                if reason.is_none() && (bm.status != "ok" || cm.status != "ok") {
                    reason = Some(format!(
                        "the base rows are {} and the candidate's {}",
                        bm.status, cm.status
                    ));
                }
                let comparable = reason.is_none();
                out.push(MeasuredDelta {
                    kind: bs.kind.clone(),
                    metric: name.clone(),
                    comparable,
                    reason,
                    base_median: bsum.median,
                    candidate_median: csum.median,
                    ratio: if comparable {
                        bsum.median
                            .zip(csum.median)
                            .filter(|(x, _)| *x != 0.0)
                            .map(|(x, y)| y / x)
                    } else {
                        None
                    },
                    base_code_size_bytes: bs.code_size_bytes,
                    candidate_code_size_bytes: cs.code_size_bytes,
                });
            }
        }
    }
    out
}

fn incomparable(a: &MeasurementSet, b: &MeasurementSet) -> Option<String> {
    if a.status != "ok" || b.status != "ok" {
        return Some(format!(
            "{} against {}: {}",
            a.status,
            b.status,
            a.reason
                .clone()
                .or_else(|| b.reason.clone())
                .unwrap_or_default()
        ));
    }
    if a.target != b.target {
        return Some(format!(
            "measured on different targets ({} and {}, or other compiler, flags or threads)",
            a.target.cpu, b.target.cpu
        ));
    }
    if a.clock.as_ref().map(|c| &c.id) != b.clock.as_ref().map(|c| &c.id) {
        return Some("counted on different clocks".into());
    }
    if a.tool != b.tool {
        return Some("estimated by different tools or CPU models".into());
    }
    if a.instrument != b.instrument {
        return Some("measured with different instruments".into());
    }
    None
}
