use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::*;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kernel-eval")
}

fn plan_text() -> String {
    std::fs::read_to_string(fixtures().join("plan.json")).unwrap()
}

fn report() -> &'static Report {
    static REPORT: OnceLock<Report> = OnceLock::new();
    REPORT.get_or_init(|| evaluate(&plan_text(), &fixtures()).expect("the fixture plan runs"))
}

fn refusal_codes(text: &str) -> Vec<String> {
    evaluate(text, &fixtures())
        .expect_err("refused")
        .into_iter()
        .map(|r| r.code)
        .collect()
}

fn edit(change: impl FnOnce(&mut serde_json::Value)) -> String {
    let mut plan: serde_json::Value = serde_json::from_str(&plan_text()).unwrap();
    change(&mut plan);
    plan.to_string()
}

#[test]
fn the_same_plan_gives_the_same_report_bytes() {
    let again = evaluate(&plan_text(), &fixtures()).unwrap();
    assert_eq!(to_json(report()), to_json(&again));
    assert_eq!(report().digest, report_digest(report()));
    let parsed = parse_report(&to_json(report())).unwrap();
    assert_eq!(parsed.digest, report().digest);
    assert_eq!(parsed.rows.len(), report().rows.len());
    let mut tampered = report().clone();
    tampered.rows[0].quality.hausdorff = Some(0.0);
    assert_eq!(
        parse_report(&to_json(&tampered)).unwrap_err().code,
        "invalid_report"
    );
    assert_eq!(chart(report()), chart(&again));
}

#[test]
fn every_instrumented_twin_agrees_with_its_kernel() {
    let rows = &report().rows;
    assert_eq!(rows.len(), 60);
    for row in rows {
        let kernel = report()
            .kernels
            .iter()
            .find(|k| k.id == row.kernel)
            .unwrap();
        if kernel.counters == "instrumented_twin" {
            assert_eq!(row.cost.twin_verified, Some(true), "{}", row.id);
            let ops = row.cost.counters.ops.expect("counted");
            assert!(ops.total > 0 && ops.store >= row.cost.counters.points_out);
            assert!(row.cost.counters.allocations.unwrap() > 0);
        } else {
            assert_eq!(row.cost.twin_verified, None);
            assert!(row.cost.counters.ops.is_none());
            assert!(row.cost.counters.ops_unavailable.is_some());
        }
    }
}

#[test]
fn quality_tracks_the_parameters_and_the_reference() {
    let row = |id: &str| report().rows.iter().find(|r| r.id == id).unwrap();
    // A tighter tolerance never deviates more, and costs more.
    let fine = row("flatten.adaptive@1/dense/tolerance=0.005");
    let coarse = row("flatten.adaptive@1/dense/tolerance=0.2");
    assert!(fine.quality.hausdorff.unwrap() < coarse.quality.hausdorff.unwrap());
    assert!(fine.quality.hausdorff.unwrap() <= 0.005 + 0.001);
    assert!(fine.cost.counters.ops.unwrap().total > coarse.cost.counters.ops.unwrap().total);
    // The work IR flattens to the same bound as the fabrication reader.
    let work = row("flatten.work_ir@1/dense/tolerance=0.02");
    assert!(work.quality.hausdorff.unwrap() <= 0.02 + 0.001);
    // Rounding to whole millimetres collapses the sliver of the boundary case.
    let rounded = row("compact.path_data@1/boundary/precision=0");
    assert!(rounded.quality.topology_changes > 0);
    assert_eq!(rounded.acceptance.status, "fail");
    assert!(
        rounded
            .quality
            .topology_notes
            .iter()
            .any(|n| n.starts_with("sliver")),
        "{:?}",
        rounded.quality.topology_notes
    );
    // A tolerance fine for the dense case loses area on the small one: the
    // worst element decides, not an average.
    let small = row("flatten.adaptive@1/small/tolerance=0.05");
    assert_eq!(small.acceptance.status, "fail");
    assert!(
        small
            .acceptance
            .failures
            .iter()
            .any(|f| f.starts_with("area_error_ratio"))
    );
    assert_eq!(small.quality.hausdorff_element.as_deref(), Some("pin"));
    // The renderer at the reference pitch is the reference.
    assert_eq!(
        row("raster.resvg@1/dense/pitch=0.05").quality.raster_iou,
        Some(1.0)
    );
    assert!(
        row("raster.resvg@1/dense/pitch=0.25")
            .quality
            .raster_iou
            .unwrap()
            < 0.98
    );
}

