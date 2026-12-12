//! The evaluator: checks a plan, runs every kernel at every parameter point
//! on every case, judges the output against the reference and builds the
//! quality-versus-cost table and its Pareto fronts.

use std::collections::{BTreeMap, BTreeSet};

use crate::fabrication::geometry::Point;
use crate::sdk::manifest::sha256_hex;

use super::case::{LoadedCase, load_case, millimetres_per, push_point};
use super::kernels::{Kernel, KernelDescriptor, KernelInput, KernelOutput, KernelRun};
use super::model::{
    Cost, CostMetric, ElementCost, ElementQuality, Front, FrontPoint, Generator, KernelInfo,
    Objective, Plan, Quality, QualityMetric, Refusal, Report, Row, Verdict,
};
use super::quality::{compare_subpath, mask_iou, raster_overlap};
use super::{COUNTER_MODEL, PLAN_FORMAT, REPORT_FORMAT, VERSION};

/// Most cases in a plan.
pub const MAX_CASES: usize = 64;
/// Most rows (kernel × case × parameter point) in a plan.
pub const MAX_ROWS: usize = 4096;
/// Most values in one sweep.
pub const MAX_SWEEP_VALUES: usize = 64;

/// Reads a plan.
///
/// # Errors
///
/// A refusal when the text is not a plan of this format and version.
pub fn parse_plan(text: &str) -> Result<Plan, Refusal> {
    let plan: Plan = serde_json::from_str(text)
        .map_err(|problem| Refusal::new("invalid_plan", "$", problem.to_string()))?;
    if plan.format != PLAN_FORMAT {
        return Err(Refusal::new(
            "invalid_plan",
            "format",
            format!("format is {:?}, not {PLAN_FORMAT:?}", plan.format),
        ));
    }
    if plan.version != VERSION {
        return Err(Refusal::new(
            "invalid_plan",
            "version",
            format!("version {:?} is not {VERSION:?}", plan.version),
        ));
    }
    Ok(plan)
}

