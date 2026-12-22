//! `docsvg compose deck`: an approval deck from a model's visual specs,
//! checked, sent back and finished as an editable PowerPoint.

use std::io::Write;
use std::path::PathBuf;

use anyhow::Context;
use clap::Parser;
use document_svg::deck::{
    DeckOptions, DeckReport, REVISION_SCHEMA, RecordedAnswers, Revision, SCHEMA, check_page,
    check_revision, compose_deck_files, extract_style, page_request, read_deck_files, revise_deck,
    revision_request,
};
use document_svg::visual_spec::Diagnostic;

#[derive(Debug, Parser)]
#[command(
    name = "docsvg compose deck",
    about = "Make an approval deck: check each page's visual spec a model wrote (numbers only from the data, text that fits, no overlaps, margins, alignment), send back what to fix, and write SVG, PNG, PDF and an editable PPTX with a report of what stayed editable",
    after_help = "Examples:\n  docsvg compose deck deck.json --data data.json --answers answers.json --output out\n  docsvg compose deck deck.json --data data.json --page cost > request.json\n  docsvg compose deck deck.json --data data.json --page cost --check answer.json --png cost.png\n  docsvg compose deck deck.json --data data.json --revise requests.json --from out --answers changes.json --output out-2\n  docsvg compose deck --extract-style company-slide.svg\n  docsvg compose deck --schema > deck-1.0.schema.json\n\ndocsvg calls no model. --answers replays recorded answers, one list per page;\n--page prints the request for a page and --check checks one answer, for an app\nthat calls its model itself."
)]
pub struct DeckCli {
    /// Deck JSON file.
    #[arg(required_unless_present_any = ["schema", "extract_style", "revision_schema"])]
    deck: Option<PathBuf>,

    /// The data the numbers come from: a JSON object of field values, or a
    /// CSV file with one row.
    #[arg(long, value_name = "FILE", required_unless_present_any = ["schema", "extract_style", "revision_schema"])]
    data: Option<PathBuf>,

    /// Recorded model answers by page: {"pages": {"cost": [spec, ...]}},
    /// one per attempt.
    #[arg(long, value_name = "FILE", conflicts_with = "page")]
    answers: Option<PathBuf>,

    /// Folder that receives pages/, deck.pptx, deck.pdf and
    /// deck.report.json.
    #[arg(short, long, requires = "answers")]
    output: Option<PathBuf>,

    /// Print the first request for this page as JSON; with --check, check
    /// one answer for it instead.
    #[arg(long, value_name = "ID")]
    page: Option<String>,

    /// The model's answer to check for --page; exit status 1 when it is
    /// sent back.
    #[arg(long, value_name = "FILE", requires = "page")]
    check: Option<PathBuf>,

    /// Which attempt the answer given to --check is.
    #[arg(long, default_value_t = 1, requires = "check")]
    attempt: u32,

    /// Write the page --check drew as a PNG.
    #[arg(long, value_name = "FILE", requires = "check")]
    png: Option<PathBuf>,

    /// Attempts per page before it is given up.
    #[arg(long, default_value_t = 3)]
    max_attempts: u32,

    /// Do not write deck.pptx.
    #[arg(long)]
    no_pptx: bool,

    /// Do not write deck.pdf.
    #[arg(long)]
    no_pdf: bool,

    /// Write each PPTX slide as one picture instead of rebuilding it as
    /// shapes, text boxes and tables.
    #[arg(long)]
    pictures: bool,

    /// Print the colours and fonts an SVG (a company slide, converted) uses,
    /// with a candidate theme, and exit.
    #[arg(long, value_name = "SVG", conflicts_with_all = ["deck", "schema"])]
    extract_style: Option<PathBuf>,

    /// Apply these accepted remarks to the finished deck of --from: only
    /// the elements they name change. --answers then holds lists of changes
    /// by page, and --output also receives the change record.
    #[arg(long, value_name = "FILE", requires = "from")]
    revise: Option<PathBuf>,

    /// The folder an earlier run finished a deck in. It is only read.
    #[arg(long, value_name = "DIR", requires = "revise")]
    from: Option<PathBuf>,

    /// Print the JSON Schema of the --revise file and exit.
    #[arg(long, conflicts_with = "deck")]
    revision_schema: bool,

    /// Print the JSON Schema of decks and exit.
    #[arg(long)]
    schema: bool,

    /// Write the report as JSON to standard output.
    #[arg(long)]
    json: bool,
}

fn print_json<T: serde::Serialize>(value: &T) -> anyhow::Result<()> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    std::io::stdout().write_all(text.as_bytes())?;
    Ok(())
}

fn findings(what: String, diagnostics: &[Diagnostic]) -> anyhow::Error {
    for diagnostic in diagnostics {
        eprintln!("{diagnostic}");
    }
    anyhow::anyhow!(what)
}

fn print_files(report: &DeckReport) {
    for written in &report.outputs {
        println!(
            "  {} {} ({} bytes, {} page(s), {})",
            written.path,
            format!("{:?}", written.format).to_uppercase(),
            written.bytes,
            written.pages,
            written.fidelity
        );
    }
}

