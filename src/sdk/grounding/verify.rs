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
use super::numbers::{NumberToken, numbers, numbers_in, same_number, unit_next_to};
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
    number_texts: HashMap<usize, NumberText>,
    options: &'a VerifyOptions,
}

/// What a caller may add to a verification.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerifyOptions {
    /// What the symbols of the document's tables mean, such as `X` for a
    /// value withheld and `-` for none, as the caller knows it from the
    /// document's legend: a `symbol_not_number` or `blank_cell` reason then
    /// carries the meaning. The key `""` (or `blank`) gives the meaning of
    /// a blank cell. docsvg never guesses a meaning.
    pub legend: BTreeMap<String, String>,
}

impl VerifyOptions {
    /// What `symbol` means, by the legend: compared after NFKC and with
    /// white space at the ends left out.
    fn meaning(&self, symbol: &str) -> Option<String> {
        let key = |text: &str| {
            normalize_str(text.trim(), MatchLevel::Nfkc)
                .trim()
                .to_string()
        };
        let wanted = key(symbol);
        self.legend
            .iter()
            .find(|(name, _)| {
                let name = key(name);
                name == wanted || (wanted.is_empty() && name.eq_ignore_ascii_case("blank"))
            })
            .map(|(_, meaning)| meaning.clone())
    }
}

/// A page's text as numbers are read from it: its characters, and the
/// line breaks the index put inside a number the source drew in pieces.
struct NumberText {
    chars: Vec<char>,
    /// Positions in `chars`, ascending, of the line breaks that are not
    /// read: each lies between two text elements of which the second
    /// continues the first
    /// ([`crate::sdk::manifest::ElementEntry::continues_previous_text`]),
    /// with a digit, or a `,` or `.`, on both sides.
    joins: Vec<usize>,
    /// Whether each character of `chars` is drawn struck through
    /// ([`crate::sdk::manifest::ElementEntry::struck`]).
    struck: Vec<bool>,
}

/// A character a number can be split at: a digit (full-width digits
/// count), or a `,` or `.` that may group or end its whole part.
fn number_char(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, '０'..='９' | ',' | '.' | '，' | '．')
}

impl NumberText {
    fn of(index: &ElementIndex) -> Self {
        let chars: Vec<char> = index.text.chars().collect();
        let mut joins: Vec<usize> = index
            .elements
            .iter()
            .filter(|element| element.continues_previous_text)
            .filter_map(|element| element.text_range?[0].checked_sub(1))
            .filter(|&at| {
                at > 0
                    && chars.get(at) == Some(&'\n')
                    && number_char(chars[at - 1])
                    && chars.get(at + 1).copied().is_some_and(number_char)
            })
            .collect();
        joins.sort_unstable();
        joins.dedup();
        let mut struck = vec![false; chars.len()];
        for run in index.elements.iter().flat_map(|element| &element.struck) {
            for flag in struck.iter_mut().take(run.range[1]).skip(run.range[0]) {
                *flag = true;
            }
        }
        Self {
            chars,
            joins,
            struck,
        }
    }

    /// True when every character of `[start, end)` that is not white space
    /// is drawn struck through.
    fn struck(&self, start: usize, end: usize) -> bool {
        let mut any = false;
        for at in start..end.min(self.chars.len()) {
            if self.chars[at].is_whitespace() || self.joined(at) {
                continue;
            }
            if !self.struck[at] {
                return false;
            }
            any = true;
        }
        any
    }

    fn joined(&self, at: usize) -> bool {
        self.joins.binary_search(&at).is_ok()
    }

    /// `[start, end)` without its joined line breaks, normalised for
    /// reading numbers, and where in the page text each character of the
    /// result came from.
    fn read(&self, start: usize, end: usize) -> (Vec<char>, Vec<[usize; 2]>) {
        let mut text = String::new();
        let mut origins = Vec::new();
        for at in start..end.min(self.chars.len()) {
            if !self.joined(at) {
                text.push(self.chars[at]);
                origins.push(at);
            }
        }
        let normalized = normalize(&text, MatchLevel::Hyphenation);
        let spans = normalized
            .spans
            .iter()
            .map(|span| match origins.get(span[0]..span[1]) {
                Some([first, .., last]) => [*first, last + 1],
                Some([only]) => [*only, only + 1],
                _ => [start, start],
            })
            .collect();
        (normalized.chars, spans)
    }

