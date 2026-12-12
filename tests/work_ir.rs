//! Work plans (RFC #319) from self-made SVGs (tests/fixtures/work): a plan
//! with units, calibration, pen states and operation ids; flattening,
//! order, closed contours and duplicates; refusals before anything is sent;
//! a simulated run mapped back to the SVG; resuming without doing anything
//! twice; and G-code from the machine profile next to the older fixed
//! export. No machine, no network, no model.

use std::path::{Path, PathBuf};
use std::process::Command;

use document_svg::sdk::recipe::RunStatus;
use document_svg::work_ir::{
    self, ExecuteOptions, MachineProfile, MotionRecipe, OperationKind, SimulationAdapter,
    WorkDocument, WorkJob, WorkStatus,
};
use serde_json::{Value, json};

#[path = "common/json_schema.rs"]
mod json_schema;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/work")
        .join(name)
}

fn read_json(name: &str) -> Value {
    serde_json::from_slice(&std::fs::read(fixture(name)).unwrap()).unwrap()
}

fn job() -> WorkJob {
    serde_json::from_value(read_json("job.json")).unwrap()
}

fn profile() -> MachineProfile {
    serde_json::from_value(read_json("profile.json")).unwrap()
}

fn drawing() -> WorkDocument {
    WorkDocument::open(&fixture("drawing.svg"), None).unwrap()
}

fn with(value: Value, changes: &[(&str, Value)]) -> Value {
    let mut value = value;
    for (pointer, replacement) in changes {
        if let Some(slot) = value.pointer_mut(pointer) {
            *slot = replacement.clone();
        } else {
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            value
                .pointer_mut(parent)
                .and_then(Value::as_object_mut)
                .unwrap_or_else(|| panic!("{pointer}"))
                .insert(key.to_string(), replacement.clone());
        }
    }
    value
}

fn job_with(changes: &[(&str, Value)]) -> WorkJob {
    serde_json::from_value(with(read_json("job.json"), changes)).unwrap()
}

fn profile_with(changes: &[(&str, Value)]) -> MachineProfile {
    serde_json::from_value(with(read_json("profile.json"), changes)).unwrap()
}

fn planned() -> (WorkDocument, MotionRecipe) {
    let document = drawing();
    let plan = work_ir::plan(&document, &job(), &profile());
    assert_eq!(plan.status, RunStatus::Planned, "{:?}", plan.reasons);
    (document, plan)
}

fn traced<'a>(plan: &'a MotionRecipe, svg_id: &str) -> &'a work_ir::Operation {
    plan.operations
        .iter()
        .find(|op| op.source.as_ref().and_then(|s| s.svg_id.as_deref()) == Some(svg_id))
        .unwrap_or_else(|| panic!("no operation for #{svg_id}"))
}

fn codes(plan: &MotionRecipe) -> Vec<String> {
    plan.reasons
        .iter()
        .map(|reason| reason.split(':').next().unwrap_or_default().to_string())
        .collect()
}

fn schemas() -> json_schema::Schemas {
    json_schema::Schemas {
        root: Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/1.0"),
    }
}

