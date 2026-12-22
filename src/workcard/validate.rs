//! Checking a card: its own consistency (references, duplicate objects,
//! goals that contradict each other, cycles in the step order), whether
//! every piece of evidence still resolves on the documents as they are now,
//! whether a person approved exactly this content, and whether an adapter
//! offers every capability the steps need.
//!
//! A card made on another revision of a document is `stale` and blocked.
//! Where the evidence would be on the new revision is reported beside it as
//! a relocation, for a person; the card itself is never re-pointed.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::execute::AdapterCapabilities;
use super::model::{Action, CARD_KIND, Check, ReviewState, WorkCard};
use crate::sdk::annotation::{Annotation, Origin, Review, ReviewStatus, Target};
use crate::sdk::manifest::{DocumentManifest, ElementIndex};
use crate::sdk::recipe::run::Issue;
use crate::sdk::recipe::{
    DocumentAdapter, IndexedAdapter, PlanOptions, RecipeDefinition, RecipeRun, RoleDocument,
    TargetStatus, TypedValue,
};
use crate::sdk::resolve::{ResolutionStatus, resolve, resolve_selector};
use crate::sdk::selector::{Selector, TextQuoteSelector};

/// `kind` of a validation report.
pub const VALIDATION_KIND: &str = "document-svg/work-card-validation";

/// A document as it is now, under its role on the card.
#[derive(Clone, Copy)]
pub struct CurrentDocument<'a> {
    pub role: &'a str,
    pub manifest: &'a DocumentManifest,
    pub indexes: &'a [ElementIndex],
}

/// What a check is given besides the card.
#[derive(Clone, Copy, Default)]
pub struct ValidateOptions<'a> {
    /// The documents now; without them the evidence is `unchecked`.
    pub documents: &'a [CurrentDocument<'a>],
    /// The card's recipe, to say where recipe evidence would be on a new
    /// revision.
    pub recipe: Option<&'a RecipeDefinition>,
    /// The adapter the card would run on.
    pub adapter: Option<&'a AdapterCapabilities>,
}

/// Where a card stands, worst first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardStatus {
    /// The card contradicts itself or refers to what it does not define.
    Invalid,
    /// A document changed since the card was made: blocked until the card
    /// is generated again and reviewed.
    Stale,
    /// On the same revision, some evidence no longer resolves to one place
    /// with the same text.
    Broken,
    /// No documents were given, so the evidence was not checked.
    Unchecked,
    /// Every piece of evidence resolved on the revision the card was made on.
    Current,
}