    /// The cited range `[start, end)` as numbers are read from it.
    ///
    /// The numbers are read with the joined line breaks left out, so that
    /// `2,` `0` `5` drawn by one operator is 2,05. A number that the range
    /// cuts, because the range starts or ends at a joined line break
    /// inside it, is not read: `5 %` cited from the last piece of 2,05 %
    /// is not five percent.
    fn evidence(&self, start: usize, end: usize) -> NumberEvidence {
        let end = end.min(self.chars.len());
        let start = start.min(end);
        let (chars, spans) = self.read(start, end);
        let origin = |token: &NumberToken| [spans[token.range[0]][0], spans[token.range[1] - 1][1]];
        let mut tokens = numbers_in(&chars);
        // The pieces joined to the range from outside it.
        let mut before = start;
        while before > 0 && self.joined(before - 1) {
            before -= 1;
            while before > 0 && (self.chars[before - 1] != '\n' || self.joined(before - 1)) {
                before -= 1;
            }
        }
        let mut after = end;
        while after < self.chars.len() && self.joined(after) {
            after += 1;
            while after < self.chars.len() && (self.chars[after] != '\n' || self.joined(after)) {
                after += 1;
            }
        }
        if before < start || after > end {
            // What a number is can depend on what follows it (`2,05` is one
            // number before a percent sign): read past the pieces as far
            // as the next character that is not whitespace.
            let before = before.saturating_sub(2);
            while after < self.chars.len() && self.chars[after].is_whitespace() {
                after += 1;
            }
            let after = (after + 1).min(self.chars.len());
            let (around, around_spans) = self.read(before, after);
            let cut: Vec<[usize; 2]> = numbers_in(&around)
                .iter()
                .map(|token| {
                    [
                        around_spans[token.range[0]][0],
                        around_spans[token.range[1] - 1][1],
                    ]
                })
                .filter(|[from, to]| (*from < start && start < *to) || (*from < end && end < *to))
                .collect();
            tokens.retain(|token| {
                let [from, to] = origin(token);
                !cut.iter()
                    .any(|[cut_from, cut_to]| from < *cut_to && *cut_from < to)
            });
        }
        let struck = tokens
            .iter()
            .map(|token| {
                let [from, to] = origin(token);
                self.struck(from, to)
            })
            .collect();
        NumberEvidence {
            chars,
            tokens,
            struck,
        }
    }
}

/// Cited text as numbers are read from it: normalised, and the numbers in
/// it that the citation does not cut.
struct NumberEvidence {
    chars: Vec<char>,
    tokens: Vec<NumberToken>,
    /// Whether each token is drawn struck through.
    struck: Vec<bool>,
}

impl NumberEvidence {
    /// Text that is not a range of an indexed page.
    fn of_text(text: &str) -> Self {
        let chars: Vec<char> = normalize_str(text, MatchLevel::Hyphenation)
            .chars()
            .collect();
        let tokens = numbers_in(&chars);
        let struck = vec![false; tokens.len()];
        Self {
            chars,
            tokens,
            struck,
        }
    }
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

    fn number_text(&mut self, position: usize) -> &NumberText {
        let indexes = self.indexes;
        self.number_texts
            .entry(position)
            .or_insert_with(|| NumberText::of(&indexes[position]))
    }

    /// The found text of `citation` as numbers are read from it: one piece
    /// per run of the page text it cites.
    fn number_evidence(
        &mut self,
        citation: &CitationReport,
        ranges: &[[usize; 2]],
    ) -> Vec<NumberEvidence> {
        let position = citation
            .page_id
            .as_deref()
            .and_then(|page_id| self.index(page_id))
            .map(|(position, _)| position);
        match position {
            Some(position) if !ranges.is_empty() => {
                let text = self.number_text(position);
                ranges
                    .iter()
                    .map(|range| text.evidence(range[0], range[1]))
                    .collect()
            }
            _ => citation
                .document_text
                .iter()
                .map(|text| NumberEvidence::of_text(text))
                .collect(),
        }
    }
}