#[test]
fn a_drawing_of_lines_circles_and_curves_becomes_a_plan_with_units_calibration_pen_states_and_ids()
{
    let (_, plan) = planned();
    assert_eq!(plan.kind, "document-svg/motion-recipe");
    assert_eq!(plan.units.length, "mm");
    assert_eq!(plan.machine.machine_id, "plotter-a3");
    let calibration = plan.calibration.as_ref().unwrap();
    assert_eq!(calibration.revision, "cal-2026-12-01");
    assert_eq!(calibration.fit, "affine");
    assert!(calibration.residual < 1e-6);
    assert_eq!(plan.source.declared_unit.as_deref(), Some("mm"));
    assert_eq!(plan.recipe.as_ref().unwrap().recipe_id, "house-drawing");
    // The frames are stored: SVG user units to the surface (declared mm,
    // the viewBox corner at 20, 20) and on to the machine (y up).
    let frames = plan.frames.as_ref().unwrap();
    assert_eq!(frames.surface.method.as_deref(), Some("declared"));
    assert_eq!(frames.machine.y_axis, "up");
    assert_eq!(
        frames.document_to_machine,
        [1.0, 0.0, 0.0, -1.0, 25.0, 282.0]
    );
    // Lines, a circle, a cubic and a quadratic curve, closed shapes.
    let base = traced(&plan, "base");
    assert_eq!(base.kind, OperationKind::TracePath);
    assert_eq!(
        base.source.as_ref().unwrap().element_id.as_deref(),
        Some("svg-line-1")
    );
    assert_eq!(base.path, vec![[45.0, 152.0], [205.0, 152.0]]);
    let sun = traced(&plan, "sun");
    assert_eq!(
        sun.source.as_ref().unwrap().element_id.as_deref(),
        Some("svg-circle-2")
    );
    assert!(sun.closed && sun.closure.as_deref() == Some("explicit"));
    assert!(sun.flattening.as_ref().unwrap().curved);
    for svg_id in ["wave", "hill"] {
        let op = traced(&plan, svg_id);
        assert!(op.flattening.as_ref().unwrap().curved, "{svg_id}");
        assert!(op.source.as_ref().unwrap().element_id.is_some(), "{svg_id}");
    }
    assert_eq!(traced(&plan, "loop").closure.as_deref(), Some("coincident"));
    assert_eq!(
        traced(&plan, "door")
            .source
            .as_ref()
            .unwrap()
            .element_id
            .as_deref(),
        Some("svg-rect-6")
    );
    // Pen states and conditions: down while tracing, up while moving.
    for op in &plan.operations {
        match op.kind {
            OperationKind::TracePath => {
                assert_eq!(op.tool.state, work_ir::ToolPosition::Down);
                assert!(
                    op.pre
                        .iter()
                        .any(|c| matches!(c, work_ir::Condition::Completed { .. }))
                );
                assert!(op.post.iter().any(|c| matches!(
                    c,
                    work_ir::Condition::ToolState {
                        state: work_ir::ToolPosition::Up,
                        ..
                    }
                )));
                assert!(op.draw_order.is_some());
            }
            OperationKind::MoveWithoutDrawing => {
                assert_eq!(op.tool.state, work_ir::ToolPosition::Up);
                assert!(op.source.is_none());
            }
            OperationKind::CaptureAtPoint => {
                assert_eq!(op.tool.tool_id, "camera");
                assert_eq!(
                    op.source.as_ref().unwrap().svg_id.as_deref(),
                    Some("target")
                );
                // The centre of the target circle (100, 20) in machine units.
                assert_eq!(op.path, vec![[125.0, 262.0]]);
            }
        }
        assert!(op.input_digest.starts_with("sha256:"));
    }
    // Every trace or capture follows a move; the work order is numbered.
    for (index, op) in plan.operations.iter().enumerate() {
        assert_eq!(op.work_order, index);
        if op.kind != OperationKind::MoveWithoutDrawing {
            assert_eq!(
                plan.operations[index - 1].kind,
                OperationKind::MoveWithoutDrawing
            );
        }
    }
    let ids: std::collections::BTreeSet<_> =
        plan.operations.iter().map(|op| &op.operation_id).collect();
    assert_eq!(ids.len(), plan.operations.len(), "operation ids are unique");
    // The same input is the same plan, with the same ids.
    let again = work_ir::plan(&drawing(), &job(), &profile());
    assert_eq!(again, plan);
    assert_eq!(again.digest(), plan.digest());
    // Read back from JSON, the digests still match.
    let text = serde_json::to_string(&plan).unwrap();
    let read: MotionRecipe = serde_json::from_str(&text).unwrap();
    for op in &read.operations {
        assert_eq!(
            op.input_digest,
            work_ir::digest_of(&json!({
                "kind": op.kind, "surfaceId": op.surface_id, "tool": op.tool, "speed": op.speed,
                "path": op.path, "closed": op.closed, "reversed": op.reversed, "pre": op.pre, "post": op.post,
            }))
        );
    }
}

#[test]
fn flattening_order_duplicates_and_skips_are_checked_and_reported() {
    let (_, plan) = planned();
    let tolerance = plan.flattening.tolerance;
    assert!(plan.summary.max_deviation <= tolerance);
    assert!(
        plan.summary.max_deviation > 0.0,
        "curves are measured, not assumed"
    );
    // A finer tolerance needs more points, within the same bound.
    let fine = work_ir::plan(
        &drawing(),
        &job_with(&[("/flattening/tolerance", json!(0.005))]),
        &profile(),
    );
    assert_eq!(fine.status, RunStatus::Planned);
    assert!(fine.summary.points > plan.summary.points * 2);
    assert!(fine.summary.max_deviation <= 0.005);
    assert_ne!(fine.plan_id, plan.plan_id);
    // A point limit is refused, not met by thinning the curve.
    let limited = work_ir::plan(
        &drawing(),
        &job_with(&[("/flattening/maxPointsPerOperation", json!(10))]),
        &profile(),
    );
    assert_eq!(limited.status, RunStatus::Blocked);
    assert!(codes(&limited).contains(&"too_many_points".to_string()));
    assert!(limited.operations.is_empty());
    let total = work_ir::plan(
        &drawing(),
        &job_with(&[("/flattening/maxPoints", json!(50))]),
        &profile(),
    );
    assert!(codes(&total).contains(&"too_many_points".to_string()));
    // The duplicate line and the capture marker are listed, not dropped.
    let duplicate = plan
        .skipped
        .iter()
        .find(|item| item.reason == "duplicate")
        .unwrap();
    assert_eq!(duplicate.source.svg_id.as_deref(), Some("base-again"));
    assert_eq!(
        duplicate.duplicate_of.as_deref(),
        Some(traced(&plan, "base").operation_id.as_str())
    );
    assert!(
        plan.skipped
            .iter()
            .any(|item| item.reason == "capture_marker")
    );
    let kept = work_ir::plan(
        &drawing(),
        &job_with(&[("/duplicates", json!("keep"))]),
        &profile(),
    );
    assert_eq!(kept.summary.traces, plan.summary.traces + 1);
    // Drawing order and work order are kept apart: nearest-first travels
    // less than the drawing order, which the plan also records.
    let ordering = plan.ordering.as_ref().unwrap();
    assert_eq!(
        ordering.draw_order.len(),
        plan.summary.traces + plan.summary.captures
    );
    assert!(ordering.travel_length < ordering.travel_length_in_draw_order);
    let work_order: Vec<_> = plan
        .operations
        .iter()
        .filter(|op| op.kind != OperationKind::MoveWithoutDrawing)
        .map(|op| op.operation_id.clone())
        .collect();
    assert_ne!(work_order, ordering.draw_order);
    let mut sorted = work_order.clone();
    sorted.sort();
    let mut drawn = ordering.draw_order.clone();
    drawn.sort();
    assert_eq!(sorted, drawn);
    let in_document_order = work_ir::plan(
        &drawing(),
        &job_with(&[("/order", json!("document"))]),
        &profile(),
    );
    let document_order: Vec<_> = in_document_order
        .operations
        .iter()
        .filter(|op| op.kind != OperationKind::MoveWithoutDrawing)
        .map(|op| op.operation_id.clone())
        .collect();
    assert_eq!(
        document_order,
        in_document_order.ordering.unwrap().draw_order
    );
    // An operation keeps its id whatever the order.
    assert!(document_order.iter().all(|id| plan.operation(id).is_some()));
}

