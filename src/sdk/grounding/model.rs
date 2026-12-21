//! The grounded answer a model returns and the report the verifier writes.
//!
//! JSON keys are `camelCase`. Optional fields may be left out or be `null`,
//! so the same type reads answers written against the full schema
//! (`schemas/1.0/grounded-answer.schema.json`) and against the strict
//! derivative for Structured Outputs
//! (`schemas/1.0/grounded-answer.strict.schema.json`), where every field is
//! required and optional ones are nullable.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::normalize::MatchLevel;
use crate::sdk::geometry::Rect;
use crate::sdk::selector::Selector;

/// What the answer as a whole says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerStatus {
    /// The answer makes claims, each with its evidence.
    #[default]
    Answered,
    /// The model found nothing in the document that answers the question.
    /// That is a correct answer, not a failure; nothing is verified.
    NotInDocument,
}

/// The document the answer is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentRef {
    /// The manifest's `documentId`.
    pub document_id: String,
    /// The revision the model read: the manifest's `sourceSha256`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

/// Who produced the answer. Filled in by the caller, not the model.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerOrigin {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_version: Option<String>,
}

/// A model's answer to a question about one document, as claims with
/// in-document locations.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroundedAnswer {
    /// `1.0`.
    pub schema_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    #[serde(default)]
    pub answer_status: AnswerStatus,
    /// The answer as prose. Not verified: the claims are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    pub document: DocumentRef,
    #[serde(default)]
    pub claims: Vec<Claim>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<AnswerOrigin>,
}

/// How a claim rests on the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimKind {
    /// Says what the cited text says.
    Quoted,
    /// A number calculated from quoted numbers by a formula.
    Computed,
    /// The model's own conclusion; citations show what it read. Never
    /// reported as supported.
    Inferred,
}

/// One statement of the answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Claim {
    pub id: String,
    pub text: String,
    pub kind: ClaimKind,
    #[serde(default)]
    pub citations: Vec<Citation>,
    /// The numbers the claim states, with their units.
    #[serde(default)]
    pub values: Vec<ClaimValue>,
    /// Required for `computed` claims.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computation: Option<Computation>,
}

/// The words a citation quotes, as a W3C text quote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub exact: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
}

/// Where in the document a claim's evidence is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Citation {
    /// Default: the answer's document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_id: Option<String>,
    /// Default: the answer's revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// `page-0001`, as the manifest names pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    /// The physical page number from 1, as `docsvg prompt` and `read_pages`
    /// number pages; not a number printed on the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<Quote>,
    /// Element index ids the evidence is inside.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_ids: Vec<String>,
    /// Page points, top-left origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    /// Further SDK selectors (schemas/1.0/selector.schema.json). A
    /// `TextQuoteSelector` stands for `quote` and an `ElementSelector` adds
    /// to `elementIds`; the others must resolve where the quote is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selectors: Vec<Selector>,
}

/// A number a claim states.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimValue {
    pub value: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// As written in the claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// How a `computed` claim's number follows from quoted numbers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Computation {
    /// Input names, numbers, `+ - * /` and brackets.
    pub formula: String,
    pub inputs: Vec<ComputationInput>,
    pub result: ComputedResult,
}

/// One quoted number a computation uses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputationInput {
    pub name: String,
    pub value: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub citation: Option<Citation>,
}

/// What a computation comes to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputedResult {
    pub value: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Decimal places the result was rounded to. Without it the formula's
    /// value must equal the result to one part in 10^9.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u32>,
}

// ---------------------------------------------------------------------------
// The report.

/// What became of one citation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CitationStatus {
    /// Found once, where the citation says.
    Found,
    /// Names another document.
    WrongDocument,
    /// Made on another revision of the source.
    StaleRevision,
    /// No page, both a page id and a number that disagree, nothing to look
    /// for, or a malformed quote.
    Invalid,
    /// The document has no such page.
    PageNotFound,
    /// No match in the indexed text; this does not prove absence in the source.
    QuoteNotFound,
    /// The quote matches another page’s indexed text but not the cited page’s; see `foundOn`.
    WrongPage,
    /// A cited element is not on the page.
    ElementNotFound,
    /// The quote is on the page, but not in the cited elements, box or
    /// selectors.
    LocationMismatch,
    /// The quote occurs more than once on the page and nothing given tells
    /// which; see `candidates`.
    Ambiguous,
}

