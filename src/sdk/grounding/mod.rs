//! Grounded answers: a model's answer about a document as claims, each
//! with the places in the document it rests on, checked without any model.
//!
//! The model proposes and this module verifies. A [`GroundedAnswer`]
//! (`schemas/1.0/grounded-answer.schema.json`, or the strict derivative for
//! Structured Outputs, `grounded-answer.strict.schema.json`) lists claims of
//! three kinds: `quoted` (says what the cited text says), `computed` (a
//! number calculated by a formula from quoted numbers) and `inferred` (the
//! model's own conclusion). Each citation names the document, its revision
//! (the source SHA-256), a page (`page-0001` or the physical number from 1)
//! and a quote, element ids, a box in page points or SDK selectors.
//!
//! [`verify`] resolves every citation on the manifest and element indexes of
//! the revision at hand ([`super::manifest`]), with the same resolver as
//! annotations ([`super::resolve::resolve_selector`]):
//!
//! - another document is `wrong_document`, another revision
//!   `stale_revision`, a page the document lacks `page_not_found`;
//! - the quote is looked for on the cited page at four normalisation levels
//!   ([`normalize`]: exact, whitespace, NFKC, hyphenation) and the level
//!   that found it is reported with the document's own words; it is never
//!   rewritten. Not on that page but on another is `wrong_page` (with where),
//!   on none `quote_not_found`; several places that the prefix, suffix,
//!   elements or box do not tell apart are `ambiguous`;
//! - cited elements must exist (`element_not_found`) and hold the quote,
//!   and a cited box or selector must be where the quote is
//!   (`location_mismatch`);
//! - a claim's numbers, those in `values` with their units and those in its
//!   text, must be in its found evidence ([`numbers`]): `number_mismatch`,
//!   `unit_mismatch`. Two integer literals must match exactly within the
//!   safe range ±(2^53 − 1); larger magnitudes cannot be verified as
//!   literals. A computed claim's formula must give its result
//!   (`computation_mismatch`). A number the source drew in pieces that
//!   the element index marks as one string
//!   ([`super::manifest::ElementEntry::continues_previous_text`]) is read
//!   whole, and a citation that cuts it does not support its pieces;
//!   quotes, ranges and cited elements are found as before.
//!
//! A claim is `supported` when all of its citations were found and its
//! numbers are in them; `inferred` claims are at best `inferred_only`;
//! `quoted` claims without citations are `uncited`. Citations that were not
//! found are dropped from the claim's evidence and listed with their
//! reason. `supported` says that the cited text exists where cited; it does
//! not say the claim is true ([`verify::MEANING`]). An answer whose status
//! is `not_in_document` and that makes no claim is `abstained`, a correct
//! answer that needs no evidence.
//!
//! [`kept_answer`] keeps the claims that passed, and
//! [`evidence_annotations`] turns their evidence into an annotation sidecar
//! for [`super::overlay`] to draw.

pub mod formula;
pub mod model;
pub mod normalize;
pub mod numbers;
pub mod verify;

pub use model::{
    AnswerOrigin, AnswerStatus, Citation, CitationReport, CitationStatus, Claim, ClaimKind,
    ClaimReport, ClaimStatus, ClaimValue, Computation, ComputationInput, ComputedResult,
    DocumentRef, GroundedAnswer, GroundingReport, Quote, ReportStatus,
};
pub use normalize::MatchLevel;
pub use verify::{MEANING, VerifyOptions, verify, verify_value, verify_value_with, verify_with};

use super::annotation::{
    Annotation, AnnotationSet, Body, Origin, OriginType, Review, ReviewStatus, Target,
};
use super::manifest::DocumentManifest;
use super::selector::{Selector, TextPositionSelector, TextQuoteSelector};

/// The name in a report's `report` field.
pub const REPORT: &str = "document-svg/grounding-report";

/// `schemas/1.0/grounded-answer.schema.json`.
pub const ANSWER_SCHEMA: &str = include_str!("../../../schemas/1.0/grounded-answer.schema.json");
/// `schemas/1.0/grounded-answer.strict.schema.json`: every field required,
/// optional ones nullable, no unions; for Structured Outputs.
pub const STRICT_ANSWER_SCHEMA: &str =
    include_str!("../../../schemas/1.0/grounded-answer.strict.schema.json");
/// `schemas/1.0/grounding-report.schema.json`.
pub const REPORT_SCHEMA: &str = include_str!("../../../schemas/1.0/grounding-report.schema.json");

