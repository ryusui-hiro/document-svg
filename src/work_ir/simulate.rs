//! A simulated two-axis machine: it moves along each operation with the
//! profile's speed and acceleration limits, keeps its own journal of what
//! it did, and records a trace that maps back to the page, the SVG element
//! and its segment. [`compare`] measures the trace against the SVG's own
//! curves and [`overlay`] draws it over the page.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::document::WorkDocument;
use super::geometry::{self, distance};
use super::model::*;
use super::run::{SendOutcome, WorkAdapter};
use super::{SCHEMA_VERSION, round6};
use crate::ir::{Matrix, compose};
use crate::sdk::geometry::{apply, invert};
use crate::xml_escape::quoted as escape;

/// Faults to put into a simulation, to see what a resume does.
#[derive(Clone, Debug, Default)]
pub struct Faults {
    /// Operations the machine carries out, but whose result never comes
    /// back.
    pub lose_result_of: BTreeSet<String>,
    /// Operations lost on the way: never carried out, no result.
    pub drop: BTreeSet<String>,
}

/// The simulated machine.
pub struct SimulationAdapter {
    profile: MachineProfile,
    /// Machine units to page points.
    machine_to_page: Matrix,
    page_id: String,
    pub journal: MachineJournal,
    pub entries: Vec<TraceEntry>,
    pub faults: Faults,
    started: f64,
}

impl SimulationAdapter {
    /// A machine at the end state of `journal` (a fresh one when `None`),
    /// drawing traces onto the page of `plan`.
    #[must_use]
    pub fn new(
        profile: &MachineProfile,
        plan: &MotionRecipe,
        journal: Option<MachineJournal>,
    ) -> Self {
        let machine_to_page = plan
            .frames
            .as_ref()
            .and_then(|frames| {
                invert(frames.document_to_machine).map(|to_document| {
                    compose(
                        frames.page.matrix.unwrap_or(crate::ir::IDENTITY),
                        to_document,
                    )
                })
            })
            .unwrap_or(crate::ir::IDENTITY);
        let journal = journal.unwrap_or_else(|| MachineJournal {
            kind: JOURNAL_KIND.into(),
            machine_id: profile.machine_id.clone(),
            entries: Vec::new(),
            position: [profile.axes.x.min, profile.axes.y.min],
            time: 0.0,
        });
        Self {
            profile: profile.clone(),
            machine_to_page,
            page_id: plan.source.page_id.clone(),
            started: journal.time,
            journal,
            entries: Vec::new(),
            faults: Faults::default(),
        }
    }

    /// Seconds for a straight move of `length` with speed `v` and
    /// acceleration `a` from rest to rest (a trapezoid, or a triangle when
    /// the move is too short to reach `v`).
    fn move_time(length: f64, v: f64, a: f64) -> f64 {
        if length <= 0.0 {
            return 0.0;
        }
        if length >= v * v / a {
            length / v + v / a
        } else {
            2.0 * (length / a).sqrt()
        }
    }

    /// The speed and acceleration along the direction `from -> to`, limited
    /// by the operation and by each axis.
    fn limits(&self, from: [f64; 2], to: [f64; 2], speed: &SpeedCondition) -> (f64, f64) {
        let length = distance(from, to).max(1e-12);
        let (ux, uy) = (
            (to[0] - from[0]).abs() / length,
            (to[1] - from[1]).abs() / length,
        );
        let axes = &self.profile.axes;
        let along = |limit_x: f64, limit_y: f64, own: f64| {
            let mut value = own;
            if ux > 1e-12 {
                value = value.min(limit_x / ux);
            }
            if uy > 1e-12 {
                value = value.min(limit_y / uy);
            }
            value
        };
        (
            along(axes.x.max_speed, axes.y.max_speed, speed.max_speed),
            along(
                axes.x.max_acceleration,
                axes.y.max_acceleration,
                speed.max_acceleration,
            ),
        )
    }

    fn run(&mut self, operation: &Operation) -> TraceEntry {
        let mut time = self.journal.time;
        let start_time = time;
        let mut position = self.journal.position;
        let mut machine = vec![[position[0], position[1], round6(time)]];
        let settle = operation.speed.settle_ms / 1000.0;
        if operation.kind != OperationKind::MoveWithoutDrawing {
            time += settle;
        }
        let targets: &[[f64; 2]] = match operation.kind {
            // A move's path starts where the last operation ended; the
            // machine goes from where it really is.
            OperationKind::MoveWithoutDrawing => &operation.path[operation.path.len() - 1..],
            _ => &operation.path,
        };
        for target in targets {
            let (v, a) = self.limits(position, *target, &operation.speed);
            time += Self::move_time(distance(position, *target), v, a);
            position = *target;
            machine.push([position[0], position[1], round6(time)]);
        }
        if operation.kind != OperationKind::MoveWithoutDrawing {
            time += settle;
            if let Some(last) = machine.last_mut() {
                last[2] = round6(time);
            }
        }
        if operation.kind == OperationKind::TracePath {
            // The first point repeats the start the move reached.
            machine.remove(0);
        }
        self.journal.position = position;
        self.journal.time = time;
        TraceEntry {
            operation_id: operation.operation_id.clone(),
            kind: operation.kind,
            source: operation.source.clone(),
            tool: operation.tool.clone(),
            start_time: round6(start_time),
            end_time: round6(time),
            page: machine
                .iter()
                .map(|p| apply(self.machine_to_page, [p[0], p[1]]).map(round6))
                .collect(),
            machine,
        }
    }