#[test]
fn element_costs_add_up_and_name_the_elements() {
    let row = report()
        .rows
        .iter()
        .find(|r| r.id == "flatten.adaptive@1/dense/tolerance=0.02")
        .unwrap();
    let names: Vec<&str> = row
        .cost
        .per_element
        .iter()
        .map(|e| e.element.as_str())
        .collect();
    assert_eq!(names, ["waves", "ring"]);
    let shares: f64 = row.cost.per_element.iter().map(|e| e.share.unwrap()).sum();
    assert!((shares - 1.0).abs() < 1e-12);
    let ops: u64 = row
        .cost
        .per_element
        .iter()
        .map(|e| e.ops_total.unwrap())
        .sum();
    assert_eq!(ops, row.cost.counters.ops.unwrap().total);
    assert_eq!(row.cost.attribution, "exact");
}

#[test]
fn fronts_keep_only_undominated_rows_and_recommend_a_passing_one() {
    for front in &report().fronts {
        for a in &front.points {
            for b in &front.points {
                assert!(
                    !(b.quality <= a.quality
                        && b.cost <= a.cost
                        && (b.quality < a.quality || b.cost < a.cost)),
                    "{:?} dominates {:?}",
                    b.rows,
                    a.rows
                );
            }
        }
        if let Some(recommended) = &front.recommended {
            for id in recommended.split(" + ") {
                let row = report().rows.iter().find(|r| r.id == id).unwrap();
                assert_eq!(row.acceptance.status, "pass");
            }
        }
    }
    let dense = report()
        .fronts
        .iter()
        .find(|f| f.family == "flatten" && f.case.as_deref() == Some("dense"))
        .unwrap();
    assert_eq!(
        dense.recommended.as_deref(),
        Some("flatten.adaptive@1/dense/tolerance=0.05")
    );
    assert!(report().fronts.iter().any(|f| f.case.is_none()));
}

#[test]
fn plans_that_do_not_fit_are_refused_before_anything_runs() {
    let stale = edit(|plan| plan["cases"][0]["sha256"] = "0".repeat(64).into());
    assert_eq!(refusal_codes(&stale), ["stale_case"]);
    let centimetres = edit(|plan| plan["kernels"][0]["sweep"]["tolerance"]["unit"] = "cm".into());
    assert_eq!(refusal_codes(&centimetres), ["unit_mismatch"]);
    let reference = edit(|plan| plan["reference"]["raster_pitch"]["unit"] = "px".into());
    assert_eq!(refusal_codes(&reference), ["unit_mismatch"]);
    let unknown = edit(|plan| plan["kernels"][0]["id"] = "flatten.magic".into());
    assert_eq!(refusal_codes(&unknown), ["unknown_kernel"]);
    let version = edit(|plan| plan["kernels"][0]["version"] = "2".into());
    assert_eq!(refusal_codes(&version), ["kernel_version_mismatch"]);
    let build = edit(|plan| plan["kernels"][0]["expected_build"] = "docsvg-0.0.1".into());
    assert_eq!(refusal_codes(&build), ["build_mismatch"]);
    let parameter = edit(|plan| {
        plan["kernels"][1]["sweep"]["tolerance"] = serde_json::json!({"values": [1], "unit": "mm"})
    });
    assert_eq!(refusal_codes(&parameter), ["unknown_parameter"]);
    let element = edit(|plan| plan["cases"][0]["elements"] = serde_json::json!(["nope"]));
    assert_eq!(refusal_codes(&element), ["unknown_element"]);
    let undeclared = edit(
        |plan| plan["cases"][0] = serde_json::json!({"id": "px", "svg_inline": "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"><rect width=\"5\" height=\"5\"/></svg>"}),
    );
    assert_eq!(refusal_codes(&undeclared), ["unit_undeclared"]);
    let conflicting =
        edit(|plan| plan["cases"][0]["scale"] = serde_json::json!({"value": 2.0, "unit": "mm"}));
    assert_eq!(refusal_codes(&conflicting), ["unit_mismatch"]);
    let format = edit(|plan| plan["format"] = "other".into());
    assert_eq!(refusal_codes(&format), ["invalid_plan"]);
}