/// `answer` with only the claims `report` keeps (supported, or inferred with
/// their citations found), each with only its found citations. The prose
/// `answer` is left as it was: it is not verified, and is not rewritten.
#[must_use]
pub fn kept_answer(answer: &GroundedAnswer, report: &GroundingReport) -> GroundedAnswer {
    let mut kept = answer.clone();
    kept.claims = answer
        .claims
        .iter()
        .zip(&report.claims)
        .filter(|(claim, verdict)| claim.id == verdict.id && verdict.status.is_kept())
        .map(|(claim, verdict)| {
            let mut claim = claim.clone();
            let found: Vec<&str> = verdict
                .evidence
                .iter()
                .map(|citation| citation.path.as_str())
                .collect();
            claim.citations = claim
                .citations
                .into_iter()
                .enumerate()
                .filter(|(position, _)| found.contains(&format!("citations[{position}]").as_str()))
                .map(|(_, citation)| citation)
                .collect();
            claim
        })
        .collect();
    kept
}

/// One annotation per found citation of the claims `report` keeps, on the
/// revision and rendition of `manifest`: a text position (and the
/// document's own words as a text quote) or the cited elements, labelled
/// with the claim's status and carrying its text. They are model proposals
/// that need review.
#[must_use]
pub fn evidence_annotations(
    answer: &GroundedAnswer,
    report: &GroundingReport,
    manifest: &DocumentManifest,
) -> AnnotationSet {
    let origin = answer.origin.clone().unwrap_or_default();
    let mut annotations = Vec::new();
    for verdict in report
        .claims
        .iter()
        .filter(|verdict| verdict.status.is_kept())
    {
        let text = answer
            .claims
            .iter()
            .find(|claim| claim.id == verdict.id)
            .map(|claim| claim.text.clone());
        for (position, citation) in verdict.evidence.iter().enumerate() {
            let Some(page_id) = citation.page_id.clone() else {
                continue;
            };
            let mut selectors = Vec::new();
            if let (Some([start, end]), Some(document_text)) =
                (citation.text_range, citation.document_text.as_ref())
            {
                selectors.push(Selector::TextPosition(TextPositionSelector { start, end }));
                if citation.quote.is_some() {
                    selectors.push(Selector::TextQuote(TextQuoteSelector {
                        exact: document_text.clone(),
                        prefix: None,
                        suffix: None,
                    }));
                }
            }
            if selectors.is_empty() {
                selectors.extend(citation.element_ids.iter().cloned().map(Selector::element));
            }
            if selectors.is_empty()
                && let Some(bbox) = citation.bbox
            {
                selectors.push(Selector::rect(bbox.x, bbox.y, bbox.width, bbox.height));
            }
            if selectors.is_empty() {
                continue;
            }
            annotations.push(Annotation {
                schema_version: super::SCHEMA_VERSION.into(),
                id: format!("{}-evidence-{}", verdict.id, position + 1),
                target: Target {
                    document_id: manifest.document_id.clone(),
                    source_sha256: Some(manifest.source_sha256.clone()),
                    rendition_id: Some(manifest.rendition_id.clone()),
                    page_id,
                    selectors,
                },
                body: Body {
                    kind: "highlight".into(),
                    label: Some(verdict.status.name().into()),
                    comment: text.clone(),
                    value: None,
                    taxonomy: None,
                },
                origin: Origin {
                    origin_type: OriginType::Ai,
                    author: None,
                    provider: origin.provider.clone(),
                    model: origin.model.clone(),
                    run_id: origin.run_id.clone(),
                    rerun_of: None,
                    prompt_version: origin.prompt_version.clone(),
                    confidence: None,
                    evidence: Vec::new(),
                },
                review: Review {
                    status: ReviewStatus::NeedsReview,
                    requires_review: true,
                    history: Vec::new(),
                },
                revision: 1,
                created: None,
                modified: None,
                conflicts_with: Vec::new(),
                reanchored: None,
            });
        }
    }
    AnnotationSet {
        schema_version: super::SCHEMA_VERSION.into(),
        document_id: manifest.document_id.clone(),
        source_sha256: Some(manifest.source_sha256.clone()),
        rendition_id: Some(manifest.rendition_id.clone()),
        revision: annotations.len() as u64,
        taxonomy: None,
        annotations,
    }
}
