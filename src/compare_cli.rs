//! `docsvg annotate compare`: the command line of
//! `document_svg::sdk::compare`.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use document_svg::sdk::compare::{self, CompareInput, CompareOptions, ComparisonReport, Finding};
use document_svg::sdk::{self, IndexOptions};

use super::ConvertArgs;

/// Largest input file read.
const MAX_INPUT_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, clap::Args)]
pub struct CompareArgs {
    /// Two or more annotation sidecars or grounded answers of the same document, from different models or people. Their order does not matter.
    #[arg(required = true, num_args = 2..)]
    inputs: Vec<PathBuf>,

    /// The manifest of the revision to compare on (docsvg manifest --output);
    /// the element indexes are read from beside it.
    #[arg(long, conflicts_with = "input", required_unless_present = "input")]
    manifest: Option<PathBuf>,

    /// Or the document itself, indexed in memory under the inputs' document id.
    #[arg(long)]
    input: Option<PathBuf>,

    /// Document id to index --input under. Default: the one the inputs name.
    #[arg(long, value_name = "ID", requires = "input")]
    document_id: Option<String>,

    /// Least box overlap (intersection over union) for two regions to be the same place.
    #[arg(long, value_name = "0..1", default_value_t = compare::DEFAULT_IOU)]
    iou: f64,

    /// Least text range overlap (shared characters over the characters of either) for two quotes to be the same place.
    #[arg(long, value_name = "0..1", default_value_t = compare::DEFAULT_TEXT_OVERLAP)]
    text_overlap: f64,

    /// Print the report as JSON.
    #[arg(long)]
    json: bool,

    /// Write the report here as JSON.
    #[arg(long, value_name = "FILE")]
    report: Option<PathBuf>,

    /// Write the review queue (disagree and only_in items, undecided) as an annotation sidecar.
    #[arg(long, value_name = "FILE")]
    review: Option<PathBuf>,

    /// A session to queue the review proposals in (docsvg session open); see --commands.
    #[arg(long, value_name = "FILE", requires = "commands")]
    session: Option<PathBuf>,

    /// Write propose commands for --session as a JSON array, for docsvg session replay.
    #[arg(long, value_name = "FILE", requires = "session")]
    commands: Option<PathBuf>,

    /// Write one SVG per page with findings into this folder: the page with agree in green, disagree in red and only_in in dark yellow over it.
    #[arg(long, value_name = "DIR")]
    overlay: Option<PathBuf>,

    #[command(flatten)]
    convert: ConvertArgs,
}

