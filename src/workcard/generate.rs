//! Filling a card from documents: the spec's evidence found through the
//! card's recipe (RFC #139) or in an annotation sidecar (RFC #120), each
//! recorded with its document, revision, page, selectors, quote and typed
//! value, and the values put where the spec has `{evidence-id}`.
//!
//! The same spec, recipe and documents give the same card. When a piece of
//! evidence is missing or ambiguous, nothing is generated: a card is never
//! filled with a guess.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::model::{
    CARD_KIND, CardDocument, CardReview, CardSpec, EvidenceBasis, EvidenceSource, GenerationInfo,
    RecipeBinding, SPEC_KIND, SourceEvidence, TaskInfo, WorkCard,
};
use super::validate::check_structure;
use crate::sdk::annotation::AnnotationSet;
use crate::sdk::geometry::Rect;
use crate::sdk::manifest::{DocumentManifest, ElementIndex};
use crate::sdk::recipe::run::Issue;
use crate::sdk::recipe::{
    DocumentAdapter, IndexedAdapter, PlanOptions, RecipeDefinition, RoleDocument, RunStatus,
    StepStatus, TypedValue,
};
use crate::sdk::resolve::{ResolutionStatus, resolve};
use crate::sdk::selector::{Selector, TextQuoteSelector};

/// How many characters of the page text a quote keeps on each side.
const CONTEXT_CHARS: usize = 24;

/// One document under its role, with its sidecar when the spec takes
/// evidence from annotations.
#[derive(Clone, Copy)]
pub struct SourceDocument<'a> {
    pub role: &'a str,
    pub manifest: &'a DocumentManifest,
    pub indexes: &'a [ElementIndex],
    pub annotations: Option<&'a AnnotationSet>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenerationStatus {
    /// The card was filled and is consistent; it starts as a draft.
    Generated,
    /// Some evidence is missing or ambiguous, or the documents are not of
    /// the recipe's family: no card.
    Blocked,
    /// The spec or the card filled from it is not consistent.
    Invalid,
}

impl GenerationStatus {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            GenerationStatus::Generated => "generated",
            GenerationStatus::Blocked => "blocked",
            GenerationStatus::Invalid => "invalid",
        }
    }
}

/// How one piece of evidence was found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceOutcome {
    pub evidence_id: String,
    /// `resolved`, `missing`, `ambiguous`, `unsupported`, `orphaned`,
    /// `stale` or `failed`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// What [`generate`] made.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenerationReport {
    pub status: GenerationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<WorkCard>,
    /// The recipe run the evidence came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_status: Option<RunStatus>,
    pub evidence: Vec<EvidenceOutcome>,
    pub reasons: Vec<String>,
    pub issues: Vec<Issue>,
}

impl GenerationReport {
    fn new() -> Self {
        Self {
            status: GenerationStatus::Invalid,
            card: None,
            run_id: None,
            run_status: None,
            evidence: Vec::new(),
            reasons: Vec::new(),
            issues: Vec::new(),
        }
    }

    fn refuse(mut self, status: GenerationStatus, reason: impl Into<String>) -> Self {
        self.status = status;
        self.reasons.push(reason.into());
        self
    }
}

/// The quote selector for text that starts in an element: the text, with
/// the page text around it as prefix and suffix. The text may be part of
/// the element or run on into the next ones.
fn quote_of(index: &ElementIndex, element_id: &str, exact: &str) -> TextQuoteSelector {
    let range = index
        .element(element_id)
        .and_then(|element| element.text_range);
    let chars: Vec<char> = index.text.chars().collect();
    let wanted: Vec<char> = exact.chars().collect();
    let range = range.map(|[start, end]| {
        (start..end)
            .find(|&at| !wanted.is_empty() && chars.get(at..at + wanted.len()) == Some(&wanted[..]))
            .map_or([start, end], |at| [at, at + wanted.len()])
    });
    let (prefix, suffix) = match range {
        Some([start, end]) if end <= chars.len() && start <= end => {
            let before: String = chars[start.saturating_sub(CONTEXT_CHARS)..start]
                .iter()
                .collect();
            let after: String = chars[end..(end + CONTEXT_CHARS).min(chars.len())]
                .iter()
                .collect();
            (
                Some(before).filter(|text| !text.is_empty()),
                Some(after).filter(|text| !text.is_empty()),
            )
        }
        _ => (None, None),
    };
    TextQuoteSelector {
        exact: exact.to_string(),
        prefix,
        suffix,
    }
}

