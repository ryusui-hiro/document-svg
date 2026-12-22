//! Looks for conversion defects in public files, behind `docsvg scout`.
//!
//! A person lists files somebody published ([`Corpus`]: URL, SHA-256,
//! licence and format, never the file itself). [`explore`] converts each one
//! in a process of its own, with a time limit, and notes what looks wrong:
//! a crash, a timeout, a refused file, many warnings of one kind, no text,
//! a blank page, or a page unlike another program's picture of it. A model
//! the caller runs says which of these look like defects, what to try next,
//! and writes the smallest made-up file that shows each. [`draft`] converts
//! those files the same way and keeps only the ones with the same symptom,
//! each with the draft of an issue for a person to read.
//!
//! Nothing is downloaded, no model is called and no issue is filed here. The
//! public files stay in the caller's cache: records and drafts hold no words
//! of them, because the names and numbers in every message are masked
//! ([`probe::kind_of`]).

mod draft;
mod explore;
mod model;
pub mod probe;

pub use draft::{Drafts, Files, INSTRUCTIONS, answer_schema, context, draft};
pub use explore::{Exploration, explore};
pub use model::*;

use crate::simtest::Refusal;

/// The `schema` of a corpus.
pub const CORPUS_SCHEMA: &str = "document-svg/scout-corpus";
/// The `schema` of a record of what was tried.
pub const RECORD_SCHEMA: &str = "document-svg/scout-record";
/// The `schema` of a model's answer.
pub const ANSWER_SCHEMA: &str = "document-svg/scout-answer";
/// The `schema` of the report about the drafts.
pub const REPORT_SCHEMA: &str = "document-svg/scout-report";
/// The version of every document above.
pub const SCHEMA_VERSION: &str = "1.0";

/// The JSON Schema of [`Corpus`].
pub const CORPUS_JSON_SCHEMA: &str = include_str!("../../schemas/scout-corpus-1.0.schema.json");
/// The JSON Schema of [`Record`].
pub const RECORD_JSON_SCHEMA: &str = include_str!("../../schemas/scout-record-1.0.schema.json");
/// The JSON Schema of [`Answer`], usable for structured outputs.
pub const ANSWER_JSON_SCHEMA: &str = include_str!("../../schemas/scout-answer-1.0.schema.json");
/// The JSON Schema of [`Report`].
pub const REPORT_JSON_SCHEMA: &str = include_str!("../../schemas/scout-report-1.0.schema.json");

/// Most files of a corpus.
pub const MAX_FILES: usize = 10_000;
/// Most reproductions of one answer.
pub const MAX_DRAFTS: usize = 64;
/// Largest reproduction, in bytes: it is meant to be read.
pub const MAX_REPRODUCTION_BYTES: usize = 64 * 1024;
/// Longest text of a model.
pub const MAX_TEXT_CHARS: usize = 2000;
/// A reproduction that shares this many bytes in a row with the public file
/// is taken as copied from it.
pub const MAX_SHARED_BYTES: usize = 256;

fn refusal(code: &str, subject: Option<&str>, message: impl Into<String>) -> Refusal {
    Refusal::new(code, subject, message)
}

/// An id that is safe as a file name.
fn is_id(id: &str) -> bool {
    (1..=48).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !id.starts_with('.')
        && !id.ends_with('.')
}

fn is_text(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= MAX_TEXT_CHARS
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_format(text: &str) -> bool {
    (1..=16).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// Reads and checks a corpus.
///
/// # Errors
///
/// Every problem found.
pub fn parse_corpus(bytes: &[u8]) -> Result<Corpus, Vec<Refusal>> {
    let corpus: Corpus = serde_json::from_slice(bytes)
        .map_err(|problem| vec![refusal("invalid_corpus", None, problem.to_string())])?;
    let mut problems = Vec::new();
    if corpus.schema != CORPUS_SCHEMA || corpus.schema_version != SCHEMA_VERSION {
        problems.push(refusal(
            "invalid_corpus",
            Some("schema"),
            format!("this is not {CORPUS_SCHEMA} {SCHEMA_VERSION}"),
        ));
    }
    if corpus.files.is_empty() || corpus.files.len() > MAX_FILES {
        problems.push(refusal(
            "invalid_corpus",
            Some("files"),
            format!("1 to {MAX_FILES} files, not {}", corpus.files.len()),
        ));
    }
    let mut ids = std::collections::BTreeSet::new();
    let mut hashes = std::collections::BTreeSet::new();
    for file in &corpus.files {
        let mut bad = |code: &str, why: &str| {
            problems.push(refusal(code, Some(&file.id), why));
        };
        if !is_id(&file.id) {
            bad(
                "invalid_corpus",
                "an id is 1 to 48 letters, digits, '-', '_' or '.'",
            );
        }
        if !ids.insert(file.id.to_ascii_lowercase()) {
            bad("invalid_corpus", "another file has this id");
        }
        if !is_sha256(&file.sha256) {
            bad("invalid_corpus", "sha256 is 64 lowercase hex digits");
        }
        if !hashes.insert(&file.sha256) {
            bad("invalid_corpus", "another file has this sha256");
        }
        if !is_format(&file.format) {
            bad(
                "invalid_corpus",
                "format is a file name extension in lower case, such as xlsx",
            );
        }
        let host = file
            .url
            .strip_prefix("https://")
            .map(|rest| rest.split(['/', '?', '#']).next().unwrap_or_default());
        if file.url.len() > 2048
            || !file.url.is_ascii()
            || file
                .url
                .contains(|c: char| c.is_whitespace() || c.is_control() || "<>\"`\\".contains(c))
            || host.is_none_or(|host| host.is_empty() || host.contains('@'))
        {
            bad(
                "invalid_url",
                "the URL is https, without spaces, a user name or a password",
            );
        }
        let license = file.license.trim();
        if license.is_empty()
            || license.chars().count() > 128
            || license.chars().any(char::is_control)
            || ["unknown", "none", "noassertion", "?", "n/a"]
                .contains(&license.to_ascii_lowercase().as_str())
        {
            bad(
                "unknown_license",
                "a file whose licence is not known is not tried",
            );
        }
    }
    if problems.is_empty() {
        Ok(corpus)
    } else {
        Err(problems)
    }
}
