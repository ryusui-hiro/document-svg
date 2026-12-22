//! `docsvg motion fit`: a motion brought closer to a reference video.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use document_svg::failure::Recording;
use document_svg::motion::fit::{self, By, Fit, FitAnswer, Goal, ReferenceView, Setting};
use document_svg::motion::{Cancel, Limits, Motion, sha256_hex};

use crate::counterexample_cli::{read_limited, refused};

const MAX_INPUT_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Subcommand)]
pub enum FitCommand {
    /// Write what a model is told: the elements it may move, the motion so far, the seconds of the reference and where the last round was furthest off.
    Context {
        #[command(flatten)]
        scene: SceneArgs,
        /// New file. Default: standard output.
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Put the tracks of an answer into the motion and measure it against the reference at every frame. Without --answer, measure the motion as it is.
    Round {
        #[command(flatten)]
        scene: SceneArgs,
        /// The model's answer (docsvg motion fit schema).
        #[arg(long, value_name = "FILE")]
        answer: Option<PathBuf>,
        /// The mean error that is good enough.
        #[arg(long, value_name = "ERROR", default_value_t = Goal::default().within)]
        within: f64,
        #[arg(long, value_name = "N", default_value_t = Goal::default().max_rounds)]
        max_rounds: usize,
        /// New folder for motion.json, fit.json, annotations.json and the drawn frames of the worst seconds.
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        /// Print the record as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print the JSON Schema of the answer, for Structured Outputs.
    Schema {
        /// Of the record (fit.json) instead.
        #[arg(long)]
        record: bool,
    },
}

#[derive(Debug, Args)]
pub struct SceneArgs {
    asset: PathBuf,
    /// The motion to change. Without it, one that stands still.
    motion: Option<PathBuf>,
    /// A folder of frames taken out of the reference video, with frames.json. Repeatable.
    #[arg(long, value_name = "DIR", required = true)]
    reference: Vec<PathBuf>,
    #[arg(long)]
    state: Option<String>,
    /// Seconds of a new motion. Default: until the last reference frame.
    #[arg(long, value_name = "SECONDS", conflicts_with = "motion")]
    duration: Option<f64>,
    /// The second of the video at which the motion starts.
    #[arg(long, value_name = "SECONDS", default_value_t = 0.0)]
    start: f64,
    /// The part of the frame that shows the asset, as fractions of it: X,Y,WIDTH,HEIGHT.
    #[arg(long, value_name = "X,Y,W,H", value_delimiter = ',')]
    crop: Vec<f64>,
    /// Compare the pictures, or only where the model saw each element. Take position when the video looks different from the asset.
    #[arg(long, value_name = "WHAT", default_value = "picture", value_parser = ["picture", "position"])]
    by: String,
    /// The folder or fit.json of the round before.
    #[arg(long, value_name = "DIR|FILE")]
    previous: Option<PathBuf>,
}

struct Scene {
    asset: String,
    asset_sha256: String,
    motion: Motion,
    motion_sha256: Option<String>,
    reference: Recording,
    view: ReferenceView,
    by: By,
    previous: Option<Fit>,
}

impl SceneArgs {
    fn load(&self) -> anyhow::Result<Scene> {
        let bytes = std::fs::read(&self.asset)
            .with_context(|| format!("failed to read {}", self.asset.display()))?;
        let asset_sha256 = sha256_hex(&bytes);
        let asset = crate::decode_svg_text(bytes)?;
        let reference = Recording::open(&self.reference, None).unwrap_or_else(|r| refused(&[r]));
        let (motion, motion_sha256) = match &self.motion {
            Some(path) => {
                let (motion, text) = super::read_motion_source(path)?;
                (motion, Some(sha256_hex(text.as_bytes())))
            }
            None => {
                let last = reference.frames.last().map_or(0.0, |frame| frame.seconds);
                let duration = self.duration.unwrap_or(last - self.start);
                if !(duration.is_finite() && duration > 0.0) {
                    bail!("the motion lasts more than 0 s; give --duration");
                }
                let name = self.state.as_deref().unwrap_or("main");
                (Motion::new(name, duration, false), None)
            }
        };
        let previous = self
            .previous
            .as_ref()
            .map(|path| {
                let path = if path.is_dir() {
                    path.join("fit.json")
                } else {
                    path.clone()
                };
                parse::<Fit>(&path, fit::RECORD_SCHEMA)
            })
            .transpose()?;
        let view = ReferenceView {
            start_seconds: self.start,
            crop: match self.crop[..] {
                [x, y, w, h] => [x, y, w, h],
                [] => ReferenceView::default().crop,
                _ => bail!("--crop is X,Y,WIDTH,HEIGHT"),
            },
        };
        let by = if self.by == "position" {
            By::Position
        } else {
            By::Picture
        };
        Ok(Scene {
            asset,
            asset_sha256,
            motion,
            motion_sha256,
            reference,
            view,
            by,
            previous,
        })
    }
}

fn parse<T: serde::de::DeserializeOwned>(path: &Path, what: &str) -> anyhow::Result<T> {
    serde_json::from_slice(&read_limited(path, MAX_INPUT_BYTES)?)
        .with_context(|| format!("{} is not {what}", path.display()))
}

fn write_new(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    std::fs::File::create_new(path)
        .and_then(|mut file| file.write_all(bytes))
        .with_context(|| format!("failed to write {}", path.display()))
}

fn pretty(value: &impl serde::Serialize) -> anyhow::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub fn run(command: FitCommand) -> anyhow::Result<()> {
    let limits = Limits::default();
    match command {
        FitCommand::Schema { record } => print!(
            "{}",
            if record {
                fit::RECORD_JSON_SCHEMA
            } else {
                fit::ANSWER_JSON_SCHEMA
            }
        ),
        FitCommand::Context { scene, output } => {
            let loaded = scene.load()?;
            let goal = Goal {
                by: loaded.by,
                ..Goal::default()
            };
            let bytes = pretty(&fit::context(&loaded.setting(&scene, &goal, &limits))?)?;
            match output {
                Some(path) => write_new(&path, &bytes)?,
                None => std::io::stdout().lock().write_all(&bytes)?,
            }
        }
        FitCommand::Round {
            scene,
            answer,
            within,
            max_rounds,
            output,
            json,
        } => {
            if output.try_exists()? && std::fs::read_dir(&output)?.next().transpose()?.is_some() {
                bail!(
                    "{} is not empty; use a fresh output folder",
                    output.display()
                );
            }
            let answer = answer
                .map(|path| parse::<FitAnswer>(&path, fit::ANSWER_SCHEMA))
                .transpose()?;
            let loaded = scene.load()?;
            let goal = Goal {
                by: loaded.by,
                within,
                max_rounds,
            };
            let made = fit::fit(
                &loaded.setting(&scene, &goal, &limits),
                answer.as_ref(),
                &Cancel::new(),
            )?;
            std::fs::create_dir_all(&output)
                .with_context(|| format!("failed to create {}", output.display()))?;
            write_new(
                &output.join("motion.json"),
                made.motion.to_json().as_bytes(),
            )?;
            for (name, png) in &made.frames {
                write_new(&output.join(name), png)?;
            }
            write_new(
                &output.join("annotations.json"),
                &pretty(&made.annotations)?,
            )?;
            write_new(&output.join("fit.json"), &pretty(&made.record)?)?;
            let record = &made.record;
            if json {
                crate::write_json_report(record)?;
            } else {
                for time in &record.times {
                    if record.worst.contains(&time.seconds) {
                        println!(
                            "{} s: error {}, structure {}",
                            time.seconds,
                            time.error.unwrap_or_default(),
                            time.structure
                        );
                    }
                }
                println!(
                    "round {}: error {} over {} frame(s), best is round {}{}",
                    record.round,
                    record.error,
                    record.times.len(),
                    record.best_round,
                    record
                        .stop
                        .as_ref()
                        .map(|why| format!("; stop: {why}"))
                        .unwrap_or_default()
                );
            }
            if record.stop.as_deref() != Some("within") {
                std::process::exit(1);
            }
        }
    }
    Ok(())
}

impl Scene {
    fn setting<'a>(
        &'a self,
        scene: &'a SceneArgs,
        goal: &'a Goal,
        limits: &'a Limits,
    ) -> Setting<'a> {
        Setting {
            asset: &self.asset,
            asset_sha256: &self.asset_sha256,
            motion: &self.motion,
            motion_sha256: self.motion_sha256.as_deref(),
            state: scene.state.as_deref(),
            reference: &self.reference,
            view: &self.view,
            goal,
            previous: self.previous.as_ref(),
            limits,
        }
    }
}
