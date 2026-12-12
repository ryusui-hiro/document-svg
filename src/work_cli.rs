//! `docsvg work`: the command line of `document_svg::work_ir`.

use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::Parser;
use document_svg::work_ir::{
    self, ExecuteOptions, MachineJournal, MachineProfile, MotionRecipe, Reconciliation,
    SimulationAdapter, WorkDocument, WorkJob, WorkRun,
};
use serde_json::Value;

#[derive(Debug, Parser)]
#[command(
    name = "docsvg work",
    about = "Turn the lines and points of an SVG into a work plan for a calibrated two-axis machine (trace, move, capture), check it against the machine, simulate it, write it as G-code, and resume a run without doing anything twice",
    after_help = "Examples:\n  docsvg work validate --job job.json --profile plotter.json\n  docsvg work plan drawing.svg --job job.json --profile plotter.json --output plan.json\n  docsvg work check plan.json --profile plotter.json --svg drawing.svg\n  docsvg work simulate plan.json --profile plotter.json --svg drawing.svg --run run.json --journal machine.json --trace trace.json --overlay overlay.svg\n  docsvg work reconcile run.json --plan plan.json --journal machine.json\n  docsvg work gcode plan.json --profile plotter.json --svg drawing.svg --output plan.nc\n\nThe drawing is never scaled by guess: document pt and screen px are not\nmillimetres. The job places it by the size the SVG declares in mm, cm or in,\nby a scale, or by measured points; the profile's calibration places the\nsurface on the machine. This G-code is written with the profile's units,\nfeeds and tool lines; `docsvg reverse --format gcode` is the older fixed\nexport and is unchanged.\nExit status 0 means valid, planned, ready, completed or written; 1 means\ninvalid, blocked, refused, uncertain or not finished; 2 means a file could\nnot be read."
)]
pub struct WorkCli {
    #[command(subcommand)]
    command: WorkCommand,
}

#[derive(Debug, clap::Args)]
struct Machine {
    /// The machine profile: axes, tools, calibration.
    #[arg(long, value_name = "PROFILE")]
    profile: PathBuf,
    /// The drawing the plan was made from: its display revision is checked,
    /// and it is what a trace is compared with and drawn over.
    #[arg(long, value_name = "SVG")]
    svg: Option<PathBuf>,
    /// The display revision the application shows, instead of --svg.
    #[arg(long, value_name = "REVISION", conflicts_with = "svg")]
    display_revision: Option<String>,
    /// Send a plan whose job is still a draft (a simulation allows it).
    #[arg(long)]
    allow_draft: bool,
}