/// The kernels of `kernels` a plan asks for, in plan order, or the reasons
/// it cannot run, without reading any case.
pub fn validate<'k>(
    plan: &Plan,
    kernels: &'k [Box<dyn Kernel>],
) -> Result<Vec<(&'k dyn Kernel, KernelDescriptor)>, Vec<Refusal>> {
    let mut refusals = Vec::new();
    let unit = plan.unit.as_str();
    if millimetres_per(unit).is_none() {
        refusals.push(Refusal::new(
            "unsupported_unit",
            "unit",
            format!("the plan's unit {unit:?} is not mm, cm, m or in"),
        ));
    }
    let length = |refusals: &mut Vec<Refusal>, at: &str, value: f64, quantity_unit: &str| {
        if quantity_unit != unit {
            refusals.push(Refusal::new(
                "unit_mismatch",
                format!("{at}.unit"),
                format!(
                    "{quantity_unit:?} is not the plan's unit {unit:?}; lengths are not converted"
                ),
            ));
        }
        if !(value.is_finite() && value > 0.0) {
            refusals.push(Refusal::new(
                "invalid_plan",
                format!("{at}.value"),
                "must be a positive length",
            ));
        }
    };
    length(
        &mut refusals,
        "reference.flatten_tolerance",
        plan.reference.flatten_tolerance.value,
        &plan.reference.flatten_tolerance.unit,
    );
    length(
        &mut refusals,
        "reference.raster_pitch",
        plan.reference.raster_pitch.value,
        &plan.reference.raster_pitch.unit,
    );
    if let Some(limit) = &plan.acceptance.max_hausdorff {
        length(
            &mut refusals,
            "acceptance.max_hausdorff",
            limit.value,
            &limit.unit,
        );
    }
    for (name, value) in [
        ("max_area_error_ratio", plan.acceptance.max_area_error_ratio),
        (
            "max_length_error_ratio",
            plan.acceptance.max_length_error_ratio,
        ),
    ] {
        if value.is_some_and(|v| !(v.is_finite() && v >= 0.0)) {
            refusals.push(Refusal::new(
                "invalid_plan",
                format!("acceptance.{name}"),
                "must be 0 or more",
            ));
        }
    }
    if plan
        .acceptance
        .min_raster_iou
        .is_some_and(|v| !(0.0..=1.0).contains(&v))
    {
        refusals.push(Refusal::new(
            "invalid_plan",
            "acceptance.min_raster_iou",
            "must be from 0 to 1",
        ));
    }
    if plan.measurement.min_samples == 0
        || !(plan.measurement.outlier_mad.is_finite() && plan.measurement.outlier_mad > 0.0)
    {
        refusals.push(Refusal::new(
            "invalid_plan",
            "measurement",
            "min_samples must be 1 or more and outlier_mad positive",
        ));
    }
    if plan.cases.is_empty() || plan.cases.len() > MAX_CASES {
        refusals.push(Refusal::new(
            "limit_exceeded",
            "cases",
            format!("a plan has 1 to {MAX_CASES} cases"),
        ));
    }
    let mut seen = BTreeSet::new();
    for (k, case) in plan.cases.iter().enumerate() {
        let at = format!("cases[{k}]");
        if case.id.is_empty() || !seen.insert(case.id.clone()) {
            refusals.push(Refusal::new(
                "invalid_plan",
                format!("{at}.id"),
                format!("case id {:?} is empty or used twice", case.id),
            ));
        }
        if case.svg.is_some() == case.svg_inline.is_some() {
            refusals.push(Refusal::new(
                "invalid_plan",
                at,
                "give either svg (a file) or svg_inline",
            ));
        }
    }
    let mut chosen = Vec::new();
    let mut seen = BTreeSet::new();
    let mut rows = 0usize;
    let available: Vec<(&dyn Kernel, KernelDescriptor)> = kernels
        .iter()
        .map(|kernel| (kernel.as_ref(), kernel.descriptor()))
        .collect();
    for (k, spec) in plan.kernels.iter().enumerate() {
        let at = format!("kernels[{k}]");
        if !seen.insert((spec.id.clone(), spec.version.clone())) {
            refusals.push(Refusal::new(
                "invalid_plan",
                at.clone(),
                format!("kernel {}@{} is listed twice", spec.id, spec.version),
            ));
            continue;
        }
        let Some((kernel, descriptor)) = available
            .iter()
            .find(|(_, d)| d.id == spec.id && d.version == spec.version)
        else {
            let versions: Vec<String> = available
                .iter()
                .filter(|(_, d)| d.id == spec.id)
                .map(|(_, d)| d.version.clone())
                .collect();
            if versions.is_empty() {
                refusals.push(Refusal::new(
                    "unknown_kernel",
                    format!("{at}.id"),
                    format!(
                        "no kernel {:?} here; `docsvg kernel-eval kernels` lists them",
                        spec.id
                    ),
                ));
            } else {
                refusals.push(Refusal::new(
                    "kernel_version_mismatch",
                    format!("{at}.version"),
                    format!(
                        "{} is version {} here, not {}",
                        spec.id,
                        versions.join(", "),
                        spec.version
                    ),
                ));
            }
            continue;
        };
        if let Some(expected) = &spec.expected_build
            && *expected != descriptor.build_id
        {
            refusals.push(Refusal::new(
                "build_mismatch",
                format!("{at}.expected_build"),
                format!(
                    "the plan was written for build {expected}, this is {}",
                    descriptor.build_id
                ),
            ));
        }
        let mut points = 1usize;
        for name in spec.sweep.keys() {
            if !descriptor.parameters.iter().any(|p| p.name == *name) {
                refusals.push(Refusal::new(
                    "unknown_parameter",
                    format!("{at}.sweep.{name}"),
                    format!("{} takes no parameter {name:?}", spec.id),
                ));
            }
        }
        for parameter in &descriptor.parameters {
            let pat = format!("{at}.sweep.{}", parameter.name);
            let Some(sweep) = spec.sweep.get(&parameter.name) else {
                refusals.push(Refusal::new(
                    "missing_parameter",
                    pat,
                    format!("{} needs values for {:?}", spec.id, parameter.name),
                ));
                continue;
            };
            let unit_ok = match parameter.kind.as_str() {
                "length" => sweep.unit.as_deref() == Some(unit),
                _ => sweep.unit.as_deref().is_none_or(|u| u == "count"),
            };
            if !unit_ok {
                refusals.push(Refusal::new(
                    "unit_mismatch",
                    format!("{pat}.unit"),
                    format!(
                        "{} is a {} and must be in {}, not {:?}",
                        parameter.name,
                        parameter.kind,
                        if parameter.kind == "length" {
                            unit
                        } else {
                            "count"
                        },
                        sweep.unit
                    ),
                ));
            }
            if sweep.values.is_empty() || sweep.values.len() > MAX_SWEEP_VALUES {
                refusals.push(Refusal::new(
                    "limit_exceeded",
                    format!("{pat}.values"),
                    format!("a sweep has 1 to {MAX_SWEEP_VALUES} values"),
                ));
            }
            let distinct: BTreeSet<u64> = sweep.values.iter().map(|v| v.to_bits()).collect();
            if distinct.len() != sweep.values.len() {
                refusals.push(Refusal::new(
                    "invalid_plan",
                    format!("{pat}.values"),
                    "a value is listed twice",
                ));
            }
            points = points.saturating_mul(sweep.values.len().max(1));
        }
        rows = rows.saturating_add(points.saturating_mul(plan.cases.len()));
        chosen.push((*kernel, descriptor.clone()));
    }
    if plan.kernels.is_empty() {
        refusals.push(Refusal::new(
            "invalid_plan",
            "kernels",
            "name at least one kernel",
        ));
    }
    if rows > MAX_ROWS {
        refusals.push(Refusal::new(
            "limit_exceeded",
            "kernels",
            format!("{rows} rows is more than {MAX_ROWS}"),
        ));
    }
    let families: BTreeSet<&str> = chosen.iter().map(|(_, d)| d.family.as_str()).collect();
    for family in plan.objectives.keys() {
        if !families.contains(family.as_str()) {
            refusals.push(Refusal::new(
                "invalid_plan",
                format!("objectives.{family}"),
                format!("no kernel of the plan is in family {family:?}"),
            ));
        }
    }
    if refusals.is_empty() {
        Ok(chosen)
    } else {
        Err(refusals)
    }
}