impl CitationStatus {
    /// The JSON name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            CitationStatus::Found => "found",
            CitationStatus::WrongDocument => "wrong_document",
            CitationStatus::StaleRevision => "stale_revision",
            CitationStatus::Invalid => "invalid",
            CitationStatus::PageNotFound => "page_not_found",
            CitationStatus::QuoteNotFound => "quote_not_found",
            CitationStatus::WrongPage => "wrong_page",
            CitationStatus::ElementNotFound => "element_not_found",
            CitationStatus::LocationMismatch => "location_mismatch",
            CitationStatus::Ambiguous => "ambiguous",
        }
    }
}

/// The verdict on one claim. `supported` means every cited location exists
/// as cited in this revision and the claim's numbers are there; it does not
/// mean the claim is true.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimStatus {
    Supported,
    /// An `inferred` claim whose citations, if any, were found.
    InferredOnly,
    /// A `quoted` claim without citations, or a computation input without one.
    Uncited,
    WrongDocument,
    StaleRevision,
    Invalid,
    PageNotFound,
    QuoteNotFound,
    WrongPage,
    ElementNotFound,
    LocationMismatch,
    Ambiguous,
    /// A number of the claim is not in its cited text.
    NumberMismatch,
    /// The number is there, with another unit.
    UnitMismatch,
    /// The formula does not give the stated result.
    ComputationMismatch,
    /// The number is in the cited text only where it is drawn struck
    /// through: a crossed-out value, not the current one.
    StruckValue,
    /// The cited text is a symbol that tables write in place of a number
    /// (`-`, `X`, `…`, `*`, `n.a.`), not a number.
    SymbolNotNumber,
    /// The cited elements or box hold no text: a blank cell is not a
    /// number.
    BlankCell,
}

impl ClaimStatus {
    /// The JSON name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ClaimStatus::Supported => "supported",
            ClaimStatus::InferredOnly => "inferred_only",
            ClaimStatus::Uncited => "uncited",
            ClaimStatus::WrongDocument => "wrong_document",
            ClaimStatus::StaleRevision => "stale_revision",
            ClaimStatus::Invalid => "invalid",
            ClaimStatus::PageNotFound => "page_not_found",
            ClaimStatus::QuoteNotFound => "quote_not_found",
            ClaimStatus::WrongPage => "wrong_page",
            ClaimStatus::ElementNotFound => "element_not_found",
            ClaimStatus::LocationMismatch => "location_mismatch",
            ClaimStatus::Ambiguous => "ambiguous",
            ClaimStatus::NumberMismatch => "number_mismatch",
            ClaimStatus::UnitMismatch => "unit_mismatch",
            ClaimStatus::ComputationMismatch => "computation_mismatch",
            ClaimStatus::StruckValue => "struck_value",
            ClaimStatus::SymbolNotNumber => "symbol_not_number",
            ClaimStatus::BlankCell => "blank_cell",
        }
    }

    /// Supported, or inferred with its citations found: nothing to drop.
    #[must_use]
    pub fn is_kept(self) -> bool {
        matches!(self, ClaimStatus::Supported | ClaimStatus::InferredOnly)
    }

    pub(super) fn of_citation(status: CitationStatus) -> Self {
        match status {
            CitationStatus::Found => ClaimStatus::Supported,
            CitationStatus::WrongDocument => ClaimStatus::WrongDocument,
            CitationStatus::StaleRevision => ClaimStatus::StaleRevision,
            CitationStatus::Invalid => ClaimStatus::Invalid,
            CitationStatus::PageNotFound => ClaimStatus::PageNotFound,
            CitationStatus::QuoteNotFound => ClaimStatus::QuoteNotFound,
            CitationStatus::WrongPage => ClaimStatus::WrongPage,
            CitationStatus::ElementNotFound => ClaimStatus::ElementNotFound,
            CitationStatus::LocationMismatch => ClaimStatus::LocationMismatch,
            CitationStatus::Ambiguous => ClaimStatus::Ambiguous,
        }
    }
}

/// The verdict on the whole answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportStatus {
    /// Every claim is supported or inferred with its citations found.
    Supported,
    /// At least one claim is not, or the answer makes no claim.
    Unsupported,
    /// The answer says the document does not state it and makes no claim.
    Abstained,
    /// The answer could not be read, or is for another schema version.
    Invalid,
}

