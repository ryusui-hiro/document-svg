//! `docsvg scout`: looks for conversion defects in public files.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use document_svg::scout::{
    self, ANSWER_JSON_SCHEMA, Answer, CORPUS_JSON_SCHEMA, Corpus, DraftStatus, Drafts, Expectation,
    Exploration, FileStatus, Limits, RECORD_JSON_SCHEMA, REPORT_JSON_SCHEMA, Record,
};
use document_svg::sdk::manifest::sha256_hex;

use crate::counterexample_cli::{inside, read_limited, refused};

const MAX_INPUT_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Parser)]
#[command(
    name = "docsvg scout",
    about = "Look for conversion defects in public files: convert each file of a list in a process of its own within limits, note what looks wrong, try the small made-up files a model writes for it, and draft an issue for each that shows the same symptom",
    after_help = "Examples:\n  docsvg scout list corpus.json --cache ~/.cache/docsvg-scout\n  docsvg scout run corpus.json --cache ~/.cache/docsvg-scout --max-files 50 --output record.json\n  docsvg scout context corpus.json record.json --output context.json\n  docsvg scout draft corpus.json record.json --answer answer.json --cache ~/.cache/docsvg-scout --output drafts\n  docsvg scout run corpus.json --cache ~/.cache/docsvg-scout --resume record.json --next r-17 --tokens 182000 --output record-2.json\n\ndocsvg downloads nothing, calls no model and files no issue. Fetch the files with\nscripts/fetch-scout-corpus.py of the repository or your own tool: the cache holds\neach as SHA256.FORMAT. Records and drafts hold no words of the public files.\n\nExit status 0 when done, 1 when a limit stopped it, a listed file is missing or a\ndraft was dropped, 3 when an input was refused."
)]
pub struct ScoutCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Check a corpus and list which of its files the cache holds.
    List {
        /// The files to try (docsvg scout schema --corpus).
        corpus: PathBuf,
        #[arg(long, value_name = "DIR")]
        cache: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Convert untried files until none is left or a limit is reached, and write what looked wrong.
    Run {
        corpus: PathBuf,
        #[arg(long, value_name = "DIR")]
        cache: PathBuf,
        /// Pages as another program drew them: DIR/SHA256/page-N.png.
        #[arg(long, value_name = "DIR")]
        references: Option<PathBuf>,
        /// Go on from this record. Its totals count towards the limits.
        #[arg(long, value_name = "RECORD")]
        resume: Option<PathBuf>,
        /// A file to try first. Repeatable, in order.
        #[arg(long, value_name = "ID")]
        next: Vec<String>,
        #[arg(long, value_name = "N", default_value_t = Limits::default().max_files)]
        max_files: usize,
        #[arg(long, value_name = "SECONDS", default_value_t = Limits::default().max_seconds)]
        max_seconds: f64,
        /// For one file; then its process is ended.
        #[arg(long, value_name = "SECONDS", default_value_t = Limits::default().file_seconds)]
        file_seconds: f64,
        /// Stop when the reported tokens reach this.
        #[arg(long, value_name = "N")]
        max_tokens: Option<u64>,
        /// Tokens your model took since the record, as its API reported them.
        #[arg(long, value_name = "N", default_value_t = 0)]
        tokens: u64,
        /// How many warnings of one kind are worth a look.
        #[arg(long, value_name = "N", default_value_t = Limits::default().many_warnings)]
        many_warnings: usize,
        /// The structure score, 0 to 1, below which a page is unlike its reference.
        #[arg(long, value_name = "SCORE", default_value_t = Limits::default().min_structure)]
        min_structure: f64,
        /// New file for the record.
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
    },
    /// Write what a model is told: the signals, the untried files and the answer schema that takes nothing else.
    Context {
        corpus: PathBuf,
        record: PathBuf,
        /// New file. Default: standard output.
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Try the made-up files of an answer and write an issue draft for each that shows the symptom.
    Draft {
        corpus: PathBuf,
        record: PathBuf,
        /// The model's answer (docsvg scout schema).
        #[arg(long, value_name = "FILE")]
        answer: PathBuf,
        #[arg(long, value_name = "DIR")]
        cache: PathBuf,
        /// New folder.
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print the JSON Schema of the answer, for Structured Outputs.
    Schema {
        /// Of the corpus instead.
        #[arg(long, group = "which")]
        corpus: bool,
        /// Of the record instead.
        #[arg(long, group = "which")]
        record: bool,
        /// Of the report instead.
        #[arg(long, group = "which")]
        report: bool,
    },
    /// Convert one file in this process and write what was found; run and draft start it.
    #[command(hide = true)]
    Probe {
        input: PathBuf,
        #[arg(long)]
        text: bool,
        #[arg(long)]
        ink: bool,
        #[arg(long)]
        references: Option<PathBuf>,
        #[arg(long)]
        output: PathBuf,
    },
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

fn corpus_of(path: &Path) -> anyhow::Result<(Corpus, String)> {
    let bytes = read_limited(path, MAX_INPUT_BYTES)?;
    let corpus = scout::parse_corpus(&bytes).unwrap_or_else(|r| refused(&r));
    Ok((corpus, sha256_hex(&bytes)))
}

fn read<T: serde::de::DeserializeOwned>(path: &Path, what: &str) -> anyhow::Result<(T, String)> {
    let bytes = read_limited(path, MAX_INPUT_BYTES)?;
    let value = serde_json::from_slice(&bytes)
        .with_context(|| format!("{} is not {what}", path.display()))?;
    Ok((value, sha256_hex(&bytes)))
}

pub fn run(cli: ScoutCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Schema {
            corpus,
            record,
            report,
        } => print!(
            "{}",
            if corpus {
                CORPUS_JSON_SCHEMA
            } else if record {
                RECORD_JSON_SCHEMA
            } else if report {
                REPORT_JSON_SCHEMA
            } else {
                ANSWER_JSON_SCHEMA
            }
        ),
        Command::Probe {
            input,
            text,
            ink,
            references,
            output,
        } => {
            let expects: Vec<Expectation> = [(text, Expectation::Text), (ink, Expectation::Ink)]
                .into_iter()
                .filter_map(|(wanted, expectation)| wanted.then_some(expectation))
                .collect();
            let found = scout::probe::probe(&input, &expects, references.as_deref())?;
            write_new(&output, &pretty(&found)?)?;
        }
        Command::List {
            corpus,
            cache,
            json,
        } => {
            let (corpus, _) = corpus_of(&corpus)?;
            let files: Vec<serde_json::Value> = corpus
                .files
                .iter()
                .map(|file| {
                    serde_json::json!({
                        "id": file.id, "url": file.url, "sha256": file.sha256,
                        "license": file.license, "format": file.format,
                        "file": file.cached(),
                        "cached": cache.join(file.cached()).is_file(),
                    })
                })
                .collect();
            let missing = files.iter().filter(|file| file["cached"] == false).count();
            if json {
                crate::write_json_report(&serde_json::json!({"files": files, "missing": missing}))?;
            } else {
                for (file, line) in corpus.files.iter().zip(&files) {
                    let state = if line["cached"] == true {
                        "cached"
                    } else {
                        "missing"
                    };
                    println!("{state} {} {} ({})", file.id, file.url, file.license);
                }
                println!("{} files, {missing} missing", files.len());
            }
            if missing > 0 {
                std::process::exit(1);
            }
        }
        Command::Run {
            corpus,
            cache,
            references,
            resume,
            next,
            max_files,
            max_seconds,
            file_seconds,
            max_tokens,
            tokens,
            many_warnings,
            min_structure,
            output,
        } => {
            if output.try_exists()? {
                bail!("{} exists; use a new file", output.display());
            }
            let (corpus, corpus_sha256) = corpus_of(&corpus)?;
            let resume = resume
                .map(|path| read::<Record>(&path, scout::RECORD_SCHEMA))
                .transpose()?
                .map(|(record, _)| record);
            let record = scout::explore(&Exploration {
                corpus: &corpus,
                corpus_sha256: &corpus_sha256,
                cache: &cache,
                references: references.as_deref(),
                program: &std::env::current_exe()?,
                limits: &Limits {
                    max_files,
                    max_seconds,
                    file_seconds,
                    max_tokens,
                    many_warnings,
                    min_structure,
                },
                resume,
                next: &next,
                tokens,
            })
            .unwrap_or_else(|r| refused(&r));
            write_new(&output, &pretty(&record)?)?;
            for file in &record.files {
                match file.status {
                    FileStatus::Missing => println!("missing {}", file.id),
                    FileStatus::OtherBytes => println!("other bytes {}", file.id),
                    FileStatus::Quiet | FileStatus::Suspicious => {}
                }
                for signal in &file.signals {
                    println!(
                        "{} {}{}{}",
                        signal.code.name(),
                        signal.id,
                        signal.count.map(|n| format!(" x{n}")).unwrap_or_default(),
                        signal
                            .kind
                            .as_ref()
                            .map(|kind| format!(": {kind}"))
                            .unwrap_or_default()
                    );
                }
            }
            println!(
                "{} files in {} s, {} suspicious, {} untried; stopped: {}",
                record.totals.files,
                record.totals.seconds,
                record
                    .files
                    .iter()
                    .filter(|file| file.status == FileStatus::Suspicious)
                    .count(),
                record.untried.len(),
                record.stopped.name()
            );
            if !record.untried.is_empty() {
                std::process::exit(1);
            }
        }
        Command::Context {
            corpus,
            record,
            output,
        } => {
            let (corpus, corpus_sha256) = corpus_of(&corpus)?;
            let (record, record_sha256) = read::<Record>(&record, scout::RECORD_SCHEMA)?;
            let context = scout::context(&corpus, &corpus_sha256, &record, &record_sha256)
                .unwrap_or_else(|r| refused(&r));
            let bytes = pretty(&context)?;
            match output {
                Some(path) => write_new(&path, &bytes)?,
                None => std::io::stdout().lock().write_all(&bytes)?,
            }
        }
        Command::Draft {
            corpus,
            record,
            answer,
            cache,
            output,
            json,
        } => {
            if output.try_exists()? && std::fs::read_dir(&output)?.next().transpose()?.is_some() {
                bail!(
                    "{} is not empty; use a fresh output folder",
                    output.display()
                );
            }
            let (corpus, corpus_sha256) = corpus_of(&corpus)?;
            let (record, record_sha256) = read::<Record>(&record, scout::RECORD_SCHEMA)?;
            let (answer, _) = read::<Answer>(&answer, scout::ANSWER_SCHEMA)?;
            let (report, mut files) = scout::draft(
                &Drafts {
                    corpus: &corpus,
                    corpus_sha256: &corpus_sha256,
                    record: &record,
                    record_sha256: &record_sha256,
                    cache: &cache,
                    program: &std::env::current_exe()?,
                },
                &answer,
            )
            .unwrap_or_else(|r| refused(&r));
            files.insert("report.json".into(), pretty(&report)?);
            for (relative, bytes) in &files {
                let path = inside(&output, relative)
                    .with_context(|| format!("{relative} is not a path inside the drafts"))?;
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .with_context(|| format!("failed to create {}", parent.display()))?;
                }
                write_new(&path, bytes)?;
            }
            let kept = |status| status == DraftStatus::Reproduced;
            if json {
                crate::write_json_report(&report)?;
            } else {
                for draft in &report.drafts {
                    println!("{} {}: {}", draft.status.name(), draft.id, draft.message);
                    if let Some(issue) = &draft.issue {
                        println!("  {}", output.join(issue).display());
                    }
                }
                for signal in &report.open {
                    println!("open {signal}: called a defect, but no draft shows it");
                }
                println!(
                    "{} of {} drafts kept. Nothing was filed; read each one first.",
                    report.drafts.iter().filter(|d| kept(d.status)).count(),
                    report.drafts.len()
                );
            }
            if report
                .drafts
                .iter()
                .any(|d| !kept(d.status) && d.status != DraftStatus::Duplicate)
                || !report.open.is_empty()
            {
                std::process::exit(1);
            }
        }
    }
    Ok(())
}
