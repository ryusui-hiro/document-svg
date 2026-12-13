//! Resolving each citation of an answer on the document and judging each
//! claim. See the module documentation of [`super`] for the rules.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use super::formula;
use super::model::{
    AnswerStatus, Citation, CitationReport, CitationStatus, Claim, ClaimKind, ClaimReport,
    ClaimStatus, ComputationCheck, ComputationStatus, GroundedAnswer, GroundingReport, Issue,
    LevelRule, NormalizationInfo, QuoteCandidate, Reason, ReportStatus, Severity, Summary,
    ValueCheck, ValueStatus,
};
use super::normalize::{
    MatchLevel, NUMBER_RULE, Normalized, RULES, RULES_VERSION, normalize, normalize_str,
};
use super::numbers::{numbers, numbers_in, same_number, unit_next_to};
use crate::sdk::geometry::Rect;
use crate::sdk::manifest::{DocumentManifest, ElementIndex, NodeType, PageManifest, page_id};
use crate::sdk::resolve::{ResolutionStatus, resolve_selector};
use crate::sdk::selector::{Selector, TextPositionSelector};

/// What `supported` means; every report carries it.
pub const MEANING: &str = "supported means that every cited quote, element and box exists where the citation says, in this revision of the document, and that the claim's numbers and units are in the cited text; it does not mean the claim is true, complete or a correct reading of the document";

/// Most claims read from one answer.
pub const MAX_CLAIMS: usize = 10_000;
/// Most citations read from one claim.
pub const MAX_CITATIONS_PER_CLAIM: usize = 100;
/// Longest quote read, in characters.
pub const MAX_QUOTE_CHARS: usize = 10_000;

/// A cited box and the box of the quoted text are the same place when they
/// overlap or lie within this many points of each other: text boxes are
/// estimated from font sizes.
pub const BOX_TOLERANCE: f64 = 2.0;

/// The page texts of one document, normalised on demand.
struct Pages<'a> {
    manifest: &'a DocumentManifest,
    indexes: &'a [ElementIndex],
    normalized: HashMap<(usize, MatchLevel), Normalized>,
    unindexed_outlines: HashMap<usize, bool>,
}

impl<'a> Pages<'a> {
    fn index(&self, page_id: &str) -> Option<(usize, &'a ElementIndex)> {
        self.indexes
            .iter()
            .enumerate()
            .find(|(_, index)| index.page_id == page_id)
    }

    // Diagnose only explicit PDF text outlines, not arbitrary path labels
    // or empty/image-only pages. This is not a second text index.
    fn has_unindexed_outlines(&mut self, position: usize) -> bool {
        let index = &self.indexes[position];
        self.manifest.source_format == "pdf"
            && *self.unindexed_outlines.entry(position).or_insert_with(|| {
                index.text.trim().is_empty()
                    && index.elements.iter().any(|e| {
                        e.visible
                            && e.node_type == NodeType::Path
                            && e.role == "text"
                            && e.content_kind.as_deref() == Some("text-outline")
                            && e.alt_text.as_deref().is_some_and(|s| !s.trim().is_empty())
                    })
            })
    }

    fn normalized(&mut self, position: usize, level: MatchLevel) -> &Normalized {
        let indexes = self.indexes;
        self.normalized
            .entry((position, level))
            .or_insert_with(|| normalize(&indexes[position].text, level))
    }
}

