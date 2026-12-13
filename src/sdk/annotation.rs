//! The annotation contract: one shape for annotations a person draws, a
//! model proposes and a re-run proposes again, and the sidecar that holds
//! them beside a document.
//!
//! Who made an annotation is its [`Origin`]; where it stands in review is
//! its [`Review`]. A model's confidence is kept as given and is `null` when
//! the model gave none: it is not a probability unless the provider says
//! so. [`merge_candidates`] adds a run's proposals without ever overwriting
//! what a person made or decided; a disagreement is kept as a conflicting
//! candidate for a person to settle.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::SCHEMA_VERSION;
use super::geometry::{CoordinateSpace, space_to_page};
use super::manifest::{DocumentManifest, ElementIndex};
use super::selector::Selector;

/// What an annotation is about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub document_id: String,
    /// The source revision the selectors were made on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    /// The rendition (converter version and options) its page geometry and
    /// element ids come from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendition_id: Option<String>,
    pub page_id: String,
    /// Alternatives for the same target, in order of preference.
    pub selectors: Vec<Selector>,
}

/// A label taxonomy and its version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Taxonomy {
    pub name: String,
    pub version: String,
    /// The labels it allows. When given, a label outside it is a warning.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
}

/// What the annotation says.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Body {
    /// `comment`, `label`, `correction`, `question`, `highlight`, or a
    /// client's own kind.
    #[serde(default = "comment")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// Structured data, such as a corrected value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taxonomy: Option<Taxonomy>,
}

fn comment() -> String {
    "comment".into()
}

/// Who or what made an annotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OriginType {
    /// A person drew or wrote it.
    Manual,
    /// A model proposed it.
    Ai,
    /// It came from another tool or file.
    Imported,
    /// A deterministic rule produced it.
    Rule,
}

/// The evidence kind for a stretch of a recording (audio or video): the
/// recording's SHA-256 and the seconds it covers. The recording itself is
/// never put in a sidecar.
pub const MEDIA_TIME_RANGE: &str = "media_time_range";

/// Something the annotation rests on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceRef {
    /// `element`, `text`, `region`, `source`, [`MEDIA_TIME_RANGE`] or a
    /// client's own kind.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// For [`MEDIA_TIME_RANGE`]: the SHA-256 of the recording, 64 lower-case
    /// hex digits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_sha256: Option<String>,
    /// For [`MEDIA_TIME_RANGE`]: seconds from the start of the recording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_seconds: Option<f64>,
    /// For [`MEDIA_TIME_RANGE`]: seconds from the start of the recording,
    /// after `startSeconds`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_seconds: Option<f64>,
}

/// Provenance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Origin {
    #[serde(rename = "type")]
    pub origin_type: OriginType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// The run this proposal replaced, when a re-run updated it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rerun_of: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_version: Option<String>,
    /// As the producer gave it, or `null`. Not a probability unless the
    /// producer says it is one.
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<EvidenceRef>,
}

impl Origin {
    /// A person's annotation.
    #[must_use]
    pub fn manual(author: impl Into<String>) -> Self {
        Self {
            origin_type: OriginType::Manual,
            author: Some(author.into()),
            provider: None,
            model: None,
            run_id: None,
            rerun_of: None,
            prompt_version: None,
            confidence: None,
            evidence: Vec::new(),
        }
    }

    /// A model's proposal from run `run_id`.
    #[must_use]
    pub fn ai(
        provider: impl Into<String>,
        model: impl Into<String>,
        run_id: impl Into<String>,
    ) -> Self {
        Self {
            origin_type: OriginType::Ai,
            author: None,
            provider: Some(provider.into()),
            model: Some(model.into()),
            run_id: Some(run_id.into()),
            rerun_of: None,
            prompt_version: None,
            confidence: None,
            evidence: Vec::new(),
        }
    }
}

/// Where an annotation stands in review.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    /// Made, not yet looked at.
    Proposed,
    /// Flagged for a person.
    NeedsReview,
    /// A person agreed.
    Accepted,
    /// A person changed it and agreed with the change.
    Corrected,
    /// A person rejected it.
    Rejected,
}

impl ReviewStatus {
    /// True when a person has decided: accepted, corrected or rejected.
    #[must_use]
    pub fn is_decided(self) -> bool {
        matches!(
            self,
            ReviewStatus::Accepted | ReviewStatus::Corrected | ReviewStatus::Rejected
        )
    }
}