#[test]
fn non_finite_input_fails_rows_instead_of_hiding_them() {
    let text = std::fs::read_to_string(fixtures().join("nonfinite-plan.json")).unwrap();
    let report = evaluate(&text, &fixtures()).unwrap();
    assert!(report.cases[0].non_finite_input > 0);
    for row in &report.rows {
        assert_eq!(row.acceptance.status, "fail", "{}", row.id);
        let huge = row.elements.iter().find(|e| e.element == "huge");
        if row.kernel.starts_with("flatten") {
            assert!(huge.unwrap().non_finite > 0);
            assert!(row.quality.hausdorff.is_none());
        } else {
            assert_eq!(row.status, "failed", "{}", row.id);
            assert!(row.reason.is_some());
        }
    }
    assert!(report.fronts.iter().all(|f| f.points.is_empty()));
}

/// A candidate that keeps every other point of the adaptive flattening:
/// cheaper, and worse.
struct Decimated;

impl Kernel for Decimated {
    fn descriptor(&self) -> KernelDescriptor {
        let mut descriptor = FlattenAdaptive.descriptor();
        descriptor.version = "2".into();
        descriptor.build_id = "candidate-build".into();
        descriptor.implementation = "test: every other point of flatten.adaptive 1".into();
        descriptor
    }

    fn run(
        &self,
        input: &KernelInput,
        parameters: &BTreeMap<String, f64>,
    ) -> Result<KernelRun, String> {
        let mut run = FlattenAdaptive.run(input, parameters)?;
        if let KernelOutput::Geometry(elements) = &mut run.output {
            for element in elements.iter_mut() {
                for (points, _) in &mut element.subpaths {
                    let kept: Vec<_> = points
                        .iter()
                        .enumerate()
                        .filter(|(k, _)| k % 2 == 0 || *k + 1 == points.len())
                        .map(|(_, p)| *p)
                        .collect();
                    *points = kept;
                }
                element.counters.points_out =
                    element.subpaths.iter().map(|(p, _)| p.len() as u64).sum();
                if let Some(ops) = element.counters.ops.as_mut() {
                    *ops = Ops {
                        add: ops.add / 2,
                        mul: ops.mul / 2,
                        ..*ops
                    }
                    .finish();
                }
            }
            run.counters = kernels::sum_counters(elements.iter().map(|e| &e.counters));
        }
        Ok(run)
    }
}

fn with_candidate() -> Report {
    let text = edit(|plan| {
        plan["kernels"] = serde_json::json!([
            {"id": "flatten.adaptive", "version": "1", "sweep": {"tolerance": {"values": [0.005, 0.02], "unit": "mm"}}},
            {"id": "flatten.adaptive", "version": "2", "sweep": {"tolerance": {"values": [0.005, 0.02], "unit": "mm"}}}
        ])
    });
    let mut kernels = builtin_kernels();
    kernels.push(Box::new(Decimated));
    let base = fixtures();
    let read = move |path: &str| std::fs::read(base.join(path)).map_err(|e| e.to_string());
    evaluate_with(&text, &read, &kernels).unwrap()
}