/// Verifies `answer` on the document `manifest` and `indexes` describe.
#[must_use]
pub fn verify(
    answer: &GroundedAnswer,
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
) -> GroundingReport {
    let mut issues = Vec::new();
    if !answer.schema_version.starts_with("1.") {
        issues.push(Issue {
            severity: Severity::Error,
            path: "schemaVersion".into(),
            message: format!(
                "schema version {} is not 1.x; this verifier reads 1.x",
                answer.schema_version
            ),
        });
    }
    if answer.claims.len() > MAX_CLAIMS {
        issues.push(Issue {
            severity: Severity::Error,
            path: "claims".into(),
            message: format!(
                "{} claims; at most {MAX_CLAIMS} are read",
                answer.claims.len()
            ),
        });
    }
    let mut seen = BTreeMap::new();
    for (position, claim) in answer.claims.iter().enumerate() {
        if let Some(first) = seen.insert(claim.id.as_str(), position) {
            issues.push(Issue {
                severity: Severity::Warning,
                path: format!("claims[{position}].id"),
                message: format!("{} is also the id of claims[{first}]", claim.id),
            });
        }
    }
    if answer.answer_status == AnswerStatus::NotInDocument && !answer.claims.is_empty() {
        issues.push(Issue {
            severity: Severity::Warning,
            path: "answerStatus".into(),
            message: "the answer says the document does not state it, yet makes claims; they are verified as given".into(),
        });
    }
    if answer.answer_status == AnswerStatus::Answered && answer.claims.is_empty() {
        issues.push(Issue {
            severity: Severity::Warning,
            path: "claims".into(),
            message: "the answer makes no claim, so nothing in it is grounded".into(),
        });
    }
    let mut pages = Pages {
        manifest,
        indexes,
        normalized: HashMap::new(),
        unindexed_outlines: HashMap::new(),
    };
    let claims: Vec<ClaimReport> = answer
        .claims
        .iter()
        .take(MAX_CLAIMS)
        .map(|claim| verify_claim(answer, claim, &mut pages))
        .collect();
    let mut summary = Summary {
        claims: claims.len(),
        ..Summary::default()
    };
    for claim in &claims {
        match claim.status {
            ClaimStatus::Supported => summary.supported += 1,
            ClaimStatus::InferredOnly => summary.inferred_only += 1,
            _ => summary.unsupported += 1,
        }
        summary.citations += claim.evidence.len() + claim.dropped.len();
        summary.citations_found += claim.evidence.len();
        summary.citations_dropped += claim.dropped.len();
        *summary
            .by_status
            .entry(claim.status.name().to_string())
            .or_default() += 1;
    }
    let status = if issues.iter().any(|issue| issue.severity == Severity::Error) {
        ReportStatus::Invalid
    } else if claims.is_empty() {
        if answer.answer_status == AnswerStatus::NotInDocument {
            ReportStatus::Abstained
        } else {
            ReportStatus::Unsupported
        }
    } else if claims.iter().all(|claim| claim.status.is_kept()) {
        ReportStatus::Supported
    } else {
        ReportStatus::Unsupported
    };
    GroundingReport {
        schema_version: crate::sdk::SCHEMA_VERSION.into(),
        report: super::REPORT.into(),
        document_id: manifest.document_id.clone(),
        source_sha256: manifest.source_sha256.clone(),
        rendition_id: manifest.rendition_id.clone(),
        answer_status: answer.answer_status,
        status,
        meaning: MEANING.into(),
        normalization: normalization_info(),
        summary,
        claims,
        issues,
    }
}

/// Reads `value` as a grounded answer and verifies it. An answer that does
/// not parse gives an `invalid` report that says why.
#[must_use]
pub fn verify_value(
    value: &Value,
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
) -> GroundingReport {
    match serde_json::from_value::<GroundedAnswer>(value.clone()) {
        Ok(answer) => verify(&answer, manifest, indexes),
        Err(problem) => GroundingReport {
            schema_version: crate::sdk::SCHEMA_VERSION.into(),
            report: super::REPORT.into(),
            document_id: manifest.document_id.clone(),
            source_sha256: manifest.source_sha256.clone(),
            rendition_id: manifest.rendition_id.clone(),
            answer_status: AnswerStatus::Answered,
            status: ReportStatus::Invalid,
            meaning: MEANING.into(),
            normalization: normalization_info(),
            summary: Summary::default(),
            claims: Vec::new(),
            issues: vec![Issue {
                severity: Severity::Error,
                path: "$".into(),
                message: format!("not a grounded answer: {problem}"),
            }],
        },
    }
}

/// The normalisation rules, as reports state them.
#[must_use]
pub fn normalization_info() -> NormalizationInfo {
    NormalizationInfo {
        version: RULES_VERSION.into(),
        unicode_version: {
            let (major, minor, patch) = unicode_normalization::UNICODE_VERSION;
            format!("{major}.{minor}.{patch}")
        },
        levels: MatchLevel::ALL
            .iter()
            .zip(RULES)
            .map(|(level, rule)| LevelRule {
                level: *level,
                rule: rule.into(),
            })
            .collect(),
        numbers: NUMBER_RULE.into(),
    }
}

