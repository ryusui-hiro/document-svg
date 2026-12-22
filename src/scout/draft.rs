//! A model's made-up files tried, and issues drafted of those that work.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use serde_json::{Value, json};

use super::explore::converter;
use super::model::{
    Answer, CheckedDraft, Corpus, CorpusFile, DraftStatus, Expectation, IssueDraft, Limits, Record,
    Report, Reproduction, Signal, SignalCode, Verdict,
};
use super::{
    ANSWER_JSON_SCHEMA, ANSWER_SCHEMA, MAX_DRAFTS, MAX_REPRODUCTION_BYTES, MAX_SHARED_BYTES,
    RECORD_SCHEMA, REPORT_SCHEMA, Refusal, SCHEMA_VERSION, is_id, is_text, probe, refusal,
};
use crate::sdk::manifest::sha256_hex;

/// The fixed instructions, sent with [`context`].
pub const INSTRUCTIONS: &str = "docsvg converted public files to SVG and noted what looked wrong. Each signal has a code and, when docsvg said something, its message with the names and numbers masked. Judge every signal: defect when docsvg is likely at fault, not_defect when the file is damaged or docsvg rightly said that it leaves something out, unsure otherwise, with the reason. For each defect write the smallest file of the same format that shows the same symptom, made up by you: never copy content of the public file. Give a text format as text and a zip format such as xlsx as its parts. When the symptom is missing text or a blank page, name in shows some words of your file that a right conversion would show. The file is converted by docsvg, and a draft whose file does not show the symptom is dropped. Say what happens and what should happen; do not claim a cause you have not seen. Then list in next the untried files most likely to show another defect. A person reads every draft before anything is filed.";

/// The JSON a model gets. `record_sha256` is the hash of the record's file.
///
/// # Errors
///
/// When the record is of another corpus.
pub fn context(
    corpus: &Corpus,
    corpus_sha256: &str,
    record: &Record,
    record_sha256: &str,
) -> Result<Value, Vec<Refusal>> {
    check_record(corpus_sha256, record)?;
    let file = |id: &str| corpus.files.iter().find(|file| file.id == id);
    Ok(json!({
        "schema": "document-svg/scout-context",
        "schema_version": SCHEMA_VERSION,
        "instructions": INSTRUCTIONS,
        "converter": record.converter,
        "signals": record.files.iter().filter(|tried| !tried.signals.is_empty()).map(|tried| json!({
            "file": tried.id,
            "format": tried.format,
            "url": file(&tried.id).map(|file| &file.url),
            "expects": file(&tried.id).map(|file| &file.expects),
            "pages": tried.pages,
            "signals": tried.signals,
        })).collect::<Vec<_>>(),
        "untried": record.untried.iter().filter_map(|id| file(id)).map(|file| json!({
            "id": file.id, "format": file.format, "url": file.url,
        })).collect::<Vec<_>>(),
        "answer_schema": answer_schema(record, record_sha256),
    }))
}

/// [`ANSWER_JSON_SCHEMA`] for this record: only its signals and untried
/// files can be named.
#[must_use]
pub fn answer_schema(record: &Record, record_sha256: &str) -> Value {
    let mut schema: Value = serde_json::from_str(ANSWER_JSON_SCHEMA).unwrap_or_default();
    let signals: Vec<&str> = record
        .files
        .iter()
        .flat_map(|file| &file.signals)
        .map(|signal| signal.id.as_str())
        .collect();
    let properties = &mut schema["properties"];
    properties["record_sha256"]["const"] = record_sha256.into();
    // An empty enum is no valid schema; then nothing can be named anyway.
    if !signals.is_empty() {
        for list in ["judgements", "drafts"] {
            properties[list]["items"]["properties"]["signal"]["enum"] = json!(signals);
        }
    }
    if !record.untried.is_empty() {
        properties["next"]["items"]["enum"] = json!(record.untried);
    }
    schema
}

fn check_record(corpus_sha256: &str, record: &Record) -> Result<(), Vec<Refusal>> {
    if record.schema != RECORD_SCHEMA || record.schema_version != SCHEMA_VERSION {
        return Err(vec![refusal(
            "invalid_record",
            Some("schema"),
            format!("this is not {RECORD_SCHEMA} {SCHEMA_VERSION}"),
        )]);
    }
    if record.corpus_sha256 != corpus_sha256 {
        return Err(vec![refusal(
            "stale_record",
            Some("corpus_sha256"),
            "the record is of another corpus",
        )]);
    }
    if record.converter != converter() {
        return Err(vec![refusal(
            "stale_record",
            Some("converter"),
            format!(
                "the record is of {}, this is {}",
                record.converter,
                converter()
            ),
        )]);
    }
    Ok(())
}

