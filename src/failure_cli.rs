//! `docsvg failure`: a model's hypotheses about why a robot's task failed,
//! tried in simulation and laid beside the recording.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use document_svg::counterexample::{MAX_SPEC_BYTES, check};
use document_svg::failure::{
    self, DIFFERENCES_JSON_SCHEMA, Differences, HYPOTHESES_JSON_SCHEMA, Hypotheses, Outcome,
    REPORT_JSON_SCHEMA, Recording, Report, Setting,
};
use document_svg::fwtrace::{self, TraceIndex};
use document_svg::sdk::manifest::sha256_hex;
use document_svg::sdk::{self, IndexOptions};

use crate::counterexample_cli::{AdapterArgs, inside, load, read_limited, refused};

const MAX_ANSWER_BYTES: u64 = 4 * 1024 * 1024;
const MAX_REPORT_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Parser)]
#[command(
    name = "docsvg failure",
    about = "Try a model's hypotheses about why a robot's task failed: each names a variable of a docsvg counterexample specification, is run in simulation around the value given, and, when it reproduces the failure, is laid beside the recording at the same seconds",
    after_help = "Examples:\n  docsvg robotlog read run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose --start 10 --end 16 --fps 4 --output reads/1\n  docsvg failure context aisle.json --read reads/1 --output context.json\n  docsvg failure test aisle.json --hypotheses answer.json --read reads/1 --start 9.4 --map maps/floor1 --output report\n  docsvg failure differences report --differences differences.json --output gaps.json\n  docsvg failure schema > failure-hypotheses-1.0.schema.json\n\nA reproduced hypothesis is not the cause: another condition may give the same\nfailure. A condition the specification has no variable for is kept as\ninexpressible, never moved to the nearest one. Runs are made on the built-in\nkinematic adapter, a fake in virtual time. docsvg sends nothing anywhere, calls\nno model and commands no robot.\n\nExit status 0 when the report was written, whatever the outcomes, 1 when a\ndifference was dropped or a file cannot be read, 3 when the specification or the\nanswer was refused."
)]
pub struct FailureCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, clap::Args)]
struct SceneArgs {
    /// The counterexample specification whose variables the hypotheses name.
    spec: PathBuf,
    /// A folder docsvg robotlog read wrote, or one with frames.json for frames taken out of an ordinary video. Repeatable.
    #[arg(long, value_name = "DIR", required = true)]
    read: Vec<PathBuf>,
    /// A firmware trace index (docsvg trace), whose operations and spans can be cited.
    #[arg(long, value_name = "FILE")]
    trace: Option<PathBuf>,
    #[command(flatten)]
    adapter: AdapterArgs,
}

impl SceneArgs {
    fn spec_sha256(&self) -> anyhow::Result<String> {
        Ok(sha256_hex(&read_limited(
            &self.spec,
            MAX_SPEC_BYTES as u64,
        )?))
    }