fn verify_claim(answer: &GroundedAnswer, claim: &Claim, pages: &mut Pages<'_>) -> ClaimReport {
    let mut report = ClaimReport {
        id: claim.id.clone(),
        kind: claim.kind,
        status: ClaimStatus::Supported,
        reasons: Vec::new(),
        evidence: Vec::new(),
        dropped: Vec::new(),
        values: Vec::new(),
        computation: None,
    };
    let mut cited: Vec<(String, &Citation)> = claim
        .citations
        .iter()
        .take(MAX_CITATIONS_PER_CLAIM)
        .enumerate()
        .map(|(position, citation)| (format!("citations[{position}]"), citation))
        .collect();
    if claim.citations.len() > MAX_CITATIONS_PER_CLAIM {
        report.reasons.push(Reason {
            code: ClaimStatus::Invalid,
            message: format!(
                "{} citations; at most {MAX_CITATIONS_PER_CLAIM} are read",
                claim.citations.len()
            ),
            path: Some("citations".into()),
        });
    }
    if let Some(computation) = &claim.computation {
        for (position, input) in computation.inputs.iter().enumerate() {
            match &input.citation {
                Some(citation) => {
                    cited.push((format!("computation.inputs[{position}].citation"), citation))
                }
                None if claim.kind == ClaimKind::Computed => report.reasons.push(Reason {
                    code: ClaimStatus::Uncited,
                    message: format!(
                        "input {} has no citation: a computed claim quotes every number it uses",
                        input.name
                    ),
                    path: Some(format!("computation.inputs[{position}]")),
                }),
                None => {}
            }
        }
    }
    match claim.kind {
        ClaimKind::Quoted if cited.is_empty() => report.reasons.push(Reason {
            code: ClaimStatus::Uncited,
            message: "a quoted claim without a citation".into(),
            path: Some("citations".into()),
        }),
        ClaimKind::Computed if claim.computation.is_none() => report.reasons.push(Reason {
            code: ClaimStatus::Invalid,
            message: "a computed claim needs a computation: its formula and the quoted inputs"
                .into(),
            path: Some("computation".into()),
        }),
        _ => {}
    }
    for (path, citation) in &cited {
        let resolved = resolve_citation(answer, path, citation, pages);
        if resolved.status == CitationStatus::Found {
            report.evidence.push(resolved);
        } else {
            report.reasons.push(Reason {
                code: ClaimStatus::of_citation(resolved.status),
                message: resolved
                    .message
                    .clone()
                    .unwrap_or_else(|| resolved.status.name().replace('_', " ")),
                path: Some(path.clone()),
            });
            report.dropped.push(resolved);
        }
    }
    if report.reasons.is_empty() {
        check_numbers(claim, &mut report);
    }
    report.status = report
        .reasons
        .iter()
        .map(|reason| reason.code)
        .min_by_key(|code| severity(*code))
        .unwrap_or(if claim.kind == ClaimKind::Inferred {
            ClaimStatus::InferredOnly
        } else {
            ClaimStatus::Supported
        });
    report
}

/// Which reason decides a claim's status: the first in this order.
fn severity(code: ClaimStatus) -> usize {
    [
        ClaimStatus::WrongDocument,
        ClaimStatus::StaleRevision,
        ClaimStatus::Invalid,
        ClaimStatus::Uncited,
        ClaimStatus::PageNotFound,
        ClaimStatus::QuoteNotFound,
        ClaimStatus::WrongPage,
        ClaimStatus::ElementNotFound,
        ClaimStatus::LocationMismatch,
        ClaimStatus::Ambiguous,
        ClaimStatus::NumberMismatch,
        ClaimStatus::UnitMismatch,
        ClaimStatus::ComputationMismatch,
    ]
    .iter()
    .position(|candidate| *candidate == code)
    .unwrap_or(usize::MAX)
}

fn citation_report(path: &str, citation: &Citation, status: CitationStatus) -> CitationReport {
    CitationReport {
        path: path.into(),
        status,
        page_id: citation.page_id.clone(),
        page: citation.page,
        quote: quote_of(citation).map(|quote| quote.0),
        match_level: None,
        document_text: None,
        text_range: None,
        bbox: None,
        element_ids: Vec::new(),
        found_on: Vec::new(),
        candidates: Vec::new(),
        message: None,
        runs: Vec::new(),
    }
}

fn failed(
    path: &str,
    citation: &Citation,
    status: CitationStatus,
    message: impl Into<String>,
) -> CitationReport {
    let mut report = citation_report(path, citation, status);
    report.message = Some(message.into());
    report
}

