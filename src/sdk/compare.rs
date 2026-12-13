//! Comparing what several models (or people) said about the same document:
//! annotations and grounded answers matched by place, with only the
//! disagreements put in front of a person.
//!
//! Each input is an annotation sidecar ([`super::AnnotationSet`]) or a
//! grounded answer ([`super::grounding::GroundedAnswer`], verified first and
//! turned into annotations with [`super::grounding::evidence_annotations`]).
//! Every annotation is resolved on the revision at hand with
//! [`super::resolve::resolve`]; items from different inputs on the same page
//! are matched when
//!
//! - both have a text range and the ranges overlap by at least
//!   [`CompareOptions::text_overlap`] (shared characters over the characters
//!   of either, as intersection over union);
//! - otherwise, both name the same set of elements;
//! - otherwise, their boxes overlap by at least [`CompareOptions::iou`]
//!   (intersection over union).
//!
//! Matched items form a finding; a finding holds at most one item per input
//! and every two of its items match (complete linkage), so a chain of near
//! neighbours never joins two places that do not overlap. What the items
//! say (their label and value, or their comment when they carry neither) is
//! compared exactly, then after normalisation ([`normalized_statement`]),
//! and the finding is put in one of three groups:
//!
//! - `agree`: every compared input has an item and they say the same thing;
//! - `disagree`: two or more items say different things;
//! - `only_in`: some inputs have nothing there.
//!
//! Annotations that do not resolve are `unresolved`; inputs and annotations
//! made on another document, revision or rendition are not compared and are
//! set apart with the reason (re-anchor them first). Every item keeps its
//! [`super::Origin`] (provider, model, run id), so it stays clear which
//! model said what.
//!
//! Nothing is decided here. There is no majority vote: an `agree` finding is
//! not adopted and a `disagree` one is not settled. [`review_set`] and
//! [`review_commands`] put the `disagree` and `only_in` items into a
//! session's review queue as undecided proposals, where a person decides.
//! The output does not depend on the order of the inputs: inputs are sorted
//! by the SHA-256 of their JSON, and every list is sorted.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::SCHEMA_VERSION;
use super::annotation::{
    Annotation, AnnotationSet, Body, EvidenceRef, Origin, OriginType, Review, ReviewStatus, Target,
};
use super::geometry::Rect;
use super::grounding::{self, GroundedAnswer, MatchLevel, normalize::normalize_str};
use super::manifest::{DocumentManifest, ElementIndex, sha256_hex};
use super::resolve::{ResolutionStatus, resolve};
use super::selector::Selector;
use super::session::{Action, Actor, ActorKind, Command, DocumentSession};

/// The name in a report's `report` field.
pub const REPORT: &str = "document-svg/annotation-comparison";

/// `schemas/1.0/annotation-comparison.schema.json`.
pub const REPORT_SCHEMA: &str = include_str!("../../schemas/1.0/annotation-comparison.schema.json");

/// What the groups mean, as every report states it.
pub const MEANING: &str = "agree means the inputs say the same thing about the same place on this revision, not that it is right; disagree and only_in are for a person to decide. Nothing was adopted or rejected, and no majority was taken.";

/// Default box overlap (intersection over union) for two regions to be the
/// same place. On the comparison fixtures two models' boxes around the same
/// table cell or paragraph overlap by 0.6 to 0.9, and boxes around
/// neighbouring cells by 0 (they touch, not overlap).
pub const DEFAULT_IOU: f64 = 0.5;

/// Default text overlap (shared characters over the characters of either)
/// for two text ranges to be the same place. On the fixtures quotes of the
/// same words differ by a character or two of punctuation (0.7 to 1.0);
/// different phrases of one paragraph share none.
pub const DEFAULT_TEXT_OVERLAP: f64 = 0.5;

/// Thresholds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareOptions {
    /// Least box intersection over union for a region match, 0 to 1.
    pub iou: f64,
    /// Least text range intersection over union for a text match, 0 to 1.
    pub text_overlap: f64,
}

impl Default for CompareOptions {
    fn default() -> Self {
        Self {
            iou: DEFAULT_IOU,
            text_overlap: DEFAULT_TEXT_OVERLAP,
        }
    }
}

impl CompareOptions {
    /// # Errors
    ///
    /// When a threshold is not a number in `(0, 1]`.
    pub fn check(&self) -> Result<(), String> {
        for (name, value) in [("iou", self.iou), ("textOverlap", self.text_overlap)] {
            if !(value.is_finite() && value > 0.0 && value <= 1.0) {
                return Err(format!("{name} must be above 0 and at most 1, not {value}"));
            }
        }
        Ok(())
    }
}

/// One input: a name (a path, or anything that tells the person which file
/// it was) and its JSON.
#[derive(Clone, Debug, PartialEq)]
pub struct CompareInput {
    pub name: String,
    pub value: Value,
}