#[test]
fn elements_that_cannot_be_traced_are_refused_or_listed_never_dropped() {
    let document = WorkDocument::open(&fixture("drawing-unsupported.svg"), None).unwrap();
    let job = job_with(&[("/capture", Value::Null), ("/park", Value::Null)]);
    let refused = work_ir::plan(&document, &job, &profile());
    assert_eq!(refused.status, RunStatus::Blocked);
    assert!(
        refused
            .reasons
            .iter()
            .any(|r| r.starts_with("unsupported_element") && r.contains("svg-text-2")),
        "{:?}",
        refused.reasons
    );
    let skipping = work_ir::plan(
        &document,
        &job_with(&[
            ("/capture", Value::Null),
            ("/park", Value::Null),
            ("/unsupported", json!("skip")),
        ]),
        &profile(),
    );
    assert_eq!(
        skipping.status,
        RunStatus::Planned,
        "{:?}",
        skipping.reasons
    );
    let text = skipping
        .skipped
        .iter()
        .find(|item| item.source.tag == "text")
        .unwrap();
    assert_eq!(text.reason, "unsupported_element");
    assert_eq!(text.source.svg_id.as_deref(), Some("label"));
    // The ellipse is traced; the element index has no id for it, so the
    // operation names the SVG id and its place.
    let lens = traced(&skipping, "lens");
    assert!(lens.source.as_ref().unwrap().element_id.is_none());
    assert!(lens.closed);
}