    /// The trace of what this adapter did, for `run_id` and `plan`.
    #[must_use]
    pub fn trace(&self, run_id: &str, plan: &MotionRecipe) -> WorkTrace {
        WorkTrace {
            schema_version: SCHEMA_VERSION.into(),
            kind: TRACE_KIND.into(),
            run_id: run_id.into(),
            plan_id: plan.plan_id.clone(),
            kinematics: self.profile.kinematics.clone(),
            page_id: self.page_id.clone(),
            entries: self.entries.clone(),
            duration: round6(self.journal.time - self.started),
            comparisons: Vec::new(),
        }
    }
}

impl WorkAdapter for SimulationAdapter {
    fn name(&self) -> &str {
        "simulation"
    }

    fn supports_tool(&self, tool: &ToolProfile) -> Result<(), String> {
        match tool.kind.as_str() {
            "pen" | "camera" => Ok(()),
            other => Err(format!(
                "the simulation knows pens and cameras, not {other:?}"
            )),
        }
    }

    fn send(&mut self, run_id: &str, operation: &Operation) -> SendOutcome {
        if let Some(entry) = self.journal.entry(run_id, &operation.operation_id) {
            return if entry.input_digest == operation.input_digest {
                SendOutcome::AlreadyCompleted
            } else {
                SendOutcome::Conflict(format!(
                    "the machine ran {} of run {run_id} as {}, not {}",
                    operation.operation_id, entry.input_digest, operation.input_digest
                ))
            };
        }
        if self.faults.drop.contains(&operation.operation_id) {
            return SendOutcome::Uncertain("no answer from the machine".into());
        }
        let entry = self.run(operation);
        self.journal.entries.push(JournalEntry {
            run_id: run_id.into(),
            operation_id: operation.operation_id.clone(),
            input_digest: operation.input_digest.clone(),
            outcome: "completed".into(),
            time: entry.end_time,
        });
        self.entries.push(entry);
        if self.faults.lose_result_of.contains(&operation.operation_id) {
            return SendOutcome::Uncertain("the answer was lost on the way back".into());
        }
        SendOutcome::Completed
    }
}

/// Measures each traced operation of `trace` against the SVG it came from:
/// the largest distance from the exact curve to the path the machine took,
/// in machine units, within `plan.flattening.tolerance` or not.
#[must_use]
pub fn compare(
    plan: &MotionRecipe,
    document: &WorkDocument,
    trace: &WorkTrace,
) -> Vec<TraceComparison> {
    let Some(frames) = &plan.frames else {
        return Vec::new();
    };
    let to_machine = frames.document_to_machine;
    let tolerance = plan.flattening.tolerance;
    let mut out = Vec::new();
    for entry in &trace.entries {
        if entry.kind != OperationKind::TracePath {
            continue;
        }
        let Some(source) = &entry.source else {
            continue;
        };
        let Some(piece) = document.svg.pieces.iter().find(|piece| {
            piece.source.ordinal == source.ordinal && piece.source.segment == source.segment
        }) else {
            continue;
        };
        let path: Vec<[f64; 2]> = entry.machine.iter().map(|p| [p[0], p[1]]).collect();
        let exact = geometry::sample(&piece.subpath, to_machine, 64);
        let deviation = geometry::hausdorff_one_way(&exact, &path)
            .max(geometry::hausdorff_one_way(&path, &exact));
        out.push(TraceComparison {
            operation_id: entry.operation_id.clone(),
            source: source.clone(),
            max_deviation: round6(deviation),
            // Coordinates are kept to 1e-6.
            within_tolerance: deviation <= tolerance + 1e-5,
        });
    }
    out
}

/// Two decimals, written the way every SVG writer here does (`crate::svg::number`).
fn number(value: f64) -> String {
    crate::svg::number(value, 2)
}

