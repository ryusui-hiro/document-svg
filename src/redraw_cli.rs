//! `docsvg redraw`: only the lines a pen machine left out.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand};
use document_svg::condition::encode_png;
use document_svg::fwtrace::{self, QueryOptions};
use document_svg::layered::{self, LayeredAsset};
use document_svg::redraw::{self, Answer, Photo, Rectified, Standing};
use document_svg::work_ir::{MotionRecipe, WorkRun};

use crate::counterexample_cli::{read_limited, refused};

const MAX_JSON_BYTES: u64 = 256 * 1024 * 1024;
const MAX_PHOTO_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Parser)]
#[command(
    name = "docsvg redraw",
    about = "Draw a picture with a pen machine, photograph it, and draw only the missing lines again: the layers a pen can draw, the photograph laid over the plan, and a run that leaves only the lines whose absence the photograph shows",
    after_help = "Examples:\n  docsvg redraw lines poster/layers.json --output lines.svg\n  docsvg work plan lines.svg --job job.json --profile plotter.json --output plan.json\n  docsvg redraw context plan.json --photo photo.json --output look\n  docsvg redraw judge plan.json --photo photo.json --answer answer.json --run run.json --output again\n  docsvg work gcode plan.json --profile plotter.json --svg lines.svg --run again/run.json --output again.nc\n\nNo model is called and no machine is moved: you do both.\nExit status of judge: 0 when there are lines to draw again, 1 when there are none."
)]
pub struct RedrawCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Write the layers of a layered picture that have lines as one SVG, and say what was left out.
    Lines {
        /// A layer document (docsvg layered import).
        layers: PathBuf,
        /// New file.
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
    },
    /// Write the photograph as seen from above, the plan in the same place and size, and what a model is told.
    Context {
        #[command(flatten)]
        sheet: Sheet,
        /// New folder.
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
    },
    /// Check a model's claims against the photograph's pixels and write the run that draws only the supported ones again.
    Judge {
        #[command(flatten)]
        sheet: Sheet,
        /// The model's answer (docsvg redraw schema).
        #[arg(long, value_name = "FILE")]
        answer: PathBuf,
        /// The run that drew the sheet. Without it the whole plan is taken as drawn.
        #[arg(long, value_name = "RUN")]
        run: Option<PathBuf>,
        /// A firmware trace index of that run (docsvg trace index), to add what it says about each supported line.
        #[arg(long, value_name = "INDEX")]
        trace: Option<PathBuf>,
        /// New folder for run.json and redraw.json.
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
    },
    /// Print a JSON Schema.
    Schema {
        #[arg(value_parser = ["answer", "photo", "report"], default_value = "answer")]
        name: String,
    },
}

#[derive(Debug, Args)]
struct Sheet {
    /// The work plan (docsvg work plan).
    plan: PathBuf,
    /// The photograph and the marks that place it.
    #[arg(long, value_name = "FILE")]
    photo: PathBuf,
}

impl Sheet {
    fn open(&self) -> anyhow::Result<(MotionRecipe, Rectified)> {
        let plan: MotionRecipe = parse(&self.plan, "a work plan")?;
        let photo: Photo = parse(&self.photo, redraw::PHOTO_SCHEMA)?;
        let file = self
            .photo
            .parent()
            .unwrap_or(Path::new("."))
            .join(&photo.file);
        let rectified = redraw::rectify(&plan, &photo, &read_limited(&file, MAX_PHOTO_BYTES)?)
            .with_context(|| format!("{} cannot be used", self.photo.display()))?;
        Ok((plan, rectified))
    }
}

fn parse<T: serde::de::DeserializeOwned>(path: &Path, what: &str) -> anyhow::Result<T> {
    serde_json::from_slice(&read_limited(path, MAX_JSON_BYTES)?)
        .with_context(|| format!("{} is not {what}", path.display()))
}

fn write_new(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    std::fs::File::create_new(path)
        .and_then(|mut file| file.write_all(bytes))
        .with_context(|| format!("failed to write {}", path.display()))
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> anyhow::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    write_new(path, &bytes)
}

