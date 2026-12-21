//! `docsvg annotate verify-answer` and `docsvg annotate answer-schema`: the
//! command line of `document_svg::sdk::grounding`.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use document_svg::sdk::grounding::{self, ClaimStatus, GroundingReport, ReportStatus};
use document_svg::sdk::{self, DocumentManifest, ElementIndex, IndexOptions};

use super::ConvertArgs;

/// Largest answer file read.
const MAX_ANSWER_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, clap::Args)]
pub struct VerifyAnswerArgs {
    /// The grounded answer JSON (schemas/1.0/grounded-answer.schema.json or its strict form).
    answer: PathBuf,

    /// The manifest of the revision to check against (docsvg manifest --output);
    /// the element indexes are read from beside it.
    #[arg(long, conflicts_with = "input", required_unless_present = "input")]
    manifest: Option<PathBuf>,

    /// Or the document itself, indexed in memory under the answer's document id.
    #[arg(long)]
    input: Option<PathBuf>,

    /// Document id to index --input under. Default: the answer's.
    #[arg(long, value_name = "ID", requires = "input")]
    document_id: Option<String>,

    /// Print the report as JSON.
    #[arg(long)]
    json: bool,

    /// Write the report here as JSON.
    #[arg(long, value_name = "FILE")]
    report: Option<PathBuf>,

    /// Write the answer with only the claims that passed, and only their found citations.
    #[arg(long, value_name = "FILE")]
    kept: Option<PathBuf>,

    /// Write the kept evidence as an annotation sidecar, for docsvg annotate overlay.
    #[arg(long, value_name = "FILE")]
    annotations: Option<PathBuf>,

    /// What the document's table symbols mean, from its own legend: a JSON
    /// object such as {"X": "withheld", "-": "none", "": "blank: not surveyed"}.
    /// A symbol_not_number or blank_cell reason then carries the meaning;
    /// without it docsvg names the symbol and never guesses what it means.
    #[arg(long, value_name = "FILE")]
    legend: Option<PathBuf>,

    #[command(flatten)]
    convert: ConvertArgs,
}

#[derive(Debug, clap::Args)]
pub struct AnswerSchemaArgs {
    /// The strict form for Structured Outputs: every field required, optional ones null.
    #[arg(long, conflicts_with = "report")]
    strict: bool,
    /// The schema of the verifier's report instead.
    #[arg(long)]
    report: bool,
}

pub fn answer_schema(args: AnswerSchemaArgs) -> anyhow::Result<()> {
    let schema = if args.strict {
        grounding::STRICT_ANSWER_SCHEMA
    } else if args.report {
        grounding::REPORT_SCHEMA
    } else {
        grounding::ANSWER_SCHEMA
    };
    print!("{schema}");
    Ok(())
}

pub fn verify_answer(args: VerifyAnswerArgs) -> anyhow::Result<()> {
    let bytes = read_limited(&args.answer)?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("{} is not JSON", args.answer.display()))?;
    let (manifest, indexes) = match (&args.manifest, &args.input) {
        (Some(manifest), _) => sdk::manifest::read_indexed(manifest)
            .with_context(|| format!("failed to read {}", manifest.display()))?,
        (None, Some(input)) => {
            let document_id = args
                .document_id
                .clone()
                .or_else(|| value["document"]["documentId"].as_str().map(str::to_string));
            let document = sdk::index_path(
                input,
                &args.convert.options(),
                IndexOptions {
                    document_id,
                    ..IndexOptions::default()
                },
            )
            .with_context(|| format!("failed to index {}", input.display()))?;
            let indexes = document.indexes();
            (document.manifest, indexes)
        }
        (None, None) => bail!("give --manifest or --input"),
    };
    let mut options = grounding::VerifyOptions::default();
    if let Some(path) = &args.legend {
        let bytes = read_limited(path)?;
        options.legend = serde_json::from_slice(&bytes).with_context(|| {
            format!(
                "{} is not a JSON object of strings (symbol: meaning)",
                path.display()
            )
        })?;
    }
    let report = grounding::verify_value_with(&value, &manifest, &indexes, &options);
    if let Some(path) = &args.report {
        write_json(path, &report)?;
    }
    if args.kept.is_some() || args.annotations.is_some() {
        let answer: grounding::GroundedAnswer = serde_json::from_value(value)
            .with_context(|| format!("{} is not a grounded answer", args.answer.display()))?;
        if let Some(path) = &args.kept {
            write_json(path, &grounding::kept_answer(&answer, &report))?;
        }
        if let Some(path) = &args.annotations {
            write_json(
                path,
                &grounding::evidence_annotations(&answer, &report, &manifest),
            )?;
        }
    }
    if args.json {
        let mut stdout = std::io::stdout().lock();
        serde_json::to_writer_pretty(&mut stdout, &report)?;
        use std::io::Write;
        stdout.write_all(b"\n")?;
    } else {
        print_report(&report, &manifest, &indexes);
    }
    if !matches!(
        report.status,
        ReportStatus::Supported | ReportStatus::Abstained
    ) {
        std::process::exit(1);
    }
    Ok(())
}