#[test]
fn units_calibration_tools_display_and_reach_are_checked_before_any_output() {
    let document = drawing();
    // Document px have no physical size: "declared" is refused, a scale works.
    let px = WorkDocument::open(&fixture("drawing-px.svg"), None).unwrap();
    let refused = work_ir::plan(&px, &job_with(&[("/capture", Value::Null)]), &profile());
    assert_eq!(codes(&refused), ["unit_not_physical"]);
    assert!(refused.reasons[0].contains("display units"));
    let scaled: WorkJob = serde_json::from_value(read_json("job-scale.json")).unwrap();
    let plan = work_ir::plan(&px, &scaled, &profile());
    assert_eq!(plan.status, RunStatus::Planned, "{:?}", plan.reasons);
    assert_eq!(
        plan.frames.as_ref().unwrap().surface.method.as_deref(),
        Some("scale")
    );
    // Measured placement points.
    let points = work_ir::plan(
        &px,
        &job_with(&[
            ("/capture", Value::Null),
            (
                "/placement",
                json!({"method": "points", "maxResidual": 0.1, "points": [
                {"document": [0, 0], "surface": [10, 10]},
                {"document": [400, 0], "surface": [210, 10]},
                {"document": [0, 300], "surface": [10, 160]}]}),
            ),
        ]),
        &profile(),
    );
    assert_eq!(points.status, RunStatus::Planned, "{:?}", points.reasons);
    let cases: Vec<(&str, MotionRecipe)> = vec![
        (
            "unit_not_physical",
            work_ir::plan(&document, &job(), &profile_with(&[("/unit", json!("pt"))])),
        ),
        (
            "unit_mismatch",
            work_ir::plan(
                &document,
                &job_with(&[("/surface/unit", json!("cm"))]),
                &profile(),
            ),
        ),
        (
            "unit_mismatch",
            work_ir::plan(
                &document,
                &job(),
                &profile_with(&[("/calibration/unit", json!("in"))]),
            ),
        ),
        (
            "untransformable",
            work_ir::plan(
                &document,
                &job(),
                &profile_with(&[(
                    "/calibration/points",
                    json!([
            {"surface": [0, 0], "machine": [0, 0]}, {"surface": [1, 1], "machine": [1, 1]}, {"surface": [2, 2], "machine": [2, 2]}]),
                )]),
            ),
        ),
        (
            "calibration_residual",
            work_ir::plan(
                &document,
                &job(),
                &profile_with(&[(
                    "/calibration/points",
                    json!([
            {"surface": [0, 0], "machine": [5, 302]}, {"surface": [400, 0], "machine": [405, 302]},
            {"surface": [0, 280], "machine": [5, 22]}, {"surface": [400, 280], "machine": [406, 23]}]),
                )]),
            ),
        ),
        (
            "calibration_mismatch",
            work_ir::plan(
                &document,
                &job(),
                &profile_with(&[("/calibration/surfaceId", json!("desk-a4"))]),
            ),
        ),
        (
            "calibration_missing",
            work_ir::plan(
                &document,
                &job(),
                &profile_with(&[("/calibration", Value::Null)]),
            ),
        ),
        (
            "stale_calibration",
            work_ir::plan(
                &document,
                &job_with(&[("/expect", json!({"calibrationRevision": "cal-2026-11-01"}))]),
                &profile(),
            ),
        ),
        (
            "stale_display",
            work_ir::plan(
                &document,
                &job_with(&[("/expect", json!({"displayRevision": "sha256:0"}))]),
                &profile(),
            ),
        ),
        (
            "unsupported_tool",
            work_ir::plan(
                &document,
                &job_with(&[("/toolId", json!("laser"))]),
                &profile(),
            ),
        ),
        (
            "unsupported_tool",
            work_ir::plan(
                &document,
                &job_with(&[("/capture/toolId", json!("pen-black"))]),
                &profile(),
            ),
        ),
        (
            "unsupported_kinematics",
            work_ir::plan(
                &document,
                &job(),
                &profile_with(&[("/kinematics", json!("six-axis-arm"))]),
            ),
        ),
        (
            "out_of_range",
            work_ir::plan(
                &document,
                &job_with(&[("/placement/origin", json!([300, 20]))]),
                &profile(),
            ),
        ),
        (
            "out_of_range",
            work_ir::plan(
                &document,
                &job(),
                &profile_with(&[("/axes/x/max", json!(150))]),
            ),
        ),
        (
            "capture_target_missing",
            work_ir::plan(
                &document,
                &job_with(&[("/capture/elements", json!(["#nothing"]))]),
                &profile(),
            ),
        ),
    ];
    for (code, plan) in cases {
        assert_ne!(plan.status, RunStatus::Planned, "{code}");
        assert!(
            codes(&plan).contains(&code.to_string()),
            "{code}: {:?}",
            plan.reasons
        );
        assert!(plan.operations.is_empty(), "{code}");
    }
}

#[test]
fn the_machine_as_it_is_now_is_checked_before_anything_is_sent() {
    let (document, plan) = planned();
    let profile = profile();
    let simulation = SimulationAdapter::new(&profile, &plan, None);
    let shown = ExecuteOptions {
        display_revision: Some(document.display_revision.clone()),
        ..ExecuteOptions::default()
    };
    work_ir::preflight(&plan, &profile, &simulation, &shown).unwrap();
    let refusal = |profile: &MachineProfile, options: &ExecuteOptions| {
        work_ir::preflight(&plan, profile, &simulation, options)
            .unwrap_err()
            .code
    };
    assert_eq!(
        refusal(
            &profile_with(&[("/calibration/revision", json!("cal-2026-12-24"))]),
            &shown
        ),
        "stale_calibration"
    );
    assert_eq!(
        refusal(&profile_with(&[("/unit", json!("in"))]), &shown),
        "unit_mismatch"
    );
    assert_eq!(
        refusal(&profile_with(&[("/revision", json!(4))]), &shown),
        "stale_profile"
    );
    assert_eq!(
        refusal(&profile_with(&[("/machineId", json!("other"))]), &shown),
        "machine_mismatch"
    );
    assert_eq!(
        refusal(&profile_with(&[("/axes/y/max", json!(200))]), &shown),
        "out_of_range"
    );
    assert_eq!(
        refusal(&profile_with(&[("/tools/1/kind", json!("laser"))]), &shown),
        "unsupported_tool"
    );
    let other_display = ExecuteOptions {
        display_revision: Some("sha256:another".into()),
        ..ExecuteOptions::default()
    };
    assert_eq!(refusal(&profile, &other_display), "stale_display");
    // A G-code adapter needs the tool's lines; a draft job needs permission.
    let no_capture_lines = profile_with(&[("/tools/1/gcode", json!({}))]);
    assert_eq!(
        work_ir::write_gcode(&plan, &no_capture_lines, None, &shown)
            .unwrap_err()
            .code,
        "unsupported_tool"
    );
    let draft = work_ir::plan(
        &document,
        &job_with(&[("/confirmation/status", json!("draft"))]),
        &profile,
    );
    assert_eq!(
        work_ir::write_gcode(&draft, &profile, None, &shown)
            .unwrap_err()
            .code,
        "draft_job"
    );
    let allowed = ExecuteOptions {
        allow_draft: true,
        ..shown.clone()
    };
    assert!(work_ir::write_gcode(&draft, &profile, None, &allowed).is_ok());
    // A blocked plan is never sent.
    let blocked = work_ir::plan(
        &document,
        &job_with(&[("/toolId", json!("laser"))]),
        &profile,
    );
    let mut adapter = SimulationAdapter::new(&profile, &blocked, None);
    assert_eq!(
        work_ir::execute(&blocked, &profile, None, &mut adapter, &allowed)
            .unwrap_err()
            .code,
        "not_planned"
    );
    assert!(adapter.journal.entries.is_empty());
}