#[test]
fn a_cheaper_candidate_that_loses_quality_is_rejected() {
    let report = with_candidate();
    let comparison = compare(
        &report,
        &report,
        Some("flatten.adaptive@1"),
        Some("flatten.adaptive@2"),
    )
    .unwrap();
    assert_eq!(comparison.mode, "paired");
    assert_eq!(comparison.status, "rejected");
    assert_eq!(comparison.candidate.build_id, "candidate-build");
    assert!(
        comparison
            .pairs
            .iter()
            .all(|p| p.verdict == "faster_but_lower_quality" || p.verdict == "fails_acceptance"),
        "{:?}",
        comparison
            .pairs
            .iter()
            .map(|p| &p.verdict)
            .collect::<Vec<_>>()
    );
    let pair = &comparison.pairs[0];
    assert!(pair.cost["abstract_ops"].ratio.unwrap() < 1.0);
    assert!(pair.quality["hausdorff"].ratio.unwrap() > 1.0);
    // The other way round it is an improvement in quality at a higher
    // cost: costlier, so still not accepted as a speed-up.
    let reverse = compare(
        &report,
        &report,
        Some("flatten.adaptive@2"),
        Some("flatten.adaptive@1"),
    )
    .unwrap();
    assert!(reverse.pairs.iter().any(|p| p.verdict == "costlier"));
    // Against itself nothing changes.
    let same = compare(
        &report,
        &report,
        Some("flatten.adaptive@1"),
        Some("flatten.adaptive@1"),
    )
    .unwrap();
    assert_eq!(same.status, "no_change");
}

#[test]
fn different_kernels_are_compared_at_equal_quality() {
    let comparison = compare(
        report(),
        report(),
        Some("flatten.uniform@1"),
        Some("flatten.adaptive@1"),
    )
    .unwrap();
    assert_eq!(comparison.mode, "at_equal_quality");
    let dense = comparison
        .pairs
        .iter()
        .find(|p| p.base_row == "flatten.uniform@1/dense/steps=16")
        .unwrap();
    // The cheapest adaptive row at least as close costs a little more than
    // 16 uniform steps on these evenly curved waves: a cost regression.
    assert_eq!(
        dense.candidate_row.as_deref(),
        Some("flatten.adaptive@1/dense/tolerance=0.02")
    );
    assert_eq!(dense.verdict, "costlier");
    assert_eq!(comparison.status, "rejected");
    let refused = compare(
        report(),
        report(),
        Some("flatten.uniform@1"),
        Some("raster.resvg@1"),
    )
    .unwrap_err();
    assert_eq!(refused[0].code, "family_mismatch");
    let mut other = report().clone();
    other.cases[0].sha256 = "f".repeat(64);
    let refused = compare(
        report(),
        &other,
        Some("flatten.uniform@1"),
        Some("flatten.uniform@1"),
    )
    .unwrap_err();
    assert_eq!(refused[0].code, "case_revision_mismatch");
    let mut other = report().clone();
    other.reference.flatten_tolerance.value = 0.01;
    let refused = compare(
        report(),
        &other,
        Some("flatten.uniform@1"),
        Some("flatten.uniform@1"),
    )
    .unwrap_err();
    assert_eq!(refused[0].code, "reference_mismatch");
}

fn sha(case: &str) -> String {
    report()
        .cases
        .iter()
        .find(|c| c.id == case)
        .unwrap()
        .sha256
        .clone()
}

fn header(kind: &str, build: &str, extra: &str) -> String {
    format!(
        r#"{{"record":"header","format":"document-svg/kernel-trace","version":"1.0","kind":"{kind}","kernel":"flatten.adaptive","kernel_version":"1","build_id":"{build}","target":{{"cpu":"cortex-m4","isa":"thumbv7em"}},"clock":{{"id":"dwt-cyccnt","hz":168000000}},"code_size_bytes":1184,"metrics":[{{"name":"cycles","unit":"cycles"}}]{extra}}}"#
    )
}

fn sample(
    case: &str,
    tolerance: f64,
    iteration: u64,
    cycles: f64,
    status: &str,
    warmup: bool,
) -> String {
    format!(
        r#"{{"record":"sample","case":"{case}","case_sha256":"{}","parameters":{{"tolerance":{tolerance}}},"iteration":{iteration},"warmup":{warmup},"status":"{status}","values":{{"cycles":{cycles}}}}}"#,
        sha(case)
    )
}