#[derive(Debug, clap::Subcommand)]
enum WorkCommand {
    /// Check a job and a machine profile on their own.
    Validate {
        #[arg(long, value_name = "JOB")]
        job: Option<PathBuf>,
        #[arg(long, value_name = "PROFILE")]
        profile: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Plan the work of a drawing; prints a summary, or writes the plan.
    Plan {
        drawing: PathBuf,
        #[arg(long, value_name = "JOB")]
        job: PathBuf,
        #[arg(long, value_name = "PROFILE")]
        profile: PathBuf,
        /// Document id to record. Default: doc- and the start of the source hash.
        #[arg(long, value_name = "ID")]
        document_id: Option<String>,
        /// Write the plan here.
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Print the plan as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Check a plan against the machine as it is now, sending nothing.
    Check {
        plan: PathBuf,
        #[command(flatten)]
        machine: Machine,
        /// The adapter whose tools are checked: simulation or gcode.
        #[arg(long, default_value = "simulation", value_parser = ["simulation", "gcode"])]
        adapter: String,
    },
    /// Run a plan on the simulated two-axis machine.
    Simulate {
        plan: PathBuf,
        #[command(flatten)]
        machine: Machine,
        /// The run record: read when it exists (a resume), then updated.
        #[arg(long, value_name = "RUN")]
        run: Option<PathBuf>,
        /// The simulated machine's own journal: read when it exists, then updated.
        #[arg(long, value_name = "FILE")]
        journal: Option<PathBuf>,
        /// The run id. Default: derived from the plan.
        #[arg(long, value_name = "ID")]
        run_id: Option<String>,
        /// Send at most N operations now; run again to carry on.
        #[arg(long, value_name = "N")]
        max_operations: Option<usize>,
        /// Fault: carry out OPERATION but lose its result.
        #[arg(long, value_name = "OPERATION")]
        lose_result: Vec<String>,
        /// Fault: lose OPERATION on the way, never carried out.
        #[arg(long, value_name = "OPERATION")]
        drop: Vec<String>,
        /// Write the trace (machine and page points, element and segment).
        #[arg(long, value_name = "FILE")]
        trace: Option<PathBuf>,
        /// Write the page with the trace drawn over it (needs --svg).
        #[arg(long, value_name = "FILE", requires = "svg")]
        overlay: Option<PathBuf>,
    },
    /// Settle operations whose result was lost, from a journal or evidence.
    Reconcile {
        run: PathBuf,
        #[arg(long, value_name = "PLAN")]
        plan: PathBuf,
        /// A machine journal (document-svg/machine-journal).
        #[arg(long, value_name = "FILE", required_unless_present = "evidence")]
        journal: Option<PathBuf>,
        /// A list of {operationId, inputDigest, outcome, evidence, note}.
        #[arg(long, value_name = "FILE", conflicts_with = "journal")]
        evidence: Option<PathBuf>,
        /// Write the run here instead of over RUN.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Write the operations not done yet as a G-code program.
    Gcode {
        plan: PathBuf,
        #[command(flatten)]
        machine: Machine,
        /// The run record: completed operations are left out, written ones
        /// are recorded as sent.
        #[arg(long, value_name = "RUN")]
        run: Option<PathBuf>,
        /// Write at most N operations.
        #[arg(long, value_name = "N")]
        max_operations: Option<usize>,
        #[arg(short, long)]
        output: PathBuf,
    },
}

pub fn run(cli: WorkCli) -> anyhow::Result<()> {
    match execute(cli) {
        Ok(code) => {
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        Err(error) => {
            eprintln!("error: {error:#}");
            std::process::exit(2);
        }
    }
}

fn read_json(path: &Path) -> anyhow::Result<Value> {
    let bytes =
        std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("{} is not JSON", path.display()))
}

fn read<T: serde::de::DeserializeOwned>(path: &Path, what: &str) -> anyhow::Result<T> {
    serde_json::from_value(read_json(path)?)
        .with_context(|| format!("{} is not a {what}", path.display()))
}

fn write_json_atomic(path: &Path, value: &impl serde::Serialize) -> anyhow::Result<()> {
    let mut json = serde_json::to_vec_pretty(value)?;
    json.push(b'\n');
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, json)
        .with_context(|| format!("failed to write {}", temporary.display()))?;
    std::fs::rename(&temporary, path).with_context(|| format!("failed to write {}", path.display()))
}

fn print_json(value: &impl serde::Serialize) -> anyhow::Result<()> {
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, value)?;
    stdout.write_all(b"\n")?;
    Ok(())
}

fn options(machine: &Machine, document: Option<&WorkDocument>) -> ExecuteOptions {
    ExecuteOptions {
        display_revision: document
            .map(|document| document.display_revision.clone())
            .or_else(|| machine.display_revision.clone()),
        allow_draft: machine.allow_draft,
        ..ExecuteOptions::default()
    }
}

fn open(machine: &Machine) -> anyhow::Result<Option<WorkDocument>> {
    machine
        .svg
        .as_deref()
        .map(|path| {
            WorkDocument::open(path, None)
                .with_context(|| format!("failed to read {}", path.display()))
        })
        .transpose()
}

fn execute(cli: WorkCli) -> anyhow::Result<i32> {
    match cli.command {
        WorkCommand::Validate { job, profile, json } => {
            let job: Option<WorkJob> = job
                .as_deref()
                .map(|path| read(path, "work job"))
                .transpose()?;
            let profile: Option<MachineProfile> = profile
                .as_deref()
                .map(|path| read(path, "machine profile"))
                .transpose()?;
            let issues = work_ir::validate(job.as_ref(), profile.as_ref());
            if json {
                print_json(&serde_json::json!({"valid": issues.is_empty(), "issues": issues}))?;
            } else {
                for issue in &issues {
                    println!(
                        "{}: {}: {}: {}",
                        issue.severity, issue.code, issue.path, issue.message
                    );
                }
                println!("{} issue(s)", issues.len());
            }
            Ok(i32::from(!issues.is_empty()))
        }
        WorkCommand::Plan {
            drawing,
            job,
            profile,
            document_id,
            output,
            json,
        } => {
            let job: WorkJob = read(&job, "work job")?;
            let profile: MachineProfile = read(&profile, "machine profile")?;
            let document = WorkDocument::open(&drawing, document_id)
                .with_context(|| format!("failed to read {}", drawing.display()))?;
            let plan = work_ir::plan(&document, &job, &profile);
            if let Some(path) = &output {
                write_json_atomic(path, &plan)?;
            }
            if json {
                print_json(&plan)?;
            } else {
                print_plan(&plan);
            }
            Ok(i32::from(
                plan.status != document_svg::sdk::recipe::RunStatus::Planned,
            ))
        }
        WorkCommand::Check {
            plan,
            machine,
            adapter,
        } => {
            let plan: MotionRecipe = read(&plan, "work plan")?;
            let profile: MachineProfile = read(&machine.profile, "machine profile")?;
            let document = open(&machine)?;
            let mut options = options(&machine, document.as_ref());
            if adapter == "simulation" {
                options.allow_draft = true;
            }
            let result = if adapter == "gcode" {
                work_ir::preflight(
                    &plan,
                    &profile,
                    &work_ir::gcode::GcodeCapabilities,
                    &options,
                )
            } else {
                let simulation = SimulationAdapter::new(&profile, &plan, None);
                work_ir::preflight(&plan, &profile, &simulation, &options)
            };
            match result {
                Ok(()) => {
                    println!("{}: ready for {adapter}", plan.plan_id);
                    Ok(0)
                }
                Err(refusal) => {
                    println!("{}: refused: {refusal}", plan.plan_id);
                    Ok(1)
                }
            }
        }
        WorkCommand::Simulate {
            plan,
            machine,
            run,
            journal,
            run_id,
            max_operations,
            lose_result,
            drop,
            trace,
            overlay,
        } => {
            let plan: MotionRecipe = read(&plan, "work plan")?;
            let profile: MachineProfile = read(&machine.profile, "machine profile")?;
            let document = open(&machine)?;
            let previous: Option<WorkRun> = match &run {
                Some(path) if path.exists() => Some(read(path, "work run")?),
                _ => None,
            };
            let stored_journal: Option<MachineJournal> = match &journal {
                Some(path) if path.exists() => Some(read(path, "machine journal")?),
                _ => None,
            };
            let mut adapter = SimulationAdapter::new(&profile, &plan, stored_journal);
            adapter.faults.lose_result_of = lose_result.into_iter().collect();
            adapter.faults.drop = drop.into_iter().collect();
            let mut options = options(&machine, document.as_ref());
            options.allow_draft = true;
            options.run_id = run_id;
            options.max_operations = max_operations;
            let report = match work_ir::execute(
                &plan,
                &profile,
                previous.as_ref(),
                &mut adapter,
                &options,
            ) {
                Ok(report) => report,
                Err(refusal) => {
                    println!("not run: {refusal}");
                    return Ok(1);
                }
            };
            // The machine's journal first: a crash before the run is written
            // resumes from the old run, and the journal says what ran.
            if let Some(path) = &journal {
                write_json_atomic(path, &adapter.journal)?;
            }
            if let Some(path) = &run {
                write_json_atomic(path, &report.run)?;
            }
            let mut work_trace = adapter.trace(&report.run_id, &plan);
            // A resumed run adds to the trace of the same run and plan.
            if let Some(path) = trace.as_ref().filter(|path| path.is_file())
                && let Ok(earlier) = serde_json::from_value::<work_ir::WorkTrace>(read_json(path)?)
            {
                work_trace.continue_from(&earlier);
            }
            if let Some(document) = &document {
                work_trace.comparisons = work_ir::compare(&plan, document, &work_trace);
            }
            if let Some(path) = &trace {
                write_json_atomic(path, &work_trace)?;
            }
            if let (Some(path), Some(document)) = (&overlay, &document) {
                let svg = work_ir::overlay(document, &plan, &work_trace, Some(&report.run));
                std::fs::write(path, svg)
                    .with_context(|| format!("failed to write {}", path.display()))?;
            }
            println!(
                "{} {}: {} sent, {} already done, {} uncertain, {} failed, {} pending; {:.3} s simulated",
                report.run_id,
                report.run.status.name(),
                report.sent.len(),
                report.already_completed.len(),
                report.uncertain.len(),
                report.failed.len(),
                report.pending.len(),
                work_trace.duration
            );
            let off: Vec<_> = work_trace
                .comparisons
                .iter()
                .filter(|comparison| !comparison.within_tolerance)
                .collect();
            for comparison in &off {
                println!(
                    "  {} ({}) strays {} from the drawing",
                    comparison.operation_id,
                    comparison.source.label(),
                    comparison.max_deviation
                );
            }
            if let Some(stopped) = &report.stopped {
                println!("  stopped: {stopped}");
            }
            let done = report.run.status == document_svg::sdk::recipe::RunStatus::Completed;
            Ok(i32::from(!done || !off.is_empty()))
        }
        WorkCommand::Reconcile {
            run,
            plan,
            journal,
            evidence,
            output,
        } => {
            let stored: WorkRun = read(&run, "work run")?;
            let plan: MotionRecipe = read(&plan, "work plan")?;
            let evidence: Vec<Reconciliation> = match (&journal, &evidence) {
                (Some(path), _) => {
                    let journal: MachineJournal = read(path, "machine journal")?;
                    work_ir::evidence_from_journal(&stored, &journal)
                }
                (None, Some(path)) => read(path, "list of reconciliations")?,
                (None, None) => Vec::new(),
            };
            match work_ir::reconcile(&plan, &stored, &evidence) {
                Ok(updated) => {
                    write_json_atomic(output.as_deref().unwrap_or(&run), &updated)?;
                    println!(
                        "{} {}: {} completed, {} pending, {} uncertain",
                        updated.run_id,
                        updated.status.name(),
                        updated.progress.completed,
                        updated.progress.pending,
                        updated.progress.uncertain
                    );
                    Ok(i32::from(updated.progress.uncertain > 0))
                }
                Err(refusal) => {
                    println!("not reconciled: {refusal}");
                    Ok(1)
                }
            }
        }
        WorkCommand::Gcode {
            plan,
            machine,
            run,
            max_operations,
            output,
        } => {
            let plan: MotionRecipe = read(&plan, "work plan")?;
            let profile: MachineProfile = read(&machine.profile, "machine profile")?;
            let document = open(&machine)?;
            let previous: Option<WorkRun> = match &run {
                Some(path) if path.exists() => Some(read(path, "work run")?),
                _ => None,
            };
            let mut options = options(&machine, document.as_ref());
            options.max_operations = max_operations;
            match work_ir::write_gcode(&plan, &profile, previous.as_ref(), &options) {
                Ok(program) => {
                    std::fs::write(&output, &program.text)
                        .with_context(|| format!("failed to write {}", output.display()))?;
                    if let Some(path) = &run {
                        write_json_atomic(path, &program.run)?;
                    }
                    println!(
                        "{}: {} operation(s) written, {} already done, {} left for later",
                        output.display(),
                        program.written.len(),
                        program.already_completed.len(),
                        program.pending.len()
                    );
                    Ok(0)
                }
                Err(refusal) => {
                    println!("not written: {refusal}");
                    Ok(1)
                }
            }
        }
    }
}

fn print_plan(plan: &MotionRecipe) {
    println!("{} {}", plan.plan_id, plan.status.name());
    for reason in &plan.reasons {
        println!("  {reason}");
    }
    let summary = &plan.summary;
    if !plan.operations.is_empty() {
        println!(
            "  {} operation(s): {} trace(s) ({} closed), {} move(s), {} capture(s); {} point(s)",
            summary.operations,
            summary.traces,
            summary.closed_contours,
            summary.moves,
            summary.captures,
            summary.points
        );
        println!(
            "  drawing {} {unit}, travel {} {unit} ({} {unit} in drawing order); largest flattening deviation {} {unit}",
            summary.draw_length,
            summary.travel_length,
            plan.ordering
                .as_ref()
                .map_or(0.0, |o| o.travel_length_in_draw_order),
            summary.max_deviation,
            unit = plan.units.length
        );
    }
    for item in &plan.skipped {
        println!(
            "  skipped {} ({}): {}",
            item.source.label(),
            item.reason,
            item.message
        );
    }
    for issue in plan.issues.iter().filter(|issue| !issue.is_error()) {
        println!("  warning: {}", issue.message);
    }
}