/// One step of review.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewEvent {
    pub status: ReviewStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    pub status: ReviewStatus,
    #[serde(default)]
    pub requires_review: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<ReviewEvent>,
}

/// What a re-anchoring did to an annotation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReanchorRecord {
    pub from_rendition_id: Option<String>,
    pub from_page_id: String,
    pub method: String,
}

/// One annotation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Annotation {
    pub schema_version: String,
    pub id: String,
    pub target: Target,
    #[serde(default)]
    pub body: Body,
    pub origin: Origin,
    pub review: Review,
    /// Starts at 1 and grows with every change.
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
    /// Annotations this one disagrees with; set by [`merge_candidates`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts_with: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reanchored: Option<ReanchorRecord>,
}

impl Annotation {
    /// True when a person made it or has decided on it: re-runs leave it
    /// alone.
    #[must_use]
    pub fn is_human_owned(&self) -> bool {
        matches!(
            self.origin.origin_type,
            OriginType::Manual | OriginType::Imported
        ) || self.review.status.is_decided()
    }
}

/// The sidecar: every annotation of one document, with a revision that
/// changes with every write.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationSet {
    pub schema_version: String,
    pub document_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendition_id: Option<String>,
    #[serde(default)]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taxonomy: Option<Taxonomy>,
    pub annotations: Vec<Annotation>,
}

/// A write refused because the sidecar changed since the caller read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevisionConflict {
    pub expected: u64,
    pub actual: u64,
}

impl std::fmt::Display for RevisionConflict {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "the annotation set is at revision {}, not {}; read it again and retry",
            self.actual, self.expected
        )
    }
}

impl std::error::Error for RevisionConflict {}

impl AnnotationSet {
    /// An empty sidecar for a document.
    #[must_use]
    pub fn new(manifest: &DocumentManifest) -> Self {
        Self {
            schema_version: SCHEMA_VERSION.into(),
            document_id: manifest.document_id.clone(),
            source_sha256: Some(manifest.source_sha256.clone()),
            rendition_id: Some(manifest.rendition_id.clone()),
            revision: 0,
            taxonomy: None,
            annotations: Vec::new(),
        }
    }

    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Annotation> {
        self.annotations
            .iter()
            .find(|annotation| annotation.id == id)
    }

    /// Adds `annotation`, or replaces the one with its id, if the set is
    /// still at `expected_revision`. A replaced annotation's revision goes
    /// up by one.
    ///
    /// # Errors
    ///
    /// When the set has moved on since `expected_revision`.
    pub fn upsert(
        &mut self,
        mut annotation: Annotation,
        expected_revision: u64,
    ) -> Result<(), RevisionConflict> {
        self.check(expected_revision)?;
        match self
            .annotations
            .iter_mut()
            .find(|existing| existing.id == annotation.id)
        {
            Some(existing) => {
                annotation.revision = existing.revision + 1;
                *existing = annotation;
            }
            None => {
                annotation.revision = annotation.revision.max(1);
                self.annotations.push(annotation);
            }
        }
        self.revision += 1;
        Ok(())
    }

    /// Removes the annotation with `id`, if the set is still at
    /// `expected_revision`. Returns what was removed.
    ///
    /// # Errors
    ///
    /// When the set has moved on since `expected_revision`.
    pub fn remove(
        &mut self,
        id: &str,
        expected_revision: u64,
    ) -> Result<Option<Annotation>, RevisionConflict> {
        self.check(expected_revision)?;
        let position = self
            .annotations
            .iter()
            .position(|annotation| annotation.id == id);
        let removed = position.map(|position| self.annotations.remove(position));
        if removed.is_some() {
            self.revision += 1;
        }
        Ok(removed)
    }

    fn check(&self, expected: u64) -> Result<(), RevisionConflict> {
        if self.revision == expected {
            Ok(())
        } else {
            Err(RevisionConflict {
                expected,
                actual: self.revision,
            })
        }
    }
}

/// What [`merge_candidates`] did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeReport {
    /// New proposals added.
    pub added: Vec<String>,
    /// Earlier undecided proposals replaced by this run's version.
    pub updated: Vec<String>,
    /// Annotations a person made or decided on, left as they were.
    pub kept: Vec<String>,
    /// Proposals that disagree with a person's annotation, added beside it
    /// as `<id>~<run>` with `conflictsWith` set.
    pub conflicts: Vec<String>,
    /// Earlier undecided proposals this run did not repeat. They are kept;
    /// a client may retire them.
    pub not_repeated: Vec<String>,
}