/// The page with the trace drawn over it, as one SVG: traces in blue
/// (`data-operation-id`, `data-element-id`, `data-segment`), moves dashed
/// grey, captures as orange rings, and the operations of `run` still
/// uncertain as dashed red outlines of their planned path. The page is
/// embedded as a picture by the SDK's overlay; removing the group
/// `docsvg-work-trace` leaves it as drawn.
#[must_use]
pub fn overlay(
    document: &WorkDocument,
    plan: &MotionRecipe,
    trace: &WorkTrace,
    run: Option<&WorkRun>,
) -> String {
    let page = &document.manifest.pages[0];
    let base = crate::sdk::overlay::compose(
        page,
        document.page_svg.as_bytes(),
        &[],
        &[],
        &crate::sdk::OverlayOptions::default(),
    );
    let machine_to_page = plan.frames.as_ref().and_then(|frames| {
        invert(frames.document_to_machine).map(|to_document| {
            compose(
                frames.page.matrix.unwrap_or(crate::ir::IDENTITY),
                to_document,
            )
        })
    });
    let mut group = String::new();
    let _ = writeln!(
        group,
        "  <g id=\"docsvg-work-trace\" data-plan-id=\"{}\" data-run-id=\"{}\" fill=\"none\" stroke-linecap=\"round\" stroke-linejoin=\"round\">",
        escape(&plan.plan_id),
        escape(&trace.run_id)
    );
    let source_attributes = |source: &Option<SourceRef>| match source {
        Some(source) => format!(
            " data-element-id=\"{}\" data-segment=\"{}\"{}",
            escape(&source.element_id.clone().unwrap_or_default()),
            source.segment,
            source
                .svg_id
                .as_ref()
                .map(|id| format!(" data-svg-id=\"{}\"", escape(id)))
                .unwrap_or_default()
        ),
        None => String::new(),
    };
    for entry in &trace.entries {
        let points: Vec<String> = entry
            .page
            .iter()
            .map(|p| format!("{},{}", number(p[0]), number(p[1])))
            .collect();
        match entry.kind {
            OperationKind::TracePath => {
                let _ = writeln!(
                    group,
                    "    <polyline points=\"{}\" stroke=\"#1f6feb\" stroke-width=\"0.6\" data-operation-id=\"{}\" data-kind=\"tracePath\"{}/>",
                    points.join(" "),
                    escape(&entry.operation_id),
                    source_attributes(&entry.source)
                );
            }
            OperationKind::MoveWithoutDrawing => {
                let _ = writeln!(
                    group,
                    "    <polyline points=\"{}\" stroke=\"#8c959f\" stroke-width=\"0.3\" stroke-dasharray=\"1.5 1.5\" data-operation-id=\"{}\" data-kind=\"moveWithoutDrawing\"/>",
                    points.join(" "),
                    escape(&entry.operation_id)
                );
            }
            OperationKind::CaptureAtPoint => {
                if let Some(at) = entry.page.last() {
                    let _ = writeln!(
                        group,
                        "    <circle cx=\"{}\" cy=\"{}\" r=\"2\" stroke=\"#d97706\" stroke-width=\"0.6\" data-operation-id=\"{}\" data-kind=\"captureAtPoint\"{}/>",
                        number(at[0]),
                        number(at[1]),
                        escape(&entry.operation_id),
                        source_attributes(&entry.source)
                    );
                }
            }
        }
    }
    if let (Some(run), Some(machine_to_page)) = (run, machine_to_page) {
        for record in &run.operations {
            if !matches!(record.status, WorkStatus::Uncertain | WorkStatus::Sent) {
                continue;
            }
            let Some(op) = plan.operation(&record.operation_id) else {
                continue;
            };
            let points: Vec<String> = op
                .path
                .iter()
                .map(|p| {
                    let p = apply(machine_to_page, *p);
                    format!("{},{}", number(p[0]), number(p[1]))
                })
                .collect();
            let _ = writeln!(
                group,
                "    <polyline points=\"{}\" stroke=\"#cf222e\" stroke-width=\"0.8\" stroke-dasharray=\"2 1\" data-operation-id=\"{}\" data-status=\"uncertain\"{}/>",
                points.join(" "),
                escape(&op.operation_id),
                source_attributes(&op.source)
            );
        }
    }
    group.push_str("  </g>\n");
    match base.rfind("</svg>") {
        Some(end) => format!("{}{}{}", &base[..end], group, &base[end..]),
        None => base + &group,
    }
}

#[cfg(test)]
mod number_tests {
    use super::number;

    #[test]
    fn trace_numbers_keep_two_decimals_and_stay_readable_svg() {
        assert_eq!(number(12.345), "12.35");
        assert_eq!(number(0.125), "0.13");
        assert_eq!(number(2.5), "2.5");
        assert_eq!(number(3.0), "3");
        assert_eq!(number(-0.001), "0");
        // These were written as `NaN` and `inf`, which no SVG reader accepts.
        assert_eq!(number(f64::NAN), "0");
        assert_eq!(number(f64::INFINITY), "0");
        assert_eq!(number(f64::NEG_INFINITY), "0");
    }
}