fn new_folder(output: &Path) -> anyhow::Result<()> {
    if output.try_exists()? && std::fs::read_dir(output)?.next().is_some() {
        bail!(
            "{} is not empty; use a fresh output folder",
            output.display()
        );
    }
    std::fs::create_dir_all(output)
        .with_context(|| format!("failed to create {}", output.display()))
}

pub fn run(cli: RedrawCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Lines { layers, output } => {
            let limits = layered::Limits::default();
            let asset = LayeredAsset::open(&layers, &limits)?;
            let lines = redraw::lines(&asset, &limits)?;
            write_new(&output, lines.svg.as_bytes())?;
            println!(
                "{} layer(s) with lines: {}",
                lines.drawn.len(),
                lines.drawn.join(", ")
            );
            for one in &lines.left_out {
                println!("left out {}: {}", one.layer, one.reason);
            }
        }
        Command::Context { sheet, output } => {
            let (plan, photo) = sheet.open()?;
            new_folder(&output)?;
            write_new(&output.join("photo.png"), &encode_png(&photo.image)?)?;
            let drawn = layered::render_png(
                &photo.plan_svg(&plan),
                photo.image.width(),
                photo.image.height(),
                &layered::Limits::default(),
            )?;
            write_new(&output.join("plan.png"), &drawn)?;
            write_json(
                &output.join("context.json"),
                &redraw::context(&plan, &photo),
            )?;
        }
        Command::Judge {
            sheet,
            answer,
            run,
            trace,
            output,
        } => {
            let (plan, photo) = sheet.open()?;
            let answer: Answer = parse(&answer, redraw::ANSWER_SCHEMA)?;
            let previous: Option<WorkRun> =
                run.map(|path| parse(&path, "a work run")).transpose()?;
            let (mut report, run) = redraw::judge(&plan, &photo, &answer, previous.as_ref())?;
            if let Some(path) = trace {
                let bytes = read_limited(&path, fwtrace::MAX_DOCUMENT_BYTES as u64)?;
                let index = fwtrace::parse_index(std::str::from_utf8(&bytes)?)
                    .unwrap_or_else(|refusal| refused(&[refusal]));
                if index.source.sha256.as_deref() != Some(plan.source.source_sha256.as_str()) {
                    bail!("{} is of another drawing", path.display());
                }
                for claim in &mut report.claims {
                    if claim.standing == Standing::Supported {
                        // The action log names elements by the drawing's ids.
                        let named = plan
                            .operations
                            .iter()
                            .filter_map(|op| op.source.as_ref())
                            .find(|source| source.element_id.as_ref() == Some(&claim.element_id))
                            .and_then(|source| source.svg_id.clone())
                            .unwrap_or_else(|| claim.element_id.clone());
                        claim.trace = Some(serde_json::to_value(fwtrace::query_element(
                            &index,
                            &named,
                            &QueryOptions::default(),
                        ))?);
                    }
                }
            }
            new_folder(&output)?;
            write_json(&output.join("run.json"), &run)?;
            write_json(&output.join("redraw.json"), &report)?;
            for claim in &report.claims {
                println!(
                    "{}: {}",
                    claim.element_id,
                    match claim.standing {
                        Standing::Supported => "to be drawn again",
                        Standing::Refuted => "not taken: the photograph shows it",
                        Standing::CannotTell => "not taken: the photograph cannot tell",
                    }
                );
            }
            for one in &report.not_claimed {
                println!(
                    "{}: not on the photograph and not named by the model; look yourself",
                    one.element_id
                );
            }
            println!("{} line(s) to draw again", report.redraw.len());
            if report.redraw.is_empty() {
                std::process::exit(1);
            }
        }
        Command::Schema { name } => print!(
            "{}",
            match name.as_str() {
                "photo" => redraw::PHOTO_JSON_SCHEMA,
                "report" => redraw::REPORT_JSON_SCHEMA,
                _ => redraw::ANSWER_JSON_SCHEMA,
            }
        ),
    }
    Ok(())
}