/// The quote of a citation: `quote`, or the first `TextQuoteSelector`, as
/// (exact, prefix, suffix).
fn quote_of(citation: &Citation) -> Option<(String, Option<String>, Option<String>)> {
    if let Some(quote) = &citation.quote {
        return Some((
            quote.exact.clone(),
            quote.prefix.clone(),
            quote.suffix.clone(),
        ));
    }
    citation
        .selectors
        .iter()
        .find_map(|selector| match selector {
            Selector::TextQuote(quote) => Some((
                quote.exact.clone(),
                quote.prefix.clone(),
                quote.suffix.clone(),
            )),
            _ => None,
        })
}

fn same_revision(cited: &str, actual: &str) -> bool {
    let cited = cited.trim();
    let cited = cited.strip_prefix("sha256:").unwrap_or(cited);
    cited.eq_ignore_ascii_case(actual)
}

/// The cited ranges in page order, joined where they overlap or only
/// whitespace lies between them.
fn runs_of(text: &str, ranges: &[[usize; 2]]) -> Vec<[usize; 2]> {
    let chars: Vec<char> = text.chars().collect();
    let mut sorted: Vec<[usize; 2]> = ranges
        .iter()
        .map(|range| [range[0].min(chars.len()), range[1].min(chars.len())])
        .filter(|range| range[0] < range[1])
        .collect();
    sorted.sort_unstable();
    let mut runs: Vec<[usize; 2]> = Vec::new();
    for range in sorted {
        match runs.last_mut() {
            Some(last)
                if range[0] <= last[1]
                    || chars[last[1]..range[0]].iter().all(|c| c.is_whitespace()) =>
            {
                last[1] = last[1].max(range[1]);
            }
            _ => runs.push(range),
        }
    }
    runs
}

fn chars_of(text: &str, range: [usize; 2]) -> String {
    text.chars()
        .skip(range[0])
        .take(range[1].saturating_sub(range[0]))
        .collect()
}

fn boxes_meet(a: &Rect, b: &Rect) -> bool {
    a.x <= b.x + b.width + BOX_TOLERANCE
        && b.x <= a.x + a.width + BOX_TOLERANCE
        && a.y <= b.y + b.height + BOX_TOLERANCE
        && b.y <= a.y + a.height + BOX_TOLERANCE
}

/// Where a quote is on one page, at the first level that finds it.
fn find_on_page(
    pages: &mut Pages<'_>,
    position: usize,
    exact: &str,
    prefix: Option<&str>,
    suffix: Option<&str>,
) -> Option<(MatchLevel, Vec<[usize; 2]>)> {
    let text = pages.indexes[position].text.clone();
    for level in MatchLevel::ALL {
        let needle: Vec<char> = if level == MatchLevel::Exact {
            exact.chars().collect()
        } else {
            normalize_str(exact, level).chars().collect()
        };
        if needle.is_empty() {
            continue;
        }
        let normalized = pages.normalized(position, level);
        let starts: Vec<usize> = normalized
            .find_all(&needle)
            .into_iter()
            .filter(|start| !cuts_a_number(&normalized.chars, *start, start + needle.len()))
            .collect();
        if starts.is_empty() {
            continue;
        }
        let ranges: Vec<[usize; 2]> = starts
            .iter()
            .filter_map(|start| normalized.original_range(*start, start + needle.len()))
            .collect();
        return Some((level, narrow_by_context(&text, ranges, prefix, suffix)));
    }
    None
}

/// Whether a match at `[start, end)` of `chars` cuts a number: it starts
/// with a digit right after a digit (or after a `,` or `.` that follows
/// one), or ends with a digit right before one. `48,000` is not quoted
/// from `3,448,000`.
fn cuts_a_number(chars: &[char], start: usize, end: usize) -> bool {
    let digit = |index: usize| chars.get(index).is_some_and(char::is_ascii_digit);
    let separator = |index: usize| chars.get(index).is_some_and(|c| matches!(c, ',' | '.'));
    let cut_before = digit(start)
        && start > 0
        && (digit(start - 1) || (start > 1 && separator(start - 1) && digit(start - 2)));
    let cut_after =
        end > start && digit(end - 1) && (digit(end) || (separator(end) && digit(end + 1)));
    cut_before || cut_after
}

