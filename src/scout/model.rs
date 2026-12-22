//! What is listed, recorded, answered and reported.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Public files to try, by reference only.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Corpus {
    pub schema: String,
    pub schema_version: String,
    pub files: Vec<CorpusFile>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CorpusFile {
    pub id: String,
    /// Where it is published, over https.
    pub url: String,
    pub sha256: String,
    /// As its publisher states it, best an SPDX id.
    pub license: String,
    /// The file name extension docsvg takes it as.
    pub format: String,
    /// What a person knows is in it. What is not said is not checked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expects: Vec<Expectation>,
}

impl CorpusFile {
    /// Its name in the cache.
    #[must_use]
    pub fn cached(&self) -> String {
        format!("{}.{}", self.sha256, self.format)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Expectation {
    /// It holds text, not only a picture of text.
    Text,
    /// Something is drawn on every page.
    Ink,
}

/// When to stop. The totals of a resumed record count too.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub max_files: usize,
    pub max_seconds: f64,
    /// For one file; then its process is ended.
    pub file_seconds: f64,
    /// Of the model, as the caller counts them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    /// How many warnings of one kind are many.
    pub many_warnings: usize,
    /// The structure score below which a page is unlike its reference.
    pub min_structure: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_files: 100,
            max_seconds: 3600.0,
            file_seconds: 60.0,
            max_tokens: None,
            many_warnings: 10,
            min_structure: 0.6,
        }
    }
}

/// What was tried, what looked wrong, and what is left.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema: String,
    pub schema_version: String,
    /// SHA-256 of the corpus file.
    pub corpus_sha256: String,
    /// The docsvg that converted them.
    pub converter: String,
    pub limits: Limits,
    pub totals: Totals,
    pub stopped: Stopped,
    pub files: Vec<TriedFile>,
    /// Ids in the order they would be tried next.
    pub untried: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Totals {
    pub files: usize,
    pub seconds: f64,
    /// As the caller reported them; docsvg counts none.
    pub tokens: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Stopped {
    AllTried,
    MaxFiles,
    MaxSeconds,
    MaxTokens,
}

impl Stopped {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::AllTried => "all_tried",
            Self::MaxFiles => "max_files",
            Self::MaxSeconds => "max_seconds",
            Self::MaxTokens => "max_tokens",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TriedFile {
    pub id: String,
    pub format: String,
    pub status: FileStatus,
    pub seconds: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signals: Vec<Signal>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    /// Nothing looked wrong. That does not make the pages right.
    Quiet,
    Suspicious,
    /// Not in the cache.
    Missing,
    /// The cache holds other bytes under its name.
    OtherBytes,
}

/// One thing that looked wrong.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Signal {
    /// `FILE.N`, one per signal.
    pub id: String,
    pub code: SignalCode,
    /// The message with every name and number masked, so it holds no words
    /// of the file and is the same for the same symptom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// How often, of warnings and pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<usize>,
    /// The first pages it is on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<usize>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum SignalCode {
    Crashed,
    TimedOut,
    ConvertFailed,
    ManyWarnings,
    NoText,
    BlankPage,
    /// Unlike the picture another program drew of the page.
    UnlikeReference,
}

impl SignalCode {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Crashed => "crashed",
            Self::TimedOut => "timed_out",
            Self::ConvertFailed => "convert_failed",
            Self::ManyWarnings => "many_warnings",
            Self::NoText => "no_text",
            Self::BlankPage => "blank_page",
            Self::UnlikeReference => "unlike_reference",
        }
    }
}

/// What a model answers to the context.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub schema: String,
    pub schema_version: String,
    /// SHA-256 of the record's file the answer is about.
    pub record_sha256: String,
    #[serde(default)]
    pub origin: crate::motion::video::FindingsOrigin,
    pub judgements: Vec<Judgement>,
    /// Ids of untried files, the most promising first.
    pub next: Vec<String>,
    pub drafts: Vec<IssueDraft>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Judgement {
    pub signal: String,
    pub verdict: Verdict,
    pub why: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Defect,
    NotDefect,
    Unsure,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IssueDraft {
    pub id: String,
    pub signal: String,
    pub title: String,
    pub symptom: String,
    pub expected: String,
    pub reproduction: Reproduction,
}

/// A made-up file: one text, or the parts of a zip such as an xlsx.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reproduction {
    pub format: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub parts: Option<Vec<Part>>,
    /// Words of it that a right conversion would show. Needed when the
    /// symptom is that something is missing: an empty file has it too.
    #[serde(default)]
    pub shows: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub path: String,
    pub text: String,
}

/// What became of the drafts.
#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub schema: String,
    pub schema_version: String,
    pub record_sha256: String,
    pub origin: crate::motion::video::FindingsOrigin,
    pub drafts: Vec<CheckedDraft>,
    /// Signals called defects that have no draft kept, for a person.
    pub open: Vec<String>,
    /// How many signals got each verdict; `none` for those not judged.
    pub verdicts: BTreeMap<String, usize>,
    /// Untried files, the model's choice first.
    pub next: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CheckedDraft {
    pub id: String,
    pub signal: String,
    pub status: DraftStatus,
    pub message: String,
    /// What the made-up file did.
    pub observed: Vec<Signal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reproduction: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DraftStatus {
    /// The made-up file has the same symptom.
    Reproduced,
    NotReproduced,
    /// It is not usable: too large, copied, or of another format.
    Invalid,
    /// A smaller file shows the same symptom.
    Duplicate,
    /// docsvg alone cannot tell.
    CannotTell,
}

impl DraftStatus {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Reproduced => "reproduced",
            Self::NotReproduced => "not_reproduced",
            Self::Invalid => "invalid",
            Self::Duplicate => "duplicate",
            Self::CannotTell => "cannot_tell",
        }
    }
}
