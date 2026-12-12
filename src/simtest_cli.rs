//! `docsvg simtest`: test contracts that connect SVG conditions to a
//! virtual MCU and a physical model.

use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::{Parser, Subcommand};
use document_svg::simtest::{
    BindOptions, Calibration, Contract, KinematicAdapter, RunStatus, SimAdapter, TestResult,
    Verdict, bind, check_source, evaluate, overlay, parse_contract, preflight, read_trace,
    simulate,
};

#[derive(Debug, Parser)]
#[command(
    name = "docsvg simtest",
    about = "Test contracts between SVG conditions and a virtual MCU / physics run: bind conditions to drawing elements, refuse mismatches before running, run the built-in fake adapter, judge a trace and draw the result over the drawing",
    after_help = "Examples:\n  docsvg simtest bind draft.json --svg cell.svg --output contract.json\n  docsvg simtest check contract.json --svg cell.svg\n  docsvg simtest run contract.json --svg cell.svg --output out\n  docsvg simtest evaluate contract.json trace.jsonl --svg cell.svg --output out\n  docsvg simtest adapters\n\nExit status: 0 when the run completed and every expectation passed, 1 when\nany failed or is unknown (or the run is partial), 3 when the contract was\nrefused before running. Times are virtual time; the built-in kinematic\nadapter is a fake, not a virtual MCU or a physics engine."
)]
pub struct SimtestCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Read each condition's geometry from the SVG element it names, and
    /// record the drawing's document and display revisions.
    Bind {
        /// A contract, usually a draft without geometry.
        contract: PathBuf,
        #[arg(long, value_name = "FILE")]
        svg: PathBuf,
        /// Frame units per SVG user unit, when the drawing declares no
        /// size in mm, cm or in.
        #[arg(long)]
        scale: Option<f64>,
        /// Write the bound contract here instead of standard output.
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Check a contract before running: on its own, against the adapter's
    /// capabilities, and (with --svg) against the drawing's revisions.
    /// Prints the refusals as JSON; exit status 3 when there are any.
    Check {
        contract: PathBuf,
        #[arg(long, value_name = "FILE")]
        svg: Option<PathBuf>,
        #[command(flatten)]
        adapter: AdapterArgs,
    },
    /// Run the contract on the built-in kinematic adapter and judge it:
    /// writes trace.jsonl, result.json and, with --svg, overlay.svg.
    Run {
        contract: PathBuf,
        #[arg(long, value_name = "FILE")]
        svg: Option<PathBuf>,
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        #[command(flatten)]
        adapter: AdapterArgs,
        /// Print the result as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Judge a recorded trace (JSON Lines) against the contract: writes
    /// result.json and, with --svg, overlay.svg.
    Evaluate {
        contract: PathBuf,
        trace: PathBuf,
        #[arg(long, value_name = "FILE")]
        svg: Option<PathBuf>,
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        /// Print the result as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print what the built-in adapter declares it can run, as JSON.
    Adapters {
        #[command(flatten)]
        adapter: AdapterArgs,
    },
    /// Print the JSON Schema of contracts, traces, results and capabilities.
    Schema,
}

#[derive(Debug, clap::Args)]
struct AdapterArgs {
    /// The calibration the kinematic model is set up with, as ID@VERSION.
    #[arg(long, value_name = "ID@VERSION")]
    calibration: Option<String>,
}

impl AdapterArgs {
    fn adapter(&self) -> anyhow::Result<KinematicAdapter> {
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

fn read_text(path: &Path) -> anyhow::Result<String> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("failed to read {}", path.display()))?;
    if metadata.len() > document_svg::simtest::MAX_DOCUMENT_BYTES as u64 {
        anyhow::bail!(
            "{} is larger than {} bytes",
            path.display(),
            document_svg::simtest::MAX_DOCUMENT_BYTES
        );
    }
    std::fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))
}

fn read_svg(path: &Path) -> anyhow::Result<Vec<u8>> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("failed to read {}", path.display()))?;
    if metadata.len() > document_svg::fabrication::MAX_SOURCE_BYTES {
        anyhow::bail!("{} is too large", path.display());
    }
    std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))
}

fn load(path: &Path) -> anyhow::Result<Contract> {
    parse_contract(&read_text(path)?).map_err(|refusal| {
        anyhow::anyhow!("{} is not a usable contract: {refusal}", path.display())
    })
}

fn write(path: &Path, text: &str) -> anyhow::Result<()> {
    std::fs::write(path, text).with_context(|| format!("failed to write {}", path.display()))
}

fn print_json(value: &impl serde::Serialize) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