/// What an input is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputKind {
    /// An annotation sidecar.
    Annotations,
    /// A grounded answer, verified and turned into annotations.
    GroundedAnswer,
    /// Neither.
    Unreadable,
}

/// Why an input or an annotation was not compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetApartCode {
    /// For another document.
    WrongDocument,
    /// Made on another revision of the source.
    StaleRevision,
    /// Made on another rendition (converter version or options).
    StaleRendition,
    /// The same JSON as another input.
    Duplicate,
    /// Not an annotation sidecar or a grounded answer.
    Unreadable,
}

/// Who made the items of an input.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginRef {
    #[serde(rename = "type")]
    pub origin_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
}

impl OriginRef {
    fn of(origin: &Origin) -> Self {
        Self {
            origin_type: match origin.origin_type {
                OriginType::Manual => "manual",
                OriginType::Ai => "ai",
                OriginType::Imported => "imported",
                OriginType::Rule => "rule",
            }
            .into(),
            provider: origin.provider.clone(),
            model: origin.model.clone(),
            run_id: origin.run_id.clone(),
            author: origin.author.clone(),
        }
    }
}

/// One input as the report lists it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputSummary {
    /// Its number in the report, from 1, in the order of `sha256`.
    pub input: usize,
    pub name: String,
    /// SHA-256 of the input's JSON written compactly.
    pub sha256: String,
    pub kind: InputKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    /// Everyone who made its annotations or its answer.
    pub origins: Vec<OriginRef>,
    /// Annotations (or claims) it holds.
    pub annotations: usize,
    /// False when the whole input was set apart.
    pub compared: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_apart: Option<SetApartCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One annotation of one input, resolved on the document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub input: usize,
    /// The annotation's id in its input (for a grounded answer, the claim's
    /// evidence: `claim-evidence-1`).
    pub annotation_id: String,
    pub page_id: String,
    pub origin: Origin,
    pub body: Body,
    pub selectors: Vec<Selector>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_range: Option<[usize; 2]>,
    /// The document's own text in `textRange`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// What it says, as compared: `{"label", "value"}`, or `{"comment"}`
    /// when it carries neither.
    pub statement: Value,
}

/// How two items were matched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchMethod {
    /// Overlapping text ranges.
    Text,
    /// The same elements.
    Element,
    /// Overlapping boxes.
    Region,
}

/// Two items of a finding and how they match.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pair {
    /// Positions in the finding's `items`.
    pub items: [usize; 2],
    pub method: MatchMethod,
    /// The overlap (1 for the same elements), rounded to 4 places.
    pub score: f64,
}

/// How the statements of a finding's items compare.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatementMatch {
    /// The same JSON.
    Exact,
    /// The same after normalisation.
    Normalized,
    /// Different.
    Mismatch,
}

/// The group of a finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Agree,
    Disagree,
    OnlyIn,
}

impl Group {
    /// The JSON name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Group::Agree => "agree",
            Group::Disagree => "disagree",
            Group::OnlyIn => "only_in",
        }
    }

    fn color(self) -> &'static str {
        match self {
            Group::Agree => "#1a7f37",
            Group::Disagree => "#cf222e",
            Group::OnlyIn => "#9a6700",
        }
    }
}

/// Items of different inputs at the same place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    /// `cmp-` and 16 hex digits of the page and its items' inputs and ids.
    pub id: String,
    pub group: Group,
    pub page_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    /// How the items' statements compare; absent with one item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statement: Option<StatementMatch>,
    /// Inputs with an item here, and compared inputs without one.
    pub inputs: Vec<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<usize>,
    pub items: Vec<Item>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pairs: Vec<Pair>,
    /// The ids its items get in the review queue (`disagree` and `only_in`
    /// only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub review: Vec<String>,
}

/// An annotation or claim that was not found on the document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Unresolved {
    pub input: usize,
    pub annotation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    /// `orphaned`, `ambiguous`, `invalid` or `unsupported`; for a claim, its
    /// grounding status (`quote_not_found`, `wrong_page`, ...).
    pub status: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    pub origin: OriginRef,
}

/// An input or annotation that was not compared.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetApart {
    pub input: usize,
    /// Absent when the whole input was set apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation_id: Option<String>,
    pub code: SetApartCode,
    pub reason: String,
}

/// The document compared on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentIdentity {
    pub document_id: String,
    pub source_sha256: String,
    pub rendition_id: String,
}

/// Counts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub inputs: usize,
    /// Inputs compared (not set apart as a whole).
    pub compared: usize,
    /// Resolved items.
    pub items: usize,
    pub agree: usize,
    pub disagree: usize,
    pub only_in: usize,
    pub unresolved: usize,
    pub set_apart: usize,
    /// Items put in the review queue.
    pub review: usize,
}