/// Keeps the places whose surroundings match the prefix and suffix, compared
/// after full normalisation; when none does, keeps them all.
fn narrow_by_context(
    text: &str,
    ranges: Vec<[usize; 2]>,
    prefix: Option<&str>,
    suffix: Option<&str>,
) -> Vec<[usize; 2]> {
    if ranges.len() <= 1 {
        return ranges;
    }
    let level = MatchLevel::Hyphenation;
    let prefix = prefix
        .map(|prefix| normalize_str(prefix, level))
        .filter(|prefix| !prefix.is_empty());
    let suffix = suffix
        .map(|suffix| normalize_str(suffix, level))
        .filter(|suffix| !suffix.is_empty());
    if prefix.is_none() && suffix.is_none() {
        return ranges;
    }
    let chars: Vec<char> = text.chars().collect();
    let narrowed: Vec<[usize; 2]> = ranges
        .iter()
        .copied()
        .filter(|[start, end]| {
            let before: String = chars[..*start].iter().collect();
            let after: String = chars[*end..].iter().collect();
            prefix
                .as_ref()
                .is_none_or(|prefix| normalize_str(&before, level).ends_with(prefix.as_str()))
                && suffix
                    .as_ref()
                    .is_none_or(|suffix| normalize_str(&after, level).starts_with(suffix.as_str()))
        })
        .collect();
    if narrowed.is_empty() {
        ranges
    } else {
        narrowed
    }
}

fn candidate(
    page: &PageManifest,
    index: &ElementIndex,
    page_id: &str,
    range: [usize; 2],
) -> QuoteCandidate {
    let place = resolve_selector(
        &Selector::TextPosition(TextPositionSelector {
            start: range[0],
            end: range[1],
        }),
        page,
        index,
    );
    QuoteCandidate {
        page_id: page_id.into(),
        text_range: range,
        document_text: chars_of(&index.text, range),
        bbox: place.bbox,
        element_ids: place.element_ids,
    }
}

/// Check the union of the cited text ranges, not the interval enclosing
/// them. Offsets count Unicode code points in the original page text, even
/// for a normalized match. Between adjacent text entries the index inserts
/// one newline which belongs to neither entry.
fn covered_by_elements(place: &QuoteCandidate, sorted_ranges: &[[usize; 2]]) -> bool {
    let [start, end] = place.text_range;
    let mut ranges = sorted_ranges.iter().peekable();
    let mut covered_until = start;
    for (offset, ch) in place.document_text.chars().enumerate() {
        let pos = start + offset;
        while let Some(&[_, right]) = ranges.next_if(|r| r[0] <= pos) {
            covered_until = covered_until.max(right);
        }
        if pos < covered_until {
            continue;
        }
        let separator = ch == '\n'
            && pos > start
            && pos + 1 < end
            && covered_until == pos
            && ranges.peek().is_some_and(|r| r[0] == pos + 1);
        if !separator {
            return false;
        }
    }
    true
}