struct Found {
    document: String,
    page_id: String,
    element_ids: Vec<String>,
    quote: String,
    bbox: Option<Rect>,
    value: Option<TypedValue>,
    basis: EvidenceBasis,
    source: EvidenceSource,
    annotation_ids: Vec<String>,
}

/// Fills `spec` from `documents`, reading recipe evidence with `recipe`.
#[must_use]
pub fn generate(
    spec: &CardSpec,
    recipe: Option<&RecipeDefinition>,
    documents: &[SourceDocument<'_>],
) -> GenerationReport {
    let mut report = GenerationReport::new();
    if !spec.schema_version.starts_with("1.") || spec.kind != SPEC_KIND {
        return report.refuse(
            GenerationStatus::Invalid,
            format!(
                "not a work card spec 1.x: kind {:?}, schema version {}",
                spec.kind, spec.schema_version
            ),
        );
    }
    for document in &spec.documents {
        match documents.iter().find(|given| given.role == document.role) {
            None => report.issues.push(Issue::error(
                "missing_document",
                format!("documents.{}", document.role),
                format!("no document was given for the role {}", document.role),
            )),
            Some(given) if given.manifest.document_id != document.document_id => {
                report.issues.push(Issue::error(
                    "other_document",
                    format!("documents.{}", document.role),
                    format!(
                        "the document given for {} is {}, not {}",
                        document.role, given.manifest.document_id, document.document_id
                    ),
                ));
            }
            Some(_) => {}
        }
    }
    let wants_recipe = spec.evidence.iter().any(|evidence| evidence.step.is_some());
    let recipe = match (wants_recipe, recipe) {
        (true, None) => {
            report.issues.push(Issue::error(
                "missing_recipe",
                "recipe",
                "evidence is read by recipe steps, but no recipe was given",
            ));
            None
        }
        (_, Some(recipe)) => {
            if let Some(expected) = &spec.recipe
                && (expected.recipe_id != recipe.recipe_id || expected.revision != recipe.revision)
            {
                report.issues.push(Issue::error(
                    "other_recipe",
                    "recipe",
                    format!(
                        "the spec reads with {} revision {}, the recipe given is {} revision {}",
                        expected.recipe_id, expected.revision, recipe.recipe_id, recipe.revision
                    ),
                ));
            }
            Some(recipe)
        }
        (false, None) => None,
    };
    for evidence in &spec.evidence {
        if evidence.step.is_some() == evidence.annotation.is_some() {
            report.issues.push(Issue::error(
                "evidence_source",
                format!("evidence.{}", evidence.evidence_id),
                "give either step or annotation",
            ));
        }
    }
    if report.issues.iter().any(Issue::is_error) {
        return report.refuse(
            GenerationStatus::Invalid,
            "the spec, the recipe or the documents given do not fit together",
        );
    }

    // The recipe, planned once.
    let run = recipe.map(|recipe| {
        let adapters: Vec<(&str, IndexedAdapter<'_>)> = documents
            .iter()
            .filter(|document| {
                recipe
                    .documents
                    .iter()
                    .any(|role| role.role == document.role)
            })
            .map(|document| {
                (
                    document.role,
                    IndexedAdapter::new(document.manifest, document.indexes),
                )
            })
            .collect();
        let roles: Vec<RoleDocument<'_>> = adapters
            .iter()
            .map(|(role, adapter)| RoleDocument {
                role,
                adapter: adapter as &dyn DocumentAdapter,
            })
            .collect();
        crate::sdk::recipe::plan(recipe, &roles, None, &PlanOptions::default(), None)
    });
    if let Some(run) = &run {
        report.run_id = Some(run.run_id.clone());
        report.run_status = Some(run.status);
        if matches!(
            run.status,
            RunStatus::Invalid | RunStatus::NotApplicable | RunStatus::Blocked
        ) {
            report.reasons.extend(run.reasons.iter().cloned());
        }
        if run.status == RunStatus::Undecided {
            report.issues.push(Issue::warning(
                "recipe_undecided",
                "recipe",
                "the recipe could not decide every assertion; see its run",
            ));
        }
    }

    // Each piece of evidence.
    let mut found: BTreeMap<String, Found> = BTreeMap::new();
    for evidence in &spec.evidence {
        let outcome = match (&evidence.step, &evidence.annotation, &run) {
            (Some(step), _, Some(run)) => from_step(run, step),
            (_, Some(reference), _) => from_annotation(documents, reference),
            _ => Err(("failed".into(), "no recipe run".into())),
        };
        match outcome {
            Ok(item) => {
                report.evidence.push(EvidenceOutcome {
                    evidence_id: evidence.evidence_id.clone(),
                    status: "resolved".into(),
                    reason: None,
                });
                found.insert(evidence.evidence_id.clone(), item);
            }
            Err((status, reason)) => report.evidence.push(EvidenceOutcome {
                evidence_id: evidence.evidence_id.clone(),
                status,
                reason: Some(reason),
            }),
        }
    }
    let unresolved: Vec<String> = report
        .evidence
        .iter()
        .filter(|outcome| outcome.status != "resolved")
        .map(|outcome| {
            format!(
                "{} is {}: {}",
                outcome.evidence_id,
                outcome.status,
                outcome.reason.as_deref().unwrap_or("")
            )
        })
        .collect();
    if !unresolved.is_empty()
        || run.as_ref().is_some_and(|run| {
            matches!(
                run.status,
                RunStatus::Invalid | RunStatus::NotApplicable | RunStatus::Blocked
            )
        })
    {
        report.reasons.extend(unresolved);
        return report.refuse(
            GenerationStatus::Blocked,
            "nothing was generated: every piece of evidence must resolve to one place",
        );
    }

    // The documents and the evidence records.
    let mut card_documents = Vec::new();
    for document in &spec.documents {
        let Some(given) = documents.iter().find(|given| given.role == document.role) else {
            continue;
        };
        card_documents.push(CardDocument {
            role: document.role.clone(),
            document_id: given.manifest.document_id.clone(),
            source_sha256: given.manifest.source_sha256.clone(),
            rendition_id: given.manifest.rendition_id.clone(),
            display_revision: crate::sdk::session::display_revision(given.manifest, given.indexes)
                .ok(),
            source_format: given.manifest.source_format.clone(),
            source_name: Some(given.manifest.source_name.clone()),
            title: document.title.clone(),
        });
    }
    let mut evidence = Vec::new();
    for spec_evidence in &spec.evidence {
        let Some(item) = found.remove(&spec_evidence.evidence_id) else {
            continue;
        };
        let Some(document) = card_documents
            .iter()
            .find(|document| document.role == item.document)
        else {
            report.issues.push(Issue::error(
                "undefined_document",
                format!("evidence.{}", spec_evidence.evidence_id),
                format!(
                    "the evidence is in the {} document, which the spec does not list",
                    item.document
                ),
            ));
            continue;
        };
        let Some(given) = documents.iter().find(|given| given.role == item.document) else {
            continue;
        };
        let index = given
            .indexes
            .iter()
            .find(|index| index.page_id == item.page_id);
        let mut selectors = Vec::new();
        if let [only] = item.element_ids.as_slice() {
            selectors.push(Selector::element(only.clone()));
        }
        selectors.push(Selector::TextQuote(
            match (index, item.element_ids.first()) {
                (Some(index), Some(first)) => quote_of(index, first, &item.quote),
                _ => TextQuoteSelector {
                    exact: item.quote.clone(),
                    prefix: None,
                    suffix: None,
                },
            },
        ));
        evidence.push(SourceEvidence {
            evidence_id: spec_evidence.evidence_id.clone(),
            document: item.document.clone(),
            document_id: document.document_id.clone(),
            source_sha256: document.source_sha256.clone(),
            rendition_id: document.rendition_id.clone(),
            display_revision: document.display_revision.clone(),
            page_number: index.map_or(1, |index| index.page_number),
            page_id: item.page_id,
            selectors,
            annotation_ids: item.annotation_ids,
            quote: item.quote,
            value: item.value,
            bbox: item
                .bbox
                .or_else(|| {
                    index
                        .zip(item.element_ids.first())
                        .and_then(|(index, first)| index.element(first))
                        .and_then(|element| element.bbox)
                })
                .map(rounded),
            basis: item.basis,
            source: item.source,
        });
    }

    // Values into the placeholders.
    let values: BTreeMap<&str, (String, Option<TypedValue>)> = evidence
        .iter()
        .map(|item| {
            (
                item.evidence_id.as_str(),
                (item.display(), item.value.clone()),
            )
        })
        .collect();
    let mut unknown = Vec::new();
    let mut fill = |value: Value, path: &str| -> Value {
        let mut value = value;
        substitute(&mut value, &values, path, &mut unknown);
        value
    };
    let objects = fill(to_json(&spec.objects), "objects");
    let locations = fill(to_json(&spec.locations), "locations");
    let preconditions = fill(to_json(&spec.preconditions), "preconditions");
    let holds = fill(to_json(&spec.safety_holds), "safetyHolds");
    let mut steps = fill(to_json(&spec.steps), "steps");
    if let Value::Array(list) = &mut steps {
        for step in list {
            if let Some(Value::Object(parameters)) = step.get_mut("parameters") {
                for parameter in parameters.values_mut() {
                    if parameter.get("value").is_none()
                        && let Some(id) = parameter.get("evidence").and_then(Value::as_str)
                        && let Some((display, value)) = values.get(id)
                    {
                        let value = value.clone().unwrap_or(TypedValue::String {
                            value: display.clone(),
                        });
                        parameter["value"] = to_json(&value);
                    }
                }
            }
        }
    }
    for path in unknown {
        report.issues.push(Issue::error(
            "unknown_placeholder",
            path.0,
            format!("{{{}}} names no evidence", path.1),
        ));
    }
    let parsed = (|| -> Result<WorkCard, serde_json::Error> {
        let steps: Vec<super::model::WorkStep> = serde_json::from_value(steps)?;
        let mut required: Vec<String> = steps
            .iter()
            .flat_map(super::model::WorkStep::capabilities)
            .collect();
        required.sort();
        required.dedup();
        Ok(WorkCard {
            schema_version: crate::sdk::SCHEMA_VERSION.into(),
            kind: CARD_KIND.into(),
            card_id: spec.card_id.clone(),
            revision: spec.revision,
            title: spec.title.clone(),
            description: spec.description.clone(),
            task: TaskInfo {
                description: spec
                    .description
                    .clone()
                    .unwrap_or_else(|| spec.title.clone()),
                recipe: recipe.map(|recipe| RecipeBinding {
                    recipe_id: recipe.recipe_id.clone(),
                    revision: recipe.revision,
                    digest: Some(recipe.digest()),
                    run_id: report.run_id.clone(),
                }),
            },
            documents: card_documents,
            evidence,
            objects: serde_json::from_value(objects)?,
            locations: serde_json::from_value(locations)?,
            preconditions: serde_json::from_value(preconditions)?,
            safety_holds: serde_json::from_value(holds)?,
            steps,
            required_capabilities: required,
            review: CardReview::default(),
            sign_off: Vec::new(),
            generation: Some(GenerationInfo {
                engine: "document-svg".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                spec_digest: spec.digest(),
            }),
            extensions: spec.extensions.clone(),
        })
    })();
    let card = match parsed {
        Ok(card) => card,
        Err(problem) => {
            report.issues.push(Issue::error(
                "invalid_card",
                "",
                format!("the filled card does not parse: {problem}"),
            ));
            return report.refuse(GenerationStatus::Invalid, "the filled card does not parse");
        }
    };
    report.issues.extend(check_structure(&card));
    report.status = if report.issues.iter().any(Issue::is_error) {
        report
            .reasons
            .push("the filled card is not consistent; see the issues".into());
        GenerationStatus::Invalid
    } else {
        GenerationStatus::Generated
    };
    report.card = Some(card);
    report
}

/// A box to a thousandth of a point: short numbers read back from JSON as
/// the same numbers, so the card's digest survives a round trip.
fn rounded(rect: Rect) -> Rect {
    let round = |value: f64| (value * 1000.0).round() / 1000.0 + 0.0;
    Rect {
        x: round(rect.x),
        y: round(rect.y),
        width: round(rect.width),
        height: round(rect.height),
    }
}

fn to_json(value: &impl Serialize) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

/// Replaces `{id}` in every string with the evidence's value; names that
/// are not evidence are collected in `unknown`.
fn substitute(
    value: &mut Value,
    values: &BTreeMap<&str, (String, Option<TypedValue>)>,
    path: &str,
    unknown: &mut Vec<(String, String)>,
) {
    match value {
        Value::String(text) => {
            let mut out = String::new();
            let mut rest = text.as_str();
            while let Some(start) = rest.find('{') {
                let Some(length) = rest[start + 1..].find('}') else {
                    break;
                };
                let name = &rest[start + 1..start + 1 + length];
                out.push_str(&rest[..start]);
                let is_name = !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
                match values.get(name) {
                    Some((display, _)) => out.push_str(display),
                    None => {
                        if is_name {
                            unknown.push((path.to_string(), name.to_string()));
                        }
                        out.push_str(&rest[start..=start + 1 + length]);
                    }
                }
                rest = &rest[start + 2 + length..];
            }
            out.push_str(rest);
            *text = out;
        }
        Value::Array(items) => {
            for (n, item) in items.iter_mut().enumerate() {
                substitute(item, values, &format!("{path}.{n}"), unknown);
            }
        }
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                substitute(item, values, &format!("{path}.{key}"), unknown);
            }
        }
        _ => {}
    }
}

