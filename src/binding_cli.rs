//! `docsvg binding`: equipment drawings bound to field observations, with
//! state overlays, re-anchoring and the re-observation ledger.

use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::{Parser, Subcommand};
use document_svg::binding::{
    self, BindingDocument, ClockStatus, EvaluateOptions, Evaluation, Ledger, Observation,
    QuestionOptions, Recording, ReobserveRequest, ReobserveResult, RequestStatus,
    VideoImportOptions, video,
};
use document_svg::sdk::{self, ResolutionStatus};

#[derive(Debug, Parser)]
#[command(
    name = "docsvg binding",
    about = "Bind drawing elements to equipment and data points, apply recorded observations to show each point's state over the drawing, carry the bindings to a new drawing revision, and track re-observation requests and results",
    after_help = "Examples:\n  docsvg binding check binding.json --drawing skid-rev-a.svg\n  docsvg binding evaluate binding.json --drawing skid-rev-a.svg --observations obs.jsonl --now 2026-12-01T10:00:00Z --output state\n  docsvg binding reanchor binding.json --from skid-rev-a.svg --to skid-rev-b.svg --output binding-rev-b.json\n  docsvg binding reconcile --binding binding.json --requests state/requests.json --results results.jsonl --ledger ledger.json --output ledger.json\n  docsvg binding video-question binding.json --recording round-12.mp4 --output question.json\n  docsvg binding import-video binding.json --answers answers.json --recording round-12.mp4 --started-at 2026-12-01T09:40:00Z --clock synced --received-at 2026-12-01T09:55:00Z --model video-reader --output obs.jsonl\n  docsvg binding video-requests binding.json --state state/state.json --output film-next.json\n  docsvg binding schema > observation-binding-1.0.schema.json\n\nStates: ok, out_of_range, unexpected_state, stale, missing, unreadable,\nunit_mismatch, unresolved. Readings are ordered by observation time, not by\narrival. Requests ask for an observation only; nothing here commands\nequipment or moves a robot."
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
    /// Write the question for a model that reads the instruments in a
    /// recording of an inspection round: per point the tag, equipment, unit
    /// and possible states, never the normal range, and the answer's
    /// schema. Nothing is sent anywhere.
    VideoQuestion {
        binding: PathBuf,
        #[command(flatten)]
        recording: RecordingArgs,
        /// Ask only about the points of the ready requests in this
        /// requests.json (the next round).
        #[arg(long, value_name = "FILE")]
        requests: Option<PathBuf>,
        /// Ask only about this point id or tag. May be repeated.
        #[arg(long = "point", value_name = "ID")]
        points: Vec<String>,
        /// Where to write the question. Default: standard output.
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Turn a model's readings of a recording into observation JSON Lines
    /// for evaluate: every value inferred, evidence the recording's SHA-256
    /// and seconds (never the video), sounds kept as notes.
    ImportVideo(Box<ImportVideoArgs>),
    /// List the re-observation requests of an evaluation as instruments to
    /// film on the next round, with where each was last read in a
    /// recording. Requests ask for an observation only.
    VideoRequests {
        binding: PathBuf,
        /// state.json written by evaluate.
        #[arg(long, value_name = "FILE")]
        state: PathBuf,
        /// Where to write the list. Default: standard output.
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Print the JSON Schema of the binding contract.
    Schema {
        /// Print the schema of a model's video readings instead.
        #[arg(long)]
        readings: bool,
    },
}

#[derive(Debug, clap::Args)]
struct ImportVideoArgs {
    binding: PathBuf,
    /// The model's answer (schema inspection-video-readings, a JSON array
    /// or JSON Lines of readings).
    #[arg(long, value_name = "FILE")]
    answers: PathBuf,
    #[command(flatten)]
    recording: RecordingArgs,
    /// Written as each evidence's uri. Default: the recording's file
    /// name, or sha256: and the hash.
    #[arg(long, value_name = "URI")]
    recording_uri: Option<String>,
    #[arg(long, value_name = "TYPE")]
    media_type: Option<String>,
    /// When the recording started (RFC 3339): observed_at is this plus
    /// the seconds read. Without it readings are ordered by received_at.
    #[arg(long, value_name = "TIME")]
    started_at: Option<String>,
    /// Whether the recorder's clock was synchronised: synced, unsynced
    /// (observed_at is not used for ordering) or unknown.
    #[arg(long, default_value = "unknown", value_name = "STATUS")]
    clock: String,
    /// When the answer was received (RFC 3339).
    #[arg(long, value_name = "TIME")]
    received_at: String,
    /// The question the answer is for: its points are the ones listed
    /// when not answered, and its recording must be this one.
    #[arg(long, value_name = "FILE")]
    question: Option<PathBuf>,
    #[arg(long, value_name = "NAME", default_value = video::ADAPTER)]
    adapter: String,
    #[arg(long, value_name = "NAME")]
    model: Option<String>,
    #[arg(long, value_name = "ID")]
    run_id: Option<String>,
    #[arg(long, value_name = "NAME")]
    device: Option<String>,
    #[arg(long, value_name = "ID")]
    camera_id: Option<String>,
    /// The observation JSON Lines.
    #[arg(short, long, value_name = "FILE")]
    output: PathBuf,
    /// The import report: what was dropped and why, the points not
    /// answered and the sounds.
    #[arg(long, value_name = "FILE")]
    report: Option<PathBuf>,
    /// Print the report.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct RecordingArgs {
    /// The recording, read only to compute its SHA-256.
    #[arg(long, value_name = "FILE", conflicts_with = "recording_sha256")]
    recording: Option<PathBuf>,
    /// The recording's SHA-256, instead of the file.
    #[arg(long, value_name = "HEX", required_unless_present = "recording")]
    recording_sha256: Option<String>,
    /// How long the recording is, in seconds; readings past it are refused.
    #[arg(long, value_name = "SECONDS")]
    duration_seconds: Option<f64>,
}

impl RecordingArgs {
    fn recording(&self) -> anyhow::Result<Recording> {
        let (sha256, uri) = match (&self.recording, &self.recording_sha256) {
            (Some(path), _) => (
                file_sha256(path)?,
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned()),
            ),
            (None, Some(sha256)) => (sha256.trim().to_ascii_lowercase(), None),
            (None, None) => anyhow::bail!("give --recording or --recording-sha256"),
        };
        Ok(Recording {
            sha256,
            uri,
            media_type: None,
            duration_seconds: self.duration_seconds,
        })
    }
}