pub fn compare(args: CompareArgs) -> anyhow::Result<()> {
    let mut inputs = Vec::new();
    for path in &args.inputs {
        let bytes = read_limited(path)?;
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .with_context(|| format!("{} is not JSON", path.display()))?;
        inputs.push(CompareInput {
            name: path.display().to_string(),
            value,
        });
    }
    let options = CompareOptions {
        iou: args.iou,
        text_overlap: args.text_overlap,
    };
    options.check().map_err(anyhow::Error::msg)?;
    let (manifest, indexes, page_svgs) = match (&args.manifest, &args.input) {
        (Some(path), _) => {
            let (manifest, indexes) = sdk::manifest::read_indexed(path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            let folder = path.parent().unwrap_or(Path::new("."));
            let svgs: Vec<Option<Vec<u8>>> = manifest
                .pages
                .iter()
                .map(|page| {
                    (!page.svg.contains(['/', '\\']) && !page.svg.starts_with('.'))
                        .then(|| std::fs::read(folder.join(&page.svg)).ok())
                        .flatten()
                })
                .collect();
            (manifest, indexes, svgs)
        }
        (None, Some(input)) => {
            let document_id = match &args.document_id {
                Some(id) => Some(id.clone()),
                None => named_document(&inputs)?,
            };
            let document = sdk::index_path(
                input,
                &args.convert.options(),
                IndexOptions {
                    document_id,
                    include_svg: args.overlay.is_some(),
                    ..IndexOptions::default()
                },
            )
            .with_context(|| format!("failed to index {}", input.display()))?;
            let indexes = document.indexes();
            let svgs: Vec<Option<Vec<u8>>> = document
                .pages
                .iter()
                .map(|page| page.svg.clone().map(String::into_bytes))
                .collect();
            (document.manifest, indexes, svgs)
        }
        (None, None) => bail!("give --manifest or --input"),
    };
    let report =
        compare::compare(&inputs, &manifest, &indexes, &options).map_err(anyhow::Error::msg)?;
    if let Some(path) = &args.report {
        write_json(path, &report)?;
    }
    if let Some(path) = &args.review {
        write_json(path, &compare::review_set(&report))?;
    }
    if let (Some(session), Some(path)) = (&args.session, &args.commands) {
        let bytes = read_limited(session)?;
        let session: sdk::DocumentSession = serde_json::from_slice(&bytes)
            .with_context(|| format!("{} is not a session", session.display()))?;
        let commands = compare::review_commands(&report, &session).map_err(anyhow::Error::msg)?;
        write_json(path, &commands)?;
    }
    if let Some(folder) = &args.overlay {
        std::fs::create_dir_all(folder)
            .with_context(|| format!("failed to create {}", folder.display()))?;
        let mut pages: Vec<&str> = report
            .findings()
            .map(|finding| finding.page_id.as_str())
            .collect();
        pages.sort_unstable();
        pages.dedup();
        for page_id in pages {
            let svg = manifest
                .pages
                .iter()
                .position(|page| page.page_id == page_id)
                .and_then(|position| page_svgs.get(position).cloned().flatten());
            let drawn = compare::overlay(&report, &manifest, &indexes, page_id, svg.as_deref())
                .map_err(anyhow::Error::msg)?;
            let path = folder.join(format!("{page_id}.svg"));
            std::fs::write(&path, drawn)
                .with_context(|| format!("failed to write {}", path.display()))?;
        }
    }
    if args.json {
        let mut stdout = std::io::stdout().lock();
        serde_json::to_writer_pretty(&mut stdout, &report)?;
        use std::io::Write;
        stdout.write_all(b"\n")?;
    } else {
        print_report(&report);
    }
    let summary = &report.summary;
    if summary.disagree + summary.only_in + summary.unresolved + summary.set_apart > 0 {
        std::process::exit(1);
    }
    Ok(())
}

/// The document id every input names, or none when none names one.
fn named_document(inputs: &[CompareInput]) -> anyhow::Result<Option<String>> {
    let mut ids: Vec<String> = inputs
        .iter()
        .filter_map(|input| {
            input.value["documentId"]
                .as_str()
                .or_else(|| input.value["document"]["documentId"].as_str())
                .map(str::to_string)
        })
        .collect();
    ids.sort();
    ids.dedup();
    match ids.len() {
        0 => Ok(None),
        1 => Ok(ids.pop()),
        _ => bail!(
            "the inputs name different documents ({}); give --document-id",
            ids.join(", ")
        ),
    }
}

fn print_report(report: &ComparisonReport) {
    for input in &report.inputs {
        let who: Vec<String> = input
            .origins
            .iter()
            .map(|origin| {
                [
                    &origin.provider,
                    &origin.model,
                    &origin.run_id,
                    &origin.author,
                ]
                .into_iter()
                .flatten()
                .cloned()
                .collect::<Vec<_>>()
                .join("/")
            })
            .collect();
        println!(
            "input {}: {} ({}){}",
            input.input,
            input.name,
            if who.is_empty() {
                "no origin".to_string()
            } else {
                who.join(", ")
            },
            input
                .reason
                .as_deref()
                .map(|reason| format!(": set apart, {reason}"))
                .unwrap_or_default()
        );
    }
    let print = |finding: &Finding| {
        println!(
            "{} {} on {}{}{}",
            finding.group.name(),
            finding.id,
            finding.page_id,
            finding
                .statement
                .map(|statement| format!(
                    " ({})",
                    serde_json::to_value(statement)
                        .ok()
                        .and_then(|value| value.as_str().map(str::to_string))
                        .unwrap_or_default()
                ))
                .unwrap_or_default(),
            if finding.missing.is_empty() {
                String::new()
            } else {
                format!(
                    ", nothing from input {}",
                    finding
                        .missing
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        );
        for item in &finding.items {
            println!(
                "  input {} {} [{}]: {}{}",
                item.input,
                item.annotation_id,
                item.origin
                    .model
                    .as_deref()
                    .or(item.origin.author.as_deref())
                    .unwrap_or("?"),
                serde_json::to_string(&item.statement).unwrap_or_default(),
                item.text
                    .as_deref()
                    .map(|text| format!(" at {text:?}"))
                    .unwrap_or_default()
            );
        }
    };
    report.disagree.iter().for_each(print);
    report.only_in.iter().for_each(print);
    report.agree.iter().for_each(print);
    for entry in &report.unresolved {
        println!(
            "unresolved: input {} {} ({}){}",
            entry.input,
            entry.annotation_id,
            entry.status,
            entry
                .notes
                .first()
                .map(|note| format!(": {note}"))
                .unwrap_or_default()
        );
    }
    for entry in report
        .set_apart
        .iter()
        .filter(|entry| entry.annotation_id.is_some())
    {
        println!(
            "set apart: input {} {}: {}",
            entry.input,
            entry.annotation_id.as_deref().unwrap_or(""),
            entry.reason
        );
    }
    for note in &report.notes {
        println!("note: {note}");
    }
    let summary = &report.summary;
    println!(
        "{} agree, {} disagree, {} only in some inputs, {} unresolved, {} set apart; {} of {} input(s) compared on {}; {} item(s) for review.",
        summary.agree,
        summary.disagree,
        summary.only_in,
        summary.unresolved,
        summary.set_apart,
        summary.compared,
        summary.inputs,
        report.document.document_id,
        summary.review
    );
    println!("{}", compare::MEANING);
}

fn read_limited(path: &Path) -> anyhow::Result<Vec<u8>> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("failed to read {}", path.display()))?;
    if metadata.len() > MAX_INPUT_BYTES {
        bail!("{} is larger than {MAX_INPUT_BYTES} bytes", path.display());
    }
    std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> anyhow::Result<()> {
    let mut json = serde_json::to_vec_pretty(value)?;
    json.push(b'\n');
    std::fs::write(path, json).with_context(|| format!("failed to write {}", path.display()))
}