fn from_step(run: &crate::sdk::recipe::RecipeRun, step: &str) -> Result<Found, (String, String)> {
    let Some(record) = run.step(step) else {
        return Err((
            "failed".into(),
            format!("the recipe has no step {step} that ran"),
        ));
    };
    if record.status != StepStatus::Ok {
        let reason = record
            .reason
            .clone()
            .or_else(|| run.target(step).and_then(|target| target.reason.clone()))
            .unwrap_or_default();
        return Err((record.status.name().into(), reason));
    }
    let target = run.target(step);
    let Some(first) = record.evidence.first() else {
        return Err((
            "failed".into(),
            format!("{step} rests on no element of a document"),
        ));
    };
    Ok(Found {
        document: first.document.clone(),
        page_id: first.page_id.clone(),
        element_ids: vec![first.element_id.clone()],
        quote: first.text.clone(),
        bbox: target
            .filter(|target| target.element_id.as_deref() == Some(first.element_id.as_str()))
            .and_then(|target| target.bbox),
        value: record
            .value
            .clone()
            .filter(|value| !matches!(value, TypedValue::Outcome { .. })),
        basis: if record.inferred {
            EvidenceBasis::Inferred
        } else {
            EvidenceBasis::Document
        },
        source: EvidenceSource::RecipeStep {
            step: step.to_string(),
            via: target
                .map(|target| target.via.clone())
                .filter(|via| !via.is_empty()),
        },
        annotation_ids: Vec::new(),
    })
}