/// The comparison. `schemas/1.0/annotation-comparison.schema.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComparisonReport {
    pub report: String,
    pub schema_version: String,
    pub document: DocumentIdentity,
    pub options: CompareOptions,
    pub meaning: String,
    pub inputs: Vec<InputSummary>,
    pub agree: Vec<Finding>,
    pub disagree: Vec<Finding>,
    pub only_in: Vec<Finding>,
    pub unresolved: Vec<Unresolved>,
    pub set_apart: Vec<SetApart>,
    /// Ids of the review proposals, `disagree` first.
    pub review_queue: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    pub summary: Summary,
}

impl ComparisonReport {
    /// Every finding, `disagree`, `only_in` and `agree`.
    pub fn findings(&self) -> impl Iterator<Item = &Finding> {
        self.disagree.iter().chain(&self.only_in).chain(&self.agree)
    }
}

/// An input read and sorted, before resolution.
struct Prepared {
    summary: InputSummary,
    value: Value,
}

/// Compares `inputs` on the revision `manifest` and `indexes` describe.
///
/// # Errors
///
/// When a threshold is out of range.
pub fn compare(
    inputs: &[CompareInput],
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
    options: &CompareOptions,
) -> Result<ComparisonReport, String> {
    options.check()?;
    let mut prepared: Vec<Prepared> = inputs
        .iter()
        .map(|input| {
            let bytes = serde_json::to_vec(&input.value).unwrap_or_default();
            Prepared {
                summary: InputSummary {
                    input: 0,
                    name: input.name.clone(),
                    sha256: sha256_hex(&bytes),
                    kind: kind_of(&input.value),
                    document_id: None,
                    source_sha256: None,
                    origins: Vec::new(),
                    annotations: 0,
                    compared: true,
                    set_apart: None,
                    reason: None,
                },
                value: input.value.clone(),
            }
        })
        .collect();
    prepared.sort_by(|a, b| {
        (&a.summary.sha256, &a.summary.name).cmp(&(&b.summary.sha256, &b.summary.name))
    });
    let mut set_apart = Vec::new();
    let mut unresolved = Vec::new();
    let mut items: Vec<Item> = Vec::new();
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for (position, input) in prepared.iter_mut().enumerate() {
        let number = position + 1;
        input.summary.input = number;
        if let Some(first) = seen.get(&input.summary.sha256) {
            input.summary.compared = false;
            input.summary.set_apart = Some(SetApartCode::Duplicate);
            input.summary.reason = Some(format!("the same JSON as input {first}"));
            continue;
        }
        seen.insert(input.summary.sha256.clone(), number);
        let annotations = match input.summary.kind {
            InputKind::Annotations => sidecar_annotations(input, manifest),
            InputKind::GroundedAnswer => {
                answer_annotations(input, manifest, indexes, &mut unresolved)
            }
            InputKind::Unreadable => {
                input.summary.compared = false;
                input.summary.set_apart = Some(SetApartCode::Unreadable);
                input.summary.reason = Some(
                    "neither an annotation sidecar (annotations) nor a grounded answer (claims)"
                        .into(),
                );
                None
            }
        };
        let Some(annotations) = annotations else {
            continue;
        };
        for annotation in &annotations {
            take(
                number,
                annotation,
                manifest,
                indexes,
                &mut items,
                &mut unresolved,
                &mut set_apart,
            );
        }
    }
    for input in &prepared {
        if let (Some(code), Some(reason)) = (input.summary.set_apart, &input.summary.reason) {
            set_apart.push(SetApart {
                input: input.summary.input,
                annotation_id: None,
                code,
                reason: reason.clone(),
            });
        }
    }
    let compared: Vec<usize> = prepared
        .iter()
        .filter(|input| input.summary.compared)
        .map(|input| input.summary.input)
        .collect();
    let shas: BTreeMap<usize, String> = prepared
        .iter()
        .map(|input| (input.summary.input, input.summary.sha256.clone()))
        .collect();
    let mut notes = Vec::new();
    let mut findings = Vec::new();
    if compared.len() < 2 {
        notes.push(format!(
            "{} input(s) on this revision: at least two are needed, so nothing was compared",
            compared.len()
        ));
    } else {
        let mut by_page: BTreeMap<(usize, String), Vec<Item>> = BTreeMap::new();
        for item in std::mem::take(&mut items) {
            let order = page_position(manifest, &item.page_id);
            by_page
                .entry((order, item.page_id.clone()))
                .or_default()
                .push(item);
        }
        for ((_, page_id), mut page_items) in by_page {
            page_items
                .sort_by(|a, b| (a.input, &a.annotation_id).cmp(&(b.input, &b.annotation_id)));
            findings.extend(match_page(&page_id, page_items, options, &compared, &shas));
        }
    }
    findings.sort_by(|a, b| {
        let (a_page, a_y, a_x) = finding_order(manifest, a);
        let (b_page, b_y, b_x) = finding_order(manifest, b);
        a_page
            .cmp(&b_page)
            .then(a_y.total_cmp(&b_y))
            .then(a_x.total_cmp(&b_x))
            .then(a.id.cmp(&b.id))
    });
    let mut agree = Vec::new();
    let mut disagree = Vec::new();
    let mut only_in = Vec::new();
    for finding in findings {
        match finding.group {
            Group::Agree => agree.push(finding),
            Group::Disagree => disagree.push(finding),
            Group::OnlyIn => only_in.push(finding),
        }
    }
    let review_queue: Vec<String> = disagree
        .iter()
        .chain(&only_in)
        .flat_map(|finding| finding.review.iter().cloned())
        .collect();
    unresolved.sort_by(|a: &Unresolved, b: &Unresolved| {
        (a.input, &a.annotation_id).cmp(&(b.input, &b.annotation_id))
    });
    set_apart.sort_by(|a: &SetApart, b: &SetApart| {
        (a.input, &a.annotation_id).cmp(&(b.input, &b.annotation_id))
    });
    let items_count: usize = agree
        .iter()
        .chain(&disagree)
        .chain(&only_in)
        .map(|finding| finding.items.len())
        .sum();
    let summary = Summary {
        inputs: prepared.len(),
        compared: compared.len(),
        items: items_count,
        agree: agree.len(),
        disagree: disagree.len(),
        only_in: only_in.len(),
        unresolved: unresolved.len(),
        set_apart: set_apart.len(),
        review: review_queue.len(),
    };
    Ok(ComparisonReport {
        report: REPORT.into(),
        schema_version: SCHEMA_VERSION.into(),
        document: DocumentIdentity {
            document_id: manifest.document_id.clone(),
            source_sha256: manifest.source_sha256.clone(),
            rendition_id: manifest.rendition_id.clone(),
        },
        options: *options,
        meaning: MEANING.into(),
        inputs: prepared.into_iter().map(|input| input.summary).collect(),
        agree,
        disagree,
        only_in,
        unresolved,
        set_apart,
        review_queue,
        notes,
        summary,
    })
}

