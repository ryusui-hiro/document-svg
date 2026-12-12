//! The G-code adapter: a plan written as a G-code program with the units,
//! feeds and tool lines of the machine profile.
//!
//! This is a different path from `docsvg reverse --format gcode`
//! ([`crate::cad::gcode::writer`]), which writes any SVG's lines with fixed
//! millimetres, feeds, Z heights and spindle lines and no calibration. Here
//! nothing is fixed: a profile without the lines a tool needs is refused,
//! every coordinate is in the calibrated machine frame, and each operation
//! is marked with its id and input digest so the machine's log can be
//! reconciled with the run.

use serde::{Deserialize, Serialize};

use super::model::*;
use super::run::{ExecuteOptions, Refusal, SendOutcome, WorkAdapter, preflight, resume_run};

/// The adapter's name in run records.
pub const ADAPTER: &str = "gcode";

/// What a G-code adapter can drive: a pen with lines to put it down and
/// lift it, a camera with lines to take a picture.
pub struct GcodeCapabilities;

impl WorkAdapter for GcodeCapabilities {
    fn name(&self) -> &str {
        ADAPTER
    }

    fn supports_tool(&self, tool: &ToolProfile) -> Result<(), String> {
        let lines = tool.gcode.clone().unwrap_or_default();
        match tool.kind.as_str() {
            "pen" if !lines.down.is_empty() && !lines.up.is_empty() => Ok(()),
            "pen" => Err("the profile gives no gcode.down and gcode.up lines for it".into()),
            "camera" if !lines.capture.is_empty() => Ok(()),
            "camera" => Err("the profile gives no gcode.capture lines for it".into()),
            other => Err(format!(
                "G-code here drives pens and cameras, not {other:?}"
            )),
        }
    }

    fn send(&mut self, _run_id: &str, _operation: &Operation) -> SendOutcome {
        SendOutcome::Failed("a G-code program is written with write_gcode".into())
    }
}

/// A program, and the run with what it holds marked `sent`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GcodeProgram {
    pub text: String,
    /// Operations in the program, in order.
    pub written: Vec<String>,
    /// Operations left out because the run has them completed.
    pub already_completed: Vec<String>,
    /// Operations left for a later program.
    pub pending: Vec<String>,
    /// The run: the written operations are `sent` until the machine's log
    /// says they ran (see [`super::reconcile`]).
    pub run: WorkRun,
}

