//! `docsvg counterexample`: counterexample scenarios and reproducible
//! evaluation data from an SVG spatial specification.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use anyhow::Context;
use clap::{Parser, Subcommand};
use document_svg::counterexample::{
    Dataset, Inputs, MAX_SPEC_BYTES, ReplayReport, Spec, check, generate, parse_spec, replay,
};
use document_svg::simtest::{Calibration, KinematicAdapter, Refusal};

#[derive(Debug, Parser)]
#[command(
    name = "docsvg counterexample",
    about = "Counterexample scenarios from an SVG spatial specification: vary shelf spacing, object placement, start pose, sensor dropout, noise, delay and speed of a simtest scene, run each case on the built-in fake adapter, shrink the failures and write a reproducible dataset with SVG overlays",
    after_help = "Examples:\n  docsvg counterexample check aisle.json\n  docsvg counterexample generate aisle.json --output dataset\n  docsvg counterexample replay dataset --svg warehouse.svg\n  docsvg counterexample replay dataset --traces runner-traces\n  docsvg counterexample schema\n\nExit status: 0 when the dataset was written (failing cases are its point) or\nthe replay matched, 1 when a replay differs, 3 when the specification or the\ndataset was refused. Only the built-in kinematic adapter runs here; it is a\nfake in virtual time, not a physics engine or a robot."
)]
pub struct CounterexampleCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Check a specification against its scene and the adapter without
    /// generating anything. Prints the refusals as JSON; exit status 3
    /// when there are any.
    Check {
        spec: PathBuf,
        #[command(flatten)]
        adapter: AdapterArgs,
    },
    /// Generate, run and judge every case, shrink the failures, and write
    /// manifest.json, cases.jsonl, overlay.svg and cases/<id>/ to DIR.
    Generate {
        spec: PathBuf,
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        #[command(flatten)]
        adapter: AdapterArgs,
        /// Print the manifest as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Read a dataset back: check every file's hash, make each case's
    /// contract again, and judge the recorded traces again (or another
    /// runner's traces, with --traces). Nothing is run.
    Replay {
        dataset: PathBuf,
        /// The drawing, to refuse a dataset made from another revision.
        #[arg(long, value_name = "FILE")]
        svg: Option<PathBuf>,
        /// A folder of traces from another runner, one CASE-ID.jsonl per
        /// case.
        #[arg(long, value_name = "DIR")]
        traces: Option<PathBuf>,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print the JSON Schema of specifications, cases, manifests and
    /// replay reports.
    Schema,
}

#[derive(Debug, clap::Args)]
pub struct AdapterArgs {
    /// The calibration the kinematic model is set up with, as ID@VERSION.
    #[arg(long, value_name = "ID@VERSION")]
    calibration: Option<String>,
}

impl AdapterArgs {
    pub fn adapter(&self) -> anyhow::Result<KinematicAdapter> {
        let Some(text) = &self.calibration else {
            return Ok(KinematicAdapter::new());
        };
        let (id, version) = text
            .split_once('@')
            .filter(|(id, version)| !id.is_empty() && !version.is_empty())
            .with_context(|| format!("--calibration {text:?} is not ID@VERSION"))?;
        Ok(KinematicAdapter::with_calibration(Calibration {
            id: id.into(),
            version: version.into(),
        }))
    }
}

pub fn read_limited(path: &Path, limit: u64) -> anyhow::Result<Vec<u8>> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("failed to read {}", path.display()))?;
    if metadata.len() > limit {
        anyhow::bail!("{} is larger than {limit} bytes", path.display());
    }
    std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))
}

/// A path the specification names, relative to its folder.
fn beside(spec: &Path, relative: &str) -> PathBuf {
    let path = Path::new(relative);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    spec.parent().unwrap_or(Path::new(".")).join(path)
}

/// Reads the specification and the files it names. A missing asset is
/// left out of the inputs, so the check refuses it by name.
pub fn load(path: &Path) -> anyhow::Result<(Spec, Inputs)> {
    let text = String::from_utf8(read_limited(path, MAX_SPEC_BYTES as u64)?)
        .with_context(|| format!("{} is not UTF-8", path.display()))?;
    let spec = parse_spec(&text).map_err(|refusal| {
        anyhow::anyhow!(
            "{} is not a usable specification: {refusal}",
            path.display()
        )
    })?;
    let limit = document_svg::fabrication::MAX_SOURCE_BYTES;
    let drawing = read_limited(&beside(path, &spec.scene.drawing.path), limit)?;
    let contract = read_limited(
        &beside(path, &spec.scene.contract.path),
        document_svg::simtest::MAX_DOCUMENT_BYTES as u64,
    )?;
    let mut assets = BTreeMap::new();
    for asset in &spec.scene.assets {
        if let Ok(bytes) = read_limited(&beside(path, &asset.path), limit) {
            assets.insert(asset.id.clone(), bytes);
        }
    }
    Ok((
        spec,
        Inputs {
            drawing,
            contract,
            assets,
        },
    ))
}

pub fn refused(refusals: &[Refusal]) -> ! {
    let report = serde_json::json!({"ok": false, "refusals": refusals});
    println!(
        "{}",
        serde_json::to_string_pretty(&report).unwrap_or_default()
    );
    std::process::exit(3);
}

/// A relative path of the dataset that stays inside it.
pub fn inside(root: &Path, relative: &str) -> Option<PathBuf> {
    let path = Path::new(relative);
    if path
        .components()
        .all(|component| matches!(component, Component::Normal(_)))
    {
        Some(root.join(path))
    } else {
        None
    }
}