fn print_report(report: &GroundingReport, manifest: &DocumentManifest, indexes: &[ElementIndex]) {
    for issue in &report.issues {
        println!(
            "{}: {}: {}",
            match issue.severity {
                grounding::model::Severity::Error => "error",
                grounding::model::Severity::Warning => "warning",
            },
            issue.path,
            issue.message
        );
    }
    for claim in &report.claims {
        println!(
            "{} {} ({} of {} citation(s) found)",
            claim.id,
            claim.status.name(),
            claim.evidence.len(),
            claim.evidence.len() + claim.dropped.len()
        );
        for citation in &claim.evidence {
            println!(
                "  {} on {}{}: {}",
                citation.path,
                citation.page_id.as_deref().unwrap_or("?"),
                citation
                    .match_level
                    .filter(|level| *level != grounding::MatchLevel::Exact)
                    .map(|level| format!(" (matched at level {})", level.name()))
                    .unwrap_or_default(),
                citation
                    .document_text
                    .as_deref()
                    .map(|text| format!("{text:?}"))
                    .unwrap_or_else(|| citation.element_ids.join(", "))
            );
        }
        if claim.status != ClaimStatus::Supported {
            for reason in &claim.reasons {
                println!(
                    "  {}{}: {}{}",
                    reason.code.name(),
                    reason
                        .path
                        .as_deref()
                        .map(|path| format!(" at {path}"))
                        .unwrap_or_default(),
                    reason.message,
                    reason
                        .meaning
                        .as_deref()
                        .map(|meaning| format!(" (the legend: {meaning})"))
                        .unwrap_or_default()
                );
            }
        }
    }
    let summary = &report.summary;
    println!(
        "{}: {} of {} claim(s) supported, {} inferred only, {} not; {} of {} citation(s) found on {} ({} page(s), {} index(es)), {} dropped",
        match report.status {
            ReportStatus::Supported => "supported",
            ReportStatus::Unsupported => "unsupported",
            ReportStatus::Abstained => "abstained",
            ReportStatus::Invalid => "invalid",
        },
        summary.supported,
        summary.claims,
        summary.inferred_only,
        summary.unsupported,
        summary.citations_found,
        summary.citations,
        manifest.document_id,
        manifest.page_count,
        indexes.len(),
        summary.citations_dropped
    );
    println!(
        "Supported means the cited text exists where cited; it does not mean the claim is true."
    );
}

fn read_limited(path: &Path) -> anyhow::Result<Vec<u8>> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("failed to read {}", path.display()))?;
    if metadata.len() > MAX_ANSWER_BYTES {
        bail!("{} is larger than {MAX_ANSWER_BYTES} bytes", path.display());
    }
    std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> anyhow::Result<()> {
    let mut json = serde_json::to_vec_pretty(value)?;
    json.push(b'\n');
    std::fs::write(path, json).with_context(|| format!("failed to write {}", path.display()))
}