#[test]
fn a_simulated_run_maps_back_to_elements_and_segments_and_matches_the_drawing() {
    let (document, plan) = planned();
    let profile = profile();
    let mut adapter = SimulationAdapter::new(&profile, &plan, None);
    let options = ExecuteOptions {
        display_revision: Some(document.display_revision.clone()),
        ..ExecuteOptions::default()
    };
    let report = work_ir::execute(&plan, &profile, None, &mut adapter, &options).unwrap();
    assert_eq!(report.run.status, RunStatus::Completed);
    assert_eq!(report.sent.len(), plan.operations.len());
    let mut trace = adapter.trace(&report.run_id, &plan);
    assert_eq!(trace.entries.len(), plan.operations.len());
    assert!(trace.duration > 0.0);
    // Time only moves forward, and every trace starts where its move ended.
    let mut last = 0.0;
    for entry in &trace.entries {
        assert!(entry.start_time >= last - 1e-9 && entry.end_time >= entry.start_time);
        last = entry.end_time;
    }
    trace.comparisons = work_ir::compare(&plan, &document, &trace);
    assert_eq!(trace.comparisons.len(), plan.summary.traces);
    assert!(
        trace.comparisons.iter().all(|c| c.within_tolerance),
        "{:?}",
        trace.comparisons
    );
    // The circle's trace lies on the circle on the page (cx 150, cy 40,
    // r 20 in page points, as the page SVG draws it).
    let sun = traced(&plan, "sun");
    let entry = trace
        .entries
        .iter()
        .find(|e| e.operation_id == sun.operation_id)
        .unwrap();
    assert_eq!(
        entry.source.as_ref().unwrap().element_id.as_deref(),
        Some("svg-circle-2")
    );
    for p in &entry.page {
        let r = (p[0] - 150.0).hypot(p[1] - 40.0);
        assert!((r - 20.0).abs() <= 0.05 + 1e-6, "{p:?} at {r}");
    }
    let element = document.index.element("svg-circle-2").unwrap();
    assert_eq!(element.svg_id.as_deref(), Some("svg-circle-2"));
    let svg = work_ir::overlay(&document, &plan, &trace, Some(&report.run));
    assert!(svg.contains("id=\"docsvg-work-trace\""));
    assert!(
        svg.contains("data-element-id=\"svg-circle-2\" data-segment=\"0\" data-svg-id=\"sun\"")
    );
    assert!(svg.contains("data-kind=\"captureAtPoint\""));
    assert!(svg.contains("id=\"docsvg-page\""));
    // The records match their schemas.
    let schemas = schemas();
    for (schema, value) in [
        (
            "work-recipe.schema.json#/$defs/plan",
            serde_json::to_value(&plan).unwrap(),
        ),
        ("work-recipe.schema.json#/$defs/job", read_json("job.json")),
        (
            "work-recipe.schema.json#/$defs/profile",
            read_json("profile.json"),
        ),
        (
            "work-recipe.schema.json#/$defs/job",
            read_json("job-scale.json"),
        ),
        (
            "work-run.schema.json#/$defs/run",
            serde_json::to_value(&report.run).unwrap(),
        ),
        (
            "work-run.schema.json#/$defs/journal",
            serde_json::to_value(&adapter.journal).unwrap(),
        ),
        (
            "work-run.schema.json#/$defs/trace",
            serde_json::to_value(&trace).unwrap(),
        ),
    ] {
        assert_eq!(
            schemas.check(schema, &value),
            Vec::<String>::new(),
            "{schema}"
        );
        let file = schema.split('#').next().unwrap();
        assert_eq!(
            schemas.check(file, &value),
            Vec::<String>::new(),
            "{file}: {}",
            value["kind"]
        );
    }
    let blocked = work_ir::plan(
        &document,
        &job_with(&[("/toolId", json!("laser"))]),
        &profile,
    );
    assert_eq!(
        schemas.check(
            "work-recipe.schema.json#/$defs/plan",
            &serde_json::to_value(&blocked).unwrap()
        ),
        Vec::<String>::new()
    );
    let evidence = work_ir::evidence_from_journal(&report.run, &adapter.journal);
    for item in &evidence {
        assert!(
            schemas
                .check(
                    "work-run.schema.json#/$defs/reconciliation",
                    &serde_json::to_value(item).unwrap()
                )
                .is_empty()
        );
    }
    assert!(
        !schemas
            .check(
                "work-recipe.schema.json",
                &json!({"kind": "document-svg/work-job"})
            )
            .is_empty()
    );
}