pub fn run(cli: SimtestCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Bind {
            contract,
            svg,
            scale,
            output,
        } => {
            let draft = load(&contract)?;
            let bytes = read_svg(&svg)?;
            let options = BindOptions {
                scale,
                file_name: svg
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned()),
            };
            match bind(&draft, &bytes, &options) {
                Ok(bound) => {
                    let text = bound.to_json()?;
                    match output {
                        Some(path) => {
                            write(&path, &text)?;
                            eprintln!(
                                "Bound {} conditions to {} (revision {})",
                                bound.conditions.len(),
                                svg.display(),
                                bound.source.sha256.as_deref().unwrap_or("")
                            );
                        }
                        None => print!("{text}"),
                    }
                    Ok(())
                }
                Err(refusals) => {
                    for refusal in &refusals {
                        eprintln!("{refusal}");
                    }
                    std::process::exit(3);
                }
            }
        }
        Command::Check {
            contract,
            svg,
            adapter,
        } => {
            let contract = load(&contract)?;
            let adapter = adapter.adapter()?;
            let mut refusals = preflight(&contract, &adapter.capabilities());
            if let Some(svg) = &svg {
                refusals.extend(check_source(&contract, &read_svg(svg)?));
            }
            print_json(&serde_json::json!({
                "contract_id": contract.id,
                "ok": refusals.is_empty(),
                "source_check": if svg.is_some() { "checked" } else { "not_checked" },
                "refusals": refusals,
            }))?;
            if !refusals.is_empty() {
                std::process::exit(3);
            }
            Ok(())
        }
        Command::Run {
            contract,
            svg,
            output,
            adapter,
            json,
        } => {
            let contract = load(&contract)?;
            let adapter = adapter.adapter()?;
            let bytes = svg.as_deref().map(read_svg).transpose()?;
            let (trace, result) = simulate(&contract, &adapter, bytes.as_deref());
            std::fs::create_dir_all(&output)
                .with_context(|| format!("failed to create {}", output.display()))?;
            if let Some(trace) = &trace {
                write(&output.join("trace.jsonl"), trace)?;
            }
            finish(
                &contract,
                &result,
                trace.as_deref(),
                bytes.as_deref(),
                &output,
                json,
            )
        }
        Command::Evaluate {
            contract,
            trace,
            svg,
            output,
            json,
        } => {
            let contract = load(&contract)?;
            let text = read_text(&trace)?;
            let bytes = svg.as_deref().map(read_svg).transpose()?;
            let mut result = evaluate(&contract, &text);
            if let Some(bytes) = &bytes {
                let stale = check_source(&contract, bytes);
                if !stale.is_empty() {
                    result.refusals.extend(stale);
                    result.run.status = RunStatus::Refused;
                    result.assertions.clear();
                    result.summary = Default::default();
                }
                result.source_check = "checked".into();
            }
            std::fs::create_dir_all(&output)
                .with_context(|| format!("failed to create {}", output.display()))?;
            finish(
                &contract,
                &result,
                Some(&text),
                bytes.as_deref(),
                &output,
                json,
            )
        }
        Command::Adapters { adapter } => print_json(&[adapter.adapter()?.capabilities()]),
        Command::Schema => {
            print!("{}", document_svg::simtest::SCHEMA);
            Ok(())
        }
    }
}

fn finish(
    contract: &Contract,
    result: &TestResult,
    trace: Option<&str>,
    svg: Option<&[u8]>,
    output: &Path,
    json: bool,
) -> anyhow::Result<()> {
    write(&output.join("result.json"), &result.to_json()?)?;
    if let Some(svg) = svg
        && result.run.status != RunStatus::Refused
    {
        let trace = trace.and_then(|text| read_trace(text).ok());
        let drawn = overlay(contract, result, trace.as_ref(), svg)?;
        write(&output.join("overlay.svg"), &drawn)?;
    }
    if json {
        print!("{}", result.to_json()?);
    } else {
        report(result);
    }
    if result.run.status == RunStatus::Refused {
        std::process::exit(3);
    }
    if !result.passed() {
        std::process::exit(1);
    }
    Ok(())
}

fn report(result: &TestResult) {
    for refusal in &result.refusals {
        println!("refused {refusal}");
    }
    if result.run.status == RunStatus::Refused {
        println!("Refused before running: nothing was run or judged.");
        return;
    }
    println!(
        "Run {}: {}{} at {} s virtual time ({} steps), drawing {}",
        result.run.run_id.as_deref().unwrap_or("-"),
        match result.run.status {
            RunStatus::Complete => "complete",
            RunStatus::Partial => "partial",
            RunStatus::Refused => "refused",
        },
        result
            .run
            .reason
            .as_deref()
            .map(|reason| format!(" ({reason})"))
            .unwrap_or_default(),
        result.run.end_time,
        result.run.steps,
        result.source_check.replace('_', " ")
    );
    for assertion in &result.assertions {
        let verdict = match assertion.verdict {
            Verdict::Pass => "pass",
            Verdict::Fail => "fail",
            Verdict::Unknown => "unknown",
        };
        println!("{verdict:<7} {}: {}", assertion.id, assertion.reason);
    }
    println!(
        "{} pass, {} fail, {} unknown",
        result.summary.pass, result.summary.fail, result.summary.unknown
    );
}