/// Adds a model's or rule's proposals from one run to `set`.
///
/// A proposal whose id is new is added. One whose id belongs to an
/// undecided proposal replaces it (`rerunOf` records the earlier run). One
/// whose id belongs to an annotation a person made or decided on never
/// replaces it: when it says something different it is added beside it as
/// a conflicting candidate, and otherwise dropped. The set's revision goes
/// up once.
///
/// # Errors
///
/// When the set has moved on since `expected_revision`.
pub fn merge_candidates(
    set: &mut AnnotationSet,
    candidates: Vec<Annotation>,
    expected_revision: u64,
) -> Result<MergeReport, RevisionConflict> {
    set.check(expected_revision)?;
    let mut report = MergeReport::default();
    let mut seen = HashSet::new();
    let mut previous_runs = HashSet::new();
    for mut candidate in candidates {
        seen.insert(candidate.id.clone());
        let run = candidate
            .origin
            .run_id
            .clone()
            .unwrap_or_else(|| "run".into());
        match set
            .annotations
            .iter()
            .position(|existing| existing.id == candidate.id)
        {
            None => {
                candidate.revision = candidate.revision.max(1);
                report.added.push(candidate.id.clone());
                set.annotations.push(candidate);
            }
            Some(position) if set.annotations[position].is_human_owned() => {
                let existing = &set.annotations[position];
                let differs = existing.target.selectors != candidate.target.selectors
                    || existing.body != candidate.body;
                report.kept.push(existing.id.clone());
                if differs {
                    let conflict_id = format!("{}~{run}", candidate.id);
                    candidate.conflicts_with = vec![existing.id.clone()];
                    candidate.id = conflict_id.clone();
                    candidate.review.status = ReviewStatus::NeedsReview;
                    candidate.review.requires_review = true;
                    candidate.revision = 1;
                    match set
                        .annotations
                        .iter_mut()
                        .find(|other| other.id == conflict_id)
                    {
                        Some(other) => *other = candidate,
                        None => set.annotations.push(candidate),
                    }
                    report.conflicts.push(conflict_id);
                }
            }
            Some(position) => {
                let existing = &mut set.annotations[position];
                if let Some(previous) = &existing.origin.run_id {
                    previous_runs.insert(previous.clone());
                }
                candidate.origin.rerun_of = existing.origin.run_id.clone();
                candidate.revision = existing.revision + 1;
                candidate.created = existing.created.clone().or(candidate.created);
                report.updated.push(candidate.id.clone());
                *existing = candidate;
            }
        }
    }
    for annotation in &set.annotations {
        if !seen.contains(&annotation.id)
            && !annotation.is_human_owned()
            && annotation.conflicts_with.is_empty()
            && matches!(
                annotation.origin.origin_type,
                OriginType::Ai | OriginType::Rule
            )
        {
            report.not_repeated.push(annotation.id.clone());
        }
    }
    set.revision += 1;
    Ok(report)
}

/// How bad a validation issue is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

/// One validation finding.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationIssue {
    pub severity: Severity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation_id: Option<String>,
    /// Where in the JSON, such as `annotations[2].target.selectors[0]`.
    pub path: String,
    pub message: String,
}

/// The outcome of [`validate`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationReport {
    /// No errors (warnings allowed).
    pub valid: bool,
    pub annotations: usize,
    pub errors: usize,
    pub warnings: usize,
    pub issues: Vec<ValidationIssue>,
}

struct Findings {
    issues: Vec<ValidationIssue>,
}

impl Findings {
    fn push(
        &mut self,
        severity: Severity,
        id: Option<&str>,
        path: String,
        message: impl Into<String>,
    ) {
        self.issues.push(ValidationIssue {
            severity,
            annotation_id: id.map(String::from),
            path,
            message: message.into(),
        });
    }
}