pub fn run(cli: DeckCli) -> anyhow::Result<()> {
    if cli.schema {
        print!("{SCHEMA}");
        return Ok(());
    }
    if cli.revision_schema {
        print!("{REVISION_SCHEMA}");
        return Ok(());
    }
    if let Some(path) = &cli.extract_style {
        let svg = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        return print_json(&extract_style(&svg));
    }
    let deck_path = cli.deck.expect("clap requires the deck");
    let data_path = cli.data.expect("clap requires --data");
    let base = deck_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."))
        .to_path_buf();
    let revision = match (&cli.revise, &cli.from) {
        (Some(path), Some(from)) => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            let revision = Revision::from_json(&text).map_err(|diagnostics| {
                findings("the revision requests cannot be used".into(), &diagnostics)
            })?;
            Some((revision, from.clone()))
        }
        _ => None,
    };
    if let Some(page) = &cli.page {
        let (deck, data) = read_deck_files(&deck_path, &data_path).map_err(|rejected| {
            findings("the deck cannot be used".into(), &rejected.diagnostics)
        })?;
        let Some(answer_path) = &cli.check else {
            let request = match &revision {
                None => page_request(&deck, &base, &data, page),
                Some((revision, from)) => {
                    revision_request(&deck, &base, &data, from, revision, page)
                }
            }
            .map_err(|rejected| findings("no request".into(), &rejected.diagnostics))?;
            return print_json(&request);
        };
        let answer = std::fs::read_to_string(answer_path)
            .with_context(|| format!("failed to read {}", answer_path.display()))?;
        let checked = match &revision {
            None => check_page(&deck, &base, &data, page, &answer, cli.attempt),
            Some((revision, from)) => check_revision(
                &deck,
                &base,
                &data,
                from,
                revision,
                page,
                &answer,
                cli.attempt,
            ),
        }
        .map_err(|rejected| findings("the answer was not checked".into(), &rejected.diagnostics))?;
        if let (Some(target), Some(png)) = (&cli.png, &checked.rendered_png) {
            std::fs::write(target, png)
                .with_context(|| format!("failed to write {}", target.display()))?;
        }
        print_json(&checked)?;
        if !checked.accepted {
            anyhow::bail!(
                "page {page:?} was sent back with {} finding(s)",
                checked.findings.len()
            );
        }
        return Ok(());
    }
    let Some(answers_path) = &cli.answers else {
        anyhow::bail!("give --answers and --output to run the deck, or --page to work on one page");
    };
    let Some(output) = &cli.output else {
        anyhow::bail!("give --output, the folder the deck is written to");
    };
    let text = std::fs::read_to_string(answers_path)
        .with_context(|| format!("failed to read {}", answers_path.display()))?;
    let mut answers = RecordedAnswers::from_json(&text).with_context(|| {
        format!(
            "{} is not a set of recorded answers",
            answers_path.display()
        )
    })?;
    let options = DeckOptions {
        max_attempts: cli.max_attempts,
        pptx: !cli.no_pptx,
        editable: !cli.pictures,
        pdf: !cli.no_pdf,
    };
    if let Some((revision, from)) = &revision {
        let (deck, data) = read_deck_files(&deck_path, &data_path).map_err(|rejected| {
            findings("the deck cannot be used".into(), &rejected.diagnostics)
        })?;
        let (report, record) = revise_deck(
            &deck,
            &base,
            &data,
            from,
            revision,
            &mut answers,
            output,
            &options,
        )
        .map_err(|rejected| {
            findings(
                format!("{} was not revised", from.display()),
                &rejected.diagnostics,
            )
        })?;
        if cli.json {
            print_json(&record)?;
        } else {
            for request in &record.requests {
                println!(
                    "  request {:<16} {} on page {} ({} change(s), accepted by {})",
                    request.request.id,
                    if request.status == "applied" {
                        "applied"
                    } else {
                        "REFUSED"
                    },
                    request.request.page,
                    request.changes.len(),
                    request.request.accepted_by
                );
            }
            for page in &record.pages {
                if !page.requested {
                    println!("  page {} {:<16} unchanged", page.number, page.id);
                    continue;
                }
                println!(
                    "  page {} {:<16} {} after {} attempt(s)",
                    page.number,
                    page.id,
                    if page.accepted { "revised" } else { "REFUSED" },
                    page.attempts.len()
                );
                if !page.accepted {
                    for finding in page.attempts.last().map_or(&[][..], |last| &last.findings) {
                        eprintln!("    {finding}");
                    }
                }
            }
            print_files(&report);
            println!(
                "  change record {}",
                output
                    .join(document_svg::deck::REVISION_TEXT_FILE)
                    .display()
            );
        }
        if !report.complete {
            anyhow::bail!("not every request could be applied; no deck file was written");
        }
        return Ok(());
    }
    let report = compose_deck_files(&deck_path, &data_path, &mut answers, output, &options)
        .map_err(|rejected| {
            findings(
                format!("{} was not composed", deck_path.display()),
                &rejected.diagnostics,
            )
        })?;
    if cli.json {
        print_json(&report)?;
    } else {
        for page in &report.pages {
            let last = page.attempts.last();
            println!(
                "  page {} {:<16} {} after {} attempt(s)",
                page.number,
                page.id,
                if page.accepted { "passed" } else { "REFUSED" },
                page.attempts.len()
            );
            if !page.accepted {
                for finding in last
                    .map(|attempt| attempt.findings.as_slice())
                    .unwrap_or(&[])
                {
                    eprintln!("    {finding}");
                }
            }
        }
        print_files(&report);
        if let Some(parts) = &report.editable {
            println!(
                "  editable in PowerPoint: {} text boxes, {} shapes, {} connectors, {} tables ({} cells), {} images",
                parts.text_boxes,
                parts.shapes,
                parts.connectors,
                parts.tables,
                parts.cells,
                parts.images
            );
        }
        if let Some(pictures) = &report.pictures {
            println!(
                "  pictures: {} element(s), {} whole slide(s)",
                pictures.elements, pictures.slides
            );
        }
        println!(
            "  report {}",
            output.join(document_svg::deck::REPORT_FILE).display()
        );
    }
    if !report.complete {
        anyhow::bail!(
            "not every page passed; nothing but the passed pages and the report was written"
        );
    }
    Ok(())
}