/// Verifies `answer` on the document `manifest` and `indexes` describe.
#[must_use]
pub fn verify(
    answer: &GroundedAnswer,
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
) -> GroundingReport {
    verify_with(answer, manifest, indexes, &VerifyOptions::default())
}

/// [`verify`] with `options`, such as the legend of the document's table
/// symbols.
#[must_use]
pub fn verify_with(
    answer: &GroundedAnswer,
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
    options: &VerifyOptions,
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
        number_texts: HashMap::new(),
        options,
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
    verify_value_with(value, manifest, indexes, &VerifyOptions::default())
}

/// [`verify_value`] with `options`.
#[must_use]
pub fn verify_value_with(
    value: &Value,
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
    options: &VerifyOptions,
) -> GroundingReport {
    match serde_json::from_value::<GroundedAnswer>(value.clone()) {
        Ok(answer) => verify_with(&answer, manifest, indexes, options),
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
            meaning: None,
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
                    meaning: None,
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
            meaning: None,
        }),
        ClaimKind::Computed if claim.computation.is_none() => report.reasons.push(Reason {
            code: ClaimStatus::Invalid,
            message: "a computed claim needs a computation: its formula and the quoted inputs"
                .into(),
            path: Some("computation".into()),
            meaning: None,
        }),
        _ => {}
    }
    let mut texts: Vec<(String, NumberEvidence)> = Vec::new();
    for (path, citation) in &cited {
        let mut ranges = Vec::new();
        let resolved = resolve_citation(answer, path, citation, pages, &mut ranges);
        if resolved.status == CitationStatus::Found {
            texts.extend(
                pages
                    .number_evidence(&resolved, &ranges)
                    .into_iter()
                    .map(|evidence| (resolved.path.clone(), evidence)),
            );
            report.evidence.push(resolved);
        } else {
            report.reasons.push(Reason {
                code: ClaimStatus::of_citation(resolved.status),
                message: resolved
                    .message
                    .clone()
                    .unwrap_or_else(|| resolved.status.name().replace('_', " ")),
                path: Some(path.clone()),
                meaning: None,
            });
            report.dropped.push(resolved);
        }
    }
    if report.reasons.is_empty() {
        check_numbers(claim, &mut report, &texts);
        name_symbols_and_blanks(&mut report, pages.options);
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
        ClaimStatus::StruckValue,
        ClaimStatus::BlankCell,
        ClaimStatus::SymbolNotNumber,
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
        blank: false,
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
    evidence: &mut Vec<[usize; 2]>,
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
        evidence.clone_from(&runs);
        // Nothing but white space where the citation points: a blank cell
        // or an empty area, when the elements named hold no text or no
        // text is drawn in the box.
        if runs
            .iter()
            .all(|range| chars_of(&index.text, *range).trim().is_empty())
        {
            report.blank = if element_ids.is_empty() {
                boxes.iter().all(|(_, bbox)| !text_inside(index, bbox))
            } else {
                true
            };
        }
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
            evidence.push(place.text_range);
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

/// The numbers of a claim against its evidence: `texts` is the found text
/// of each citation, by the citation's path.
fn check_numbers(claim: &Claim, report: &mut ClaimReport, texts: &[(String, NumberEvidence)]) {
    if claim.kind == ClaimKind::Inferred {
        return;
    }
    let mut checks = Vec::new();
    let look = |path: String,
                value: f64,
                unit: Option<&str>,
                within: Option<&str>,
                checks: &mut Vec<ValueCheck>| {
        let mut status = ValueStatus::NumberMissing;
        let mut found_in = None;
        for (citation, evidence) in texts {
            if within.is_some_and(|within| within != citation) {
                continue;
            }
            for (position, token) in evidence.tokens.iter().enumerate() {
                if !same_literal(token.value, value) {
                    continue;
                }
                if unit.is_none_or(|unit| unit_next_to(&evidence.chars, token.range, unit)) {
                    if evidence.struck.get(position).copied().unwrap_or(false) {
                        // Crossed out: look on for the value where it is
                        // not.
                        status = ValueStatus::Struck;
                        found_in = Some(citation.clone());
                        continue;
                    }
                    status = ValueStatus::Found;
                    found_in = Some(citation.clone());
                    break;
                }
                if status == ValueStatus::NumberMissing {
                    status = ValueStatus::UnitMissing;
                }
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
            ValueStatus::Struck => (
                ClaimStatus::StruckValue,
                format!(
                    "{} is in the cited text only where it is struck through: a crossed-out value, not the current one",
                    number_text(check.value)
                ),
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
            meaning: None,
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
                meaning: None,
            });
        }
        report.computation = Some(check);
    }
}

/// True when a visible text element that is not blank has its middle in
/// `bbox`.
fn text_inside(index: &ElementIndex, bbox: &Rect) -> bool {
    index.elements.iter().any(|element| {
        element.visible
            && element
                .text
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty())
            && element.bbox.is_some_and(|found| {
                let (x, y) = (found.x + found.width / 2.0, found.y + found.height / 2.0);
                x >= bbox.x && x <= bbox.x + bbox.width && y >= bbox.y && y <= bbox.y + bbox.height
            })
    })
}