fn kind_of(value: &Value) -> InputKind {
    if value["annotations"].is_array() {
        InputKind::Annotations
    } else if value["claims"].is_array() && value["document"].is_object() {
        InputKind::GroundedAnswer
    } else {
        InputKind::Unreadable
    }
}

/// The annotations of a sidecar input, or `None` when the whole sidecar is
/// set apart.
fn sidecar_annotations(
    input: &mut Prepared,
    manifest: &DocumentManifest,
) -> Option<Vec<Annotation>> {
    let set: AnnotationSet = match serde_json::from_value(input.value.clone()) {
        Ok(set) => set,
        Err(problem) => {
            input.summary.compared = false;
            input.summary.set_apart = Some(SetApartCode::Unreadable);
            input.summary.reason = Some(format!(
                "not an annotation sidecar ({problem}); validate_annotations says why"
            ));
            return None;
        }
    };
    input.summary.document_id = Some(set.document_id.clone());
    input.summary.source_sha256 = set.source_sha256.clone();
    input.summary.annotations = set.annotations.len();
    input.summary.origins = set
        .annotations
        .iter()
        .map(|annotation| OriginRef::of(&annotation.origin))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if let Some((code, reason)) = identity_problem(
        &set.document_id,
        set.source_sha256.as_deref(),
        set.rendition_id.as_deref(),
        manifest,
    ) {
        input.summary.compared = false;
        input.summary.set_apart = Some(code);
        input.summary.reason = Some(reason);
        return None;
    }
    Some(set.annotations)
}

/// Why something made for `document_id` at `source` and `rendition` cannot
/// be compared on `manifest`.
fn identity_problem(
    document_id: &str,
    source: Option<&str>,
    rendition: Option<&str>,
    manifest: &DocumentManifest,
) -> Option<(SetApartCode, String)> {
    if document_id != manifest.document_id {
        return Some((
            SetApartCode::WrongDocument,
            format!(
                "made for document {document_id}, not {}",
                manifest.document_id
            ),
        ));
    }
    if let Some(source) = source.filter(|source| *source != manifest.source_sha256) {
        return Some((
            SetApartCode::StaleRevision,
            format!(
                "made on revision {source} of the source, not {}; carry it over with docsvg annotate reanchor (reanchor_annotations) and compare again",
                manifest.source_sha256
            ),
        ));
    }
    if let Some(rendition) = rendition.filter(|rendition| *rendition != manifest.rendition_id) {
        return Some((
            SetApartCode::StaleRendition,
            format!(
                "made on rendition {rendition}, not {} (another converter version or options); carry it over with docsvg annotate reanchor and compare again",
                manifest.rendition_id
            ),
        ));
    }
    None
}

