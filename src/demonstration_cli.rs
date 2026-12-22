//! `docsvg demonstration`: a recording of a person showing a task, as a
//! draft of a work card and of action sketches.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use document_svg::action_sketch::PlanarCalibration;
use document_svg::demonstration::{
    self, Ground, REPORT_JSON_SCHEMA, SETUP_JSON_SCHEMA, STEPS_JSON_SCHEMA, Setting, Setup,
    StepStatus, Steps,
};
use document_svg::failure::Recording;
use document_svg::sdk::manifest::sha256_hex;
use document_svg::sdk::{DocumentManifest, ElementIndex};
use document_svg::workcard::SourceDocument;

use crate::counterexample_cli::{inside, read_limited, refused};
use crate::workcard_cli::{Documents, load_documents};

const MAX_INPUT_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Parser)]
#[command(
    name = "docsvg demonstration",
    about = "Draft a robot work card and action sketches from the steps a model saw in a recording of a person showing the task: every quote is looked up in the documents, limits of the work standard and keepout areas reject a step with the reason, and nothing runs until a person approves it",
    after_help = "Examples:\n  docsvg demonstration context tray.setup.json --read frames --doc drawing=tray.svg --doc procedure=ws12.pdf --output context.json\n  docsvg demonstration draft tray.setup.json --steps answer.json --read frames --doc drawing=tray.svg --doc procedure=ws12.pdf --planar plane.json --map maps/cell --output draft\n  docsvg workcard review draft/card.json submit --by alice\n  docsvg demonstration schema > demonstration-steps-1.0.schema.json\n\nThe card is a draft: docsvg workcard run refuses it until a person approves this\ncontent, and a step that could not be confirmed waits behind a safety hold.\nWithout --planar and --map no place is compared with a keepout area, and every\nstep that touches something waits. docsvg calls no model, sends nothing and\ncommands no robot.\n\nExit status 0 when every step was drafted, 1 when a step was not or a file cannot\nbe read, 3 when the setup or the answer was refused."
)]
pub struct DemonstrationCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, clap::Args)]
struct SceneArgs {
    /// What the demonstration is about (docsvg demonstration schema --setup).
    setup: PathBuf,
    /// A folder docsvg robotlog read wrote, or one with frames.json for frames taken out of an ordinary video. Repeatable.
    #[arg(long, value_name = "DIR", required = true)]
    read: Vec<PathBuf>,
    #[command(flatten)]
    documents: Documents,
}

type Loaded = Vec<(String, DocumentManifest, Vec<ElementIndex>)>;

impl SceneArgs {
    /// The setup, the hash of its file, its documents and the frames.
    fn load(&self) -> anyhow::Result<(Setup, String, Loaded, Recording)> {
        let bytes = read_limited(&self.setup, MAX_INPUT_BYTES)?;
        let setup: Setup = serde_json::from_slice(&bytes).with_context(|| {
            format!(
                "{} is not {} (docsvg demonstration schema --setup prints the schema)",
                self.setup.display(),
                demonstration::SETUP_SCHEMA
            )
        })?;
        let ids: Vec<(String, String)> = setup
            .documents
            .iter()
            .map(|document| (document.role.clone(), document.document_id.clone()))
            .collect();
        let documents = load_documents(&self.documents, &ids, false)?
            .into_iter()
            .map(|(role, loaded)| (role, loaded.manifest, loaded.indexes))
            .collect();
        let recording = Recording::open(&self.read, None).unwrap_or_else(|r| refused(&[r]));
        Ok((setup, sha256_hex(&bytes), documents, recording))
    }
}