impl CardStatus {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            CardStatus::Invalid => "invalid",
            CardStatus::Stale => "stale",
            CardStatus::Broken => "broken",
            CardStatus::Unchecked => "unchecked",
            CardStatus::Current => "current",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentStatus {
    /// The same source drawn the same way.
    Same,
    /// Other source bytes: another revision.
    Revised,
    /// The same source drawn by another converter version or options.
    Rerendered,
    /// Not given.
    Missing,
    /// Given, but with another document id.
    OtherDocument,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentCheck {
    pub role: String,
    pub document_id: String,
    pub status: DocumentStatus,
    pub expected_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_sha256: Option<String>,
    pub expected_rendition_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_rendition_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceStatus {
    /// Found in one place with the same text.
    Resolved,
    /// Not found.
    Orphaned,
    /// Found in more than one place.
    Ambiguous,
    /// Found, but its text is not what the card quotes.
    Changed,
    /// Made on another revision of the document.
    Stale,
    /// Its document was not given.
    Unchecked,
}

impl EvidenceStatus {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            EvidenceStatus::Resolved => "resolved",
            EvidenceStatus::Orphaned => "orphaned",
            EvidenceStatus::Ambiguous => "ambiguous",
            EvidenceStatus::Changed => "changed",
            EvidenceStatus::Stale => "stale",
            EvidenceStatus::Unchecked => "unchecked",
        }
    }
}

/// Where stale evidence would be on the current revision. Reported for a
/// person; the card is not changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Relocation {
    /// `resolved`, `orphaned` or `ambiguous`.
    pub status: EvidenceStatus,
    /// `recipe` (the card's recipe planned again) or `text-quote`.
    pub via: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<TypedValue>,
    /// True when the value read there differs from the card's.
    pub value_changed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceCheck {
    pub evidence_id: String,
    pub document: String,
    pub status: EvidenceStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relocation: Option<Relocation>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepCheck {
    pub step_id: String,
    /// True when every piece of its evidence resolved and its adapter (when
    /// given) offers what it needs.
    pub ready: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityCheck {
    pub adapter_id: String,
    pub adapter_kind: String,
    /// Capabilities the card needs that the adapter does not offer.
    pub missing: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSummary {
    pub status: ReviewState,
    /// True when the approval names this content's digest.
    pub approved_for_content: bool,
    pub released_holds: Vec<String>,
    pub pending_holds: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationSummary {
    pub evidence: usize,
    pub resolved: usize,
    pub orphaned: usize,
    pub ambiguous: usize,
    pub changed: usize,
    pub stale: usize,
    pub unchecked: usize,
    pub errors: usize,
    pub warnings: usize,
}

/// What [`validate`] found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardValidation {
    pub schema_version: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    /// The digest of the content checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    pub status: CardStatus,
    /// True only when the card is current, approved for this content, and
    /// an adapter offering every capability was given. A card that draws
    /// well is not thereby executable.
    pub executable: bool,
    /// Why it is not executable.
    pub reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewSummary>,
    pub documents: Vec<DocumentCheck>,
    pub evidence: Vec<EvidenceCheck>,
    pub steps: Vec<StepCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<CapabilityCheck>,
    pub issues: Vec<Issue>,
    pub summary: ValidationSummary,
}

impl CardValidation {
    fn empty() -> Self {
        Self {
            schema_version: crate::sdk::SCHEMA_VERSION.into(),
            kind: VALIDATION_KIND.into(),
            card_id: None,
            revision: None,
            digest: None,
            status: CardStatus::Invalid,
            executable: false,
            reasons: Vec::new(),
            review: None,
            documents: Vec::new(),
            evidence: Vec::new(),
            steps: Vec::new(),
            capabilities: None,
            issues: Vec::new(),
            summary: ValidationSummary::default(),
        }
    }

    #[must_use]
    pub fn evidence(&self, id: &str) -> Option<&EvidenceCheck> {
        self.evidence.iter().find(|check| check.evidence_id == id)
    }

    /// The error issues' codes, sorted and without repeats.
    #[must_use]
    pub fn error_codes(&self) -> Vec<String> {
        let codes: BTreeSet<String> = self
            .issues
            .iter()
            .filter(|issue| issue.is_error())
            .map(|issue| issue.code.clone())
            .collect();
        codes.into_iter().collect()
    }
}

/// Reads a card from JSON and validates it; a card that does not parse is
/// `invalid` with the parser's message.
#[must_use]
pub fn validate_value(
    value: &Value,
    options: &ValidateOptions<'_>,
) -> (Option<WorkCard>, CardValidation) {
    let mut report = CardValidation::empty();
    if let Some(version) = value.get("schemaVersion").and_then(Value::as_str)
        && !version.starts_with("1.")
    {
        report.issues.push(Issue::error(
            "unsupported_schema_version",
            "schemaVersion",
            format!("schema version {version} is not 1.x"),
        ));
        finish_counts(&mut report);
        return (None, report);
    }
    match serde_json::from_value::<WorkCard>(value.clone()) {
        Ok(card) => {
            let report = validate(&card, options);
            (Some(card), report)
        }
        Err(problem) => {
            report.issues.push(Issue::error(
                "invalid_card",
                "",
                format!("not a work card: {problem}"),
            ));
            report
                .reasons
                .push("the card does not follow the schema".into());
            finish_counts(&mut report);
            (None, report)
        }
    }
}

/// Checks `card` on its own and, with `options`, against the documents as
/// they are now, its recipe and an adapter.
#[must_use]
pub fn validate(card: &WorkCard, options: &ValidateOptions<'_>) -> CardValidation {
    let mut report = CardValidation::empty();
    let digest = card.digest();
    report.card_id = Some(card.card_id.clone());
    report.revision = Some(card.revision);
    report.digest = Some(digest.clone());
    report.issues = check_structure(card);

    // Documents.
    let mut document_status: HashMap<&str, DocumentStatus> = HashMap::new();
    for document in &card.documents {
        let current = options
            .documents
            .iter()
            .find(|current| current.role == document.role);
        let status = match current {
            None => DocumentStatus::Missing,
            Some(current) if current.manifest.document_id != document.document_id => {
                report.issues.push(Issue::error(
                    "other_document",
                    format!("documents.{}", document.role),
                    format!(
                        "the document given for {} is {}, not {}",
                        document.role, current.manifest.document_id, document.document_id
                    ),
                ));
                DocumentStatus::OtherDocument
            }
            Some(current) if current.manifest.source_sha256 != document.source_sha256 => {
                DocumentStatus::Revised
            }
            Some(current) if current.manifest.rendition_id != document.rendition_id => {
                DocumentStatus::Rerendered
            }
            Some(_) => DocumentStatus::Same,
        };
        document_status.insert(document.role.as_str(), status);
        report.documents.push(DocumentCheck {
            role: document.role.clone(),
            document_id: document.document_id.clone(),
            status,
            expected_sha256: document.source_sha256.clone(),
            current_sha256: current.map(|current| current.manifest.source_sha256.clone()),
            expected_rendition_id: document.rendition_id.clone(),
            current_rendition_id: current.map(|current| current.manifest.rendition_id.clone()),
        });
    }

    // Evidence.
    let mut replanned: Option<Option<RecipeRun>> = None;
    for evidence in &card.evidence {
        let status = document_status
            .get(evidence.document.as_str())
            .copied()
            .unwrap_or(DocumentStatus::Missing);
        let current = options
            .documents
            .iter()
            .find(|current| current.role == evidence.document);
        let mut check = EvidenceCheck {
            evidence_id: evidence.evidence_id.clone(),
            document: evidence.document.clone(),
            status: EvidenceStatus::Unchecked,
            element_ids: Vec::new(),
            current_text: None,
            note: None,
            relocation: None,
        };
        match (status, current) {
            (DocumentStatus::Same, Some(current)) => {
                resolve_here(evidence, current, &mut check);
            }
            (DocumentStatus::Revised | DocumentStatus::Rerendered, Some(current)) => {
                check.status = EvidenceStatus::Stale;
                check.note = Some(if status == DocumentStatus::Revised {
                    "the document is another revision; generate the card again and review it".into()
                } else {
                    "the document was drawn by another converter or with other options; element ids are not comparable".into()
                });
                let by_recipe = match (&evidence.source, options.recipe) {
                    (super::model::EvidenceSource::RecipeStep { step, .. }, Some(recipe)) => {
                        let run = replanned
                            .get_or_insert_with(|| plan_again(recipe, options.documents))
                            .as_ref();
                        run.and_then(|run| relocate_by_recipe(run, step, evidence))
                    }
                    _ => None,
                };
                check.relocation = by_recipe.or_else(|| Some(relocate_by_quote(evidence, current)));
            }
            _ => {
                check.note = Some(format!("no {} document was given", evidence.document));
            }
        }
        report.evidence.push(check);
    }

    // Review and holds.
    let approved = card.approved();
    let released: Vec<String> = card
        .released_holds()
        .into_iter()
        .map(str::to_string)
        .collect();
    let pending: Vec<String> = card
        .safety_holds
        .iter()
        .filter(|hold| !released.contains(&hold.hold_id))
        .map(|hold| hold.hold_id.clone())
        .collect();
    report.review = Some(ReviewSummary {
        status: card.review.status,
        approved_for_content: approved,
        released_holds: released,
        pending_holds: pending,
    });

    // Adapter.
    if let Some(adapter) = options.adapter {
        let missing: Vec<String> = card
            .required_capabilities
            .iter()
            .filter(|capability| !adapter.capabilities.contains(capability))
            .cloned()
            .collect();
        report.capabilities = Some(CapabilityCheck {
            adapter_id: adapter.adapter_id.clone(),
            adapter_kind: adapter.kind.name().into(),
            missing,
        });
    }

    // Steps.
    for step in &card.steps {
        let mut blockers = Vec::new();
        for id in &step.evidence {
            if let Some(check) = report.evidence(id)
                && check.status != EvidenceStatus::Resolved
            {
                blockers.push(format!("evidence {id} is {}", check.status.name()));
            }
        }
        if let Some(adapter) = options.adapter {
            for capability in step.capabilities() {
                if !adapter.capabilities.contains(&capability) {
                    blockers.push(format!(
                        "the adapter {} does not offer {capability}",
                        adapter.adapter_id
                    ));
                }
            }
        }
        report.steps.push(StepCheck {
            step_id: step.step_id.clone(),
            ready: blockers.is_empty(),
            blockers,
        });
    }

    finish_counts(&mut report);
    let statuses: Vec<EvidenceStatus> = report.evidence.iter().map(|check| check.status).collect();
    report.status = if report.summary.errors > 0 {
        CardStatus::Invalid
    } else if statuses.contains(&EvidenceStatus::Stale)
        || report
            .documents
            .iter()
            .any(|document| matches!(document.status, DocumentStatus::Revised))
    {
        CardStatus::Stale
    } else if statuses.iter().any(|status| {
        matches!(
            status,
            EvidenceStatus::Orphaned | EvidenceStatus::Ambiguous | EvidenceStatus::Changed
        )
    }) {
        CardStatus::Broken
    } else if statuses.contains(&EvidenceStatus::Unchecked) || options.documents.is_empty() {
        CardStatus::Unchecked
    } else {
        CardStatus::Current
    };

    let mut reasons = Vec::new();
    match report.status {
        CardStatus::Invalid => reasons.push(format!(
            "the card has {} error(s): {}",
            report.summary.errors,
            report.error_codes().join(", ")
        )),
        CardStatus::Stale => reasons.push(
            "a document changed since the card was made; the card is blocked and its evidence is not re-pointed".into(),
        ),
        CardStatus::Broken => {
            reasons.push("some evidence no longer resolves to one place with the same text".into());
        }
        CardStatus::Unchecked => reasons.push(
            "the documents were not given, so the evidence was not checked".into(),
        ),
        CardStatus::Current => {}
    }
    if !approved {
        reasons.push(format!(
            "the card is {} and not approved for this content",
            card.review.status.name()
        ));
    }
    match &report.capabilities {
        None => reasons.push(
            "no adapter capabilities were given; the card was not checked against any robot".into(),
        ),
        Some(check) if !check.missing.is_empty() => reasons.push(format!(
            "the adapter {} does not offer {}",
            check.adapter_id,
            check.missing.join(", ")
        )),
        Some(_) => {}
    }
    report.executable = reasons.is_empty();
    report.reasons = reasons;
    report
}

fn finish_counts(report: &mut CardValidation) {
    let mut summary = ValidationSummary {
        evidence: report.evidence.len(),
        ..ValidationSummary::default()
    };
    for check in &report.evidence {
        match check.status {
            EvidenceStatus::Resolved => summary.resolved += 1,
            EvidenceStatus::Orphaned => summary.orphaned += 1,
            EvidenceStatus::Ambiguous => summary.ambiguous += 1,
            EvidenceStatus::Changed => summary.changed += 1,
            EvidenceStatus::Stale => summary.stale += 1,
            EvidenceStatus::Unchecked => summary.unchecked += 1,
        }
    }
    summary.errors = report
        .issues
        .iter()
        .filter(|issue| issue.is_error())
        .count();
    summary.warnings = report.issues.len() - summary.errors;
    report.summary = summary;
}

/// Resolves evidence on the revision and rendition it was made on.
fn resolve_here(
    evidence: &super::model::SourceEvidence,
    current: &CurrentDocument<'_>,
    check: &mut EvidenceCheck,
) {
    let annotation = Annotation {
        schema_version: crate::sdk::SCHEMA_VERSION.into(),
        id: evidence.evidence_id.clone(),
        target: Target {
            document_id: evidence.document_id.clone(),
            source_sha256: Some(evidence.source_sha256.clone()),
            rendition_id: Some(evidence.rendition_id.clone()),
            page_id: evidence.page_id.clone(),
            selectors: evidence.selectors.clone(),
        },
        body: crate::sdk::annotation::Body::default(),
        origin: Origin::manual("work-card"),
        review: Review {
            status: ReviewStatus::Accepted,
            requires_review: false,
            history: Vec::new(),
        },
        revision: 1,
        created: None,
        modified: None,
        conflicts_with: Vec::new(),
        reanchored: None,
    };
    let resolution = resolve(&annotation, current.manifest, current.indexes);
    check.element_ids.clone_from(&resolution.element_ids);
    check.status = match resolution.status {
        ResolutionStatus::Resolved => EvidenceStatus::Resolved,
        ResolutionStatus::Ambiguous => EvidenceStatus::Ambiguous,
        ResolutionStatus::Stale => EvidenceStatus::Stale,
        _ => EvidenceStatus::Orphaned,
    };
    if !resolution.notes.is_empty() {
        check.note = Some(resolution.notes.join("; "));
    }
    if check.status != EvidenceStatus::Resolved {
        return;
    }
    let text = current
        .indexes
        .iter()
        .find(|index| index.page_id == evidence.page_id)
        .map(|index| {
            resolution
                .element_ids
                .iter()
                .filter_map(|id| index.element(id))
                .filter_map(|element| element.text.as_deref())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    check.current_text = Some(text.clone());
    // A quote over several elements has the page's line breaks in it.
    let spaced = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !spaced(&text).contains(&spaced(&evidence.quote)) {
        check.status = EvidenceStatus::Changed;
        check.note = Some(format!(
            "the element now reads {text:?}, not {:?}",
            evidence.quote
        ));
    }
}

fn plan_again(recipe: &RecipeDefinition, documents: &[CurrentDocument<'_>]) -> Option<RecipeRun> {
    let adapters: Vec<(&str, IndexedAdapter<'_>)> = documents
        .iter()
        .map(|document| {
            (
                document.role,
                IndexedAdapter::new(document.manifest, document.indexes),
            )
        })
        .collect();
    if recipe
        .documents
        .iter()
        .any(|role| !adapters.iter().any(|(given, _)| *given == role.role))
    {
        return None;
    }
    let roles: Vec<RoleDocument<'_>> = adapters
        .iter()
        .map(|(role, adapter)| RoleDocument {
            role,
            adapter: adapter as &dyn DocumentAdapter,
        })
        .collect();
    Some(crate::sdk::recipe::plan(
        recipe,
        &roles,
        None,
        &PlanOptions::default(),
        None,
    ))
}

fn relocate_by_recipe(
    run: &RecipeRun,
    step: &str,
    evidence: &super::model::SourceEvidence,
) -> Option<Relocation> {
    let target = run.target(step)?;
    let record = run.step(step);
    let value = record.and_then(|record| record.value.clone());
    let status = match target.status {
        TargetStatus::Resolved => EvidenceStatus::Resolved,
        TargetStatus::Ambiguous => EvidenceStatus::Ambiguous,
        TargetStatus::Missing | TargetStatus::Unsupported => EvidenceStatus::Orphaned,
    };
    let value_changed = status == EvidenceStatus::Resolved
        && match (&value, &evidence.value) {
            (Some(now), Some(then)) => now.display() != then.display(),
            _ => target.text.as_deref() != Some(evidence.quote.as_str()),
        };
    Some(Relocation {
        status,
        via: "recipe".into(),
        page_id: target.page_id.clone(),
        element_ids: target.element_id.iter().cloned().collect(),
        text: target.text.clone(),
        value,
        value_changed,
        candidates: target
            .candidates
            .iter()
            .map(|candidate| format!("{} {}", candidate.element_id, candidate.text))
            .collect(),
    })
}

fn relocate_by_quote(
    evidence: &super::model::SourceEvidence,
    current: &CurrentDocument<'_>,
) -> Relocation {
    let quote = evidence
        .selectors
        .iter()
        .find_map(|selector| match selector {
            Selector::TextQuote(quote) => Some(quote.clone()),
            _ => None,
        })
        .unwrap_or_else(|| TextQuoteSelector {
            exact: evidence.quote.clone(),
            prefix: None,
            suffix: None,
        });
    let selector = Selector::TextQuote(quote);
    let mut places: Vec<(String, Vec<String>)> = Vec::new();
    for page in &current.manifest.pages {
        let Some(index) = current
            .indexes
            .iter()
            .find(|index| index.page_id == page.page_id)
        else {
            continue;
        };
        let resolution = resolve_selector(&selector, page, index);
        match resolution.status {
            ResolutionStatus::Resolved => {
                places.push((page.page_id.clone(), resolution.element_ids.clone()));
            }
            ResolutionStatus::Ambiguous => {
                for candidate in &resolution.candidates {
                    places.push((page.page_id.clone(), candidate.element_ids.clone()));
                }
            }
            _ => {}
        }
    }
    let status = match places.len() {
        0 => EvidenceStatus::Orphaned,
        1 => EvidenceStatus::Resolved,
        _ => EvidenceStatus::Ambiguous,
    };
    let single = (places.len() == 1).then(|| places[0].clone());
    Relocation {
        status,
        via: "text-quote".into(),
        page_id: single.as_ref().map(|(page, _)| page.clone()),
        element_ids: single.map(|(_, ids)| ids).unwrap_or_default(),
        text: None,
        value: None,
        value_changed: false,
        candidates: if places.len() > 1 {
            places
                .iter()
                .map(|(page, ids)| format!("{page} {}", ids.join(" ")))
                .collect()
        } else {
            Vec::new()
        },
    }
}

// ---------------------------------------------------------------------------
// The card on its own.

fn duplicates<'a>(ids: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut seen = BTreeSet::new();
    let mut repeated = BTreeSet::new();
    for id in ids {
        if !seen.insert(id) {
            repeated.insert(id);
        }
    }
    repeated.into_iter().collect()
}

fn normalized(text: &str) -> String {
    crate::sdk::recipe::locate::normalize(text, false)
}

/// Every problem the card has on its own, without any document.
#[must_use]
pub fn check_structure(card: &WorkCard) -> Vec<Issue> {
    let mut issues = Vec::new();
    if !card.schema_version.starts_with("1.") {
        issues.push(Issue::error(
            "unsupported_schema_version",
            "schemaVersion",
            format!("schema version {} is not 1.x", card.schema_version),
        ));
    }
    if card.kind != CARD_KIND {
        issues.push(Issue::error(
            "wrong_kind",
            "kind",
            format!("kind is {:?}, not {CARD_KIND:?}", card.kind),
        ));
    }
    if card.card_id.trim().is_empty() {
        issues.push(Issue::error("empty_id", "cardId", "the card has no id"));
    }
    if card.revision == 0 {
        issues.push(Issue::error(
            "invalid_revision",
            "revision",
            "revisions start at 1",
        ));
    }

    let id_lists: [(&str, Vec<&str>); 7] = [
        (
            "documents",
            card.documents.iter().map(|d| d.role.as_str()).collect(),
        ),
        (
            "evidence",
            card.evidence
                .iter()
                .map(|e| e.evidence_id.as_str())
                .collect(),
        ),
        (
            "objects",
            card.objects.iter().map(|o| o.object_id.as_str()).collect(),
        ),
        (
            "locations",
            card.locations
                .iter()
                .map(|l| l.location_id.as_str())
                .collect(),
        ),
        (
            "preconditions",
            card.preconditions
                .iter()
                .map(|p| p.condition_id.as_str())
                .collect(),
        ),
        (
            "safetyHolds",
            card.safety_holds
                .iter()
                .map(|h| h.hold_id.as_str())
                .collect(),
        ),
        (
            "steps",
            card.steps.iter().map(|s| s.step_id.as_str()).collect(),
        ),
    ];
    for (path, ids) in &id_lists {
        for id in duplicates(ids.iter().copied()) {
            issues.push(Issue::error(
                "duplicate_id",
                format!("{path}.{id}"),
                format!("{id} is defined more than once in {path}"),
            ));
        }
    }
    let results: Vec<&str> = card
        .steps
        .iter()
        .flat_map(|step| step.expected.iter().map(|result| result.result_id.as_str()))
        .collect();
    for id in duplicates(results.into_iter()) {
        issues.push(Issue::error(
            "duplicate_id",
            format!("steps.expected.{id}"),
            format!("the expected result {id} is defined more than once"),
        ));
    }

    let evidence_ids: BTreeSet<&str> = id_lists[1].1.iter().copied().collect();
    let object_ids: BTreeSet<&str> = id_lists[2].1.iter().copied().collect();
    let location_ids: BTreeSet<&str> = id_lists[3].1.iter().copied().collect();
    let condition_ids: BTreeSet<&str> = id_lists[4].1.iter().copied().collect();
    let hold_ids: BTreeSet<&str> = id_lists[5].1.iter().copied().collect();
    let step_ids: BTreeSet<&str> = id_lists[6].1.iter().copied().collect();

    let refer = |issues: &mut Vec<Issue>, path: String, ids: &[String]| {
        for id in ids {
            if !evidence_ids.contains(id.as_str()) {
                issues.push(Issue::error(
                    "undefined_evidence",
                    path.clone(),
                    format!("no evidence {id} is defined"),
                ));
            }
        }
    };

    // Evidence against its documents.
    for evidence in &card.evidence {
        let path = format!("evidence.{}", evidence.evidence_id);
        match card.document(&evidence.document) {
            None => issues.push(Issue::error(
                "undefined_document",
                path.clone(),
                format!("no document has the role {}", evidence.document),
            )),
            Some(document) => {
                if document.document_id != evidence.document_id
                    || document.source_sha256 != evidence.source_sha256
                    || document.rendition_id != evidence.rendition_id
                {
                    issues.push(Issue::error(
                        "evidence_document_mismatch",
                        path.clone(),
                        "the evidence names another document, revision or rendition than the card's documents",
                    ));
                }
            }
        }
        if evidence.selectors.is_empty() {
            issues.push(Issue::error(
                "no_selector",
                path.clone(),
                "the evidence has no selector",
            ));
        }
        if evidence.quote.trim().is_empty() {
            issues.push(Issue::error(
                "empty_quote",
                path.clone(),
                "the evidence quotes no text",
            ));
        }
        if evidence.basis == super::model::EvidenceBasis::Inferred {
            issues.push(Issue::warning(
                "inferred_evidence",
                path.clone(),
                "the evidence was inferred by a model or service, not read from the document",
            ));
        }
        if let Some(TypedValue::Quantity { unit, .. }) = &evidence.value
            && unit.trim().is_empty()
        {
            issues.push(Issue::error(
                "missing_unit",
                path,
                "a quantity without a unit",
            ));
        }
    }

    // Objects: the same name twice is two targets a robot cannot tell apart.
    for object in &card.objects {
        refer(
            &mut issues,
            format!("objects.{}", object.object_id),
            &object.evidence,
        );
    }
    let mut by_label: BTreeMap<(String, String), Vec<&str>> = BTreeMap::new();
    let mut by_tag: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for object in &card.objects {
        by_label
            .entry((normalized(&object.kind), normalized(&object.label)))
            .or_default()
            .push(&object.object_id);
        if let Some(tag) = &object.equipment_tag {
            by_tag
                .entry(normalized(tag))
                .or_default()
                .push(&object.object_id);
        }
    }
    for ((_, label), ids) in by_label.iter().filter(|(_, ids)| ids.len() > 1) {
        issues.push(Issue::error(
            "duplicate_object",
            format!("objects.{}", ids.join(",")),
            format!(
                "{} objects are named {label:?}: {}",
                ids.len(),
                ids.join(", ")
            ),
        ));
    }
    for (tag, ids) in by_tag.iter().filter(|(_, ids)| ids.len() > 1) {
        issues.push(Issue::error(
            "duplicate_object",
            format!("objects.{}", ids.join(",")),
            format!(
                "{} objects carry the tag {tag:?}: {}",
                ids.len(),
                ids.join(", ")
            ),
        ));
    }
    for location in &card.locations {
        refer(
            &mut issues,
            format!("locations.{}", location.location_id),
            &location.evidence,
        );
    }

    let check_refs = |issues: &mut Vec<Issue>, path: &str, check: &Check| match check {
        Check::ObjectAt { object, location } => {
            if !object_ids.contains(object.as_str()) {
                issues.push(Issue::error(
                    "undefined_object",
                    path.to_string(),
                    format!("no object {object} is defined (a missing part)"),
                ));
            }
            if !location_ids.contains(location.as_str()) {
                issues.push(Issue::error(
                    "undefined_location",
                    path.to_string(),
                    format!("no location {location} is defined"),
                ));
            }
        }
        Check::LocationsEmpty { locations } => {
            for location in locations {
                if !location_ids.contains(location.as_str()) {
                    issues.push(Issue::error(
                        "undefined_location",
                        path.to_string(),
                        format!("no location {location} is defined"),
                    ));
                }
            }
        }
        Check::Quantity { unit, .. } => {
            if crate::sdk::recipe::units::find(unit).is_none() {
                issues.push(Issue::error(
                    "unknown_unit",
                    path.to_string(),
                    format!("{unit} is not a unit this version knows"),
                ));
            }
        }
        Check::HoldReleased { hold } => {
            if !hold_ids.contains(hold.as_str()) {
                issues.push(Issue::error(
                    "undefined_hold",
                    path.to_string(),
                    format!("no safety hold {hold} is defined"),
                ));
            }
        }
    };
    for condition in &card.preconditions {
        let path = format!("preconditions.{}", condition.condition_id);
        refer(&mut issues, path.clone(), &condition.evidence);
        check_refs(&mut issues, &path, &condition.check);
    }
    for hold in &card.safety_holds {
        refer(
            &mut issues,
            format!("safetyHolds.{}", hold.hold_id),
            &hold.evidence,
        );
        if hold.release_role.trim().is_empty() {
            issues.push(Issue::error(
                "no_release_role",
                format!("safetyHolds.{}", hold.hold_id),
                "nobody may release the hold",
            ));
        }
    }

    let mut needed: BTreeSet<String> = BTreeSet::new();
    for step in &card.steps {
        let path = format!("steps.{}", step.step_id);
        refer(&mut issues, path.clone(), &step.evidence);
        if step.evidence.is_empty() {
            issues.push(Issue::warning(
                "step_without_evidence",
                path.clone(),
                "the step rests on no evidence from a document",
            ));
        }
        match &step.object {
            Some(object) if !object_ids.contains(object.as_str()) => issues.push(Issue::error(
                "undefined_object",
                path.clone(),
                format!("no object {object} is defined (a missing part)"),
            )),
            None if step.action.needs_object() => issues.push(Issue::error(
                "missing_object",
                path.clone(),
                format!("a {} step names no object", step.action.name()),
            )),
            _ => {}
        }
        match &step.destination {
            Some(location) if !location_ids.contains(location.as_str()) => {
                issues.push(Issue::error(
                    "undefined_location",
                    path.clone(),
                    format!("no location {location} is defined"),
                ));
            }
            None if step.action.needs_destination() => issues.push(Issue::error(
                "missing_destination",
                path.clone(),
                format!("a {} step names no destination", step.action.name()),
            )),
            _ => {}
        }
        for id in &step.after {
            if !step_ids.contains(id.as_str()) {
                issues.push(Issue::error(
                    "undefined_step",
                    path.clone(),
                    format!("no step {id} is defined"),
                ));
            }
        }
        for id in &step.preconditions {
            if !condition_ids.contains(id.as_str()) {
                issues.push(Issue::error(
                    "undefined_precondition",
                    path.clone(),
                    format!("no precondition {id} is defined"),
                ));
            }
        }
        for id in &step.holds {
            if !hold_ids.contains(id.as_str()) {
                issues.push(Issue::error(
                    "undefined_hold",
                    path.clone(),
                    format!("no safety hold {id} is defined"),
                ));
            }
        }
        for (name, parameter) in &step.parameters {
            let here = format!("{path}.parameters.{name}");
            if let Some(id) = &parameter.evidence {
                refer(&mut issues, here.clone(), std::slice::from_ref(id));
            }
            match (
                &parameter.value,
                parameter
                    .evidence
                    .as_deref()
                    .and_then(|id| card.evidence(id)),
            ) {
                (None, _) => issues.push(Issue::error(
                    "missing_value",
                    here,
                    "the parameter has no value",
                )),
                (Some(value), Some(evidence)) if evidence.value.as_ref() != Some(value) => {
                    issues.push(Issue::error(
                        "parameter_mismatch",
                        here,
                        format!(
                            "the parameter is {}, its evidence reads {}",
                            value.display(),
                            evidence.display()
                        ),
                    ));
                }
                (Some(TypedValue::Quantity { unit, .. }), _) if unit.trim().is_empty() => {
                    issues.push(Issue::error(
                        "missing_unit",
                        here,
                        "a quantity without a unit",
                    ));
                }
                _ => {}
            }
        }
        for result in &step.expected {
            check_refs(
                &mut issues,
                &format!("{path}.expected.{}", result.result_id),
                &result.check,
            );
        }
        needed.extend(step.capabilities());
    }

    // Capabilities.
    let declared: BTreeSet<String> = card.required_capabilities.iter().cloned().collect();
    for capability in needed.difference(&declared) {
        issues.push(Issue::error(
            "capability_not_declared",
            "requiredCapabilities",
            format!("a step needs {capability}, which requiredCapabilities does not list"),
        ));
    }
    for capability in declared.difference(&needed) {
        issues.push(Issue::warning(
            "capability_not_used",
            "requiredCapabilities",
            format!("no step needs {capability}"),
        ));
    }

    // Order, then goals.
    match order(card) {
        Ok(order) => issues.extend(goal_conflicts(card, &order)),
        Err(cycle) => issues.push(Issue::error(
            "dependency_cycle",
            "steps",
            format!(
                "the steps {} wait for each other; no order runs them",
                cycle.join(", ")
            ),
        )),
    }

    if card.review.status == ReviewState::Approved
        && card.review.approved_digest.as_deref() != Some(card.digest().as_str())
    {
        issues.push(Issue::warning(
            "approval_outdated",
            "review",
            "the card changed after it was approved; the approval does not hold",
        ));
    }
    issues
}

/// The steps in an order that respects `after`, ties broken by their order
/// in the card. The steps left in a cycle when there is none.
///
/// # Errors
///
/// The ids of the steps in or behind a cycle.
pub fn order(card: &WorkCard) -> Result<Vec<usize>, Vec<String>> {
    let position: HashMap<&str, usize> = card
        .steps
        .iter()
        .enumerate()
        .map(|(n, step)| (step.step_id.as_str(), n))
        .collect();
    let mut waiting: Vec<usize> = card
        .steps
        .iter()
        .map(|step| {
            step.after
                .iter()
                .filter(|id| position.contains_key(id.as_str()))
                .count()
        })
        .collect();
    let mut done = vec![false; card.steps.len()];
    let mut order = Vec::new();
    while order.len() < card.steps.len() {
        let Some(next) = (0..card.steps.len()).find(|&n| !done[n] && waiting[n] == 0) else {
            let left = (0..card.steps.len())
                .filter(|&n| !done[n])
                .map(|n| card.steps[n].step_id.clone())
                .collect();
            return Err(left);
        };
        done[next] = true;
        order.push(next);
        let id = card.steps[next].step_id.as_str();
        for (n, step) in card.steps.iter().enumerate() {
            if !done[n] {
                waiting[n] -= step.after.iter().filter(|after| *after == id).count();
            }
        }
    }
    Ok(order)
}

/// For every step, the steps it waits for directly or not.
fn ancestors(card: &WorkCard) -> Vec<BTreeSet<usize>> {
    let position: HashMap<&str, usize> = card
        .steps
        .iter()
        .enumerate()
        .map(|(n, step)| (step.step_id.as_str(), n))
        .collect();
    let mut all = vec![BTreeSet::new(); card.steps.len()];
    for (n, set) in all.iter_mut().enumerate() {
        let mut stack: Vec<usize> = card.steps[n]
            .after
            .iter()
            .filter_map(|id| position.get(id.as_str()).copied())
            .collect();
        while let Some(m) = stack.pop() {
            if set.insert(m) {
                stack.extend(
                    card.steps[m]
                        .after
                        .iter()
                        .filter_map(|id| position.get(id.as_str()).copied()),
                );
            }
        }
    }
    all
}

/// Where each object was last sent among `steps`: the destinations of the
/// moves that no other of them follows.
fn last_destinations<'a>(
    card: &'a WorkCard,
    ancestors: &[BTreeSet<usize>],
    steps: &BTreeSet<usize>,
    object: &str,
) -> BTreeSet<&'a str> {
    let moves: Vec<usize> = steps
        .iter()
        .copied()
        .filter(|&n| {
            let step = &card.steps[n];
            matches!(step.action, Action::Place | Action::Move)
                && step.object.as_deref() == Some(object)
                && step.destination.is_some()
        })
        .collect();
    moves
        .iter()
        .filter(|&&n| !moves.iter().any(|&m| m != n && ancestors[m].contains(&n)))
        .filter_map(|&n| card.steps[n].destination.as_deref())
        .collect()
}

fn goal_conflicts(card: &WorkCard, _order: &[usize]) -> Vec<Issue> {
    let mut issues = Vec::new();
    let ancestors = ancestors(card);
    let all: BTreeSet<usize> = (0..card.steps.len()).collect();
    // What each expected result says must hold after its step.
    for (n, step) in card.steps.iter().enumerate() {
        let mut upto = ancestors[n].clone();
        upto.insert(n);
        for result in &step.expected {
            if let Check::ObjectAt { object, location } = &result.check {
                let sent = last_destinations(card, &ancestors, &upto, object);
                if sent.len() > 1 {
                    issues.push(Issue::error(
                        "conflicting_goal",
                        format!("steps.{}.expected.{}", step.step_id, result.result_id),
                        format!(
                            "{object} is sent to {} by steps in no fixed order",
                            sent.into_iter().collect::<Vec<_>>().join(" and ")
                        ),
                    ));
                } else if let Some(sent) = sent.first()
                    && *sent != location.as_str()
                {
                    issues.push(Issue::error(
                        "conflicting_goal",
                        format!("steps.{}.expected.{}", step.step_id, result.result_id),
                        format!("{object} is expected at {location}, but the steps before send it to {sent}"),
                    ));
                }
            }
        }
    }
    // Where everything ends up.
    let mut final_at: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for object in &card.objects {
        let sent = last_destinations(card, &ancestors, &all, &object.object_id);
        if sent.len() > 1 {
            issues.push(Issue::error(
                "conflicting_goal",
                format!("objects.{}", object.object_id),
                format!(
                    "{} is sent to {} by steps in no fixed order",
                    object.object_id,
                    sent.iter().copied().collect::<Vec<_>>().join(" and ")
                ),
            ));
        }
        for location in sent {
            final_at
                .entry(location)
                .or_default()
                .push(&object.object_id);
        }
    }
    for (location, objects) in final_at.iter().filter(|(_, objects)| objects.len() > 1) {
        issues.push(Issue::error(
            "conflicting_goal",
            format!("locations.{location}"),
            format!(
                "{} objects end in {location}: {}",
                objects.len(),
                objects.join(", ")
            ),
        ));
    }
    issues
}