#[test]
fn a_resend_or_a_resume_does_nothing_twice_and_an_uncertain_operation_is_never_taken_as_done() {
    let (_, plan) = planned();
    let profile = profile();
    let options = ExecuteOptions::default();
    // Interrupted after five operations, then resumed.
    let mut adapter = SimulationAdapter::new(&profile, &plan, None);
    let first = work_ir::execute(
        &plan,
        &profile,
        None,
        &mut adapter,
        &ExecuteOptions {
            max_operations: Some(5),
            ..options.clone()
        },
    )
    .unwrap();
    assert_eq!(first.run.status, RunStatus::Partial);
    assert_eq!(first.sent.len(), 5);
    let journal = adapter.journal.clone();
    let lose = plan.operations[7].operation_id.clone();
    let mut adapter = SimulationAdapter::new(&profile, &plan, Some(journal));
    adapter.faults.lose_result_of.insert(lose.clone());
    let second =
        work_ir::execute(&plan, &profile, Some(&first.run), &mut adapter, &options).unwrap();
    assert_eq!(second.already_completed.len(), 5);
    assert_eq!(second.uncertain, vec![lose.clone()]);
    assert_eq!(second.run.status, RunStatus::Blocked);
    assert_eq!(
        second.run.record(&lose).unwrap().status,
        WorkStatus::Uncertain
    );
    // Nothing goes on, and nothing is redone, until it is settled.
    let mut retry = SimulationAdapter::new(&profile, &plan, Some(adapter.journal.clone()));
    let refused =
        work_ir::execute(&plan, &profile, Some(&second.run), &mut retry, &options).unwrap_err();
    assert_eq!(refused.code, "uncertain_operations");
    assert!(retry.entries.is_empty());
    assert_eq!(
        work_ir::write_gcode(&plan, &profile, Some(&second.run), &options)
            .unwrap_err()
            .code,
        "uncertain_operations"
    );
    // No evidence: still uncertain.
    let unsettled = work_ir::reconcile(&plan, &second.run, &[]).unwrap();
    assert_eq!(
        unsettled.record(&lose).unwrap().status,
        WorkStatus::Uncertain
    );
    // The machine's journal says it ran: completed by the machine log.
    let evidence = work_ir::evidence_from_journal(&second.run, &adapter.journal);
    assert_eq!(evidence.len(), 1);
    assert_eq!(evidence[0].outcome, "completed");
    let settled = work_ir::reconcile(&plan, &second.run, &evidence).unwrap();
    assert_eq!(
        settled.record(&lose).unwrap().completed_by.as_deref(),
        Some("machine_log")
    );
    let mut adapter = SimulationAdapter::new(&profile, &plan, Some(adapter.journal.clone()));
    let third = work_ir::execute(&plan, &profile, Some(&settled), &mut adapter, &options).unwrap();
    assert_eq!(third.run.status, RunStatus::Completed);
    // Every operation ran exactly once on the machine.
    let mut seen = std::collections::BTreeMap::new();
    for entry in &adapter.journal.entries {
        *seen.entry(entry.operation_id.clone()).or_insert(0) += 1;
    }
    assert_eq!(seen.len(), plan.operations.len());
    assert!(seen.values().all(|count| *count == 1), "{seen:?}");
    // A resend of a finished run sends nothing.
    let mut again = SimulationAdapter::new(&profile, &plan, Some(adapter.journal.clone()));
    let resent = work_ir::execute(&plan, &profile, Some(&third.run), &mut again, &options).unwrap();
    assert!(resent.sent.is_empty());
    assert_eq!(resent.already_completed.len(), plan.operations.len());
    assert!(again.entries.is_empty());
    // The run record lost, the machine's journal still knows: nothing twice.
    let mut fresh = SimulationAdapter::new(&profile, &plan, Some(adapter.journal.clone()));
    let lost_record = work_ir::execute(&plan, &profile, None, &mut fresh, &options).unwrap();
    assert!(lost_record.sent.is_empty());
    assert!(fresh.entries.is_empty());
    assert_eq!(lost_record.run.status, RunStatus::Completed);
}