/// Validates an annotation sidecar given as JSON, annotation by annotation,
/// so one malformed annotation does not hide the others. With a manifest
/// and element indexes it also checks that targets exist: the document,
/// the page, element ids, text ranges, and that geometry is on the page.
#[must_use]
pub fn validate(
    sidecar: &Value,
    manifest: Option<&DocumentManifest>,
    indexes: &[ElementIndex],
) -> ValidationReport {
    let mut findings = Findings { issues: Vec::new() };
    let mut count = 0;
    let set_document = sidecar.get("documentId").and_then(Value::as_str);
    match sidecar.get("schemaVersion").and_then(Value::as_str) {
        Some(version) => check_version(version, None, "schemaVersion".into(), &mut findings),
        None => findings.push(
            Severity::Error,
            None,
            "schemaVersion".into(),
            "the sidecar needs a schemaVersion",
        ),
    }
    if set_document.is_none() {
        findings.push(
            Severity::Error,
            None,
            "documentId".into(),
            "the sidecar needs a documentId",
        );
    }
    if let (Some(manifest), Some(document)) = (manifest, set_document)
        && manifest.document_id != document
    {
        findings.push(
            Severity::Error,
            None,
            "documentId".into(),
            format!(
                "the sidecar is for {document}, the manifest for {}",
                manifest.document_id
            ),
        );
    }
    let Some(annotations) = sidecar.get("annotations").and_then(Value::as_array) else {
        findings.push(
            Severity::Error,
            None,
            "annotations".into(),
            "the sidecar needs an annotations array",
        );
        return finish(findings, 0);
    };
    let set_taxonomy: Option<Taxonomy> = sidecar
        .get("taxonomy")
        .and_then(|value| serde_json::from_value(value.clone()).ok());
    let mut ids: HashMap<String, usize> = HashMap::new();
    for (position, value) in annotations.iter().enumerate() {
        count += 1;
        let path = format!("annotations[{position}]");
        let id = value.get("id").and_then(Value::as_str);
        match serde_json::from_value::<Annotation>(value.clone()) {
            Ok(annotation) => {
                if let Some(previous) = ids.insert(annotation.id.clone(), position) {
                    findings.push(
                        Severity::Error,
                        Some(&annotation.id),
                        format!("{path}.id"),
                        format!("the id is also used by annotations[{previous}]"),
                    );
                }
                check_annotation(
                    &annotation,
                    &path,
                    set_document,
                    manifest,
                    indexes,
                    &mut findings,
                );
                let taxonomy = annotation.body.taxonomy.as_ref().or(set_taxonomy.as_ref());
                if let (Some(taxonomy), Some(label)) = (taxonomy, &annotation.body.label)
                    && !taxonomy.labels.is_empty()
                    && !taxonomy.labels.contains(label)
                {
                    findings.push(
                        Severity::Warning,
                        Some(&annotation.id),
                        format!("{path}.body.label"),
                        format!(
                            "{label:?} is not a label of {} {}",
                            taxonomy.name, taxonomy.version
                        ),
                    );
                }
            }
            Err(error) => findings.push(
                Severity::Error,
                id,
                path,
                format!("not a valid annotation: {error}"),
            ),
        }
    }
    finish(findings, count)
}

/// Validates a typed sidecar; see [`validate`].
#[must_use]
pub fn validate_set(
    set: &AnnotationSet,
    manifest: Option<&DocumentManifest>,
    indexes: &[ElementIndex],
) -> ValidationReport {
    match serde_json::to_value(set) {
        Ok(value) => validate(&value, manifest, indexes),
        Err(error) => ValidationReport {
            valid: false,
            annotations: set.annotations.len(),
            errors: 1,
            warnings: 0,
            issues: vec![ValidationIssue {
                severity: Severity::Error,
                annotation_id: None,
                path: String::new(),
                message: format!("the set cannot be written as JSON: {error}"),
            }],
        },
    }
}

fn finish(findings: Findings, annotations: usize) -> ValidationReport {
    let errors = findings
        .issues
        .iter()
        .filter(|issue| issue.severity == Severity::Error)
        .count();
    ValidationReport {
        valid: errors == 0,
        annotations,
        errors,
        warnings: findings.issues.len() - errors,
        issues: findings.issues,
    }
}

fn check_version(version: &str, id: Option<&str>, path: String, findings: &mut Findings) {
    if version == SCHEMA_VERSION {
        return;
    }
    if version.split('.').next() == Some("1") {
        findings.push(
            Severity::Warning,
            id,
            path,
            format!("schema version {version} is newer than {SCHEMA_VERSION}; fields this version does not know are ignored"),
        );
    } else {
        findings.push(
            Severity::Error,
            id,
            path,
            format!("schema version {version} is not supported; this is {SCHEMA_VERSION}"),
        );
    }
}