fn trace(build: &str, cycles: &[f64]) -> String {
    let mut lines = vec![header("measured", build, "")];
    lines.push(sample("dense", 0.02, 0, 99_999.0, "ok", true));
    for (k, value) in cycles.iter().enumerate() {
        lines.push(sample("dense", 0.02, k as u64 + 1, *value, "ok", false));
    }
    lines.push(sample("dense", 0.02, 99, 0.0, "timeout", false));
    lines.join("\n")
}

#[test]
fn external_measurements_keep_every_sample_and_their_spread() {
    let imported = import_trace(
        report(),
        &trace("fw-1", &[1000.0, 1010.0, 990.0, 1005.0, 5000.0]),
        &ImportOptions::default(),
    )
    .unwrap();
    assert_ne!(imported.digest, report().digest);
    assert_eq!(imported.digest, report_digest(&imported));
    let set = &imported.measurements[0];
    assert_eq!((set.kind.as_str(), set.status.as_str()), ("measured", "ok"));
    let row = &set.rows[0];
    assert_eq!(row.row, "flatten.adaptive@1/dense/tolerance=0.02");
    assert_eq!(
        (row.status.as_str(), row.warmup, row.timeouts),
        ("ok", 1, 1)
    );
    let cycles = &row.metrics["cycles"];
    assert_eq!(cycles.samples, [1000.0, 1010.0, 990.0, 1005.0, 5000.0]);
    assert_eq!(cycles.median, Some(1005.0));
    assert_eq!(cycles.max, Some(5000.0));
    assert_eq!(cycles.outliers, [4]);
    let attribution = row.attribution.as_ref().unwrap();
    assert_eq!(attribution.method, "abstract_ops_share");
    let total: f64 = row.per_element.iter().map(|e| e.median).sum();
    assert!((total - 1005.0).abs() < 1e-9);
    assert!(
        row.per_element
            .iter()
            .all(|e| e.low <= e.median && e.median <= e.high)
    );

    // Too few samples are insufficient, not a median.
    let few = import_trace(
        report(),
        &trace("fw-1", &[1000.0, 1001.0]),
        &ImportOptions::default(),
    )
    .unwrap();
    assert_eq!(few.measurements[0].rows[0].status, "insufficient");

    // Another build is not mixed into the same report.
    let mixed = import_trace(
        &imported,
        &trace("fw-2", &[900.0; 5]),
        &ImportOptions::default(),
    )
    .unwrap_err();
    assert_eq!(mixed[0].code, "build_mismatch");
    let pinned = import_trace(
        report(),
        &trace("fw-2", &[900.0; 5]),
        &ImportOptions {
            expected_build: Some("fw-1".into()),
        },
    )
    .unwrap_err();
    assert_eq!(pinned[0].code, "build_mismatch");
}