    fn trace(&self) -> anyhow::Result<Option<TraceIndex>> {
        self.trace
            .as_ref()
            .map(|path| {
                let text =
                    String::from_utf8(read_limited(path, fwtrace::MAX_DOCUMENT_BYTES as u64)?)
                        .with_context(|| format!("{} is not UTF-8", path.display()))?;
                fwtrace::parse_index(&text).map_err(|refusal| {
                    anyhow::anyhow!("{} is not a trace index: {refusal}", path.display())
                })
            })
            .transpose()
    }
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Write what a model is told: the variables it may name, the expectations, the frames and trace entries it may cite, and the answer schema that takes nothing else.
    Context {
        #[command(flatten)]
        scene: SceneArgs,
        /// New file. Default: standard output.
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Try the hypotheses and write the report.
    Test {
        #[command(flatten)]
        scene: SceneArgs,
        /// The model's answer (docsvg failure schema).
        #[arg(long, value_name = "FILE")]
        hypotheses: PathBuf,
        /// The second of the recording the run starts at. Without it the two failures are laid on each other.
        #[arg(long, value_name = "SECONDS", allow_hyphen_values = true)]
        start: Option<f64>,
        /// An expectation the recorded run does not meet, instead of the model's. Repeatable.
        #[arg(long, value_name = "ID")]
        expectation: Vec<String>,
        /// The folder docsvg spatial map wrote for this drawing, to compare positions.
        #[arg(long, value_name = "DIR")]
        map: Option<PathBuf>,
        /// New folder for report.json, report.md, overlay.svg, annotations.json and the runs.
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Keep what a model says differs between the paired frames, with what was measured.
    Differences {
        /// The folder docsvg failure test wrote.
        report: PathBuf,
        /// The model's answer (docsvg failure schema --differences).
        #[arg(long, value_name = "FILE")]
        differences: PathBuf,
        /// New file.
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Print the JSON Schema of hypotheses, for Structured Outputs.
    Schema {
        /// Of differences instead.
        #[arg(long, conflicts_with = "report")]
        differences: bool,
        /// Of the report and the other documents instead.
        #[arg(long)]
        report: bool,
    },
}

fn write_new(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    std::fs::File::create_new(path)
        .and_then(|mut file| file.write_all(bytes))
        .with_context(|| format!("failed to write {}", path.display()))
}

fn pretty(value: &impl serde::Serialize) -> anyhow::Result<Vec<u8>> {
    let mut text = serde_json::to_vec_pretty(value)?;
    text.push(b'\n');
    Ok(text)
}

pub fn run(cli: FailureCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Schema {
            differences,
            report,
        } => {
            print!(
                "{}",
                if differences {
                    DIFFERENCES_JSON_SCHEMA
                } else if report {
                    REPORT_JSON_SCHEMA
                } else {
                    HYPOTHESES_JSON_SCHEMA
                }
            );
        }
        Command::Context { scene, output } => {
            let (spec, inputs) = load(&scene.spec)?;
            let trace = scene.trace()?;
            let recording = Recording::open(&scene.read, None).unwrap_or_else(|r| refused(&[r]));
            let prepared =
                check(&spec, &inputs, &scene.adapter.adapter()?).unwrap_or_else(|r| refused(&r));
            let context =
                failure::context(&prepared, &scene.spec_sha256()?, &recording, trace.as_ref())
                    .unwrap_or_else(|r| refused(&[r]));
            let bytes = pretty(&context)?;
            match output {
                Some(path) => write_new(&path, &bytes)?,
                None => std::io::stdout().lock().write_all(&bytes)?,
            }
        }
        Command::Test {
            scene,
            hypotheses,
            start,
            expectation,
            map,
            output,
            json,
        } => {
            if output.try_exists()? && std::fs::read_dir(&output)?.next().transpose()?.is_some() {
                bail!(
                    "{} is not empty; use a fresh output folder",
                    output.display()
                );
            }
            let answer: Hypotheses =
                serde_json::from_slice(&read_limited(&hypotheses, MAX_ANSWER_BYTES)?)
                    .with_context(|| {
                        format!(
                            "{} is not {} (docsvg failure schema prints the schema)",
                            hypotheses.display(),
                            failure::HYPOTHESES_SCHEMA
                        )
                    })?;
            let (spec, inputs) = load(&scene.spec)?;
            let trace = scene.trace()?;
            let recording = Recording::open(&scene.read, Some(&answer.revision))
                .unwrap_or_else(|r| refused(&[r]));
            let folder = scene.spec.parent().unwrap_or(Path::new("."));
            let drawing = folder.join(&spec.scene.drawing.path);
            let document = sdk::index_path(&drawing, &Default::default(), IndexOptions::default())
                .with_context(|| format!("failed to read {}", drawing.display()))?;
            let examination = failure::test(
                &Setting {
                    spec: &spec,
                    spec_sha256: &scene.spec_sha256()?,
                    inputs: &inputs,
                    adapter: &scene.adapter.adapter()?,
                    recording: &recording,
                    drawing: &document.manifest,
                    trace: trace.as_ref(),
                    start_seconds: start,
                    expectations: &expectation,
                    map: map.as_deref(),
                },
                &answer,
            )
            .unwrap_or_else(|r| refused(&r));
            for (relative, bytes) in &examination.files {
                let path = inside(&output, relative)
                    .with_context(|| format!("{relative} is not a path inside the report"))?;
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .with_context(|| format!("failed to create {}", parent.display()))?;
                }
                write_new(&path, bytes)?;
            }
            let report = &examination.report;
            if json {
                return crate::write_json_report(report);
            }
            for tested in &report.hypotheses {
                println!(
                    "{} {} ({}): {}",
                    tested.outcome.name(),
                    tested.id,
                    tested.reason,
                    tested.message
                );
                for threshold in &tested.thresholds {
                    println!(
                        "  {} fails at {} {} and holds at {}",
                        threshold.expectation,
                        threshold.fails_at,
                        threshold.unit,
                        threshold.holds_at
                    );
                }
                if !tested.evidence_found {
                    println!("  none of the evidence it cites was found");
                }
                if let Some(comparison) = &tested.comparison {
                    println!(
                        "  {} pair(s) of frames: {}",
                        comparison.pairs.len(),
                        output.join(&comparison.sheet).display()
                    );
                }
                if let Some(why) = &tested.comparison_missing {
                    println!("  not compared with the recording: {why}");
                }
            }
            println!(
                "{} reproduced, {} not, {} inexpressible, {} untested. A reproduction is not the cause; a person decides.",
                report.count(Outcome::Reproduced),
                report.count(Outcome::NotReproduced),
                report.count(Outcome::Inexpressible),
                report.count(Outcome::Untested)
            );
        }
        Command::Differences {
            report,
            differences,
            output,
            json,
        } => {
            let path = report.join("report.json");
            let bytes = read_limited(&path, MAX_REPORT_BYTES)?;
            let report: Report = serde_json::from_slice(&bytes)
                .with_context(|| format!("{} is not a report", path.display()))?;
            let answer: Differences =
                serde_json::from_slice(&read_limited(&differences, MAX_ANSWER_BYTES)?)
                    .with_context(|| {
                        format!(
                            "{} is not {} (docsvg failure schema --differences prints the schema)",
                            differences.display(),
                            failure::DIFFERENCES_SCHEMA
                        )
                    })?;
            let record = failure::record_gaps(&report, &sha256_hex(&bytes), &answer)
                .unwrap_or_else(|r| refused(&[r]));
            write_new(&output, &pretty(&record)?)?;
            if json {
                crate::write_json_report(&record)?;
            } else {
                for dropped in &record.dropped {
                    println!(
                        "dropped {} ({}): {}",
                        dropped.difference.id, dropped.reason, dropped.message
                    );
                }
                println!(
                    "{} difference(s) kept, {} dropped. Each needs a person's review.",
                    record.gaps.len(),
                    record.dropped.len()
                );
            }
            if !record.dropped.is_empty() {
                std::process::exit(1);
            }
        }
    }
    Ok(())
}