/// The files of the drafts that were kept, by path.
pub type Files = BTreeMap<String, Vec<u8>>;

/// What the drafts are checked against.
pub struct Drafts<'a> {
    pub corpus: &'a Corpus,
    pub corpus_sha256: &'a str,
    pub record: &'a Record,
    /// SHA-256 of the record's file.
    pub record_sha256: &'a str,
    /// Holds the public files, to see that none was copied.
    pub cache: &'a Path,
    /// The docsvg to convert with.
    pub program: &'a Path,
}

/// Tries every made-up file of `answer`. Returns the report and the files of
/// the drafts that were kept, by path.
///
/// # Errors
///
/// When the answer is about another record or names what is not in it.
pub fn draft(what: &Drafts<'_>, answer: &Answer) -> Result<(Report, Files), Vec<Refusal>> {
    check_record(what.corpus_sha256, what.record)?;
    let signals: BTreeMap<&str, (&Signal, &CorpusFile)> = what
        .record
        .files
        .iter()
        .filter_map(|tried| {
            let file = what.corpus.files.iter().find(|file| file.id == tried.id)?;
            Some(
                tried
                    .signals
                    .iter()
                    .map(move |s| (s.id.as_str(), (s, file))),
            )
        })
        .flatten()
        .collect();
    check_answer(what, answer, &signals)?;

    let mut files = BTreeMap::new();
    let mut checked: Vec<CheckedDraft> = Vec::new();
    // The smallest file of each symptom, as its place in `checked`.
    let mut smallest: BTreeMap<(SignalCode, String), usize> = BTreeMap::new();
    let mut kept: BTreeMap<usize, (&IssueDraft, Vec<u8>)> = BTreeMap::new();
    for one in &answer.drafts {
        let (signal, file) = signals[one.signal.as_str()];
        let mut result = CheckedDraft {
            id: one.id.clone(),
            signal: one.signal.clone(),
            status: DraftStatus::Invalid,
            message: String::new(),
            observed: Vec::new(),
            bytes: None,
            reproduction: None,
            issue: None,
        };
        let here = checked.len();
        match reproduce(what, one, signal, file) {
            Err((status, message)) => (result.status, result.message) = (status, message),
            Ok((bytes, observed)) => {
                result.bytes = Some(bytes.len());
                let same = observed
                    .iter()
                    .any(|seen| seen.code == signal.code && seen.kind == signal.kind);
                result.observed = observed;
                if same {
                    result.status = DraftStatus::Reproduced;
                    result.message = "its made-up file shows the same symptom".into();
                    // Of one symptom one issue is enough, with the file
                    // that is quickest to read.
                    let symptom = (
                        signal.code,
                        signal.kind.clone().unwrap_or_else(|| file.format.clone()),
                    );
                    let other = smallest.get(&symptom).copied();
                    let larger = match other {
                        Some(other) if checked[other].bytes <= result.bytes => {
                            result.status = DraftStatus::Duplicate;
                            result.message =
                                format!("{} shows this symptom too", checked[other].id);
                            None
                        }
                        other => {
                            smallest.insert(symptom, here);
                            kept.insert(here, (one, bytes));
                            other
                        }
                    };
                    if let Some(other) = larger {
                        checked[other].status = DraftStatus::Duplicate;
                        checked[other].message =
                            format!("{} shows this symptom too, in a smaller file", one.id);
                        kept.remove(&other);
                    }
                } else {
                    result.status = DraftStatus::NotReproduced;
                    result.message = "its made-up file does not show the symptom".into();
                }
            }
        }
        checked.push(result);
    }
    for (index, (one, bytes)) in kept {
        let (signal, file) = signals[one.signal.as_str()];
        let reproduction = format!("reproductions/{}.{}", one.id, one.reproduction.format);
        let issue = format!("issues/{}.md", one.id);
        files.insert(
            issue.clone(),
            markdown(one, signal, file, &reproduction, &bytes, answer).into_bytes(),
        );
        files.insert(reproduction.clone(), bytes);
        checked[index].reproduction = Some(reproduction);
        checked[index].issue = Some(issue);
    }

    let settled: BTreeSet<&str> = checked
        .iter()
        .filter(|one| matches!(one.status, DraftStatus::Reproduced | DraftStatus::Duplicate))
        .map(|one| one.signal.as_str())
        .collect();
    let mut verdicts: BTreeMap<String, usize> = BTreeMap::new();
    for id in signals.keys() {
        let verdict = answer
            .judgements
            .iter()
            .find(|judgement| judgement.signal == *id)
            .map_or("none", |judgement| match judgement.verdict {
                Verdict::Defect => "defect",
                Verdict::NotDefect => "not_defect",
                Verdict::Unsure => "unsure",
            });
        *verdicts.entry(verdict.into()).or_default() += 1;
    }
    let mut next = answer.next.clone();
    for id in &what.record.untried {
        if !next.contains(id) {
            next.push(id.clone());
        }
    }
    let report = Report {
        schema: REPORT_SCHEMA.into(),
        schema_version: SCHEMA_VERSION.into(),
        record_sha256: what.record_sha256.into(),
        origin: answer.origin.clone(),
        open: answer
            .judgements
            .iter()
            .filter(|judgement| {
                judgement.verdict == Verdict::Defect
                    && !settled.contains(judgement.signal.as_str())
            })
            .map(|judgement| judgement.signal.clone())
            .collect(),
        drafts: checked,
        verdicts,
        next,
        notes: vec![
            "nothing was filed: a person reads each draft, and looks whether the issue exists already".into(),
            "the same symptom does not prove the same cause".into(),
            "a file docsvg refuses or crashes on may be damaged: whether the made-up file is a valid one of its format is for the reader".into(),
        ],
    };
    Ok((report, files))
}