fn resolve_citation(
    answer: &GroundedAnswer,
    path: &str,
    citation: &Citation,
    pages: &mut Pages<'_>,
) -> CitationReport {
    let manifest = pages.manifest;
    let document_id = citation
        .document_id
        .as_deref()
        .unwrap_or(&answer.document.document_id);
    if document_id != manifest.document_id {
        return failed(
            path,
            citation,
            CitationStatus::WrongDocument,
            format!(
                "cites document {document_id}; the document checked is {}",
                manifest.document_id
            ),
        );
    }
    if let Some(revision) = citation
        .revision
        .as_deref()
        .or(answer.document.revision.as_deref())
        && !same_revision(revision, &manifest.source_sha256)
    {
        return failed(
            path,
            citation,
            CitationStatus::StaleRevision,
            format!(
                "made on revision {revision}; the document is now {}",
                manifest.source_sha256
            ),
        );
    }
    let page_id = match (citation.page_id.as_deref(), citation.page) {
        (Some(id), Some(number)) if id != page_id(number) => {
            return failed(
                path,
                citation,
                CitationStatus::Invalid,
                format!("pageId {id} and page {number} name different pages"),
            );
        }
        (Some(id), _) => id.to_string(),
        (None, Some(number)) => page_id(number),
        (None, None) => {
            return failed(
                path,
                citation,
                CitationStatus::Invalid,
                "the citation names no page (pageId or page)",
            );
        }
    };
    let Some(page) = manifest.page(&page_id) else {
        return failed(
            path,
            citation,
            CitationStatus::PageNotFound,
            format!(
                "the document has no page {page_id}; it has {} page(s)",
                manifest.page_count
            ),
        );
    };
    let Some((position, index)) = pages.index(&page_id) else {
        return failed(
            path,
            citation,
            CitationStatus::Invalid,
            format!("no element index for {page_id} was given"),
        );
    };
    let mut report = citation_report(path, citation, CitationStatus::Found);
    report.page_id = Some(page_id.clone());
    report.page = Some(page.number);

    // The elements, box and selectors the citation names.
    let mut element_ids: Vec<String> = citation.element_ids.clone();
    for selector in &citation.selectors {
        if let Selector::Element(element) = selector
            && !element_ids.contains(&element.id)
        {
            element_ids.push(element.id.clone());
        }
    }
    let mut element_ranges = Vec::new();
    let mut element_boxes = Vec::new();
    for id in &element_ids {
        let resolution = resolve_selector(&Selector::element(id.clone()), page, index);
        if resolution.status != ResolutionStatus::Resolved {
            report.status = CitationStatus::ElementNotFound;
            report.message = Some(format!("{page_id} has no element {id}"));
            return report;
        }
        if let Some(range) = resolution.text_range {
            element_ranges.push(range);
        }
        if let Some(bbox) = resolution.bbox {
            element_boxes.push(bbox);
        }
    }
    let mut boxes: Vec<(String, Rect)> = Vec::new();
    if let Some(bbox) = citation.bbox {
        if !bbox.is_finite() || bbox.width < 0.0 || bbox.height < 0.0 {
            report.status = CitationStatus::Invalid;
            report.message = Some("the box is not a finite, non-negative rectangle".into());
            return report;
        }
        boxes.push(("bbox".into(), bbox));
    }
    for selector in &citation.selectors {
        if matches!(selector, Selector::Element(_) | Selector::TextQuote(_)) {
            continue;
        }
        let resolution = resolve_selector(selector, page, index);
        match (resolution.status, resolution.bbox) {
            (ResolutionStatus::Resolved, Some(bbox)) => {
                boxes.push((selector.type_name().to_string(), bbox));
            }
            (ResolutionStatus::Resolved, None) => {}
            (status, _) => {
                report.status = CitationStatus::LocationMismatch;
                report.message = Some(format!(
                    "the {} does not resolve on {page_id} ({status:?}){}",
                    selector.type_name(),
                    resolution
                        .message
                        .map(|message| format!(": {message}"))
                        .unwrap_or_default()
                ));
                return report;
            }
        }
    }

    let Some((exact, prefix, suffix)) = quote_of(citation) else {
        // No quote: the evidence is what the elements or the box hold.
        if element_ids.is_empty() && boxes.is_empty() {
            report.status = CitationStatus::Invalid;
            report.message =
                Some("the citation gives nothing to look for: no quote, element or box".into());
            return report;
        }
        // Only the cited elements' own text is evidence: elements that sit
        // next to each other are one run, and text between two cited
        // elements that the citation did not name stays out.
        let runs = runs_of(&index.text, &element_ranges);
        if let [range] = runs[..] {
            report.text_range = Some(range);
            report.document_text = Some(chars_of(&index.text, range));
        } else if !runs.is_empty() {
            let texts: Vec<String> = runs
                .iter()
                .map(|range| chars_of(&index.text, *range))
                .collect();
            report.document_text = Some(texts.join("\n"));
            report.runs = texts;
        }
        report.element_ids = element_ids;
        report.bbox = element_boxes
            .iter()
            .copied()
            .reduce(|a, b| a.union(&b))
            .or(boxes.first().map(|(_, bbox)| *bbox));
        if let (Some(place), Some((name, bbox))) = (report.bbox, boxes.first())
            && !element_boxes.is_empty()
            && !boxes_meet(&place, bbox)
        {
            report.status = CitationStatus::LocationMismatch;
            report.message = Some(format!("the {name} is not where the cited elements are"));
        }
        return report;
    };
    if exact.trim().is_empty() {
        report.status = CitationStatus::Invalid;
        report.message = Some("the quote is empty".into());
        return report;
    }
    if exact.chars().count() > MAX_QUOTE_CHARS {
        report.status = CitationStatus::Invalid;
        report.message = Some(format!(
            "the quote is longer than {MAX_QUOTE_CHARS} characters"
        ));
        return report;
    }
    let Some((level, ranges)) = find_on_page(
        pages,
        position,
        &exact,
        prefix.as_deref(),
        suffix.as_deref(),
    ) else {
        // Not on the cited page: is it anywhere else?
        let mut elsewhere = Vec::new();
        for (other, other_index) in pages.indexes.iter().enumerate() {
            if other == position {
                continue;
            }
            let Some(other_page) = manifest.page(&other_index.page_id) else {
                continue;
            };
            if let Some((_, ranges)) =
                find_on_page(pages, other, &exact, prefix.as_deref(), suffix.as_deref())
            {
                for range in ranges {
                    elsewhere.push(candidate(
                        other_page,
                        other_index,
                        &other_index.page_id,
                        range,
                    ));
                }
            }
        }
        let note = if pages.has_unindexed_outlines(position) {
            format!(
                "; {page_id} has PDF text outlines with labels but no searchable text in this index; check the rendered page"
            )
        } else {
            String::new()
        };
        if elsewhere.is_empty() {
            report.status = CitationStatus::QuoteNotFound;
            report.message = Some(format!(
                "{exact:?} was not found in the indexed text at any normalisation level{note}"
            ));
        } else {
            report.status = CitationStatus::WrongPage;
            let mut on: Vec<&str> = elsewhere.iter().map(|c| c.page_id.as_str()).collect();
            on.dedup();
            report.message = Some(format!(
                "the quote was not found in the indexed text of {page_id} but matched on {}{note}",
                on.join(", ")
            ));
            report.found_on = elsewhere;
        }
        return report;
    };
    report.match_level = Some(level);
    let places: Vec<QuoteCandidate> = ranges
        .iter()
        .map(|range| candidate(page, index, &page_id, *range))
        .collect();
    element_ranges.sort_unstable();
    let in_elements = |place: &QuoteCandidate| {
        element_ids.is_empty() || covered_by_elements(place, &element_ranges)
    };
    let in_boxes = |place: &QuoteCandidate| {
        boxes.iter().all(|(_, bbox)| {
            place
                .bbox
                .as_ref()
                .is_none_or(|found| boxes_meet(found, bbox))
        })
    };
    let fitting: Vec<&QuoteCandidate> = places
        .iter()
        .filter(|place| in_elements(place) && in_boxes(place))
        .collect();
    match fitting.len() {
        1 => {
            let place = fitting[0];
            report.text_range = Some(place.text_range);
            report.document_text = Some(place.document_text.clone());
            report.bbox = place.bbox;
            report.element_ids = place.element_ids.clone();
        }
        0 => {
            report.status = CitationStatus::LocationMismatch;
            let what = if places.iter().all(in_elements) {
                boxes
                    .iter()
                    .map(|(name, _)| name.as_str())
                    .collect::<Vec<_>>()
                    .join(" and ")
            } else {
                format!("cited element(s) {}", element_ids.join(", "))
            };
            report.message = Some(format!("the quote is on {page_id}, but not in the {what}"));
            report.candidates = places;
        }
        count => {
            report.status = CitationStatus::Ambiguous;
            report.message = Some(format!(
                "the quote occurs {count} times on {page_id}; give a prefix, suffix, element or box"
            ));
            report.candidates = fitting.into_iter().cloned().collect();
        }
    }
    report
}