fn write_dataset(dataset: &Dataset, output: &Path) -> anyhow::Result<()> {
    for (relative, bytes) in &dataset.files {
        let path = inside(output, relative)
            .with_context(|| format!("{relative} is not a path inside the dataset"))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        std::fs::write(&path, bytes)
            .with_context(|| format!("failed to write {}", path.display()))?;
    }
    Ok(())
}

pub fn run(cli: CounterexampleCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Check { spec, adapter } => {
            let (spec, inputs) = load(&spec)?;
            match check(&spec, &inputs, &adapter.adapter()?) {
                Err(refusals) => refused(&refusals),
                Ok(prepared) => {
                    let report = serde_json::json!({
                        "ok": true,
                        "spec_id": prepared.spec.id,
                        "scene": prepared.scene,
                        "parameters": prepared.spec.parameters.iter().map(|p| &p.id).collect::<Vec<_>>(),
                        "omitted": prepared.omitted,
                        "refusals": [],
                    });
                    println!("{}", serde_json::to_string_pretty(&report)?);
                    Ok(())
                }
            }
        }
        Command::Generate {
            spec,
            output,
            adapter,
            json,
        } => {
            let (spec, inputs) = load(&spec)?;
            let dataset = match generate(&spec, &inputs, &adapter.adapter()?) {
                Ok(dataset) => dataset,
                Err(refusals) => refused(&refusals),
            };
            write_dataset(&dataset, &output)?;
            if json {
                print!("{}", dataset.manifest.to_json()?);
            } else {
                let summary = &dataset.manifest.summary;
                println!(
                    "{} cases: {} pass, {} fail, {} invalid, {} excluded, {} incomplete ({} ran); {} shrunk",
                    summary.total,
                    summary.pass,
                    summary.fail,
                    summary.invalid,
                    summary.excluded,
                    summary.incomplete,
                    summary.runs,
                    summary.shrunk
                );
                for falsification in &dataset.manifest.falsifications {
                    let boundaries = falsification
                        .minimal
                        .as_ref()
                        .and_then(|id| dataset.cases.iter().find(|c| &c.id == id))
                        .and_then(|case| case.shrink.as_ref())
                        .map(|shrink| {
                            shrink
                                .boundaries
                                .iter()
                                .map(|b| {
                                    format!(
                                        "{} fails at {} {} (holds at {})",
                                        b.parameter,
                                        b.failing,
                                        b.unit,
                                        b.passing.map_or_else(|| "-".into(), |v| v.to_string())
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("; ")
                        })
                        .unwrap_or_default();
                    println!(
                        "falsified {}: {} case(s) varying {}{}{}",
                        falsification.expectation,
                        falsification.cases.len(),
                        falsification.parameters.join(", "),
                        falsification
                            .minimal
                            .as_ref()
                            .map(|id| format!("; minimal {id}"))
                            .unwrap_or_default(),
                        if boundaries.is_empty() {
                            String::new()
                        } else {
                            format!(": {boundaries}")
                        }
                    );
                }
                eprintln!(
                    "Wrote {} files to {}",
                    dataset.files.len(),
                    output.display()
                );
            }
            Ok(())
        }
        Command::Replay {
            dataset,
            svg,
            traces,
            json,
        } => {
            let root = dataset.clone();
            let read = move |relative: &str| -> Option<Vec<u8>> {
                let path = inside(&root, relative)?;
                read_limited(&path, document_svg::simtest::MAX_DOCUMENT_BYTES as u64).ok()
            };
            let drawing = svg
                .as_deref()
                .map(|path| read_limited(path, document_svg::fabrication::MAX_SOURCE_BYTES))
                .transpose()?;
            let external = traces.map(|folder| {
                move |case: &str| -> Option<Vec<u8>> {
                    let path = inside(&folder, &format!("{case}.jsonl"))?;
                    read_limited(&path, document_svg::simtest::MAX_DOCUMENT_BYTES as u64).ok()
                }
            });
            let report = replay(
                &read,
                drawing.as_deref(),
                external
                    .as_ref()
                    .map(|f| f as &dyn Fn(&str) -> Option<Vec<u8>>),
            )
            .map_err(|refusal| {
                anyhow::anyhow!("{} is not a dataset: {refusal}", dataset.display())
            })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print_report(&report);
            }
            if !report.refusals.is_empty() {
                std::process::exit(3);
            }
            if !report.consistent() {
                std::process::exit(1);
            }
            Ok(())
        }
        Command::Schema => {
            print!("{}", document_svg::counterexample::SCHEMA);
            Ok(())
        }
    }
}

fn print_report(report: &ReplayReport) {
    for refusal in &report.refusals {
        println!("refused {refusal}");
    }
    for case in &report.cases {
        let mut line = format!(
            "{:<10} {:<9} contract {}, result {}",
            case.id, case.origin, case.contract, case.result
        );
        if !case.changes_match {
            line.push_str(", changes differ");
        }
        if !case.verdicts_changed.is_empty() {
            line.push_str(&format!(
                ", verdicts changed: {}",
                case.verdicts_changed.join(", ")
            ));
        }
        println!("{line}");
    }
    let summary = &report.summary;
    println!(
        "{} cases, {} judged again ({}): {} same, {} different, {} not run, {} missing trace; {} files checked, drawing {}",
        summary.cases,
        summary.judged,
        report.origin,
        summary.same,
        summary.different,
        summary.not_run,
        summary.missing_trace,
        report.files_checked,
        report.scene_check.replace('_', " ")
    );
}