#[test]
fn a_lost_send_is_resent_only_after_the_log_says_it_never_ran_and_other_input_is_a_conflict() {
    let (document, plan) = planned();
    let profile = profile();
    let options = ExecuteOptions::default();
    let dropped = plan.operations[3].operation_id.clone();
    let mut adapter = SimulationAdapter::new(&profile, &plan, None);
    adapter.faults.drop.insert(dropped.clone());
    let first = work_ir::execute(&plan, &profile, None, &mut adapter, &options).unwrap();
    assert_eq!(first.uncertain, vec![dropped.clone()]);
    let evidence = work_ir::evidence_from_journal(&first.run, &adapter.journal);
    assert_eq!(evidence[0].outcome, "not_executed");
    let settled = work_ir::reconcile(&plan, &first.run, &evidence).unwrap();
    assert_eq!(
        settled.record(&dropped).unwrap().status,
        WorkStatus::Pending
    );
    let mut adapter = SimulationAdapter::new(&profile, &plan, Some(adapter.journal.clone()));
    let second = work_ir::execute(&plan, &profile, Some(&settled), &mut adapter, &options).unwrap();
    assert_eq!(second.run.status, RunStatus::Completed);
    assert_eq!(second.sent.first(), Some(&dropped));
    assert_eq!(second.run.record(&dropped).unwrap().attempts, 2);
    // Evidence about another digest is refused.
    let mut wrong = evidence.clone();
    wrong[0].input_digest =
        "sha256:0000000000000000000000000000000000000000000000000000000000000000".into();
    assert_eq!(
        work_ir::reconcile(&plan, &first.run, &wrong)
            .unwrap_err()
            .code,
        "run_conflict"
    );
    // The same run id with another input is a conflict, before any send.
    let changed = work_ir::plan(
        &document,
        &job_with(&[("/flattening/tolerance", json!(0.01))]),
        &profile,
    );
    let reuse = ExecuteOptions {
        run_id: Some(second.run_id.clone()),
        ..options.clone()
    };
    let mut adapter = SimulationAdapter::new(&profile, &changed, Some(adapter.journal.clone()));
    assert_eq!(
        work_ir::execute(&changed, &profile, Some(&second.run), &mut adapter, &reuse)
            .unwrap_err()
            .code,
        "run_conflict"
    );
    // Without the run record, the machine's journal finds the conflict.
    let report = work_ir::execute(&changed, &profile, None, &mut adapter, &reuse).unwrap();
    assert!(
        report
            .stopped
            .as_deref()
            .unwrap()
            .starts_with("run_conflict")
    );
    assert!(adapter.entries.is_empty());
    // An operation with the same id and another digest within the same run.
    let mut tampered = plan.clone();
    tampered.operations[1].input_digest =
        "sha256:1111111111111111111111111111111111111111111111111111111111111111".into();
    assert_eq!(
        work_ir::resume_run(&tampered, "simulation", Some(&second.run), &options)
            .unwrap_err()
            .code,
        "run_conflict"
    );
}

#[test]
fn gcode_comes_from_the_profile_and_stays_apart_from_the_fixed_reverse_export() {
    let (document, plan) = planned();
    let profile = profile();
    let options = ExecuteOptions {
        display_revision: Some(document.display_revision.clone()),
        ..ExecuteOptions::default()
    };
    let program = work_ir::write_gcode(&plan, &profile, None, &options).unwrap();
    let text = &program.text;
    assert!(text.contains("G21\nG90\nG94\n"));
    assert!(
        text.contains("M3 S30\nG4 P0.15\nG1 X205 Y152 F2400\n"),
        "{text}"
    );
    assert!(text.contains("M240"));
    assert!(text.contains(&format!(
        "(op {} tracePath svg-line-1#0 {})",
        traced(&plan, "base").operation_id,
        traced(&plan, "base").input_digest
    )));
    assert!(text.contains("calibration cal-2026-12-01"));
    assert!(!text.contains("M03 S1000"), "no fixed spindle line");
    assert!(text.trim_end().ends_with("G0 X0 Y0\nM2"));
    assert_eq!(program.written.len(), plan.operations.len());
    assert!(
        program
            .run
            .operations
            .iter()
            .all(|op| op.status == WorkStatus::Sent)
    );
    // The existing G-code reader draws it back.
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("plan.nc");
    std::fs::write(&path, text).unwrap();
    let out = folder.path().join("svg");
    document_svg::convert_path(&path, &out, &document_svg::ConvertOptions::default()).unwrap();
    let svg = std::fs::read_to_string(out.join("page-0001.svg")).unwrap();
    assert!(svg.contains("gcode:cut") && svg.contains("gcode:rapid"));
    // A resumed program leaves out what the machine log says is done.
    let evidence: Vec<work_ir::Reconciliation> = program.run.operations[..6]
        .iter()
        .map(|op| work_ir::Reconciliation {
            operation_id: op.operation_id.clone(),
            input_digest: op.input_digest.clone(),
            outcome: "completed".into(),
            evidence: "machine_log".into(),
            note: None,
        })
        .chain(
            program.run.operations[6..]
                .iter()
                .map(|op| work_ir::Reconciliation {
                    operation_id: op.operation_id.clone(),
                    input_digest: op.input_digest.clone(),
                    outcome: "not_executed".into(),
                    evidence: "machine_log".into(),
                    note: None,
                }),
        )
        .collect();
    let settled = work_ir::reconcile(&plan, &program.run, &evidence).unwrap();
    let rest = work_ir::write_gcode(&plan, &profile, Some(&settled), &options).unwrap();
    assert_eq!(rest.already_completed.len(), 6);
    assert_eq!(rest.written.len(), plan.operations.len() - 6);
    assert!(
        !rest
            .text
            .contains(&format!("(op {} ", plan.operations[1].operation_id))
    );
    // The older export is unchanged: fixed millimetres, feeds and spindle.
    let reverse = folder.path().join("reverse.nc");
    document_svg::svg_to_document(
        fixture("drawing.svg"),
        &reverse,
        &document_svg::ReverseOptions::default(),
    )
    .unwrap();
    let old = std::fs::read_to_string(&reverse).unwrap();
    assert!(old.contains("M03 S1000") && old.contains("F1200.0"));
    assert!(!old.contains("(op "));
}