/// The evidence of a grounded answer's kept claims as annotations; the
/// claims that were not kept go to `unresolved`.
fn answer_annotations(
    input: &mut Prepared,
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
    unresolved: &mut Vec<Unresolved>,
) -> Option<Vec<Annotation>> {
    let answer: GroundedAnswer = match serde_json::from_value(input.value.clone()) {
        Ok(answer) => answer,
        Err(problem) => {
            input.summary.compared = false;
            input.summary.set_apart = Some(SetApartCode::Unreadable);
            input.summary.reason = Some(format!(
                "not a grounded answer ({problem}); verify_answer says why"
            ));
            return None;
        }
    };
    let origin = answer.origin.clone().unwrap_or_default();
    let origin_ref = OriginRef {
        origin_type: "ai".into(),
        provider: origin.provider.clone(),
        model: origin.model.clone(),
        run_id: origin.run_id.clone(),
        author: None,
    };
    input.summary.document_id = Some(answer.document.document_id.clone());
    input.summary.source_sha256 = answer.document.revision.clone();
    input.summary.annotations = answer.claims.len();
    input.summary.origins = vec![origin_ref.clone()];
    if let Some((code, reason)) = identity_problem(
        &answer.document.document_id,
        answer.document.revision.as_deref(),
        None,
        manifest,
    ) {
        input.summary.compared = false;
        input.summary.set_apart = Some(code);
        input.summary.reason = Some(reason);
        return None;
    }
    let report = grounding::verify(&answer, manifest, indexes);
    for verdict in report
        .claims
        .iter()
        .filter(|verdict| !verdict.status.is_kept())
    {
        unresolved.push(Unresolved {
            input: input.summary.input,
            annotation_id: verdict.id.clone(),
            page_id: None,
            status: verdict.status.name().into(),
            notes: verdict
                .reasons
                .iter()
                .map(|reason| reason.message.clone())
                .collect(),
            origin: origin_ref.clone(),
        });
    }
    let mut set = grounding::evidence_annotations(&answer, &report, manifest);
    for annotation in &mut set.annotations {
        // `claim-evidence-1` belongs to claim `claim`.
        let claim = answer.claims.iter().find(|claim| {
            annotation
                .id
                .strip_prefix(claim.id.as_str())
                .is_some_and(|rest| rest.starts_with("-evidence-"))
        });
        // What a claim says is its numbers with their units, or else its
        // text; the grounding status is not part of it.
        annotation.body.kind = "claim".into();
        annotation.body.label = None;
        annotation.body.value = claim.filter(|claim| !claim.values.is_empty()).map(|claim| {
            Value::Array(
                claim
                    .values
                    .iter()
                    .map(|value| json!({"value": value.value, "unit": value.unit}))
                    .collect(),
            )
        });
    }
    Some(set.annotations)
}

/// Resolves one annotation and files it as an item, unresolved or set
/// apart.
fn take(
    input: usize,
    annotation: &Annotation,
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
    items: &mut Vec<Item>,
    unresolved: &mut Vec<Unresolved>,
    set_apart: &mut Vec<SetApart>,
) {
    let target = &annotation.target;
    if let Some((code, reason)) = identity_problem(
        &target.document_id,
        target.source_sha256.as_deref(),
        target.rendition_id.as_deref(),
        manifest,
    ) {
        set_apart.push(SetApart {
            input,
            annotation_id: Some(annotation.id.clone()),
            code,
            reason,
        });
        return;
    }
    let resolution = resolve(annotation, manifest, indexes);
    if resolution.status != ResolutionStatus::Resolved {
        let mut notes = resolution.notes.clone();
        notes.extend(
            resolution
                .selectors
                .iter()
                .filter_map(|selector| selector.message.clone()),
        );
        unresolved.push(Unresolved {
            input,
            annotation_id: annotation.id.clone(),
            page_id: Some(target.page_id.clone()),
            status: status_name(resolution.status).into(),
            notes,
            origin: OriginRef::of(&annotation.origin),
        });
        return;
    }
    let first = resolution
        .selectors
        .iter()
        .find(|selector| selector.status == ResolutionStatus::Resolved);
    let text_range = first.and_then(|selector| selector.text_range);
    let text = text_range.and_then(|[start, end]| {
        indexes
            .iter()
            .find(|index| index.page_id == target.page_id)
            .map(|index| {
                index
                    .text
                    .chars()
                    .skip(start)
                    .take(end.saturating_sub(start).min(400))
                    .collect::<String>()
            })
    });
    let mut element_ids = resolution.element_ids.clone();
    element_ids.sort();
    element_ids.dedup();
    items.push(Item {
        input,
        annotation_id: annotation.id.clone(),
        page_id: target.page_id.clone(),
        origin: annotation.origin.clone(),
        body: annotation.body.clone(),
        selectors: target.selectors.clone(),
        bbox: resolution.bbox,
        element_ids,
        text_range,
        text,
        statement: statement(&annotation.body),
    });
}

fn status_name(status: ResolutionStatus) -> &'static str {
    match status {
        ResolutionStatus::Resolved => "resolved",
        ResolutionStatus::Orphaned => "orphaned",
        ResolutionStatus::Ambiguous => "ambiguous",
        ResolutionStatus::Stale => "stale",
        ResolutionStatus::Invalid => "invalid",
        ResolutionStatus::Unsupported => "unsupported",
    }
}