fn check_annotation(
    annotation: &Annotation,
    path: &str,
    set_document: Option<&str>,
    manifest: Option<&DocumentManifest>,
    indexes: &[ElementIndex],
    findings: &mut Findings,
) {
    let id = Some(annotation.id.as_str());
    check_version(
        &annotation.schema_version,
        id,
        format!("{path}.schemaVersion"),
        findings,
    );
    if annotation.id.trim().is_empty() {
        findings.push(Severity::Error, id, format!("{path}.id"), "the id is empty");
    }
    if annotation.revision == 0 {
        findings.push(
            Severity::Error,
            id,
            format!("{path}.revision"),
            "revisions start at 1",
        );
    }
    for (position, evidence) in annotation.origin.evidence.iter().enumerate() {
        if evidence.kind != MEDIA_TIME_RANGE {
            continue;
        }
        let path = format!("{path}.origin.evidence[{position}]");
        if !evidence.media_sha256.as_deref().is_some_and(|sha| {
            sha.len() == 64 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        }) {
            findings.push(
                Severity::Error,
                id,
                format!("{path}.mediaSha256"),
                "a media_time_range names its recording by SHA-256 (64 lower-case hex digits)",
            );
        }
        match (evidence.start_seconds, evidence.end_seconds) {
            (Some(start), Some(end))
                if start.is_finite() && end.is_finite() && 0.0 <= start && start <= end => {}
            _ => findings.push(
                Severity::Error,
                id,
                path,
                "a media_time_range needs startSeconds and endSeconds with 0 <= start <= end",
            ),
        }
    }
    let target = &annotation.target;
    if let Some(document) = set_document
        && target.document_id != document
    {
        findings.push(
            Severity::Error,
            id,
            format!("{path}.target.documentId"),
            format!(
                "the target is {}, the sidecar is for {document}",
                target.document_id
            ),
        );
    }
    if target.selectors.is_empty() {
        findings.push(
            Severity::Error,
            id,
            format!("{path}.target.selectors"),
            "a target needs at least one selector",
        );
    }
    let page = manifest.and_then(|manifest| {
        if let Some(sha) = &target.source_sha256
            && *sha != manifest.source_sha256
        {
            findings.push(
                Severity::Warning,
                id,
                format!("{path}.target.sourceSha256"),
                "made on another revision of the source; re-anchor it before trusting its geometry",
            );
        } else if let Some(rendition) = &target.rendition_id
            && *rendition != manifest.rendition_id
        {
            findings.push(
                Severity::Warning,
                id,
                format!("{path}.target.renditionId"),
                "made on another rendition (converter version or options); element ids and boxes may differ",
            );
        }
        let page = manifest.page(&target.page_id);
        if page.is_none() {
            findings.push(
                Severity::Error,
                id,
                format!("{path}.target.pageId"),
                format!("the document has no page {}", target.page_id),
            );
        }
        page
    });
    let index = indexes.iter().find(|index| index.page_id == target.page_id);
    for (position, selector) in target.selectors.iter().enumerate() {
        check_selector(
            selector,
            &format!("{path}.target.selectors[{position}]"),
            id,
            page,
            index,
            findings,
        );
    }
    if let Some(confidence) = annotation.origin.confidence
        && !(confidence.is_finite() && (0.0..=1.0).contains(&confidence))
    {
        findings.push(
            Severity::Error,
            id,
            format!("{path}.origin.confidence"),
            "confidence is from 0 to 1, or null",
        );
    }
    match annotation.origin.origin_type {
        OriginType::Ai => {
            if annotation.origin.model.is_none() || annotation.origin.run_id.is_none() {
                findings.push(
                    Severity::Warning,
                    id,
                    format!("{path}.origin"),
                    "a model's proposal should name its model and runId so a re-run can be told apart",
                );
            }
            if !annotation.review.status.is_decided() && !annotation.review.requires_review {
                findings.push(
                    Severity::Warning,
                    id,
                    format!("{path}.review.requiresReview"),
                    "an undecided model proposal should require review",
                );
            }
        }
        OriginType::Manual => {
            if annotation.origin.author.is_none() {
                findings.push(
                    Severity::Warning,
                    id,
                    format!("{path}.origin.author"),
                    "a manual annotation should name its author",
                );
            }
        }
        OriginType::Imported | OriginType::Rule => {}
    }
    if annotation.review.status.is_decided()
        && !annotation
            .review
            .history
            .iter()
            .any(|event| event.status == annotation.review.status && event.by.is_some())
        && annotation.origin.origin_type != OriginType::Manual
    {
        findings.push(
            Severity::Warning,
            id,
            format!("{path}.review.history"),
            "a decision should be in the history with who made it",
        );
    }
    for conflict in &annotation.conflicts_with {
        if conflict == &annotation.id {
            findings.push(
                Severity::Error,
                id,
                format!("{path}.conflictsWith"),
                "an annotation cannot conflict with itself",
            );
        }
    }
}