/// True when `text` is only a mark that tables write in place of a number:
/// dashes (`-`, `―`, `ー`), `X` or `×` (withheld), `*`, dots or an ellipsis,
/// `?`, `#`, `/`, or `n.a.`, `n/a`, `nd`, `nil`, `NaN`. What the mark means
/// is the document's own legend's to say.
fn is_table_symbol(text: &str) -> bool {
    let text: String = normalize_str(text, MatchLevel::Nfkc)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if text.is_empty() {
        return false;
    }
    let lower = text.to_lowercase();
    if ["n.a.", "na", "n/a", "nd", "n.d.", "nan", "nil"].contains(&lower.as_str()) {
        return true;
    }
    text.chars().all(|c| {
        matches!(
            c,
            '-' | '\u{2010}'
                | '\u{2011}'
                | '\u{2012}'
                | '\u{2013}'
                | '\u{2014}'
                | '\u{2015}'
                | '\u{2212}'
                | '\u{30FC}'
                | 'X'
                | 'x'
                | '\u{00D7}'
                | '*'
                | '.'
                | '\u{30FB}'
                | '\u{00B7}'
                | '?'
                | '#'
                | '/'
        )
    })
}

/// Names what a number missing from its evidence stands on instead: a
/// symbol that tables write in place of a number (`symbol_not_number`), or
/// elements or a box with no text (`blank_cell`), with the meaning the
/// caller's legend gives.
fn name_symbols_and_blanks(report: &mut ClaimReport, options: &VerifyOptions) {
    for reason in &mut report.reasons {
        if reason.code != ClaimStatus::NumberMismatch {
            continue;
        }
        let Some(path) = reason.path.as_deref() else {
            continue;
        };
        // An input is looked for in its own citation, the rest in all.
        let within = path
            .starts_with("computation.inputs[")
            .then(|| format!("{path}.citation"));
        let cited: Vec<&CitationReport> = report
            .evidence
            .iter()
            .filter(|citation| {
                within
                    .as_ref()
                    .is_none_or(|within| &citation.path == within)
            })
            .collect();
        if cited.is_empty() {
            continue;
        }
        if cited.iter().all(|citation| citation.blank) {
            reason.code = ClaimStatus::BlankCell;
            reason.message = format!(
                "{}: the cited place holds no text, and a blank cell is not a number",
                reason.message
            );
            reason.meaning = options.meaning("");
            continue;
        }
        let symbols: Vec<String> = cited
            .iter()
            .filter(|citation| !citation.blank)
            .filter_map(|citation| citation.document_text.as_deref())
            .map(|text| text.trim().to_string())
            .collect();
        if !symbols.is_empty()
            && symbols.len() == cited.iter().filter(|citation| !citation.blank).count()
            && symbols.iter().all(|symbol| is_table_symbol(symbol))
        {
            reason.code = ClaimStatus::SymbolNotNumber;
            reason.message = format!(
                "{}, which is {}: a symbol written in place of a number, not a number",
                reason.message,
                symbols
                    .iter()
                    .map(|symbol| format!("{symbol:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            reason.meaning = symbols
                .iter()
                .all(|symbol| *symbol == symbols[0])
                .then(|| options.meaning(&symbols[0]))
                .flatten();
        }
    }
}

fn number_text(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}
