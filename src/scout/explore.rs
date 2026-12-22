//! The files of a corpus, one after the other, within limits.

use std::path::Path;
use std::time::Instant;

use super::model::{Corpus, CorpusFile, FileStatus, Limits, Record, Stopped, Totals, TriedFile};
use super::{RECORD_SCHEMA, Refusal, SCHEMA_VERSION, probe, refusal};
use crate::sdk::manifest::sha256_hex;

/// What an exploration goes by.
pub struct Exploration<'a> {
    pub corpus: &'a Corpus,
    pub corpus_sha256: &'a str,
    /// Holds each file as `SHA256.FORMAT`.
    pub cache: &'a Path,
    /// `SHA256/page-N.png`: pages as another program drew them.
    pub references: Option<&'a Path>,
    /// The docsvg to convert with.
    pub program: &'a Path,
    pub limits: &'a Limits,
    /// The record to go on from.
    pub resume: Option<Record>,
    /// Files to try first.
    pub next: &'a [String],
    /// Tokens the caller's model took since that record.
    pub tokens: u64,
}

/// The docsvg version a record is of.
pub(super) fn converter() -> String {
    format!("docsvg {}", env!("CARGO_PKG_VERSION"))
}

/// Converts untried files until none is left or a limit is reached. Missing
/// files take no place under the limit and are tried again when resumed.
///
/// # Errors
///
/// When the record is of another corpus or docsvg, a file to try next is not
/// in the corpus, a limit is not usable, or docsvg cannot be started.
pub fn explore(what: &Exploration<'_>) -> Result<Record, Vec<Refusal>> {
    let limits = what.limits;
    let mut problems = Vec::new();
    for (name, value) in [
        ("max_seconds", limits.max_seconds),
        ("file_seconds", limits.file_seconds),
    ] {
        if !(value.is_finite() && value > 0.0 && value <= 604_800.0) {
            problems.push(refusal(
                "invalid_limit",
                Some(name),
                "more than 0 and at most 604800 seconds",
            ));
        }
    }
    if limits.many_warnings == 0 || !(0.0..=1.0).contains(&limits.min_structure) {
        problems.push(refusal(
            "invalid_limit",
            None,
            "many_warnings is 1 or more and min_structure 0 to 1",
        ));
    }
    let (mut files, mut totals) = (Vec::new(), Totals::default());
    if let Some(record) = &what.resume {
        if record.schema != RECORD_SCHEMA || record.schema_version != SCHEMA_VERSION {
            problems.push(refusal(
                "invalid_record",
                Some("schema"),
                format!("this is not {RECORD_SCHEMA} {SCHEMA_VERSION}"),
            ));
        }
        if record.corpus_sha256 != what.corpus_sha256 {
            problems.push(refusal(
                "stale_record",
                Some("corpus_sha256"),
                "the record is of another corpus",
            ));
        }
        if record.converter != converter() {
            problems.push(refusal(
                "stale_record",
                Some("converter"),
                format!(
                    "the record is of {}, this is {}",
                    record.converter,
                    converter()
                ),
            ));
        }
        totals = record.totals.clone();
        files.extend(
            record
                .files
                .iter()
                .filter(|file| matches!(file.status, FileStatus::Quiet | FileStatus::Suspicious))
                .cloned(),
        );
    }
    totals.tokens = totals.tokens.saturating_add(what.tokens);

    let mut order: Vec<&CorpusFile> = Vec::new();
    for id in what.next {
        match what.corpus.files.iter().find(|file| file.id == *id) {
            Some(file) if !order.iter().any(|other| other.id == *id) => order.push(file),
            Some(_) => {}
            None => problems.push(refusal(
                "unknown_file",
                Some(id),
                "the corpus lists no such file",
            )),
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    for file in &what.corpus.files {
        if !order.iter().any(|other| other.id == file.id) {
            order.push(file);
        }
    }
    order.retain(|file| !files.iter().any(|tried: &TriedFile| tried.id == file.id));

    let began = Instant::now();
    let before = totals.seconds;
    let mut stopped = Stopped::AllTried;
    let mut untried = Vec::new();
    let mut absent = Vec::new();
    let mut waiting = order.into_iter();
    while let Some(file) = waiting.next() {
        let seconds = before + began.elapsed().as_secs_f64();
        let limit = if limits.max_tokens.is_some_and(|most| totals.tokens >= most) {
            Some(Stopped::MaxTokens)
        } else if totals.files >= limits.max_files {
            Some(Stopped::MaxFiles)
        } else if seconds >= limits.max_seconds {
            Some(Stopped::MaxSeconds)
        } else {
            None
        };
        if let Some(limit) = limit {
            stopped = limit;
            untried.push(file.id.clone());
            untried.extend(waiting.by_ref().map(|file| file.id.clone()));
            break;
        }
        // The last file does not run past the end of the whole.
        let within = Limits {
            file_seconds: limits.file_seconds.min(limits.max_seconds - seconds),
            ..limits.clone()
        };
        let tried = try_file(what, file, &within)
            .map_err(|problem| vec![refusal("cannot_run", Some(&file.id), problem.to_string())])?;
        // Ended by the whole's limit, not its own: it says nothing about
        // the file.
        if within.file_seconds < limits.file_seconds
            && tried
                .signals
                .iter()
                .any(|signal| signal.code == super::SignalCode::TimedOut)
        {
            stopped = Stopped::MaxSeconds;
            untried.push(file.id.clone());
            untried.extend(waiting.by_ref().map(|file| file.id.clone()));
            break;
        }
        if matches!(tried.status, FileStatus::Quiet | FileStatus::Suspicious) {
            totals.files += 1;
        } else {
            absent.push(file.id.clone());
        }
        files.push(tried);
    }
    untried.extend(absent);
    totals.seconds = round(before + began.elapsed().as_secs_f64());
    Ok(Record {
        schema: RECORD_SCHEMA.into(),
        schema_version: SCHEMA_VERSION.into(),
        corpus_sha256: what.corpus_sha256.into(),
        converter: converter(),
        limits: limits.clone(),
        totals,
        stopped,
        files,
        untried,
    })
}

fn round(seconds: f64) -> f64 {
    (seconds * 1000.0).round() / 1000.0
}

fn try_file(
    what: &Exploration<'_>,
    file: &CorpusFile,
    limits: &Limits,
) -> std::io::Result<TriedFile> {
    let path = what.cache.join(file.cached());
    let mut tried = TriedFile {
        id: file.id.clone(),
        format: file.format.clone(),
        status: FileStatus::Missing,
        seconds: 0.0,
        pages: None,
        signals: Vec::new(),
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return Ok(tried);
    };
    if sha256_hex(&bytes) != file.sha256 {
        tried.status = FileStatus::OtherBytes;
        return Ok(tried);
    }
    drop(bytes);
    let path = path.canonicalize()?;
    let references = what
        .references
        .map(|folder| folder.join(&file.sha256))
        .and_then(|folder| folder.canonicalize().ok());
    let began = Instant::now();
    (tried.signals, tried.pages) = probe::in_child(
        what.program,
        &file.id,
        &path,
        &file.expects,
        references.as_deref(),
        limits,
    )?;
    tried.seconds = round(began.elapsed().as_secs_f64());
    tried.status = if tried.signals.is_empty() {
        FileStatus::Quiet
    } else {
        FileStatus::Suspicious
    };
    Ok(tried)
}