fn sources(loaded: &Loaded) -> Vec<SourceDocument<'_>> {
    loaded
        .iter()
        .map(|(role, manifest, indexes)| SourceDocument {
            role,
            manifest,
            indexes,
            annotations: None,
        })
        .collect()
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Write what a model is told: the objects, places and actions it may name, the frames it may draw on, and the answer schema that takes nothing else.
    Context {
        #[command(flatten)]
        scene: SceneArgs,
        /// New file. Default: standard output.
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Check the steps of an answer and write the draft card, the sketches, the annotations and the report.
    Draft {
        #[command(flatten)]
        scene: SceneArgs,
        /// The model's answer (docsvg demonstration schema).
        #[arg(long, value_name = "FILE")]
        steps: PathBuf,
        /// The camera's plane calibration, as docsvg sketch resolve takes it.
        #[arg(long, value_name = "FILE", requires = "map")]
        planar: Option<PathBuf>,
        /// The folder docsvg spatial map wrote, with the keepout areas.
        #[arg(long, value_name = "DIR", requires = "planar")]
        map: Option<PathBuf>,
        /// Metres a sketch keeps from every keepout area.
        #[arg(long, value_name = "METRES", default_value_t = 0.0, requires = "map")]
        clearance: f64,
        /// New folder.
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print the JSON Schema of the steps, for Structured Outputs.
    Schema {
        /// Of the setup instead.
        #[arg(long, conflicts_with = "report")]
        setup: bool,
        /// Of the report instead.
        #[arg(long)]
        report: bool,
    },
}

fn write_new(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    std::fs::File::create_new(path)
        .and_then(|mut file| file.write_all(bytes))
        .with_context(|| format!("failed to write {}", path.display()))
}

pub fn run(cli: DemonstrationCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Schema { setup, report } => print!(
            "{}",
            if setup {
                SETUP_JSON_SCHEMA
            } else if report {
                REPORT_JSON_SCHEMA
            } else {
                STEPS_JSON_SCHEMA
            }
        ),
        Command::Context { scene, output } => {
            let (setup, sha256, documents, recording) = scene.load()?;
            let context = demonstration::context(&setup, &sha256, &sources(&documents), &recording)
                .unwrap_or_else(|r| refused(&r));
            let mut bytes = serde_json::to_vec_pretty(&context)?;
            bytes.push(b'\n');
            match output {
                Some(path) => write_new(&path, &bytes)?,
                None => std::io::stdout().lock().write_all(&bytes)?,
            }
        }
        Command::Draft {
            scene,
            steps,
            planar,
            map,
            clearance,
            output,
            json,
        } => {
            if output.try_exists()? && std::fs::read_dir(&output)?.next().transpose()?.is_some() {
                bail!(
                    "{} is not empty; use a fresh output folder",
                    output.display()
                );
            }
            let answer: Steps = serde_json::from_slice(&read_limited(&steps, MAX_INPUT_BYTES)?)
                .with_context(|| {
                    format!(
                        "{} is not {} (docsvg demonstration schema prints the schema)",
                        steps.display(),
                        demonstration::STEPS_SCHEMA
                    )
                })?;
            let ground = match planar.zip(map) {
                None => None,
                Some((planar, map)) => {
                    let calibration: PlanarCalibration =
                        serde_json::from_slice(&read_limited(&planar, MAX_INPUT_BYTES)?)
                            .with_context(|| {
                                format!("{} is not a plane calibration", planar.display())
                            })?;
                    Some(
                        Ground::open(calibration, &map, clearance)
                            .unwrap_or_else(|r| refused(&[r])),
                    )
                }
            };
            let (setup, sha256, documents, recording) = scene.load()?;
            let draft = demonstration::draft(
                &Setting {
                    setup: &setup,
                    setup_sha256: &sha256,
                    documents: &sources(&documents),
                    recording: &recording,
                    ground: ground.as_ref(),
                },
                &answer,
            )
            .unwrap_or_else(|r| refused(&r));
            for (relative, bytes) in &draft.files {
                let path = inside(&output, relative)
                    .with_context(|| format!("{relative} is not a path inside the draft"))?;
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .with_context(|| format!("failed to create {}", parent.display()))?;
                }
                write_new(&path, bytes)?;
            }
            let report = &draft.report;
            if json {
                crate::write_json_report(report)?;
            } else {
                for step in &report.steps {
                    println!(
                        "{} {} ({}-{} s, {})",
                        step.status.name(),
                        step.id,
                        step.start_seconds,
                        step.end_seconds,
                        step.action.map_or("no action", |action| action.name())
                    );
                    for reason in &step.reasons {
                        println!("  {}: {}", reason.code, reason.message);
                    }
                }
                match &report.card.file {
                    Some(file) => println!("draft card: {}", output.join(file).display()),
                    None => println!("no card: {}", report.card.status),
                }
                for problem in &report.card.problems {
                    println!("  {problem}");
                }
                println!(
                    "{} drafted, {} unconfirmed, {} unmapped, {} rejected. Nobody has reviewed this; the card does not run until a person approves it.",
                    report.count(StepStatus::Drafted),
                    report.count(StepStatus::Unconfirmed),
                    report.count(StepStatus::Unmapped),
                    report.count(StepStatus::Rejected)
                );
            }
            if report.count(StepStatus::Drafted) != report.steps.len()
                || report.card.file.is_none()
                || !report.card.problems.is_empty()
            {
                std::process::exit(1);
            }
        }
    }
    Ok(())
}