fn from_annotation(
    documents: &[SourceDocument<'_>],
    reference: &super::model::AnnotationRef,
) -> Result<Found, (String, String)> {
    let Some(document) = documents
        .iter()
        .find(|document| document.role == reference.document)
    else {
        return Err((
            "failed".into(),
            format!("no {} document was given", reference.document),
        ));
    };
    let Some(set) = document.annotations else {
        return Err((
            "failed".into(),
            format!(
                "no sidecar was given for the {} document",
                reference.document
            ),
        ));
    };
    let Some(annotation) = set.get(&reference.annotation_id) else {
        return Err((
            "missing".into(),
            format!("the sidecar has no annotation {}", reference.annotation_id),
        ));
    };
    let resolution = resolve(annotation, document.manifest, document.indexes);
    if resolution.status != ResolutionStatus::Resolved {
        let status = match resolution.status {
            ResolutionStatus::Ambiguous => "ambiguous",
            ResolutionStatus::Stale => "stale",
            _ => "orphaned",
        };
        return Err((status.into(), resolution.notes.join("; ")));
    }
    let index = document
        .indexes
        .iter()
        .find(|index| index.page_id == resolution.page_id);
    let quote = annotation
        .target
        .selectors
        .iter()
        .find_map(|selector| match selector {
            Selector::TextQuote(quote) => Some(quote.exact.clone()),
            _ => None,
        })
        .or_else(|| {
            index.map(|index| {
                resolution
                    .element_ids
                    .iter()
                    .filter_map(|id| index.element(id))
                    .filter_map(|element| element.text.as_deref())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
        })
        .unwrap_or_default();
    Ok(Found {
        document: reference.document.clone(),
        page_id: resolution.page_id.clone(),
        element_ids: resolution.element_ids.clone(),
        quote,
        bbox: resolution.bbox,
        value: None,
        basis: EvidenceBasis::Document,
        source: EvidenceSource::Annotation {
            annotation_id: reference.annotation_id.clone(),
        },
        annotation_ids: vec![reference.annotation_id.clone()],
    })
}