fn check_answer(
    what: &Drafts<'_>,
    answer: &Answer,
    signals: &BTreeMap<&str, (&Signal, &CorpusFile)>,
) -> Result<(), Vec<Refusal>> {
    let mut problems = Vec::new();
    if answer.schema != ANSWER_SCHEMA || answer.schema_version != SCHEMA_VERSION {
        problems.push(refusal(
            "invalid_answer",
            Some("schema"),
            format!("this is not {ANSWER_SCHEMA} {SCHEMA_VERSION}"),
        ));
    }
    if answer.record_sha256 != what.record_sha256 {
        problems.push(refusal(
            "stale_answer",
            Some("record_sha256"),
            "the answer is about another record",
        ));
    }
    let mut bad = |subject: &str, why: &str| {
        problems.push(refusal("invalid_answer", Some(subject), why));
    };
    let mut judged = BTreeSet::new();
    for judgement in &answer.judgements {
        if !signals.contains_key(judgement.signal.as_str()) {
            bad(&judgement.signal, "the record has no such signal");
        }
        if !judged.insert(&judgement.signal) {
            bad(&judgement.signal, "the signal is judged twice");
        }
        if !is_text(&judgement.why) {
            bad(&judgement.signal, "the reason is empty or too long");
        }
    }
    let mut next = BTreeSet::new();
    for id in &answer.next {
        if !what.record.untried.contains(id) || !next.insert(id) {
            bad(id, "next names each untried file at most once");
        }
    }
    if answer.drafts.len() > MAX_DRAFTS {
        bad("drafts", "there are too many drafts");
    }
    let mut ids = BTreeSet::new();
    for one in &answer.drafts {
        if !is_id(&one.id) || !ids.insert(one.id.to_ascii_lowercase()) {
            bad(
                &one.id,
                "a draft's id is its own, 1 to 48 letters, digits, '-', '_' or '.'",
            );
        }
        if !signals.contains_key(one.signal.as_str()) {
            bad(&one.id, "the record has no such signal");
        }
        if ![&one.title, &one.symptom, &one.expected]
            .into_iter()
            .all(|text| is_text(text))
            || one.title.chars().count() > 200
        {
            bad(
                &one.id,
                "its title, symptom or expected result is empty or too long",
            );
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

/// The bytes of a draft's file and what docsvg does with them.
fn reproduce(
    what: &Drafts<'_>,
    one: &IssueDraft,
    signal: &Signal,
    file: &CorpusFile,
) -> Result<(Vec<u8>, Vec<Signal>), (DraftStatus, String)> {
    let invalid = |why: String| (DraftStatus::Invalid, why);
    if signal.code == SignalCode::UnlikeReference {
        return Err((
            DraftStatus::CannotTell,
            "there is no other program's picture of a made-up file to compare with".into(),
        ));
    }
    let reproduction = &one.reproduction;
    // The format is part of a file name.
    if reproduction.format != file.format {
        return Err(invalid(format!(
            "its file is {:?}, the public one {}",
            reproduction.format, file.format
        )));
    }
    let missing = matches!(signal.code, SignalCode::NoText | SignalCode::BlankPage);
    if missing {
        let shows = reproduction.shows.as_deref().unwrap_or_default().trim();
        let held = !shows.is_empty()
            && (reproduction.text.iter().any(|text| text.contains(shows))
                || reproduction
                    .parts
                    .iter()
                    .flatten()
                    .any(|part| part.text.contains(shows)));
        if !held {
            return Err(invalid(
                "shows names no words of the file, and a file with nothing in it proves nothing"
                    .into(),
            ));
        }
    }
    let bytes = build(reproduction).map_err(invalid)?;
    if bytes.len() > MAX_REPRODUCTION_BYTES {
        return Err(invalid(format!(
            "its file has {} bytes, more than {MAX_REPRODUCTION_BYTES}",
            bytes.len()
        )));
    }
    let public = std::fs::read(what.cache.join(file.cached())).map_err(|_| {
        (
            DraftStatus::CannotTell,
            "the public file is not in the cache, so nobody can say that nothing was copied"
                .to_string(),
        )
    })?;
    if sha256_hex(&public) != file.sha256 {
        return Err((
            DraftStatus::CannotTell,
            "the cache holds other bytes for the public file".into(),
        ));
    }
    if copied(reproduction, &public) {
        return Err(invalid(format!(
            "it shares {MAX_SHARED_BYTES} bytes or more in a row with the public file"
        )));
    }

    let run = || -> std::io::Result<Vec<Signal>> {
        let folder = tempfile::Builder::new()
            .prefix("document-svg-scout-")
            .tempdir()?;
        let folder_path = folder.path().canonicalize()?;
        let input = folder_path.join(format!("reproduction.{}", reproduction.format));
        std::fs::write(&input, &bytes)?;
        let expects = match signal.code {
            SignalCode::NoText => vec![Expectation::Text],
            SignalCode::BlankPage => vec![Expectation::Ink],
            _ => Vec::new(),
        };
        // One warning of the kind is enough here; the file is small.
        let limits = Limits {
            many_warnings: 1,
            ..what.record.limits.clone()
        };
        probe::in_child(what.program, &one.id, &input, &expects, None, &limits)
            .map(|(signals, _)| signals)
    };
    let observed = run().map_err(|problem| {
        (
            DraftStatus::CannotTell,
            format!("it could not be converted here: {problem}"),
        )
    })?;
    Ok((bytes, observed))
}

fn build(reproduction: &Reproduction) -> Result<Vec<u8>, String> {
    match (&reproduction.text, &reproduction.parts) {
        (Some(text), None) => Ok(text.clone().into_bytes()),
        (None, Some(parts)) if !parts.is_empty() && parts.len() <= 64 => {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            // No time and no compression: the same parts, the same bytes.
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            let mut names = BTreeSet::new();
            for part in parts {
                let safe = !part.path.is_empty()
                    && part.path.len() <= 200
                    && !part.path.contains(['\\', ':'])
                    && !part.path.contains(char::is_control)
                    && part
                        .path
                        .split('/')
                        .all(|name| !matches!(name, "" | "." | ".."));
                if !safe || !names.insert(&part.path) {
                    return Err(format!("{:?} is not a part's path of its own", part.path));
                }
                zip.start_file(part.path.as_str(), options)
                    .and_then(|()| zip.write_all(part.text.as_bytes()).map_err(Into::into))
                    .map_err(|problem| problem.to_string())?;
            }
            zip.finish()
                .map(std::io::Cursor::into_inner)
                .map_err(|problem| problem.to_string())
        }
        _ => Err("give either its text or 1 to 64 parts".into()),
    }
}

/// Whether a long run of the made-up file is in the public one, or in a part
/// of it when that is a zip.
fn copied(reproduction: &Reproduction, public: &[u8]) -> bool {
    use std::io::Read as _;
    let mut texts: Vec<&[u8]> = reproduction.text.iter().map(String::as_bytes).collect();
    texts.extend(
        reproduction
            .parts
            .iter()
            .flatten()
            .map(|part| part.text.as_bytes()),
    );
    let mut runs: std::collections::HashSet<&[u8]> = std::collections::HashSet::new();
    for text in texts {
        // Every run of the full length holds one that starts at a multiple
        // of half of it.
        let half = MAX_SHARED_BYTES / 2;
        runs.extend(
            (0..)
                .map(|n| n * half)
                .take_while(|start| start + half <= text.len())
                .map(|start| &text[start..start + half]),
        );
    }
    if runs.is_empty() {
        return false;
    }
    let long = |bytes: &[u8]| {
        reproduction
            .text
            .iter()
            .map(String::as_bytes)
            .chain(
                reproduction
                    .parts
                    .iter()
                    .flatten()
                    .map(|part| part.text.as_bytes()),
            )
            .any(|text| shares(text, bytes, &runs))
    };
    if long(public) {
        return true;
    }
    let Ok(mut zip) = zip::ZipArchive::new(std::io::Cursor::new(public)) else {
        return false;
    };
    (0..zip.len().min(10_000)).any(|index| {
        let mut bytes = Vec::new();
        zip.by_index(index)
            .ok()
            .and_then(|part| part.take(16 * 1024 * 1024).read_to_end(&mut bytes).ok())
            .is_some()
            && long(&bytes)
    })
}

/// Whether `text` and `public` have [`MAX_SHARED_BYTES`] in a row in common.
fn shares(text: &[u8], public: &[u8], runs: &std::collections::HashSet<&[u8]>) -> bool {
    let half = MAX_SHARED_BYTES / 2;
    public
        .windows(half)
        .enumerate()
        .filter(|(_, window)| runs.contains(window))
        .any(|(at, window)| {
            (0..)
                .map(|n| n * half)
                .take_while(|start| start + half <= text.len())
                .filter(|&start| &text[start..start + half] == window)
                .any(|start| {
                    let before = text[..start]
                        .iter()
                        .rev()
                        .zip(public[..at].iter().rev())
                        .take_while(|(a, b)| a == b)
                        .count();
                    let after = text[start..]
                        .iter()
                        .zip(&public[at..])
                        .take_while(|(a, b)| a == b)
                        .count();
                    before + after >= MAX_SHARED_BYTES
                })
        })
}

/// One line of text that Markdown takes as text, and that calls nobody.
fn text(words: &str) -> String {
    let mut out = String::new();
    for c in words
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
    {
        if "\\`*_[]<>|#!&~".contains(c) {
            out.push('\\');
        }
        out.push(c);
        if c == '@' {
            // GitHub tells the owner of a name after an @.
            out.push('\u{200b}');
        }
    }
    out
}

fn fenced(out: &mut String, content: &str) {
    let longest = content
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest.max(2) + 1);
    let _ = writeln!(
        out,
        "{fence}text\n{}\n{fence}\n",
        content.trim_end_matches('\n')
    );
}

fn markdown(
    one: &IssueDraft,
    signal: &Signal,
    file: &CorpusFile,
    reproduction: &str,
    bytes: &[u8],
    answer: &Answer,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# {}\n", text(&one.title));
    let _ = writeln!(
        out,
        "> Draft: a model wrote it and nobody has read it. docsvg confirmed only that the file below shows the symptom.\n"
    );
    let _ = writeln!(out, "## What happens\n\n{}\n", text(&one.symptom));
    let _ = writeln!(
        out,
        "- Signal: {}{}",
        text(signal.code.name()),
        signal
            .kind
            .as_ref()
            .map(|kind| format!(": {}", text(kind)))
            .unwrap_or_default()
    );
    let _ = writeln!(out, "- Converter: {}\n", converter());
    let _ = writeln!(out, "## What should happen\n\n{}\n", text(&one.expected));
    let _ = writeln!(
        out,
        "## File to reproduce it\n\n`{reproduction}`, {} bytes, sha256 `{}`. Made up, not taken from the public file.\n",
        bytes.len(),
        sha256_hex(bytes)
    );
    if let Some(content) = &one.reproduction.text {
        fenced(&mut out, content);
    }
    for part in one.reproduction.parts.iter().flatten() {
        let _ = writeln!(out, "{}\n", text(&part.path));
        fenced(&mut out, &part.text);
    }
    let _ = writeln!(
        out,
        "## Seen first in\n\n- <{}>\n- Licence: {}\n- sha256 `{}`\n",
        file.url,
        text(&file.license),
        file.sha256
    );
    let model = answer.origin.model.as_deref().unwrap_or("not named");
    let _ = writeln!(out, "Model: {}", text(model));
    out
}