fn coordinate(value: f64) -> String {
    let text = format!("{:.4}", value + 0.0);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

fn comment(text: &str) -> String {
    // Parentheses end a comment; keep them out of it.
    format!("({})", text.replace(['(', ')'], " "))
}

/// Writes the operations of `plan` that the run has not completed as a
/// G-code program, after the same checks as [`super::execute`].
///
/// # Errors
///
/// A refusal from the checks: stale calibration or display, another
/// machine, unit or profile revision, a tool without its lines, a target
/// out of reach, a draft job, a run conflict or uncertain operations.
pub fn write_gcode(
    plan: &MotionRecipe,
    profile: &MachineProfile,
    previous: Option<&WorkRun>,
    options: &ExecuteOptions,
) -> Result<GcodeProgram, Refusal> {
    let capabilities = GcodeCapabilities;
    preflight(plan, profile, &capabilities, options)?;
    let units = match profile.unit.as_str() {
        "mm" => "G21",
        "in" => "G20",
        other => {
            return Err(Refusal {
                code: "unit_mismatch".into(),
                message: format!(
                    "G-code has millimetres (G21) and inches (G20); the profile is in {other}"
                ),
            });
        }
    };
    let mut run = resume_run(plan, ADAPTER, previous, options)?;
    let tool_lines = |id: &str| {
        profile
            .tool(id)
            .and_then(|tool| tool.gcode.clone())
            .unwrap_or_default()
    };
    let mut text = String::new();
    let mut line = |value: &str| {
        text.push_str(value);
        text.push('\n');
    };
    line(&comment(&format!(
        "document-svg work plan {} run {}",
        plan.plan_id, run.run_id
    )));
    line(&comment(&format!(
        "machine {} revision {} calibration {} unit {}",
        plan.machine.machine_id,
        plan.machine.revision,
        plan.calibration
            .as_ref()
            .map_or("none", |c| c.revision.as_str()),
        plan.units.length
    )));
    line(&comment(&format!(
        "source sha256 {} display {}",
        plan.source.source_sha256, plan.source.display_revision
    )));
    line(&comment(
        "profile path: units, feeds and tool lines come from the machine profile",
    ));
    if let Some(dialect) = profile.gcode.as_ref().and_then(|g| g.dialect.as_ref()) {
        line(&comment(&format!("dialect {dialect}")));
    }
    line(units);
    line("G90");
    for start in profile
        .gcode
        .as_ref()
        .map(|g| g.start.as_slice())
        .unwrap_or(&[])
    {
        line(start);
    }
    let pen = plan
        .tools
        .iter()
        .find(|tool| tool.kind == "pen")
        .map(|tool| tool.tool_id.clone())
        .unwrap_or_default();
    for up in &tool_lines(&pen).up {
        line(up);
    }
    let budget = options.max_operations.unwrap_or(usize::MAX);
    let mut written = Vec::new();
    let mut already_completed = Vec::new();
    // Where the program has put the machine; unknown at its start.
    let mut at: Option<[f64; 2]> = None;
    for op in &plan.operations {
        let record = run
            .operations
            .iter_mut()
            .find(|record| record.operation_id == op.operation_id)
            .expect("checked by resume_run");
        if record.status == WorkStatus::Completed {
            already_completed.push(op.operation_id.clone());
            continue;
        }
        if written.len() >= budget {
            continue;
        }
        let label = op
            .source
            .as_ref()
            .map(|source| format!(" {}", source.label()))
            .unwrap_or_default();
        line(&comment(&format!(
            "op {} {}{} {}",
            op.operation_id,
            op.kind.name(),
            label,
            op.input_digest
        )));
        let start = op.path[0];
        let rapid =
            |point: [f64; 2]| format!("G0 X{} Y{}", coordinate(point[0]), coordinate(point[1]));
        match op.kind {
            OperationKind::MoveWithoutDrawing => {
                let target = *op.path.last().unwrap_or(&start);
                line(&rapid(target));
                at = Some(target);
            }
            OperationKind::TracePath => {
                if at != Some(start) {
                    line(&rapid(start));
                }
                let lines = tool_lines(&op.tool.tool_id);
                for down in &lines.down {
                    line(down);
                }
                let feed = coordinate(op.speed.max_speed * 60.0);
                for (index, point) in op.path.iter().enumerate().skip(1) {
                    if index == 1 {
                        line(&format!(
                            "G1 X{} Y{} F{feed}",
                            coordinate(point[0]),
                            coordinate(point[1])
                        ));
                    } else {
                        line(&format!(
                            "G1 X{} Y{}",
                            coordinate(point[0]),
                            coordinate(point[1])
                        ));
                    }
                }
                for up in &lines.up {
                    line(up);
                }
                at = op.path.last().copied();
            }
            OperationKind::CaptureAtPoint => {
                if at != Some(start) {
                    line(&rapid(start));
                }
                for capture in &tool_lines(&op.tool.tool_id).capture {
                    line(capture);
                }
                at = Some(start);
            }
        }
        record.status = WorkStatus::Sent;
        record.attempts += 1;
        record.reason =
            Some("written to a G-code program; reconcile with the machine's log".into());
        written.push(op.operation_id.clone());
    }
    for up in &tool_lines(&pen).up {
        line(up);
    }
    let end = profile
        .gcode
        .as_ref()
        .map(|g| g.end.clone())
        .unwrap_or_default();
    if end.is_empty() {
        line("M2");
    } else {
        for value in &end {
            line(value);
        }
    }
    run.recount();
    if !written.is_empty() {
        run.reasons = vec![format!(
            "{} operation(s) written to a G-code program wait for the machine's log",
            written.len()
        )];
    }
    let pending = run
        .operations
        .iter()
        .filter(|op| op.status == WorkStatus::Pending)
        .map(|op| op.operation_id.clone())
        .collect();
    Ok(GcodeProgram {
        text,
        written,
        already_completed,
        pending,
        run,
    })
}
