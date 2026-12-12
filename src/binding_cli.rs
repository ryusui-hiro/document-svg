//! `docsvg binding`: equipment drawings bound to field observations, with
//! state overlays, re-anchoring and the re-observation ledger.

use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::{Parser, Subcommand};
use document_svg::binding::{
    self, BindingDocument, EvaluateOptions, Ledger, Observation, ReobserveRequest, ReobserveResult,
    RequestStatus,
};
use document_svg::sdk::{self, ResolutionStatus};

#[derive(Debug, Parser)]
#[command(
    name = "docsvg binding",
    about = "Bind drawing elements to equipment and data points, apply recorded observations to show each point's state over the drawing, carry the bindings to a new drawing revision, and track re-observation requests and results",
    after_help = "Examples:\n  docsvg binding check binding.json --drawing skid-rev-a.svg\n  docsvg binding evaluate binding.json --drawing skid-rev-a.svg --observations obs.jsonl --now 2026-12-01T10:00:00Z --output state\n  docsvg binding reanchor binding.json --from skid-rev-a.svg --to skid-rev-b.svg --output binding-rev-b.json\n  docsvg binding reconcile --binding binding.json --requests state/requests.json --results results.jsonl --ledger ledger.json --output ledger.json\n  docsvg binding schema > observation-binding-1.0.schema.json\n\nStates: ok, out_of_range, unexpected_state, stale, missing, unreadable,\nunit_mismatch, unresolved. Readings are ordered by observation time, not by\narrival. Requests ask for an observation only; nothing here commands\nequipment or moves a robot."
)]
pub struct BindingCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Check a binding document and, with --drawing, find each element on
    /// the drawing. Exit status 1 on errors or unresolved bindings.
    Check {
        binding: PathBuf,
        /// The drawing (SVG, PDF or any format docsvg reads).
        #[arg(long)]
        drawing: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Apply observations (JSONL) to the drawing and write state.json,
    /// requests.json, annotations.json and one overlay SVG per page.
    Evaluate {
        binding: PathBuf,
        #[arg(long)]
        drawing: PathBuf,
        /// Observation JSON Lines (or a JSON array). May be repeated.
        #[arg(long, required = true)]
        observations: Vec<PathBuf>,
        /// The time readings are judged at (RFC 3339). Default: the latest
        /// received_at; later observations are left out.
        #[arg(long, value_name = "TIME")]
        now: Option<String>,
        /// A capability the re-observation executor has, such as
        /// gauge-photo; requests needing another are held. May be repeated.
        #[arg(long = "capability", value_name = "NAME")]
        capabilities: Vec<String>,
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        /// Print state.json.
        #[arg(long)]
        json: bool,
    },
    /// Carry the bindings to a new revision of the drawing. Exit status 1
    /// when any binding is orphaned or ambiguous.
    Reanchor {
        binding: PathBuf,
        /// The drawing revision the bindings were made on.
        #[arg(long)]
        from: PathBuf,
        /// The new revision.
        #[arg(long)]
        to: PathBuf,
        /// The printed revision of the new drawing, such as "Rev B".
        #[arg(long, value_name = "TEXT")]
        display_revision: Option<String>,
        /// The binding document for the new revision.
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Add requests and results to a ledger, matched by request id, and
    /// work out where each request stands against the current bindings.
    Reconcile {
        #[arg(long)]
        binding: PathBuf,
        /// An existing ledger to add to.
        #[arg(long)]
        ledger: Option<PathBuf>,
        /// requests.json from evaluate (JSON array or JSON Lines). May be repeated.
        #[arg(long)]
        requests: Vec<PathBuf>,
        /// Results (JSON Lines or a JSON array). May be repeated.
        #[arg(long)]
        results: Vec<PathBuf>,
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Print the JSON Schema of the binding contract.
    Schema,
}

pub fn run(cli: BindingCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Schema => {
            print!("{}", binding::SCHEMA);
            Ok(())
        }
        Command::Check {
            binding,
            drawing,
            json,
        } => check(&binding, drawing.as_deref(), json),
        Command::Evaluate {
            binding,
            drawing,
            observations,
            now,
            capabilities,
            output,
            json,
        } => {
            let document = read_document(&binding)?;
            let mut records: Vec<Observation> = Vec::new();
            for path in &observations {
                records.extend(read_records(path, "observations")?);
            }
            let indexed = index(&drawing, &document)?;
            let evaluated = binding::evaluate_drawing(
                &document,
                &indexed,
                &records,
                &EvaluateOptions {
                    now,
                    capabilities: (!capabilities.is_empty()).then_some(capabilities),
                },
            )?;
            std::fs::create_dir_all(&output)
                .with_context(|| format!("failed to create {}", output.display()))?;
            write_json(&output.join("state.json"), &evaluated.evaluation)?;
            write_json(
                &output.join("requests.json"),
                &evaluated.evaluation.requests,
            )?;
            write_json(&output.join("annotations.json"), &evaluated.annotations)?;
            for (page, svg) in &evaluated.overlays {
                let path = output.join(format!("overlay-{page}.svg"));
                std::fs::write(&path, svg)
                    .with_context(|| format!("failed to write {}", path.display()))?;
            }
            let evaluation = &evaluated.evaluation;
            if json {
                print_json(evaluation)?;
            } else {
                let states: Vec<String> = evaluation
                    .summary
                    .states
                    .iter()
                    .map(|(state, count)| format!("{count} {state}"))
                    .collect();
                println!(
                    "{} binding(s) at {}: {}; {} re-observation request(s) ready, {} held; drawing {}; written to {}",
                    evaluation.summary.bindings,
                    evaluation.evaluated_at,
                    states.join(", "),
                    evaluation.summary.requests_ready,
                    evaluation.summary.requests_held,
                    evaluation.drawing.status,
                    output.display()
                );
                for state in &evaluation.states {
                    println!(
                        "  {:<16} {:<12} {} ({})",
                        state.point_id,
                        state.state.name(),
                        state.display,
                        state
                            .observation
                            .as_ref()
                            .map_or("no observation", |observation| observation
                                .provenance
                                .name())
                    );
                }
                for aside in &evaluation.set_aside {
                    println!("  set aside {}: {}", aside.observation_id, aside.reason);
                }
            }
            Ok(())
        }
        Command::Reanchor {
            binding,
            from,
            to,
            display_revision,
            output,
            json,
        } => {
            let document = read_document(&binding)?;
            let old = index(&from, &document)?;
            let new = index(&to, &document)?;
            let mut report = binding::reanchor_bindings(
                &document,
                (&old.manifest, &old.indexes()),
                (&new.manifest, &new.indexes()),
            )?;
            if display_revision.is_some() {
                report.document.drawing.display_revision = display_revision;
            }
            write_json(&output, &report.document)?;
            if json {
                print_json(&report)?;
            } else {
                println!(
                    "{} resolved, {} orphaned, {} ambiguous of {}; binding revision {} -> {}; written to {}",
                    report.resolved,
                    report.orphaned,
                    report.ambiguous,
                    report.bindings.len(),
                    report.from_binding_revision,
                    report.to_binding_revision,
                    output.display()
                );
                for result in &report.bindings {
                    println!(
                        "  {:<16} {:<10} by {} (revision {} -> {})",
                        result.point_id,
                        format!("{:?}", result.status).to_lowercase(),
                        result.method,
                        result.from_revision,
                        result.to_revision
                    );
                    for note in &result.notes {
                        println!("      {note}");
                    }
                }
            }
            if report
                .bindings
                .iter()
                .any(|result| result.status != ResolutionStatus::Resolved)
            {
                std::process::exit(1);
            }
            Ok(())
        }
        Command::Reconcile {
            binding,
            ledger,
            requests,
            results,
            output,
            json,
        } => {
            let document = read_document(&binding)?;
            let ledger: Option<Ledger> = match &ledger {
                Some(path) if path.exists() => Some(
                    serde_json::from_slice(
                        &std::fs::read(path)
                            .with_context(|| format!("failed to read {}", path.display()))?,
                    )
                    .with_context(|| format!("{} is not a ledger", path.display()))?,
                ),
                _ => None,
            };
            let mut all_requests: Vec<ReobserveRequest> = Vec::new();
            for path in &requests {
                all_requests.extend(read_records(path, "requests")?);
            }
            let mut all_results: Vec<ReobserveResult> = Vec::new();
            for path in &results {
                all_results.extend(read_records(path, "results")?);
            }
            let ledger = binding::reconcile(ledger, &all_requests, &all_results, &document)?;
            write_json(&output, &ledger)?;
            if json {
                print_json(&ledger)?;
            } else {
                let count = |status: RequestStatus| {
                    ledger
                        .entries
                        .iter()
                        .filter(|entry| entry.status == status)
                        .count()
                };
                println!(
                    "{} request(s): {} open, {} held, {} fulfilled, {} failed, {} superseded; {} unmatched result(s); written to {}",
                    ledger.entries.len(),
                    count(RequestStatus::Open),
                    count(RequestStatus::Held),
                    count(RequestStatus::Fulfilled),
                    count(RequestStatus::Failed),
                    count(RequestStatus::Superseded),
                    ledger.unmatched_results.len(),
                    output.display()
                );
            }
            Ok(())
        }
    }
}

fn check(path: &Path, drawing: Option<&Path>, json: bool) -> anyhow::Result<()> {
    let document = read_document(path)?;
    let findings = binding::check_document(&document);
    let mut anchors = Vec::new();
    if let Some(drawing) = drawing {
        let indexed = index(drawing, &document)?;
        let indexes = indexed.indexes();
        for item in &document.bindings {
            if let Some(review) = &item.anchor_review {
                anchors.push(serde_json::json!({
                    "binding_id": item.binding_id,
                    "equipment_id": item.equipment_id,
                    "point_id": item.point_id,
                    "status": review.status,
                    "notes": ["waiting for a person to choose the element (anchor_review)"],
                }));
                continue;
            }
            let annotation = binding::binding_annotation(&document, item);
            let resolution = sdk::resolve(&annotation, &indexed.manifest, &indexes);
            anchors.push(serde_json::json!({
                "binding_id": item.binding_id,
                "equipment_id": item.equipment_id,
                "point_id": item.point_id,
                "status": resolution.status,
                "bbox": resolution.bbox,
                "element_ids": resolution.element_ids,
                "notes": resolution.notes,
            }));
        }
    }
    let unresolved = anchors
        .iter()
        .filter(|anchor| anchor["status"] != "resolved")
        .count();
    if json {
        print_json(&serde_json::json!({"findings": findings, "anchors": anchors}))?;
    } else {
        for finding in &findings {
            println!("{finding}");
        }
        for anchor in &anchors {
            println!(
                "{} {} {}: {}",
                anchor["binding_id"].as_str().unwrap_or(""),
                anchor["equipment_id"].as_str().unwrap_or(""),
                anchor["point_id"].as_str().unwrap_or(""),
                anchor["status"].as_str().unwrap_or("")
            );
        }
        println!(
            "{} binding(s), {} finding(s){}",
            document.bindings.len(),
            findings.len(),
            if drawing.is_some() {
                format!(", {unresolved} not resolved on the drawing")
            } else {
                String::new()
            }
        );
    }
    if binding::has_errors(&findings) || unresolved > 0 {
        std::process::exit(1);
    }
    Ok(())
}

fn read_document(path: &Path) -> anyhow::Result<BindingDocument> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    binding::parse_document(&text)
        .with_context(|| format!("{} is not a binding document", path.display()))
}

fn read_records<T: serde::de::DeserializeOwned>(path: &Path, what: &str) -> anyhow::Result<Vec<T>> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    binding::read_records(what, &text).with_context(|| format!("in {}", path.display()))
}

fn index(path: &Path, document: &BindingDocument) -> anyhow::Result<sdk::IndexedDocument> {
    binding::index_drawing(path, document)
        .with_context(|| format!("failed to index {}", path.display()))
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> anyhow::Result<()> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    std::fs::write(path, text).with_context(|| format!("failed to write {}", path.display()))
}

fn print_json(value: &impl serde::Serialize) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}