fn check_selector(
    selector: &Selector,
    path: &str,
    id: Option<&str>,
    page: Option<&super::manifest::PageManifest>,
    index: Option<&ElementIndex>,
    findings: &mut Findings,
) {
    let finite = |values: &[f64]| values.iter().all(|value| value.is_finite());
    if let Some(frame) = selector.frame() {
        if frame.space == CoordinateSpace::Pixel && frame.viewport.is_none() {
            findings.push(
                Severity::Error,
                id,
                format!("{path}.viewport"),
                "pixel coordinates need a viewport",
            );
        }
        if let Some(page) = page
            && let Err(message) = space_to_page(page, frame.space, frame.viewport.as_ref())
            && !(frame.space == CoordinateSpace::Pixel && frame.viewport.is_none())
        {
            findings.push(Severity::Error, id, format!("{path}.space"), message);
        }
    }
    let points: Vec<[f64; 2]> = match selector {
        Selector::Rect(rect) => {
            if !finite(&[rect.x, rect.y, rect.width, rect.height]) {
                findings.push(
                    Severity::Error,
                    id,
                    path.into(),
                    "coordinates must be finite numbers",
                );
                return;
            }
            if rect.width < 0.0 || rect.height < 0.0 {
                findings.push(
                    Severity::Error,
                    id,
                    path.into(),
                    "width and height cannot be negative",
                );
            }
            vec![
                [rect.x, rect.y],
                [rect.x + rect.width, rect.y + rect.height],
            ]
        }
        Selector::Polygon(polygon) => {
            if polygon.points.len() < 3 {
                findings.push(
                    Severity::Error,
                    id,
                    format!("{path}.points"),
                    "a polygon needs at least 3 points",
                );
            }
            polygon.points.clone()
        }
        Selector::Polyline(line) => {
            if line.points.len() < 2 {
                findings.push(
                    Severity::Error,
                    id,
                    format!("{path}.points"),
                    "a polyline needs at least 2 points",
                );
            }
            line.points.clone()
        }
        Selector::Quad(quad) => quad.points.to_vec(),
        Selector::Point(point) => vec![[point.x, point.y]],
        Selector::Element(element) => {
            if let Some(index) = index
                && index.element(&element.id).is_none()
            {
                findings.push(
                    Severity::Error,
                    id,
                    format!("{path}.id"),
                    format!("{} has no element {}", index.page_id, element.id),
                );
            }
            return;
        }
        Selector::Source(source) => {
            if source.source_id.is_empty() {
                findings.push(
                    Severity::Error,
                    id,
                    format!("{path}.sourceId"),
                    "the source id is empty",
                );
            } else if let Some(index) = index
                && !index
                    .elements
                    .iter()
                    .any(|element| element.source_id.as_deref() == Some(source.source_id.as_str()))
            {
                findings.push(
                    Severity::Warning,
                    id,
                    format!("{path}.sourceId"),
                    format!(
                        "no element on {} carries source id {}",
                        index.page_id, source.source_id
                    ),
                );
            }
            return;
        }
        Selector::TextQuote(quote) => {
            if quote.exact.is_empty() {
                findings.push(
                    Severity::Error,
                    id,
                    format!("{path}.exact"),
                    "the quote is empty",
                );
            }
            return;
        }
        Selector::TextPosition(position) => {
            if position.start > position.end {
                findings.push(Severity::Error, id, path.into(), "start is after end");
            }
            if let Some(page) = page
                && position.end > page.text_length
            {
                findings.push(
                    Severity::Error,
                    id,
                    format!("{path}.end"),
                    format!("the page text is {} code points long", page.text_length),
                );
            }
            return;
        }
        Selector::MultiRegion(multi) => {
            if multi.selectors.is_empty() {
                findings.push(
                    Severity::Error,
                    id,
                    format!("{path}.selectors"),
                    "a multi-region selector needs regions",
                );
            }
            for (position, inner) in multi.selectors.iter().enumerate() {
                check_selector(
                    inner,
                    &format!("{path}.selectors[{position}]"),
                    id,
                    page,
                    index,
                    findings,
                );
            }
            return;
        }
        Selector::TimeRange(range) => {
            if !finite(&[range.start, range.end]) || range.start < 0.0 || range.start > range.end {
                findings.push(
                    Severity::Error,
                    id,
                    path.into(),
                    "a time range is 0 <= start <= end seconds",
                );
            }
            findings.push(
                Severity::Warning,
                id,
                path.into(),
                "TimeRangeSelector is experimental",
            );
            return;
        }
        Selector::Layer(layer) => {
            if !["image", "language", "motion", "audio"].contains(&layer.layer.as_str()) {
                findings.push(
                    Severity::Error,
                    id,
                    format!("{path}.layer"),
                    "the layer is image, language, motion or audio",
                );
            }
            findings.push(
                Severity::Warning,
                id,
                path.into(),
                "LayerSelector is experimental",
            );
            return;
        }
        Selector::Extension(_) => {
            findings.push(
                Severity::Warning,
                id,
                path.into(),
                format!(
                    "{} is not a selector this version reads; it is kept but not resolved",
                    selector.type_name()
                ),
            );
            return;
        }
    };
    if !points.iter().all(|point| finite(point)) {
        findings.push(
            Severity::Error,
            id,
            path.into(),
            "coordinates must be finite numbers",
        );
        return;
    }
    let Some(frame) = selector.frame() else {
        return;
    };
    if frame.space == CoordinateSpace::Normalized
        && points.iter().any(|point| {
            point
                .iter()
                .any(|value| !(-1e-9..=1.0 + 1e-9).contains(value))
        })
    {
        findings.push(
            Severity::Warning,
            id,
            path.into(),
            "normalized coordinates outside 0..1 are off the page",
        );
        return;
    }
    if let Some(page) = page
        && let Ok(matrix) = space_to_page(page, frame.space, frame.viewport.as_ref())
    {
        let slack = 0.5;
        let off_page = points.iter().all(|point| {
            let [x, y] = super::geometry::apply(matrix, *point);
            x < -slack || y < -slack || x > page.width + slack || y > page.height + slack
        });
        if off_page {
            findings.push(
                Severity::Warning,
                id,
                path.into(),
                "the geometry is off the page",
            );
        }
    }
}