/// SHA-256 of a file, read in pieces; the file is not kept.
fn file_sha256(path: &Path) -> anyhow::Result<String> {
    use sha2::Digest;
    use std::io::Read;
    let mut file =
        std::fs::File::open(path).with_context(|| format!("failed to read {}", path.display()))?;
    let mut hash = sha2::Sha256::new();
    let mut buffer = vec![0_u8; 1 << 16];
    loop {
        let read = file
            .read(&mut buffer)
            .with_context(|| format!("failed to read {}", path.display()))?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

pub fn run(cli: BindingCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Schema { readings } => {
            print!(
                "{}",
                if readings {
                    video::READINGS_SCHEMA
                } else {
                    binding::SCHEMA
                }
            );
            Ok(())
        }
        Command::VideoQuestion {
            binding,
            recording,
            requests,
            points,
            output,
        } => {
            let document = read_document(&binding)?;
            let requests = match &requests {
                Some(path) => Some(read_records::<ReobserveRequest>(path, "requests")?),
                None => None,
            };
            let question = binding::video_question(
                &document,
                &recording.recording()?,
                &QuestionOptions { points, requests },
            )?;
            match &output {
                Some(path) => {
                    write_json(path, &question)?;
                    eprintln!(
                        "{} point(s) asked about, no normal range given; written to {} (nothing was sent)",
                        question.points.len(),
                        path.display()
                    );
                }
                None => print_json(&question)?,
            }
            Ok(())
        }
        Command::ImportVideo(arguments) => {
            let ImportVideoArgs {
                binding,
                answers,
                recording,
                recording_uri,
                media_type,
                started_at,
                clock,
                received_at,
                question,
                adapter,
                model,
                run_id,
                device,
                camera_id,
                output,
                report,
                json,
            } = *arguments;
            let document = read_document(&binding)?;
            let text = std::fs::read_to_string(&answers)
                .with_context(|| format!("failed to read {}", answers.display()))?;
            let readings = binding::parse_readings(&text)
                .with_context(|| format!("in {}", answers.display()))?;
            let mut recording = recording.recording()?;
            if recording_uri.is_some() {
                recording.uri = recording_uri;
            }
            recording.media_type = media_type;
            let clock: ClockStatus =
                serde_json::from_value(serde_json::Value::String(clock.clone())).map_err(|_| {
                    anyhow::anyhow!("--clock is synced, unsynced or unknown, not {clock}")
                })?;
            let asked = match &question {
                Some(path) => {
                    let question: binding::VideoQuestion = serde_json::from_slice(
                        &std::fs::read(path)
                            .with_context(|| format!("failed to read {}", path.display()))?,
                    )
                    .with_context(|| format!("{} is not a video question", path.display()))?;
                    if question.recording.sha256 != recording.sha256 {
                        anyhow::bail!(
                            "{} asks about recording {}, not {}",
                            path.display(),
                            question.recording.sha256,
                            recording.sha256
                        );
                    }
                    if recording.duration_seconds.is_none() {
                        recording.duration_seconds = question.recording.duration_seconds;
                    }
                    Some(
                        question
                            .points
                            .into_iter()
                            .map(|point| point.point_id)
                            .collect(),
                    )
                }
                None => None,
            };
            let imported = binding::import_readings(
                &document,
                &readings,
                &VideoImportOptions {
                    recording,
                    started_at,
                    clock,
                    received_at,
                    source: binding::model::ObservationSource {
                        adapter,
                        device,
                        model,
                        run_id,
                    },
                    camera_id,
                    asked,
                },
            )?;
            if let Some(parent) = output
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("failed to create {}", parent.display()))?;
            }
            std::fs::write(&output, binding::write_jsonl(&imported.observations))
                .with_context(|| format!("failed to write {}", output.display()))?;
            if let Some(path) = &report {
                write_json(path, &imported.report)?;
            }
            let report = &imported.report;
            if json {
                print_json(report)?;
            } else {
                println!(
                    "{} reading(s): {} observation(s) ({} value(s), all inferred; {} status(es)), {} dropped, {} point(s) not answered, {} sound(s) kept as notes; written to {}",
                    report.summary.readings,
                    report.summary.observations,
                    report.summary.values,
                    report.summary.statuses,
                    report.summary.dropped,
                    report.summary.not_answered,
                    report.summary.audio_cues,
                    output.display()
                );
                for item in &report.dropped {
                    println!(
                        "  dropped #{} {:?}: {}",
                        item.index, item.point_id, item.message
                    );
                }
                for note in &report.notes {
                    println!("  {note}");
                }
            }
            Ok(())
        }
        Command::VideoRequests {
            binding,
            state,
            output,
        } => {
            let document = read_document(&binding)?;
            let evaluation: Evaluation = serde_json::from_slice(
                &std::fs::read(&state)
                    .with_context(|| format!("failed to read {}", state.display()))?,
            )
            .with_context(|| format!("{} is not a binding evaluation", state.display()))?;
            let list = binding::video_requests(&document, &evaluation);
            match &output {
                Some(path) => {
                    write_json(path, &list)?;
                    eprintln!(
                        "{} instrument(s) to observe again ({} ready); requests for an observation only; written to {}",
                        list.items.len(),
                        list.items
                            .iter()
                            .filter(|item| item.dispatch == binding::Dispatch::Ready)
                            .count(),
                        path.display()
                    );
                }
                None => print_json(&list)?,
            }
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