/// What an annotation says, as compared.
#[must_use]
pub fn statement(body: &Body) -> Value {
    if body.label.is_none() && body.value.is_none() {
        json!({"comment": body.comment.clone().unwrap_or_default()})
    } else {
        let mut map = Map::new();
        map.insert("label".into(), json!(body.label));
        map.insert("value".into(), body.value.clone().unwrap_or(Value::Null));
        Value::Object(map)
    }
}

/// `statement` after normalisation: text in Unicode NFKC with the
/// whitespace rule of [`super::grounding::normalize`], lower case, without
/// trailing punctuation; text that is a number once thousands separators
/// are removed becomes that number; numbers are rounded to nine
/// significant digits.
#[must_use]
pub fn normalized_statement(statement: &Value) -> Value {
    match statement {
        Value::String(text) => {
            let normal = normalize_str(text, MatchLevel::Nfkc).to_lowercase();
            let normal = normal
                .trim_end_matches(['.', '。', '!', '！', '?', '？', ',', '、'])
                .trim()
                .to_string();
            let digits: String = normal.chars().filter(|c| !matches!(c, ',' | '_')).collect();
            match digits.parse::<f64>() {
                Ok(number) if number.is_finite() && !digits.is_empty() => round(number),
                _ => Value::String(normal),
            }
        }
        Value::Number(number) => number.as_f64().map_or(Value::Null, round),
        Value::Array(values) => Value::Array(values.iter().map(normalized_statement).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), normalized_statement(value)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn round(number: f64) -> Value {
    let text = format!("{number:.8e}");
    json!(text.parse::<f64>().unwrap_or(number))
}

/// How (and how well) two items are the same place, or `None`.
fn pair_match(a: &Item, b: &Item, options: &CompareOptions) -> Option<(MatchMethod, f64)> {
    if let (Some(x), Some(y)) = (a.text_range, b.text_range) {
        let shared = x[1].min(y[1]).saturating_sub(x[0].max(y[0]));
        let union = x[1].max(y[1]) - x[0].min(y[0]);
        let overlap = if union == 0 {
            if x == y { 1.0 } else { 0.0 }
        } else {
            shared as f64 / union as f64
        };
        return (overlap >= options.text_overlap).then_some((MatchMethod::Text, overlap));
    }
    if !a.element_ids.is_empty() && a.element_ids == b.element_ids {
        return Some((MatchMethod::Element, 1.0));
    }
    if let (Some(x), Some(y)) = (a.bbox, b.bbox) {
        let iou = x.iou(&y);
        if iou >= options.iou {
            return Some((MatchMethod::Region, iou));
        }
    }
    None
}

fn match_page(
    page_id: &str,
    items: Vec<Item>,
    options: &CompareOptions,
    compared: &[usize],
    shas: &BTreeMap<usize, String>,
) -> Vec<Finding> {
    let count = items.len();
    let mut matches: BTreeMap<(usize, usize), (MatchMethod, f64)> = BTreeMap::new();
    for i in 0..count {
        for j in i + 1..count {
            if items[i].input == items[j].input {
                continue;
            }
            if let Some(found) = pair_match(&items[i], &items[j], options) {
                matches.insert((i, j), found);
            }
        }
    }
    let mut edges: Vec<((usize, usize), (MatchMethod, f64))> =
        matches.iter().map(|(key, value)| (*key, *value)).collect();
    edges.sort_by(
        |(a_key, (a_method, a_score)), (b_key, (b_method, b_score))| {
            b_score
                .partial_cmp(a_score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a_method.cmp(b_method))
                .then(a_key.cmp(b_key))
        },
    );
    let mut cluster: Vec<usize> = (0..count).collect();
    let mut members: Vec<Vec<usize>> = (0..count).map(|i| vec![i]).collect();
    for ((i, j), _) in edges {
        let (a, b) = (cluster[i], cluster[j]);
        if a == b {
            continue;
        }
        let inputs_a: BTreeSet<usize> = members[a].iter().map(|&k| items[k].input).collect();
        if members[b]
            .iter()
            .any(|&k| inputs_a.contains(&items[k].input))
        {
            continue;
        }
        let all_match = members[a].iter().all(|&x| {
            members[b]
                .iter()
                .all(|&y| matches.contains_key(&(x.min(y), x.max(y))))
        });
        if !all_match {
            continue;
        }
        let (keep, gone) = (a.min(b), a.max(b));
        let moved = std::mem::take(&mut members[gone]);
        for &k in &moved {
            cluster[k] = keep;
        }
        members[keep].extend(moved);
        members[keep].sort_unstable();
    }
    let mut findings = Vec::new();
    for group_members in members.into_iter().filter(|members| !members.is_empty()) {
        let mut pairs = Vec::new();
        for (x_position, &x) in group_members.iter().enumerate() {
            for (y_position, &y) in group_members.iter().enumerate().skip(x_position + 1) {
                if let Some((method, score)) = matches.get(&(x, y)) {
                    pairs.push(Pair {
                        items: [x_position, y_position],
                        method: *method,
                        score: (score * 10_000.0).round() / 10_000.0,
                    });
                }
            }
        }
        let finding_items: Vec<Item> = group_members.iter().map(|&k| items[k].clone()).collect();
        findings.push(finding(page_id, finding_items, pairs, compared, shas));
    }
    findings
}

fn finding(
    page_id: &str,
    items: Vec<Item>,
    pairs: Vec<Pair>,
    compared: &[usize],
    shas: &BTreeMap<usize, String>,
) -> Finding {
    let inputs: Vec<usize> = items.iter().map(|item| item.input).collect();
    let missing: Vec<usize> = compared
        .iter()
        .copied()
        .filter(|input| !inputs.contains(input))
        .collect();
    let statement = (items.len() > 1).then(|| {
        let first = &items[0].statement;
        if items.iter().all(|item| item.statement == *first) {
            StatementMatch::Exact
        } else {
            let normal = normalized_statement(first);
            if items
                .iter()
                .all(|item| normalized_statement(&item.statement) == normal)
            {
                StatementMatch::Normalized
            } else {
                StatementMatch::Mismatch
            }
        }
    });
    let group = match statement {
        Some(StatementMatch::Mismatch) => Group::Disagree,
        Some(_) if missing.is_empty() => Group::Agree,
        _ => Group::OnlyIn,
    };
    let mut key = page_id.to_string();
    for item in &items {
        key.push('\n');
        key.push_str(shas.get(&item.input).map_or("", String::as_str));
        key.push(':');
        key.push_str(&item.annotation_id);
    }
    let id = format!("cmp-{}", &sha256_hex(key.as_bytes())[..16]);
    let bbox = items
        .iter()
        .filter_map(|item| item.bbox)
        .reduce(|a, b| a.union(&b));
    let review = if group == Group::Agree {
        Vec::new()
    } else {
        (1..=items.len()).map(|n| format!("{id}-{n}")).collect()
    };
    Finding {
        id,
        group,
        page_id: page_id.into(),
        bbox,
        statement,
        inputs,
        missing,
        items,
        pairs,
        review,
    }
}

fn page_position(manifest: &DocumentManifest, page_id: &str) -> usize {
    manifest
        .pages
        .iter()
        .position(|page| page.page_id == page_id)
        .unwrap_or(usize::MAX)
}

/// Page, then top, then left.
fn finding_order(manifest: &DocumentManifest, finding: &Finding) -> (usize, f64, f64) {
    let (y, x) = finding
        .bbox
        .map_or((f64::MAX, f64::MAX), |bbox| (bbox.y, bbox.x));
    (page_position(manifest, &finding.page_id), y, x)
}

/// The review queue as an annotation sidecar: one undecided proposal per
/// item of every `disagree` and `only_in` finding, with the item's selectors,
/// body and origin, `needs_review`, and, for a disagreement, `conflictsWith`
/// naming the other items of the finding. Ids are those in
/// [`Finding::review`]. `agree` findings are not in it, and nothing in it is
/// accepted or rejected.
#[must_use]
pub fn review_set(report: &ComparisonReport) -> AnnotationSet {
    let annotations: Vec<Annotation> = report
        .disagree
        .iter()
        .chain(&report.only_in)
        .flat_map(|finding| finding_annotations(report, finding, true))
        .collect();
    AnnotationSet {
        schema_version: SCHEMA_VERSION.into(),
        document_id: report.document.document_id.clone(),
        source_sha256: Some(report.document.source_sha256.clone()),
        rendition_id: Some(report.document.rendition_id.clone()),
        revision: annotations.len() as u64,
        taxonomy: None,
        annotations,
    }
}

fn finding_annotations(
    report: &ComparisonReport,
    finding: &Finding,
    review: bool,
) -> Vec<Annotation> {
    let ids: Vec<String> = (1..=finding.items.len())
        .map(|n| format!("{}-{n}", finding.id))
        .collect();
    finding
        .items
        .iter()
        .enumerate()
        .map(|(position, item)| {
            let mut origin = item.origin.clone();
            origin.evidence.push(EvidenceRef {
                kind: "comparison".into(),
                page_id: Some(item.page_id.clone()),
                element_id: None,
                text: item.text.clone(),
                note: Some(format!(
                    "{} {}: input {} annotation {}",
                    finding.group.name(),
                    finding.id,
                    item.input,
                    item.annotation_id
                )),
            });
            let mut body = item.body.clone();
            if !review {
                body.label = Some(format!(
                    "{}: {}: {}",
                    finding.group.name(),
                    who(&item.origin, item.input),
                    said(&item.statement)
                ));
            }
            Annotation {
                schema_version: SCHEMA_VERSION.into(),
                id: ids[position].clone(),
                target: Target {
                    document_id: report.document.document_id.clone(),
                    source_sha256: Some(report.document.source_sha256.clone()),
                    rendition_id: Some(report.document.rendition_id.clone()),
                    page_id: item.page_id.clone(),
                    selectors: item.selectors.clone(),
                },
                body,
                origin,
                review: Review {
                    status: ReviewStatus::NeedsReview,
                    requires_review: true,
                    history: Vec::new(),
                },
                revision: 1,
                created: None,
                modified: None,
                conflicts_with: if finding.group == Group::Disagree {
                    ids.iter()
                        .filter(|id| **id != ids[position])
                        .cloned()
                        .collect()
                } else {
                    Vec::new()
                },
                reanchored: None,
            }
        })
        .collect()
}

/// Who made an item, for a label: model, author, provider or input number.
fn who(origin: &Origin, input: usize) -> String {
    origin
        .model
        .clone()
        .or_else(|| origin.author.clone())
        .or_else(|| origin.provider.clone())
        .unwrap_or_else(|| format!("input {input}"))
}

/// A statement in a few words, for a label.
fn said(statement: &Value) -> String {
    let text = match (
        &statement["label"],
        &statement["value"],
        &statement["comment"],
    ) {
        (Value::String(label), Value::Null, _) => label.clone(),
        (Value::String(label), value, _) => format!("{label} {value}"),
        (Value::Null, value, _) if !value.is_null() => value.to_string(),
        (_, _, Value::String(comment)) => comment.clone(),
        _ => String::new(),
    };
    let mut short: String = text.chars().take(40).collect();
    if text.chars().count() > 40 {
        short.push('…');
    }
    short
}

/// `propose` commands that put [`review_set`] into `session`'s review
/// queue, one per proposal, against the session's current annotation
/// revision and display. A host applies them in order (`docsvg session
/// replay`); a person then approves or rejects each one. Proposals never
/// overwrite what a person made or decided ([`super::merge_candidates`]).
///
/// # Errors
///
/// When the session is for another document, revision or rendition than
/// the comparison.
pub fn review_commands(
    report: &ComparisonReport,
    session: &DocumentSession,
) -> Result<Vec<Command>, String> {
    if session.source.document_id != report.document.document_id
        || session.source.source_sha256 != report.document.source_sha256
        || session.display.rendition_id != report.document.rendition_id
    {
        return Err(format!(
            "the session is for {} at {} (rendition {}), the comparison for {} at {} (rendition {})",
            session.source.document_id,
            session.source.source_sha256,
            session.display.rendition_id,
            report.document.document_id,
            report.document.source_sha256,
            report.document.rendition_id
        ));
    }
    let revision = session.annotations.revision;
    Ok(review_set(report)
        .annotations
        .into_iter()
        .enumerate()
        .map(|(position, annotation)| Command {
            schema_version: SCHEMA_VERSION.into(),
            request_id: format!("compare-r{revision}-{}", annotation.id),
            session_id: session.session_id.clone(),
            document_id: session.source.document_id.clone(),
            expected_revision: Some(revision + position as u64),
            expected_display_revision: Some(session.display.display_revision.clone()),
            actor: Some(Actor {
                id: "docsvg annotate compare".into(),
                kind: ActorKind::Rule,
            }),
            at: None,
            action: Action::Propose { annotation },
        })
        .collect())
}

/// An overlay of one page with every finding's items, outlined by group:
/// `agree` green, `disagree` red, `only_in` dark yellow, all dashed (none is
/// decided), each labelled with its group, who said it and what. With
/// `page_svg`, the page is put under it ([`super::compose`]).
///
/// # Errors
///
/// When the document has no such page.
pub fn overlay(
    report: &ComparisonReport,
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
    page_id: &str,
    page_svg: Option<&[u8]>,
) -> Result<String, String> {
    let page = manifest
        .page(page_id)
        .ok_or_else(|| format!("the document has no page {page_id}"))?;
    let mut colors = BTreeMap::new();
    let mut annotations = Vec::new();
    for finding in report
        .findings()
        .filter(|finding| finding.page_id == page_id)
    {
        for annotation in finding_annotations(report, finding, false) {
            colors.insert(annotation.id.clone(), finding.group.color().to_string());
            annotations.push(annotation);
        }
    }
    let set = AnnotationSet {
        schema_version: SCHEMA_VERSION.into(),
        document_id: manifest.document_id.clone(),
        source_sha256: Some(manifest.source_sha256.clone()),
        rendition_id: Some(manifest.rendition_id.clone()),
        revision: 1,
        taxonomy: None,
        annotations,
    };
    let resolutions = super::resolve::resolve_all(&set, manifest, indexes);
    let annotations: Vec<&Annotation> = set.annotations.iter().collect();
    let options = super::overlay::OverlayOptions {
        colors,
        ..super::overlay::OverlayOptions::default()
    };
    Ok(match page_svg {
        Some(svg) => super::overlay::compose(page, svg, &annotations, &resolutions, &options),
        None => super::overlay::render_overlay(page, &annotations, &resolutions, &options),
    })
}
