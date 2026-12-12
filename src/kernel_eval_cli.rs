//! `docsvg kernel-eval`: output quality against instruction cost for
//! geometry kernels.

use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::{Parser, Subcommand};
use document_svg::kernel_eval::{
    ImportOptions, MAX_DOCUMENT_BYTES, Refusal, Report, SCHEMA, builtin_kernels, chart, compare,
    evaluate, import_trace, parse_report, table, to_json,
};

#[derive(Debug, Parser)]
#[command(
    name = "docsvg kernel-eval",
    about = "Map the output quality of geometry kernels (curve flattening, simplification, path compaction, rasterisation) to their cost on SVG cases: a quality-versus-cost table with Pareto fronts, external measurements imported apart, and a regression comparison of two kernels",
    after_help = "Examples:\n  docsvg kernel-eval kernels\n  docsvg kernel-eval run plan.json --output out\n  docsvg kernel-eval import out/report.json trace.jsonl --output measured.json\n  docsvg kernel-eval compare out/report.json --base-kernel flatten.uniform@1 --candidate-kernel flatten.adaptive@1\n\nExit status: 0 on success, 1 when compare rejects the candidate, 3 when a\nplan, trace or comparison was refused (nothing is run, imported or ranked).\nCosts are counted by docsvg (abstract instructions, points, bytes, pixels);\nno CPU is measured."
)]
pub struct KernelEvalCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// List the built-in kernels with their parameters, as JSON.
    Kernels,
    /// Run a plan: writes report.json and pareto.svg and prints the table.
    Run {
        plan: PathBuf,
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        /// Print the report as JSON instead of the table.
        #[arg(long)]
        json: bool,
    },
    /// Attach external measurements (a JSON Lines trace) to a report.
    Import {
        report: PathBuf,
        trace: PathBuf,
        /// Write the report with the measurements here.
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        /// Refuse a trace of any other build.
        #[arg(long, value_name = "BUILD_ID")]
        expect_build: Option<String>,
    },
    /// Compare a candidate kernel with a baseline on the same cases and
    /// print the comparison as JSON. Quality first: exit status 1 when the
    /// candidate is rejected.
    Compare {
        base: PathBuf,
        /// The candidate's report; the base report when left out.
        candidate: Option<PathBuf>,
        #[arg(long, value_name = "ID@VERSION")]
        base_kernel: Option<String>,
        #[arg(long, value_name = "ID@VERSION")]
        candidate_kernel: Option<String>,
        /// Also write the comparison here.
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Print the table of a report.
    Table { report: PathBuf },
    /// Print the JSON Schema of plans, reports, comparisons and trace lines.
    Schema,
}

fn read_text(path: &Path) -> anyhow::Result<String> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("failed to read {}", path.display()))?;
    if metadata.len() > MAX_DOCUMENT_BYTES as u64 {
        anyhow::bail!(
            "{} is larger than {MAX_DOCUMENT_BYTES} bytes",
            path.display()
        );
    }
    std::fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))
}

fn write(path: &Path, text: &str) -> anyhow::Result<()> {
    std::fs::write(path, text).with_context(|| format!("failed to write {}", path.display()))
}

fn refuse(refusals: &[Refusal]) -> ! {
    println!(
        "{}",
        to_json(&serde_json::json!({"ok": false, "refusals": refusals})).trim_end()
    );
    for refusal in refusals {
        eprintln!("refused: {refusal}");
    }
    std::process::exit(3);
}

fn load_report(path: &Path) -> anyhow::Result<Report> {
    match parse_report(&read_text(path)?) {
        Ok(report) => Ok(report),
        Err(refusal) => refuse(&[refusal]),
    }
}

pub fn run(cli: KernelEvalCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Kernels => {
            let kernels: Vec<serde_json::Value> = builtin_kernels()
                .iter()
                .map(|kernel| {
                    let d = kernel.descriptor();
                    serde_json::json!({
                        "id": d.id, "version": d.version, "family": d.family,
                        "build_id": d.build_id, "implementation": d.implementation,
                        "parameters": d.parameters, "counters": d.counters,
                        "objective": d.objective, "notes": d.notes,
                    })
                })
                .collect();
            print!("{}", to_json(&kernels));
            Ok(())
        }
        Command::Run { plan, output, json } => {
            let text = read_text(&plan)?;
            let base = plan.parent().unwrap_or_else(|| Path::new("."));
            let report = match evaluate(&text, base) {
                Ok(report) => report,
                Err(refusals) => refuse(&refusals),
            };
            std::fs::create_dir_all(&output)
                .with_context(|| format!("failed to create {}", output.display()))?;
            write(&output.join("report.json"), &to_json(&report))?;
            write(&output.join("pareto.svg"), &chart(&report))?;
            if json {
                print!("{}", to_json(&report));
            } else {
                print!("{}", table(&report));
                eprintln!(
                    "Wrote {} and {} ({} rows, digest {})",
                    output.join("report.json").display(),
                    output.join("pareto.svg").display(),
                    report.rows.len(),
                    report.digest
                );
            }
            Ok(())
        }
        Command::Import {
            report,
            trace,
            output,
            expect_build,
        } => {
            let loaded = load_report(&report)?;
            let options = ImportOptions {
                expected_build: expect_build,
            };
            match import_trace(&loaded, &read_text(&trace)?, &options) {
                Ok(updated) => {
                    write(&output, &to_json(&updated))?;
                    let set = updated.measurements.last().expect("one set was added");
                    eprintln!(
                        "Imported {} {} rows of {}@{} on {} ({}) into {}",
                        set.rows.len(),
                        set.kind,
                        set.kernel,
                        set.kernel_version,
                        set.target.cpu,
                        set.status,
                        output.display()
                    );
                    for row in &set.rows {
                        println!(
                            "{}\t{}\t{}",
                            row.row,
                            row.status,
                            row.reason.as_deref().unwrap_or("")
                        );
                    }
                    Ok(())
                }
                Err(refusals) => refuse(&refusals),
            }
        }
        Command::Compare {
            base,
            candidate,
            base_kernel,
            candidate_kernel,
            output,
        } => {
            let base_report = load_report(&base)?;
            let candidate_report = match &candidate {
                Some(path) => load_report(path)?,
                None => base_report.clone(),
            };
            let comparison = match compare(
                &base_report,
                &candidate_report,
                base_kernel.as_deref(),
                candidate_kernel.as_deref(),
            ) {
                Ok(comparison) => comparison,
                Err(refusals) => refuse(&refusals),
            };
            let text = to_json(&comparison);
            if let Some(path) = &output {
                write(path, &text)?;
            }
            print!("{text}");
            eprintln!(
                "{}@{} against {}@{}: {} ({})",
                comparison.candidate.kernel,
                comparison.candidate.kernel_version,
                comparison.base.kernel,
                comparison.base.kernel_version,
                comparison.status,
                comparison.reasons.join("; ")
            );
            if comparison.status == "rejected" {
                std::process::exit(1);
            }
            Ok(())
        }
        Command::Table { report } => {
            print!("{}", table(&load_report(&report)?));
            Ok(())
        }
        Command::Schema => {
            print!("{SCHEMA}");
            Ok(())
        }
    }
}