// Beyond this limit distinct integers can map to the same f64. Reject
// them as literal evidence even if the two parsed values compare equal.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// Relative error can hide whole units in a large quoted amount. Require
/// exact equality for integer pairs, both when looking in the source and
/// when deciding if a number in the claim has already been checked.
/// Formula results use their own rounding and tolerance below.
fn same_literal(a: f64, b: f64) -> bool {
    if a.abs() > MAX_SAFE_INTEGER || b.abs() > MAX_SAFE_INTEGER {
        return false;
    }
    if a.fract() == 0.0 && b.fract() == 0.0 {
        a == b
    } else {
        same_number(a, b)
    }
}

/// The numbers of a claim against its evidence.
fn check_numbers(claim: &Claim, report: &mut ClaimReport) {
    if claim.kind == ClaimKind::Inferred {
        return;
    }
    let level = MatchLevel::Hyphenation;
    let texts: Vec<(String, Vec<char>)> = report
        .evidence
        .iter()
        .flat_map(|citation| {
            let texts: Vec<&String> = if citation.runs.is_empty() {
                citation.document_text.iter().collect()
            } else {
                citation.runs.iter().collect()
            };
            texts.into_iter().map(|text| {
                (
                    citation.path.clone(),
                    normalize_str(text, level).chars().collect(),
                )
            })
        })
        .collect();
    let mut checks = Vec::new();
    let look = |path: String,
                value: f64,
                unit: Option<&str>,
                within: Option<&str>,
                checks: &mut Vec<ValueCheck>| {
        let mut status = ValueStatus::NumberMissing;
        let mut found_in = None;
        for (citation, chars) in &texts {
            if within.is_some_and(|within| within != citation) {
                continue;
            }
            for token in numbers_in(chars) {
                if !same_literal(token.value, value) {
                    continue;
                }
                if unit.is_none_or(|unit| unit_next_to(chars, token.range, unit)) {
                    status = ValueStatus::Found;
                    found_in = Some(citation.clone());
                    break;
                }
                status = ValueStatus::UnitMissing;
            }
            if status == ValueStatus::Found {
                break;
            }
        }
        checks.push(ValueCheck {
            path,
            value,
            unit: unit.map(str::to_string),
            status,
            found_in,
        });
    };
    for (position, value) in claim.values.iter().enumerate() {
        look(
            format!("values[{position}]"),
            value.value,
            value.unit.as_deref(),
            None,
            &mut checks,
        );
    }
    if let Some(computation) = &claim.computation {
        for (position, input) in computation.inputs.iter().enumerate() {
            let within = format!("computation.inputs[{position}].citation");
            look(
                format!("computation.inputs[{position}]"),
                input.value,
                input.unit.as_deref(),
                Some(&within),
                &mut checks,
            );
        }
    }
    // Numbers written in the claim's text must be in the evidence too (or,
    // for a computed claim, be its inputs or result).
    let computed: Vec<f64> = claim
        .computation
        .iter()
        .flat_map(|computation| {
            computation
                .inputs
                .iter()
                .map(|input| input.value)
                .chain([computation.result.value])
        })
        .collect();
    for token in numbers(&claim.text) {
        if computed
            .iter()
            .chain(claim.values.iter().map(|value| &value.value))
            .any(|value| same_literal(*value, token.value))
        {
            continue;
        }
        look("text".into(), token.value, None, None, &mut checks);
    }
    for check in &checks {
        let (code, message) = match check.status {
            ValueStatus::Found => continue,
            ValueStatus::NumberMissing if check.value.abs() > MAX_SAFE_INTEGER => (
                ClaimStatus::NumberMismatch,
                "literal outside the safe integer range (±9007199254740991); exact identity cannot be verified".into(),
            ),
            ValueStatus::NumberMissing => (
                ClaimStatus::NumberMismatch,
                format!("{} is not in the cited text", number_text(check.value)),
            ),
            ValueStatus::UnitMissing => (
                ClaimStatus::UnitMismatch,
                format!(
                    "{} is in the cited text, but not in {}",
                    number_text(check.value),
                    check.unit.as_deref().unwrap_or("")
                ),
            ),
        };
        report.reasons.push(Reason {
            code,
            message,
            path: Some(check.path.clone()),
        });
    }
    report.values = checks;
    if let Some(computation) = &claim.computation {
        let inputs: BTreeMap<String, f64> = computation
            .inputs
            .iter()
            .map(|input| (input.name.clone(), input.value))
            .collect();
        let stated = computation.result.value;
        let check = match formula::evaluate(&computation.formula, &inputs) {
            Ok((value, _)) => {
                let (computed, matches) = match computation.result.decimals {
                    Some(decimals) => {
                        let rounded = formula::round_to(value, decimals);
                        (
                            rounded,
                            same_number(rounded, formula::round_to(stated, decimals)),
                        )
                    }
                    None => (value, same_number(value, stated)),
                };
                ComputationCheck {
                    formula: computation.formula.clone(),
                    status: if matches {
                        ComputationStatus::Matches
                    } else {
                        ComputationStatus::Mismatch
                    },
                    computed: Some(computed),
                    stated,
                    message: (!matches).then(|| {
                        format!(
                            "{} gives {}, not {}",
                            computation.formula,
                            number_text(computed),
                            number_text(stated)
                        )
                    }),
                }
            }
            Err(message) => ComputationCheck {
                formula: computation.formula.clone(),
                status: ComputationStatus::Invalid,
                computed: None,
                stated,
                message: Some(message),
            },
        };
        if check.status != ComputationStatus::Matches {
            report.reasons.push(Reason {
                code: if check.status == ComputationStatus::Invalid {
                    ClaimStatus::Invalid
                } else {
                    ClaimStatus::ComputationMismatch
                },
                message: check.message.clone().unwrap_or_default(),
                path: Some("computation".into()),
            });
        }
        report.computation = Some(check);
    }
}

fn number_text(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}