/// Reads every case of a plan with `read` (given the case's `svg` path as
/// written) and the reference geometry.
///
/// # Errors
///
/// The refusals: stale or unreadable cases, unknown elements, unit
/// mismatches.
pub fn load_cases(
    plan: &Plan,
    read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<Vec<LoadedCase>, Vec<Refusal>> {
    let mut refusals = Vec::new();
    let mut cases = Vec::new();
    for (k, spec) in plan.cases.iter().enumerate() {
        let at = format!("cases[{k}]");
        let bytes = match (&spec.svg, &spec.svg_inline) {
            (Some(path), _) => match read(path) {
                Ok(bytes) => bytes,
                Err(problem) => {
                    refusals.push(Refusal::new(
                        "unreadable_case",
                        format!("{at}.svg"),
                        format!("case {:?}: {problem}", spec.id),
                    ));
                    continue;
                }
            },
            (None, Some(text)) => text.as_bytes().to_vec(),
            (None, None) => continue,
        };
        match load_case(
            spec,
            &at,
            bytes,
            &plan.unit,
            plan.reference.flatten_tolerance.value,
        ) {
            Ok(case) => cases.push(case),
            Err(found) => refusals.extend(found),
        }
    }
    if refusals.is_empty() {
        Ok(cases)
    } else {
        Err(refusals)
    }
}

/// Runs a plan whose text is `plan_text` on `kernels`, reading case files
/// with `read`.
///
/// # Errors
///
/// The refusals, when the plan, a case or a kernel does not fit; nothing
/// runs then.
pub fn evaluate_with(
    plan_text: &str,
    read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    kernels: &[Box<dyn Kernel>],
) -> Result<Report, Vec<Refusal>> {
    let plan = parse_plan(plan_text).map_err(|refusal| vec![refusal])?;
    let chosen = validate(&plan, kernels)?;
    let cases = load_cases(&plan, read)?;
    Ok(build_report(
        &plan,
        &sha256_hex(plan_text.as_bytes()),
        &chosen,
        &cases,
    ))
}

/// Runs a plan file's text with the built-in kernels, reading case files
/// relative to `base`.
///
/// # Errors
///
/// As [`evaluate_with`].
pub fn evaluate(plan_text: &str, base: &std::path::Path) -> Result<Report, Vec<Refusal>> {
    let read = |path: &str| -> Result<Vec<u8>, String> {
        let full = base.join(path);
        let size = std::fs::metadata(&full)
            .map_err(|problem| format!("{}: {problem}", full.display()))?
            .len();
        if size > crate::fabrication::MAX_SOURCE_BYTES {
            return Err(format!("{} is too large", full.display()));
        }
        std::fs::read(&full).map_err(|problem| format!("{}: {problem}", full.display()))
    };
    evaluate_with(plan_text, &read, &super::builtin_kernels())
}

fn parameter_points(
    spec_sweep: &BTreeMap<String, super::model::Sweep>,
) -> Vec<BTreeMap<String, f64>> {
    let mut points = vec![BTreeMap::new()];
    for (name, sweep) in spec_sweep {
        let mut next = Vec::new();
        for point in &points {
            for value in &sweep.values {
                let mut extended = point.clone();
                extended.insert(name.clone(), *value);
                next.push(extended);
            }
        }
        points = next;
    }
    points
}

pub(crate) fn row_id(
    kernel: &str,
    version: &str,
    case: &str,
    parameters: &BTreeMap<String, f64>,
) -> String {
    let point: Vec<String> = parameters
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    format!("{kernel}@{version}/{case}/{}", point.join(","))
}

fn build_report(
    plan: &Plan,
    plan_sha256: &str,
    chosen: &[(&dyn Kernel, KernelDescriptor)],
    cases: &[LoadedCase],
) -> Report {
    let objective_of = |descriptor: &KernelDescriptor| -> Objective {
        plan.objectives
            .get(&descriptor.family)
            .cloned()
            .or_else(|| {
                chosen
                    .iter()
                    .find(|(_, d)| d.family == descriptor.family)
                    .map(|(_, d)| d.objective.clone())
            })
            .unwrap_or_else(|| descriptor.objective.clone())
    };
    let mut rows = Vec::new();
    let mut not_verified = vec![
        "No cycle, instruction or time measurement was made on any CPU: abstract instructions are counted by instrumented twins and are not cycles. External measurements are imported separately (`docsvg kernel-eval import`).".to_string(),
        format!(
            "The reference flattens curves by de Casteljau subdivision within {} {}; deviations below it are not resolved.",
            plan.reference.flatten_tolerance.value, plan.unit
        ),
    ];
    let mut twin_failures = BTreeSet::new();
    for (kernel, descriptor) in chosen {
        let spec = plan
            .kernels
            .iter()
            .find(|k| k.id == descriptor.id && k.version == descriptor.version)
            .expect("chosen kernels come from the plan");
        let objective = objective_of(descriptor);
        for case in cases {
            for parameters in parameter_points(&spec.sweep) {
                let input = KernelInput {
                    case,
                    reference_tolerance: plan.reference.flatten_tolerance.value,
                    raster_pitch: plan.reference.raster_pitch.value,
                };
                let row = judge(
                    plan,
                    descriptor,
                    &objective,
                    case,
                    &parameters,
                    kernel.run(&input, &parameters),
                );
                if row.cost.twin_verified == Some(false) {
                    twin_failures.insert(format!("{}@{}", descriptor.id, descriptor.version));
                }
                rows.push(row);
            }
        }
    }
    for kernel in twin_failures {
        not_verified.push(format!(
            "The instrumented twin of {kernel} disagreed with the kernel in some rows; their abstract instruction counts are left out."
        ));
    }
    if chosen.iter().any(|(_, d)| d.counters == "io_only") {
        not_verified.push(
            "Kernels marked io_only are not instrumented: only their inputs and outputs are counted."
                .into(),
        );
    }
    let mut families: Vec<(String, Objective)> = Vec::new();
    for (_, descriptor) in chosen {
        if !families.iter().any(|(f, _)| *f == descriptor.family) {
            families.push((descriptor.family.clone(), objective_of(descriptor)));
        }
    }
    let mut fronts = Vec::new();
    for (family, objective) in &families {
        for case in cases {
            let candidates: Vec<&Row> = rows
                .iter()
                .filter(|r| r.family == *family && r.case == case.info.id)
                .collect();
            fronts.push(front(family, Some(&case.info.id), objective, &candidates));
        }
        if cases.len() > 1 {
            fronts.push(all_case_front(family, objective, &rows, cases.len()));
        }
    }
    let mut report = Report {
        format: REPORT_FORMAT.into(),
        version: VERSION.into(),
        plan_id: plan.id.clone(),
        plan_sha256: plan_sha256.into(),
        generator: Generator {
            name: "docsvg".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            counter_model: COUNTER_MODEL.into(),
        },
        unit: plan.unit.clone(),
        reference: plan.reference.clone(),
        acceptance: plan.acceptance.clone(),
        measurement: plan.measurement.clone(),
        kernels: chosen
            .iter()
            .map(|(_, d)| KernelInfo {
                id: d.id.clone(),
                version: d.version.clone(),
                family: d.family.clone(),
                build_id: d.build_id.clone(),
                implementation: d.implementation.clone(),
                parameters: d.parameters.clone(),
                counters: d.counters.clone(),
                objective: objective_of(d),
                notes: d.notes.clone(),
            })
            .collect(),
        cases: cases.iter().map(|c| c.info.clone()).collect(),
        rows,
        fronts,
        measurements: Vec::new(),
        not_verified,
        digest: String::new(),
    };
    report.digest = super::report_digest(&report);
    report
}

fn judge(
    plan: &Plan,
    descriptor: &KernelDescriptor,
    objective: &Objective,
    case: &LoadedCase,
    parameters: &BTreeMap<String, f64>,
    run: Result<KernelRun, String>,
) -> Row {
    let resolution = plan.reference.flatten_tolerance.value;
    let mut row = Row {
        id: row_id(
            &descriptor.id,
            &descriptor.version,
            &case.info.id,
            parameters,
        ),
        kernel: descriptor.id.clone(),
        kernel_version: descriptor.version.clone(),
        family: descriptor.family.clone(),
        case: case.info.id.clone(),
        parameters: parameters.clone(),
        status: "ok".into(),
        reason: None,
        quality: Quality {
            resolution,
            ..Quality::default()
        },
        elements: Vec::new(),
        acceptance: Verdict::default(),
        cost: Cost {
            method: descriptor.counters.clone(),
            attribution: "exact".into(),
            ..Cost::default()
        },
        output_sha256: None,
    };
    let run = match run {
        Ok(run) => run,
        Err(reason) => {
            row.status = "failed".into();
            row.reason = Some(reason.clone());
            row.acceptance = Verdict {
                status: "fail".into(),
                failures: vec![format!("the kernel failed: {reason}")],
                unknown: Vec::new(),
            };
            return row;
        }
    };
    row.cost.twin_verified = run.twin_verified;
    row.cost.counters = run.counters.clone();
    let mut applicable = Applicable::default();
    match &run.output {
        KernelOutput::Geometry(elements) => {
            if elements.len() != case.elements.len() {
                row.status = "failed".into();
                row.reason = Some(format!(
                    "the kernel returned {} elements for {}",
                    elements.len(),
                    case.elements.len()
                ));
            } else {
                judge_geometry(plan, case, elements, &mut row, &mut applicable);
                let total = cost_value(&row.cost.counters, objective.cost);
                row.cost.per_element = case
                    .elements
                    .iter()
                    .zip(elements)
                    .map(|(element, output)| {
                        let value = cost_value(&output.counters, objective.cost);
                        ElementCost {
                            element: element.name.clone(),
                            points_in: output.counters.points_in,
                            points_out: output.counters.points_out,
                            ops_total: output.counters.ops.map(|ops| ops.total),
                            share: value
                                .zip(total)
                                .filter(|(_, total)| *total > 0.0)
                                .map(|(value, total)| value / total),
                        }
                    })
                    .collect();
                let mut digest = Vec::new();
                for output in elements {
                    for (points, closed) in &output.subpaths {
                        digest.push(if *closed { b'Z' } else { b'M' });
                        digest.extend_from_slice(&(points.len() as u64).to_le_bytes());
                        for p in points {
                            push_point(&mut digest, *p);
                        }
                    }
                }
                row.output_sha256 = Some(sha256_hex(&digest));
            }
        }
        KernelOutput::Raster { output, reference } => {
            row.cost.attribution = "whole_document".into();
            applicable.raster = true;
            row.quality.raster_iou = mask_iou(&output.as_mask(), &reference.as_mask());
            let mut digest = Vec::new();
            digest.extend_from_slice(&(output.width as u64).to_le_bytes());
            digest.extend_from_slice(&(output.height as u64).to_le_bytes());
            digest.extend(output.covered.iter().map(|c| u8::from(*c)));
            row.output_sha256 = Some(sha256_hex(&digest));
        }
    }
    row.acceptance = acceptance(plan, &row, &applicable);
    row
}

#[derive(Default)]
struct Applicable {
    hausdorff: bool,
    area: bool,
    length: bool,
    raster: bool,
}

fn judge_geometry(
    plan: &Plan,
    case: &LoadedCase,
    elements: &[super::kernels::ElementOutput],
    row: &mut Row,
    applicable: &mut Applicable,
) {
    let pitch = plan.reference.raster_pitch.value;
    applicable.hausdorff = true;
    applicable.length = true;
    let mut hausdorff: Option<(f64, String)> = Some((0.0, String::new()));
    let mut max_deviation = Some(0.0f64);
    let (mut area_delta, mut area_reference) = (0.0f64, 0.0f64);
    let (mut length_output, mut length_reference) = (0.0f64, 0.0f64);
    let (mut raster_intersection, mut raster_union, mut raster_known) = (0u64, 0u64, true);
    let mut any_closed = false;
    for (element, output) in case.elements.iter().zip(elements) {
        let non_finite: u64 = output
            .subpaths
            .iter()
            .flat_map(|(points, _)| points.iter())
            .map(|p| p.iter().filter(|v| !v.is_finite()).count() as u64)
            .sum::<u64>()
            + element.non_finite;
        let points: u64 = output.subpaths.iter().map(|(p, _)| p.len() as u64).sum();
        row.quality.point_count += points;
        row.quality.segment_count += output.counters.segments_out;
        row.quality.non_finite += non_finite;
        let mut quality = ElementQuality {
            element: element.name.clone(),
            hausdorff: None,
            area_error_ratio: None,
            length_error_ratio: None,
            raster_iou: None,
            point_count: points,
            topology_changes: 0,
            non_finite,
        };
        if non_finite > 0 {
            hausdorff = None;
            max_deviation = None;
            raster_known = false;
            row.quality.topology_notes.push(format!(
                "{}: coordinates that are not finite numbers",
                element.name
            ));
            row.elements.push(quality);
            continue;
        }
        let mut worst = 0.0f64;
        let (mut e_area_delta, mut e_area_reference) = (0.0f64, 0.0f64);
        let (mut e_length_output, mut e_length_reference) = (0.0f64, 0.0f64);
        let mut output_rings: Vec<&[Point]> = Vec::new();
        let mut reference_rings: Vec<&[Point]> = Vec::new();
        for (k, reference) in element.reference.iter().enumerate() {
            let closed = element.closed(k);
            let Some((points, output_closed)) = output.subpaths.get(k).map(|(points, closed)| {
                // A closed ring that ends on its first point repeats it.
                let mut points = points.as_slice();
                if *closed && points.len() > 1 && points.first() == points.last() {
                    points = &points[..points.len() - 1];
                }
                (points, closed)
            }) else {
                quality.topology_changes += 1;
                row.quality.topology_notes.push(format!(
                    "{} subpath {k}: missing from the output",
                    element.name
                ));
                worst = f64::INFINITY;
                continue;
            };
            let compared = compare_subpath(
                points,
                *output_closed,
                reference,
                closed,
                element.reference_crosses[k],
            );
            worst = worst.max(compared.hausdorff());
            if let Some(m) = max_deviation.as_mut() {
                *m = m.max(compared.max_deviation);
            }
            e_length_output += compared.output_length;
            e_length_reference += compared.reference_length;
            if let (Some(reference_area), Some(output_area)) =
                (compared.reference_area, compared.output_area)
            {
                e_area_delta += (output_area.abs() - reference_area.abs()).abs();
                e_area_reference += reference_area.abs();
                output_rings.push(points);
                reference_rings.push(reference);
            }
            for note in &compared.topology {
                quality.topology_changes += 1;
                row.quality
                    .topology_notes
                    .push(format!("{} subpath {k}: {note}", element.name));
            }
        }
        if output.subpaths.len() > element.reference.len() {
            let extra = output.subpaths.len() - element.reference.len();
            quality.topology_changes += extra as u32;
            row.quality.topology_notes.push(format!(
                "{}: {extra} subpath(s) the input does not have",
                element.name
            ));
        }
        quality.hausdorff = worst.is_finite().then_some(worst);
        match (&mut hausdorff, quality.hausdorff) {
            (Some(best), Some(value)) if value > best.0 || best.1.is_empty() => {
                *best = (value, element.name.clone());
            }
            (_, None) => hausdorff = None,
            _ => {}
        }
        quality.length_error_ratio = (e_length_reference > 0.0)
            .then(|| (e_length_output - e_length_reference).abs() / e_length_reference);
        length_output += e_length_output;
        length_reference += e_length_reference;
        if !reference_rings.is_empty() {
            any_closed = true;
            quality.area_error_ratio =
                (e_area_reference > 0.0).then(|| e_area_delta / e_area_reference);
            area_delta += e_area_delta;
            area_reference += e_area_reference;
            match raster_overlap(&output_rings, &reference_rings, pitch) {
                Some((intersection, union)) => {
                    quality.raster_iou = (union > 0).then(|| intersection as f64 / union as f64);
                    raster_intersection += intersection;
                    raster_union += union;
                }
                None => raster_known = false,
            }
        }
        row.quality.topology_changes += quality.topology_changes;
        row.elements.push(quality);
    }
    applicable.area = any_closed;
    applicable.raster = any_closed;
    if let Some((value, element)) = hausdorff {
        row.quality.hausdorff = Some(value);
        row.quality.hausdorff_element = (!element.is_empty()).then_some(element);
    }
    row.quality.max_deviation = max_deviation;
    let finite = row.quality.non_finite == 0;
    row.quality.area_error_ratio =
        (finite && area_reference > 0.0).then(|| area_delta / area_reference);
    row.quality.length_error_ratio = (finite && length_reference > 0.0)
        .then(|| (length_output - length_reference).abs() / length_reference);
    row.quality.raster_iou = (finite && raster_known && raster_union > 0)
        .then(|| raster_intersection as f64 / raster_union as f64);
}

fn acceptance(plan: &Plan, row: &Row, applicable: &Applicable) -> Verdict {
    let mut verdict = Verdict::default();
    if row.status != "ok" {
        verdict.failures.push(format!(
            "the kernel failed: {}",
            row.reason.clone().unwrap_or_default()
        ));
    }
    if row.quality.non_finite > 0 {
        verdict.failures.push(format!(
            "{} coordinates are not finite numbers",
            row.quality.non_finite
        ));
    }
    let limits = &plan.acceptance;
    let mut check =
        |name: &str, applies: bool, value: Option<f64>, limit: Option<f64>, at_most: bool| {
            let Some(limit) = limit else { return };
            if !applies {
                return;
            }
            match value {
                None => verdict.unknown.push(format!("{name} was not measured")),
                Some(value) if (at_most && value > limit) || (!at_most && value < limit) => {
                    verdict.failures.push(format!(
                        "{name} {value} is {} the limit {limit}",
                        if at_most { "over" } else { "under" }
                    ));
                }
                Some(_) => {}
            }
        };
    check(
        "hausdorff",
        applicable.hausdorff,
        row.quality.hausdorff,
        limits.max_hausdorff.as_ref().map(|q| q.value),
        true,
    );
    check(
        "area_error_ratio",
        applicable.area,
        row.quality.area_error_ratio,
        limits.max_area_error_ratio,
        true,
    );
    check(
        "length_error_ratio",
        applicable.length,
        row.quality.length_error_ratio,
        limits.max_length_error_ratio,
        true,
    );
    check(
        "raster_iou",
        applicable.raster,
        row.quality.raster_iou,
        limits.min_raster_iou,
        false,
    );
    if row.quality.topology_changes > limits.max_topology_changes {
        verdict.failures.push(format!(
            "{} topology change(s), more than {}",
            row.quality.topology_changes, limits.max_topology_changes
        ));
    }
    verdict.status = if !verdict.failures.is_empty() {
        "fail"
    } else if !verdict.unknown.is_empty() {
        "unknown"
    } else {
        "pass"
    }
    .into();
    verdict
}

pub(crate) fn quality_value(quality: &Quality, metric: QualityMetric) -> Option<f64> {
    match metric {
        QualityMetric::Hausdorff => quality.hausdorff,
        QualityMetric::AreaError => quality.area_error_ratio,
        QualityMetric::LengthError => quality.length_error_ratio,
        QualityMetric::RasterIouLoss => quality.raster_iou.map(|iou| 1.0 - iou),
    }
}

pub(crate) fn cost_value(counters: &super::model::Counters, metric: CostMetric) -> Option<f64> {
    match metric {
        CostMetric::AbstractOps => counters.ops.map(|ops| ops.total as f64),
        CostMetric::PointsOut => Some(counters.points_out as f64),
        CostMetric::SegmentsOut => Some(counters.segments_out as f64),
        CostMetric::BytesOut => Some(counters.bytes_out as f64),
        CostMetric::Pixels => Some(counters.pixels as f64),
    }
}

struct Candidate {
    rows: Vec<String>,
    kernel: String,
    parameters: BTreeMap<String, f64>,
    quality: f64,
    cost: f64,
    acceptance: String,
}

fn pareto(
    family: &str,
    case: Option<&str>,
    objective: &Objective,
    candidates: Vec<Candidate>,
) -> Front {
    let dominated_by = |a: &Candidate, b: &Candidate| {
        b.quality <= a.quality && b.cost <= a.cost && (b.quality < a.quality || b.cost < a.cost)
    };
    let mut points = Vec::new();
    let mut dominated = Vec::new();
    for a in &candidates {
        if candidates.iter().any(|b| dominated_by(a, b)) {
            dominated.extend(a.rows.iter().cloned());
        } else {
            points.push(FrontPoint {
                rows: a.rows.clone(),
                kernel: a.kernel.clone(),
                parameters: a.parameters.clone(),
                quality: a.quality,
                cost: a.cost,
                acceptance: a.acceptance.clone(),
            });
        }
    }
    points.sort_by(|a, b| {
        a.cost
            .total_cmp(&b.cost)
            .then(a.quality.total_cmp(&b.quality))
            .then(a.rows.cmp(&b.rows))
    });
    let recommended = candidates
        .iter()
        .filter(|c| c.acceptance == "pass")
        .min_by(|a, b| {
            a.cost
                .total_cmp(&b.cost)
                .then(a.quality.total_cmp(&b.quality))
                .then(a.rows.cmp(&b.rows))
        })
        .map(|c| c.rows.join(" + "));
    Front {
        family: family.into(),
        case: case.map(str::to_string),
        quality: objective.quality,
        cost: objective.cost,
        points,
        dominated,
        recommended,
    }
}

fn front(family: &str, case: Option<&str>, objective: &Objective, rows: &[&Row]) -> Front {
    let candidates = rows
        .iter()
        .filter(|r| r.status == "ok")
        .filter_map(|r| {
            Some(Candidate {
                rows: vec![r.id.clone()],
                kernel: format!("{}@{}", r.kernel, r.kernel_version),
                parameters: r.parameters.clone(),
                quality: quality_value(&r.quality, objective.quality)?,
                cost: cost_value(&r.cost.counters, objective.cost)?,
                acceptance: r.acceptance.status.clone(),
            })
        })
        .collect();
    pareto(family, case, objective, candidates)
}

/// The front over every case: a kernel at a parameter point counts when it
/// ran on every case, at its summed cost and its worst quality.
fn all_case_front(family: &str, objective: &Objective, rows: &[Row], cases: usize) -> Front {
    let mut groups: BTreeMap<(String, String), Vec<&Row>> = BTreeMap::new();
    for row in rows.iter().filter(|r| r.family == family) {
        let point: Vec<String> = row
            .parameters
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        groups
            .entry((
                format!("{}@{}", row.kernel, row.kernel_version),
                point.join(","),
            ))
            .or_default()
            .push(row);
    }
    let mut candidates = Vec::new();
    for ((kernel, _), group) in groups {
        if group.len() != cases || group.iter().any(|r| r.status != "ok") {
            continue;
        }
        let qualities: Option<Vec<f64>> = group
            .iter()
            .map(|r| quality_value(&r.quality, objective.quality))
            .collect();
        let costs: Option<Vec<f64>> = group
            .iter()
            .map(|r| cost_value(&r.cost.counters, objective.cost))
            .collect();
        let (Some(qualities), Some(costs)) = (qualities, costs) else {
            continue;
        };
        let acceptance = if group.iter().any(|r| r.acceptance.status == "fail") {
            "fail"
        } else if group.iter().all(|r| r.acceptance.status == "pass") {
            "pass"
        } else {
            "unknown"
        };
        candidates.push(Candidate {
            rows: group.iter().map(|r| r.id.clone()).collect(),
            kernel,
            parameters: group[0].parameters.clone(),
            quality: qualities.into_iter().fold(0.0, f64::max),
            cost: costs.into_iter().sum(),
            acceptance: acceptance.into(),
        });
    }
    pareto(family, None, objective, candidates)
}