/// Annotations grouped by page id, in sidecar order.
#[must_use]
pub fn by_page(set: &AnnotationSet) -> BTreeMap<String, Vec<&Annotation>> {
    let mut pages: BTreeMap<String, Vec<&Annotation>> = BTreeMap::new();
    for annotation in &set.annotations {
        pages
            .entry(annotation.target.page_id.clone())
            .or_default()
            .push(annotation);
    }
    pages
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn annotation(id: &str, origin: Origin, status: ReviewStatus, label: &str) -> Annotation {
        Annotation {
            schema_version: SCHEMA_VERSION.into(),
            id: id.into(),
            target: Target {
                document_id: "doc-1".into(),
                source_sha256: None,
                rendition_id: None,
                page_id: "page-0001".into(),
                selectors: vec![Selector::rect(1.0, 2.0, 3.0, 4.0)],
            },
            body: Body {
                kind: "label".into(),
                label: Some(label.into()),
                ..Body::default()
            },
            origin,
            review: Review {
                status,
                requires_review: !status.is_decided(),
                history: Vec::new(),
            },
            revision: 1,
            created: None,
            modified: None,
            conflicts_with: Vec::new(),
            reanchored: None,
        }
    }

    fn set(annotations: Vec<Annotation>) -> AnnotationSet {
        AnnotationSet {
            schema_version: SCHEMA_VERSION.into(),
            document_id: "doc-1".into(),
            source_sha256: None,
            rendition_id: None,
            revision: 3,
            taxonomy: None,
            annotations,
        }
    }

    #[test]
    fn a_rerun_never_overwrites_what_a_person_made_or_decided() {
        let mut sidecar = set(vec![
            annotation(
                "manual",
                Origin::manual("ana"),
                ReviewStatus::Accepted,
                "valve",
            ),
            annotation(
                "accepted",
                Origin::ai("p", "m", "run-1"),
                ReviewStatus::Accepted,
                "pump",
            ),
            annotation(
                "open",
                Origin::ai("p", "m", "run-1"),
                ReviewStatus::Proposed,
                "pipe",
            ),
            annotation(
                "stale",
                Origin::ai("p", "m", "run-1"),
                ReviewStatus::Proposed,
                "tank",
            ),
        ]);
        let candidates = vec![
            annotation(
                "manual",
                Origin::ai("p", "m", "run-2"),
                ReviewStatus::Proposed,
                "gate",
            ),
            annotation(
                "accepted",
                Origin::ai("p", "m", "run-2"),
                ReviewStatus::Proposed,
                "pump",
            ),
            annotation(
                "open",
                Origin::ai("p", "m", "run-2"),
                ReviewStatus::Proposed,
                "hose",
            ),
            annotation(
                "new",
                Origin::ai("p", "m", "run-2"),
                ReviewStatus::Proposed,
                "meter",
            ),
        ];
        assert!(merge_candidates(&mut sidecar, candidates.clone(), 2).is_err());
        let report = merge_candidates(&mut sidecar, candidates, 3).unwrap();
        assert_eq!(report.added, ["new"]);
        assert_eq!(report.updated, ["open"]);
        assert_eq!(report.kept, ["manual", "accepted"]);
        assert_eq!(report.conflicts, ["manual~run-2"]);
        assert_eq!(report.not_repeated, ["stale"]);
        assert_eq!(sidecar.revision, 4);
        assert_eq!(
            sidecar.get("manual").unwrap().body.label.as_deref(),
            Some("valve")
        );
        let conflict = sidecar.get("manual~run-2").unwrap();
        assert_eq!(conflict.conflicts_with, ["manual"]);
        assert_eq!(conflict.review.status, ReviewStatus::NeedsReview);
        let open = sidecar.get("open").unwrap();
        assert_eq!(open.revision, 2);
        assert_eq!(open.origin.rerun_of.as_deref(), Some("run-1"));
    }

    #[test]
    fn writes_check_the_revision_they_were_based_on() {
        let mut sidecar = set(Vec::new());
        let note = annotation("a", Origin::manual("ana"), ReviewStatus::Accepted, "x");
        assert_eq!(
            sidecar.upsert(note.clone(), 2),
            Err(RevisionConflict {
                expected: 2,
                actual: 3
            })
        );
        sidecar.upsert(note.clone(), 3).unwrap();
        sidecar.upsert(note, 4).unwrap();
        assert_eq!(sidecar.get("a").unwrap().revision, 2);
        assert!(sidecar.remove("a", 5).unwrap().is_some());
        assert_eq!(sidecar.revision, 6);
    }

    #[test]
    fn validation_reports_every_bad_annotation_not_only_the_first() {
        let mut value = serde_json::to_value(set(vec![
            annotation("a", Origin::manual("ana"), ReviewStatus::Accepted, "x"),
            annotation("a", Origin::ai("p", "m", "r"), ReviewStatus::Proposed, "y"),
        ]))
        .unwrap();
        value["annotations"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "broken"}));
        value["annotations"][1]["origin"]["confidence"] = json!(1.5);
        value["annotations"][0]["target"]["selectors"] =
            json!([{"type": "PolygonSelector", "points": [[0, 0], [1, 1]]}]);
        let report = validate(&value, None, &[]);
        assert!(!report.valid);
        let messages: Vec<_> = report
            .issues
            .iter()
            .map(|issue| issue.message.as_str())
            .collect();
        assert!(
            messages.iter().any(|m| m.contains("at least 3 points")),
            "{messages:?}"
        );
        assert!(
            messages.iter().any(|m| m.contains("also used")),
            "{messages:?}"
        );
        assert!(
            messages.iter().any(|m| m.contains("confidence")),
            "{messages:?}"
        );
        assert!(
            messages
                .iter()
                .any(|m| m.contains("not a valid annotation")),
            "{messages:?}"
        );
        assert_eq!(report.annotations, 3);
    }
}