#[test]
fn docsvg_work_plans_simulates_resumes_and_writes_gcode() {
    let folder = tempfile::tempdir().unwrap();
    let docsvg = env!("CARGO_BIN_EXE_docsvg");
    let run = |args: &[&str]| {
        let output = Command::new(docsvg)
            .arg("work")
            .args(args)
            .output()
            .unwrap();
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).into_owned(),
        )
    };
    let path = |name: &str| folder.path().join(name).to_string_lossy().into_owned();
    let drawing = fixture("drawing.svg").to_string_lossy().into_owned();
    let job = fixture("job.json").to_string_lossy().into_owned();
    let profile = fixture("profile.json").to_string_lossy().into_owned();
    let (code, out) = run(&["validate", "--job", &job, "--profile", &profile]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = run(&[
        "plan",
        &drawing,
        "--job",
        &job,
        "--profile",
        &profile,
        "--output",
        &path("plan.json"),
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("planned") && out.contains("skipped svg-line-8#0 (duplicate)"),
        "{out}"
    );
    let (code, out) = run(&[
        "check",
        &path("plan.json"),
        "--profile",
        &profile,
        "--svg",
        &drawing,
        "--adapter",
        "gcode",
    ]);
    assert_eq!(code, 0, "{out}");
    let simulate = |extra: &[&str]| {
        let mut args = vec![
            "simulate".to_string(),
            path("plan.json"),
            "--profile".into(),
            profile.clone(),
            "--svg".into(),
            drawing.clone(),
            "--run".into(),
            path("run.json"),
            "--journal".into(),
            path("machine.json"),
            "--trace".into(),
            path("trace.json"),
            "--overlay".into(),
            path("overlay.svg"),
        ];
        args.extend(extra.iter().map(|s| s.to_string()));
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run(&refs)
    };
    let (code, out) = simulate(&["--max-operations", "4"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("partial: 4 sent"), "{out}");
    let (code, out) = simulate(&[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("completed: 13 sent, 4 already done"), "{out}");
    // The trace of the resumed run holds both parts.
    let overlay = std::fs::read_to_string(path("overlay.svg")).unwrap();
    assert_eq!(
        overlay.matches("data-operation-id=").count(),
        17,
        "{overlay}"
    );
    let trace: Value = serde_json::from_slice(&std::fs::read(path("trace.json")).unwrap()).unwrap();
    assert_eq!(trace["entries"].as_array().unwrap().len(), 17);
    let (code, out) = run(&[
        "reconcile",
        &path("run.json"),
        "--plan",
        &path("plan.json"),
        "--journal",
        &path("machine.json"),
    ]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = run(&[
        "gcode",
        &path("plan.json"),
        "--profile",
        &profile,
        "--output",
        &path("plan.nc"),
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(
        std::fs::read_to_string(path("plan.nc"))
            .unwrap()
            .contains("G21")
    );
    // Refused before output: a stale display, a calibration measured again.
    let (code, out) = run(&[
        "check",
        &path("plan.json"),
        "--profile",
        &profile,
        "--display-revision",
        "sha256:old",
    ]);
    assert_eq!(code, 1);
    assert!(out.contains("stale_display"), "{out}");
    let recalibrated = with(
        read_json("profile.json"),
        &[("/calibration/revision", json!("cal-2027-01-05"))],
    );
    std::fs::write(path("recalibrated.json"), recalibrated.to_string()).unwrap();
    let (code, out) = run(&[
        "gcode",
        &path("plan.json"),
        "--profile",
        &path("recalibrated.json"),
        "--output",
        &path("stale.nc"),
    ]);
    assert_eq!(code, 1);
    assert!(out.contains("stale_calibration"), "{out}");
    assert!(!folder.path().join("stale.nc").exists());
    let px = fixture("drawing-px.svg").to_string_lossy().into_owned();
    let (code, out) = run(&["plan", &px, "--job", &job, "--profile", &profile]);
    assert_eq!(code, 1);
    assert!(out.contains("unit_not_physical"), "{out}");
    let (code, _) = run(&[
        "plan",
        &path("missing.svg"),
        "--job",
        &job,
        "--profile",
        &profile,
    ]);
    assert_eq!(code, 2);
}