#[test]
fn traces_that_do_not_fit_the_report_are_refused() {
    let codes = |text: String| -> Vec<String> {
        import_trace(report(), &text, &ImportOptions::default())
            .unwrap_err()
            .into_iter()
            .map(|r| r.code)
            .collect()
    };
    let good = sample("dense", 0.02, 1, 10.0, "ok", false);
    let stale = good.replace(&sha("dense"), &"a".repeat(64));
    assert_eq!(
        codes(format!("{}\n{stale}", header("measured", "b", ""))),
        ["case_revision_mismatch"]
    );
    let off_grid = sample("dense", 0.03, 1, 10.0, "ok", false);
    assert_eq!(
        codes(format!("{}\n{off_grid}", header("measured", "b", ""))),
        ["parameters_mismatch"]
    );
    let version =
        header("measured", "b", "").replace("\"kernel_version\":\"1\"", "\"kernel_version\":\"9\"");
    assert!(codes(format!("{version}\n{good}")).contains(&"kernel_version_mismatch".to_string()));
    let seconds = header("measured", "b", "").replace("\"unit\":\"cycles\"", "\"unit\":\"s\"");
    assert!(codes(format!("{seconds}\n{good}")).contains(&"unit_mismatch".to_string()));
    let undeclared = good.replace("\"cycles\":10", "\"time\":10");
    assert_eq!(
        codes(format!("{}\n{undeclared}", header("measured", "b", ""))),
        ["unit_mismatch"]
    );
    let conflict = sample("dense", 0.02, 1, 11.0, "ok", false);
    assert_eq!(
        codes(format!(
            "{}\n{good}\n{good}\n{conflict}",
            header("measured", "b", "")
        )),
        ["conflicting_duplicate"]
    );
    let no_clock =
        header("measured", "b", "").replace(r#""clock":{"id":"dwt-cyccnt","hz":168000000},"#, "");
    assert_eq!(codes(format!("{no_clock}\n{good}")), ["invalid_trace"]);
    let plan = header("measured", "b", r#","plan_id":"another""#);
    assert_eq!(codes(format!("{plan}\n{good}")), ["plan_mismatch"]);
    let static_without_tool = header("static_estimate", "b", "");
    assert_eq!(
        codes(format!("{static_without_tool}\n{good}")),
        ["invalid_trace"]
    );
}

#[test]
fn an_unsupported_cpu_model_is_reported_not_substituted() {
    let estimate = header(
        "static_estimate",
        "b",
        r#","tool":{"name":"llvm-mca","version":"18.1.8","cpu_model":"cortex-m4","model_supported":false}"#,
    );
    let imported = import_trace(
        report(),
        &format!(
            "{estimate}\n{}",
            sample("dense", 0.02, 0, 812.0, "ok", false)
        ),
        &ImportOptions::default(),
    )
    .unwrap();
    let set = &imported.measurements[0];
    assert_eq!(set.status, "unsupported");
    assert!(
        set.reason
            .as_deref()
            .unwrap()
            .contains("no scheduling model")
    );
    assert_eq!(set.rows[0].status, "unsupported");
}

#[test]
fn measured_times_are_ranked_only_on_the_same_target() {
    let base = import_trace(
        report(),
        &trace("fw-1", &[1000.0, 1010.0, 990.0, 1005.0, 1002.0]),
        &ImportOptions::default(),
    )
    .unwrap();
    let candidate = import_trace(
        report(),
        &trace("fw-2", &[800.0, 810.0, 790.0, 805.0, 802.0]),
        &ImportOptions::default(),
    )
    .unwrap();
    let comparison = compare(
        &base,
        &candidate,
        Some("flatten.adaptive@1"),
        Some("flatten.adaptive@1"),
    )
    .unwrap();
    let pair = comparison
        .pairs
        .iter()
        .find(|p| p.base_row == "flatten.adaptive@1/dense/tolerance=0.02")
        .unwrap();
    assert!(pair.measured[0].comparable);
    assert!((pair.measured[0].ratio.unwrap() - 802.0 / 1002.0).abs() < 1e-12);
    assert_eq!(pair.measured[0].base_code_size_bytes, Some(1184));
    // The deterministic counters are the same build here: no change.
    assert_eq!(comparison.status, "no_change");

    let elsewhere = trace("fw-2", &[800.0; 5]).replace("cortex-m4", "cortex-m7");
    let candidate = import_trace(report(), &elsewhere, &ImportOptions::default()).unwrap();
    let comparison = compare(
        &base,
        &candidate,
        Some("flatten.adaptive@1"),
        Some("flatten.adaptive@1"),
    )
    .unwrap();
    let measured = &comparison
        .pairs
        .iter()
        .find(|p| p.base_row == "flatten.adaptive@1/dense/tolerance=0.02")
        .unwrap()
        .measured[0];
    assert!(!measured.comparable);
    assert!(measured.ratio.is_none());
    assert!(
        measured
            .reason
            .as_deref()
            .unwrap()
            .contains("different targets")
    );
}