/// One place a quote occurs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuoteCandidate {
    pub page_id: String,
    pub text_range: [usize; 2],
    pub document_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_ids: Vec<String>,
}

/// What one citation resolved to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CitationReport {
    /// Where the citation is in the claim: `citations[0]`,
    /// `computation.inputs[1].citation`.
    pub path: String,
    pub status: CitationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<usize>,
    /// The quote as the answer gave it, never changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    /// How much normalisation the quote needed to be found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_level: Option<MatchLevel>,
    /// The document's own words at the place found: what a person checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_text: Option<String>,
    /// Code points of the page text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_range: Option<[usize; 2]>,
    /// Page points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_ids: Vec<String>,
    /// For `wrong_page`: where the quote is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub found_on: Vec<QuoteCandidate>,
    /// For `ambiguous`: the places it could mean.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<QuoteCandidate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// For a citation of elements that do not sit next to each other: the
    /// text of each run of cited elements on its own. Numbers and units are
    /// only read within one run, so text the citation skipped is never part
    /// of the evidence and two runs never join into a new number or unit.
    /// Empty when the evidence is one run (then it is `document_text`).
    #[serde(skip)]
    pub runs: Vec<String>,
    /// True when the citation names elements or a box that hold no text,
    /// such as a blank table cell.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blank: bool,
}

/// Why a claim has its status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reason {
    pub code: ClaimStatus,
    pub message: String,
    /// The part of the claim concerned: `citations[1]`, `values[0]`, `text`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// For `symbol_not_number` and `blank_cell`: what the symbol or the
    /// blank means, as the legend the caller gave says. docsvg never guesses
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meaning: Option<String>,
}

/// Whether a number was found in the cited text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueStatus {
    Found,
    NumberMissing,
    UnitMissing,
    /// In the cited text, but only where it is drawn struck through.
    Struck,
}

/// One number of a claim, looked for in its evidence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValueCheck {
    /// `values[0]`, `text`, `computation.inputs[0]`.
    pub path: String,
    pub value: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub status: ValueStatus,
    /// The citation it was found in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found_in: Option<String>,
}

/// Whether a computation's formula gives its result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputationStatus {
    Matches,
    Mismatch,
    Invalid,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputationCheck {
    pub formula: String,
    pub status: ComputationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computed: Option<f64>,
    pub stated: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// The verdict on one claim and the evidence kept and dropped.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimReport {
    pub id: String,
    pub kind: ClaimKind,
    pub status: ClaimStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<Reason>,
    /// Citations found as cited.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<CitationReport>,
    /// Citations that were not, with why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<CitationReport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<ValueCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computation: Option<ComputationCheck>,
}

/// Counts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub claims: usize,
    pub supported: usize,
    pub inferred_only: usize,
    pub unsupported: usize,
    pub citations: usize,
    pub citations_found: usize,
    pub citations_dropped: usize,
    /// Claims per status.
    pub by_status: BTreeMap<String, usize>,
}

/// A problem with the answer itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub severity: Severity,
    pub path: String,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

/// One normalisation level and its rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LevelRule {
    pub level: MatchLevel,
    pub rule: String,
}

/// The rules quotes were compared under.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizationInfo {
    pub version: String,
    /// The Unicode version of the NFKC tables.
    pub unicode_version: String,
    pub levels: Vec<LevelRule>,
    /// The rule that holds at every level: a match does not cut a number.
    pub numbers: String,
}

/// What the verifier found for one answer on one document revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroundingReport {
    pub schema_version: String,
    /// `document-svg/grounding-report`.
    pub report: String,
    pub document_id: String,
    pub source_sha256: String,
    pub rendition_id: String,
    pub answer_status: AnswerStatus,
    pub status: ReportStatus,
    /// What `supported` means, and does not.
    pub meaning: String,
    pub normalization: NormalizationInfo,
    pub summary: Summary,
    pub claims: Vec<ClaimReport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<Issue>,
}

impl GroundingReport {
    /// The report of one claim.
    #[must_use]
    pub fn claim(&self, id: &str) -> Option<&ClaimReport> {
        self.claims.iter().find(|claim| claim.id == id)
    }
}
