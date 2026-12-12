//! Validation: types, ids, references, bounds, units, times and limits,
//! each failure with a code a caller can act on.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::model::{
    FORMAT, Primitive, PrimitiveKind, ProvenanceKind, RelationKind, ReviewStatus, RobotSketch,
    SCHEMA_VERSION, SourceKind, SpaceKind, limits,
};
use super::policy::PolicyProfile;
use super::transform::{compose_steps, matrices_agree};
use crate::binding::model::ClockStatus;
use crate::sdk::geometry::invert;

/// The `format` of a validation report.
pub const VALIDATION_FORMAT: &str = "document-svg/robot-sketch-validation";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

/// One finding.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub code: String,
    pub severity: Severity,
    /// Where, as a JSON path such as `$.primitives[2].xyxy`.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primitive_id: Option<String>,
    pub message: String,
}

impl Issue {
    fn error(code: &str, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            severity: Severity::Error,
            path: path.into(),
            primitive_id: None,
            message: message.into(),
        }
    }

    fn warning(code: &str, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            ..Self::error(code, path, message)
        }
    }

    fn on(mut self, id: &str) -> Self {
        self.primitive_id = Some(id.into());
        self
    }

    #[must_use]
    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ValidationStatus {
    Valid,
    Invalid,
}

/// The limits a sketch was checked against.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitsUsed {
    pub max_document_bytes: usize,
    pub max_primitives: usize,
    pub max_relations: usize,
    pub max_path_points: usize,
    pub max_id_chars: usize,
    pub max_label_chars: usize,
    pub max_instruction_chars: usize,
    pub max_rationale_chars: usize,
    pub max_coordinate: f64,
}

impl Default for LimitsUsed {
    fn default() -> Self {
        Self {
            max_document_bytes: limits::MAX_DOCUMENT_BYTES,
            max_primitives: limits::MAX_PRIMITIVES,
            max_relations: limits::MAX_RELATIONS,
            max_path_points: limits::MAX_PATH_POINTS,
            max_id_chars: limits::MAX_ID_CHARS,
            max_label_chars: limits::MAX_LABEL_CHARS,
            max_instruction_chars: limits::MAX_INSTRUCTION_CHARS,
            max_rationale_chars: limits::MAX_RATIONALE_CHARS,
            max_coordinate: limits::MAX_COORDINATE,
        }
    }
}

/// What validation found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SketchValidation {
    pub format: String,
    pub status: ValidationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sketch_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_revision: Option<u64>,
    /// SHA-256 of the content a person confirms (everything but `review`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
    /// SHA-256 of the whole sketch as canonical JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_hash: Option<String>,
    /// `confirmed` only when a person confirmed this revision's content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewStatus>,
    /// The policy profile checked against, as `adapterId@capabilityVersion`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    pub errors: usize,
    pub warnings: usize,
    pub issues: Vec<Issue>,
    pub limits: LimitsUsed,
}

impl SketchValidation {
    fn new(issues: Vec<Issue>) -> Self {
        let errors = issues.iter().filter(|issue| issue.is_error()).count();
        Self {
            format: VALIDATION_FORMAT.into(),
            status: if errors == 0 {
                ValidationStatus::Valid
            } else {
                ValidationStatus::Invalid
            },
            sketch_id: None,
            plan_revision: None,
            content_hash: None,
            canonical_hash: None,
            review: None,
            profile: None,
            errors,
            warnings: issues.len() - errors,
            issues,
            limits: LimitsUsed::default(),
        }
    }

    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.status == ValidationStatus::Valid
    }

    /// The codes found, in order, without repeats.
    #[must_use]
    pub fn codes(&self) -> Vec<String> {
        let mut seen = BTreeSet::new();
        self.issues
            .iter()
            .filter(|issue| seen.insert(issue.code.clone()))
            .map(|issue| issue.code.clone())
            .collect()
    }
}

/// What a sketch is checked against besides itself.
#[derive(Clone, Copy, Debug, Default)]
pub struct ValidateOptions<'a> {
    /// The policy's profile: which primitives, relations and operations it
    /// accepts.
    pub profile: Option<&'a PolicyProfile>,
}

/// Reads and validates a sketch from JSON text.
#[must_use]
pub fn validate_text(
    text: &str,
    options: &ValidateOptions<'_>,
) -> (Option<RobotSketch>, SketchValidation) {
    if text.len() > limits::MAX_DOCUMENT_BYTES {
        return (
            None,
            SketchValidation::new(vec![Issue::error(
                "too_large",
                "$",
                format!(
                    "the sketch is larger than {} bytes",
                    limits::MAX_DOCUMENT_BYTES
                ),
            )]),
        );
    }
    match serde_json::from_str::<Value>(text) {
        Ok(value) => validate_value(&value, options),
        Err(error) => (None, SketchValidation::new(vec![json_error(text, &error)])),
    }
}

/// The issue for JSON that does not parse: `non_finite_number` for NaN,
/// Infinity or a number too large for a double, `invalid_json` otherwise.
pub(crate) fn json_error(text: &str, error: &serde_json::Error) -> Issue {
    let message = error.to_string();
    if message.contains("number out of range") || has_non_finite_token(text) {
        Issue::error(
            "non_finite_number",
            "$",
            format!("a number is NaN, Infinity or too large: {message}"),
        )
    } else {
        Issue::error("invalid_json", "$", message)
    }
}

/// Whether `NaN` or `Infinity` appears outside a string.
fn has_non_finite_token(text: &str) -> bool {
    let mut in_string = false;
    let mut escaped = false;
    let bytes = text.as_bytes();
    for (index, &byte) in bytes.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        if byte == b'"' {
            in_string = true;
        } else if bytes[index..].starts_with(b"NaN") || bytes[index..].starts_with(b"Infinity") {
            return true;
        }
    }
    false
}

/// Validates a sketch given as JSON: the shape first (format, version,
/// unknown primitive and relation kinds, unknown fields), then everything
/// [`validate`] checks on what could be read.
#[must_use]
pub fn validate_value(
    value: &Value,
    options: &ValidateOptions<'_>,
) -> (Option<RobotSketch>, SketchValidation) {
    let mut issues = Vec::new();
    if !value.is_object() {
        issues.push(Issue::error(
            "invalid_document",
            "$",
            "a sketch is a JSON object",
        ));
        return (None, SketchValidation::new(issues));
    }
    if value["format"] != FORMAT {
        issues.push(Issue::error(
            "unsupported_format",
            "$.format",
            format!("format must be {FORMAT:?}"),
        ));
        return (None, SketchValidation::new(issues));
    }
    if value["schemaVersion"] != SCHEMA_VERSION {
        issues.push(Issue::error(
            "unsupported_version",
            "$.schemaVersion",
            format!(
                "schemaVersion {} is not read by this build, which reads {SCHEMA_VERSION:?}",
                value["schemaVersion"]
            ),
        ));
        return (None, SketchValidation::new(issues));
    }
    let mut value = value.clone();
    if let Some(primitives) = value["primitives"].as_array_mut() {
        let mut index = 0;
        primitives.retain(|primitive| {
            let kind = primitive["kind"].as_str().unwrap_or_default();
            let keep = PrimitiveKind::from_name(kind).is_some();
            if !keep {
                let mut issue = Issue::error(
                    "unknown_primitive",
                    format!("$.primitives[{index}].kind"),
                    format!(
                        "{:?} is not a primitive this contract has ({}); it is not drawn, sent or guessed at",
                        primitive["kind"],
                        PrimitiveKind::NAMES.join(", ")
                    ),
                );
                if let Some(id) = primitive["id"].as_str() {
                    issue = issue.on(id);
                }
                issues.push(issue);
            }
            index += 1;
            keep
        });
    }
    if let Some(relations) = value["relations"].as_array_mut() {
        let mut index = 0;
        relations.retain(|relation| {
            let kind = relation["kind"].as_str().unwrap_or_default();
            let keep = RelationKind::NAMES.contains(&kind);
            if !keep {
                issues.push(Issue::error(
                    "unknown_relation",
                    format!("$.relations[{index}].kind"),
                    format!(
                        "{:?} is not a relation this contract has ({})",
                        relation["kind"],
                        RelationKind::NAMES.join(", ")
                    ),
                ));
            }
            index += 1;
            keep
        });
    }
    match serde_json::from_value::<RobotSketch>(value) {
        Ok(sketch) => {
            let mut report = validate(&sketch, options);
            if !issues.is_empty() {
                issues.append(&mut report.issues);
                let mut merged = SketchValidation::new(issues);
                merged.sketch_id = report.sketch_id;
                merged.plan_revision = report.plan_revision;
                merged.content_hash = report.content_hash;
                merged.canonical_hash = report.canonical_hash;
                merged.review = report.review;
                merged.profile = report.profile;
                return (Some(sketch), merged);
            }
            (Some(sketch), report)
        }
        Err(error) => {
            let message = error.to_string();
            let code = if message.starts_with("unknown field") {
                "unknown_field"
            } else if message.starts_with("missing field") {
                "missing_field"
            } else {
                "invalid_document"
            };
            issues.push(Issue::error(code, "$", message));
            (None, SketchValidation::new(issues))
        }
    }
}

fn hash_ok(hash: &str) -> bool {
    hash.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= limits::MAX_ID_CHARS
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
}

fn time_ok(text: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(text).is_ok()
}

/// Checks a sketch. Nothing is guessed: a missing field, a reference to
/// nothing or a coordinate off the image is an error, never filled in.
#[must_use]
pub fn validate(sketch: &RobotSketch, options: &ValidateOptions<'_>) -> SketchValidation {
    let mut issues = Vec::new();
    let check_id = |id: &str, path: String, issues: &mut Vec<Issue>| {
        if !id_ok(id) {
            issues.push(Issue::error(
                "invalid_id",
                path,
                format!(
                    "{id:?} is not an id: 1 to {} letters, digits, '-', '_', '.' or ':'",
                    limits::MAX_ID_CHARS
                ),
            ));
        }
    };
    check_id(&sketch.session_id, "$.sessionId".into(), &mut issues);
    check_id(&sketch.task_id, "$.taskId".into(), &mut issues);
    check_id(&sketch.sketch_id, "$.sketchId".into(), &mut issues);
    if let Some(step) = &sketch.step_id {
        check_id(step, "$.stepId".into(), &mut issues);
    }
    check_id(
        &sketch.observation.id,
        "$.observation.id".into(),
        &mut issues,
    );

    // Identity of the observation and the source.
    if sketch.reference_observation_id != sketch.observation.id {
        issues.push(Issue::error(
            "observation_mismatch",
            "$.referenceObservationId",
            format!(
                "the plan refers to observation {:?} but carries {:?}; a timestamp or a file name never stands in for the id",
                sketch.reference_observation_id, sketch.observation.id
            ),
        ));
    }
    if !hash_ok(&sketch.source.content_hash) {
        issues.push(Issue::error(
            "invalid_hash",
            "$.source.contentHash",
            "contentHash is sha256: and 64 lowercase hex digits of the source bytes",
        ));
    }
    let expected_space = match sketch.source.kind {
        SourceKind::CameraFrame | SourceKind::SimulatorFrame => SpaceKind::ImagePixel,
        SourceKind::DocumentPage => SpaceKind::PagePt,
        SourceKind::Drawing => SpaceKind::DrawingUnit,
    };
    if sketch.space.kind != expected_space {
        issues.push(Issue::error(
            "space_source_mismatch",
            "$.space.kind",
            format!(
                "a {} is sketched in {}, not {}",
                sketch.source.kind.name(),
                expected_space.name(),
                sketch.space.kind.name()
            ),
        ));
    }
    if let Some(unit) = &sketch.space.unit
        && unit != sketch.space.kind.unit()
    {
        issues.push(Issue::error(
            "unit_mismatch",
            "$.space.unit",
            format!(
                "{} coordinates are in {}, not {unit:?}; physical units belong to a frame resolution, never to a sketch",
                sketch.space.kind.name(),
                sketch.space.kind.unit()
            ),
        ));
    }
    if sketch.source.kind == SourceKind::CameraFrame && sketch.observation.camera_id.is_none() {
        issues.push(Issue::error(
            "missing_field",
            "$.observation.cameraId",
            "a camera frame names its camera",
        ));
    }
    if sketch.source.kind == SourceKind::DocumentPage
        && (sketch.source.document_id.is_none() || sketch.source.page_id.is_none())
    {
        issues.push(Issue::error(
            "missing_field",
            "$.source",
            "a document page names its documentId and pageId",
        ));
    }
    let (width, height) = (sketch.observation.width, sketch.observation.height);
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        issues.push(Issue::error(
            "invalid_size",
            "$.observation.width",
            "the observation's width and height must be positive",
        ));
    }
    for (path, time) in [
        (
            "$.observation.capturedAt",
            Some(&sketch.observation.captured_at),
        ),
        (
            "$.observation.receivedAt",
            sketch.observation.received_at.as_ref(),
        ),
        ("$.provenance.at", sketch.provenance.at.as_ref()),
        ("$.review.at", sketch.review.at.as_ref()),
        (
            "$.times.modelRequestedAt",
            sketch.times.model_requested_at.as_ref(),
        ),
        (
            "$.times.modelReceivedAt",
            sketch.times.model_received_at.as_ref(),
        ),
        ("$.times.editedAt", sketch.times.edited_at.as_ref()),
        (
            "$.times.executionRequestedAt",
            sketch.times.execution_requested_at.as_ref(),
        ),
    ] {
        if let Some(time) = time
            && !time_ok(time)
        {
            issues.push(Issue::error(
                "invalid_time",
                path,
                format!("{time:?} is not an RFC 3339 time with an offset"),
            ));
        }
    }
    if sketch.observation.clock_domain.trim().is_empty() {
        issues.push(Issue::error(
            "missing_field",
            "$.observation.clockDomain",
            "times are compared only within a named clock domain",
        ));
    }
    if sketch.observation.clock_status == ClockStatus::Unsynced {
        issues.push(Issue::warning(
            "clock_unsynced",
            "$.observation.clockStatus",
            "the capturing clock was not synchronised: capturedAt is not compared with other clocks",
        ));
    }

    // The display transform.
    let display = &sketch.display;
    if !display.image_to_view.iter().all(|v| v.is_finite())
        || invert(display.image_to_view).is_none()
    {
        issues.push(Issue::error(
            "invalid_transform",
            "$.display.imageToView",
            "imageToView must be finite and invertible",
        ));
    } else if !display.steps.is_empty() {
        match compose_steps(&display.steps, width, height) {
            Ok((matrix, _)) if !matrices_agree(matrix, display.image_to_view) => {
                issues.push(Issue::error(
                    "transform_mismatch",
                    "$.display.steps",
                    format!(
                        "the recorded steps compose to {matrix:?}, not imageToView {:?}",
                        display.image_to_view
                    ),
                ));
            }
            Ok(_) => {}
            Err(problem) => issues.push(Issue::error(
                "invalid_transform",
                "$.display.steps",
                problem,
            )),
        }
    }
    if let Some(viewport) = &display.viewport
        && let Err(problem) = super::transform::viewport_matrix(viewport)
    {
        issues.push(Issue::error(
            "invalid_transform",
            "$.display.viewport",
            problem,
        ));
    }

    // Primitives.
    if sketch.primitives.is_empty() {
        issues.push(Issue::error(
            "empty_sketch",
            "$.primitives",
            "the sketch has no primitives; an empty plan is not sent",
        ));
    }
    if sketch.primitives.len() > limits::MAX_PRIMITIVES {
        issues.push(Issue::error(
            "limit_exceeded",
            "$.primitives",
            format!(
                "{} primitives, more than {}",
                sketch.primitives.len(),
                limits::MAX_PRIMITIVES
            ),
        ));
    }
    if sketch.relations.len() > limits::MAX_RELATIONS {
        issues.push(Issue::error(
            "limit_exceeded",
            "$.relations",
            format!(
                "{} relations, more than {}",
                sketch.relations.len(),
                limits::MAX_RELATIONS
            ),
        ));
    }
    let mut ids: BTreeMap<&str, PrimitiveKind> = BTreeMap::new();
    for (index, primitive) in sketch.primitives.iter().enumerate() {
        let path = format!("$.primitives[{index}]");
        check_id(&primitive.id, format!("{path}.id"), &mut issues);
        if ids.insert(&primitive.id, primitive.kind).is_some() {
            issues.push(
                Issue::error(
                    "duplicate_id",
                    format!("{path}.id"),
                    format!("{:?} is used by more than one primitive", primitive.id),
                )
                .on(&primitive.id),
            );
        }
    }
    let mut ids_with_relations: BTreeSet<&str> = ids.keys().copied().collect();
    let mut tracks: BTreeMap<&str, &str> = BTreeMap::new();
    for (index, primitive) in sketch.primitives.iter().enumerate() {
        let path = format!("$.primitives[{index}]");
        check_primitive(sketch, primitive, &path, &ids, &mut issues);
        if let Some(label) = &primitive.label
            && label.chars().count() > limits::MAX_LABEL_CHARS
        {
            issues.push(
                Issue::error(
                    "text_too_long",
                    format!("{path}.label"),
                    format!("labels are at most {} characters", limits::MAX_LABEL_CHARS),
                )
                .on(&primitive.id),
            );
        }
        if let Some(track) = &primitive.object_track_id {
            check_id(track, format!("{path}.objectTrackId"), &mut issues);
            if let Some(other) = tracks.insert(track, &primitive.id) {
                issues.push(
                    Issue::error(
                        "duplicate_track",
                        format!("{path}.objectTrackId"),
                        format!(
                            "object track {track:?} is on {other:?} and {:?}: one tracked object is one primitive",
                            primitive.id
                        ),
                    )
                    .on(&primitive.id),
                );
            }
            if primitive.track_status == Some(super::model::TrackStatus::Unresolved)
                || primitive.track_status == Some(super::model::TrackStatus::Lost)
            {
                issues.push(
                    Issue::warning(
                        "track_unresolved",
                        format!("{path}.trackStatus"),
                        "the tracker cannot confirm this is the same object; the track id is kept as a claim, not carried over by shape",
                    )
                    .on(&primitive.id),
                );
            }
        }
    }

    // Relations.
    for (index, relation) in sketch.relations.iter().enumerate() {
        let path = format!("$.relations[{index}]");
        check_id(&relation.id, format!("{path}.id"), &mut issues);
        if !ids_with_relations.insert(&relation.id) {
            issues.push(Issue::error(
                "duplicate_id",
                format!("{path}.id"),
                format!("{:?} is used more than once", relation.id),
            ));
        }
        for (end, id) in [("from", &relation.from), ("to", &relation.to)] {
            if !ids.contains_key(id.as_str()) {
                issues.push(Issue::error(
                    "dangling_reference",
                    format!("{path}.{end}"),
                    format!(
                        "relation {:?} names {id:?}, which is not a primitive",
                        relation.id
                    ),
                ));
            }
        }
        if relation.from == relation.to {
            issues.push(Issue::error(
                "self_reference",
                &path,
                format!(
                    "relation {:?} relates {:?} to itself",
                    relation.id, relation.from
                ),
            ));
        }
        if relation.kind == RelationKind::PartOf {
            check_part_of(sketch, relation, &path, &mut issues);
        }
        if let Some(profile) = options.profile
            && !profile.relations.contains(&relation.kind)
        {
            issues.push(Issue::error(
                "unsupported_relation",
                format!("{path}.kind"),
                format!(
                    "{} does not accept {} relations",
                    profile.adapter_id,
                    relation.kind.name()
                ),
            ));
        }
    }

    // Intent.
    if let Some(intent) = &sketch.intent {
        if intent.operation.trim().is_empty() || intent.operation.chars().count() > 64 {
            issues.push(Issue::error(
                "invalid_intent",
                "$.intent.operation",
                "the operation is a name of 1 to 64 characters",
            ));
        }
        for (field, reference) in [
            ("targetRef", &intent.target_ref),
            ("destinationRef", &intent.destination_ref),
        ] {
            if let Some(reference) = reference
                && !ids.contains_key(reference.as_str())
            {
                issues.push(Issue::error(
                    "dangling_reference",
                    format!("$.intent.{field}"),
                    format!("{reference:?} is not a primitive"),
                ));
            }
        }
        for (field, text, limit) in [
            (
                "instruction",
                &intent.instruction,
                limits::MAX_INSTRUCTION_CHARS,
            ),
            ("rationale", &intent.rationale, limits::MAX_RATIONALE_CHARS),
        ] {
            if let Some(text) = text
                && text.chars().count() > limit
            {
                issues.push(Issue::error(
                    "text_too_long",
                    format!("$.intent.{field}"),
                    format!("{field} is at most {limit} characters"),
                ));
            }
        }
        if let Some(profile) = options.profile
            && !profile.operations.is_empty()
            && !profile.operations.contains(&intent.operation)
        {
            issues.push(Issue::error(
                "unsupported_intent",
                "$.intent.operation",
                format!(
                    "{} accepts the operations {:?}, not {:?}",
                    profile.adapter_id, profile.operations, intent.operation
                ),
            ));
        }
    }

    // Provenance and review.
    if let Some(parent) = sketch.provenance.parent_revision
        && parent >= sketch.plan_revision
    {
        issues.push(Issue::error(
            "invalid_provenance",
            "$.provenance.parentRevision",
            format!(
                "parent revision {parent} is not before plan revision {}",
                sketch.plan_revision
            ),
        ));
    }
    if sketch.provenance.kind == ProvenanceKind::HumanEdit
        && sketch.provenance.parent_revision.is_none()
    {
        issues.push(Issue::error(
            "invalid_provenance",
            "$.provenance.parentRevision",
            "an edit names the revision it was made on",
        ));
    }
    let content = super::content_hash(sketch);
    let mut review = sketch.review.status;
    if sketch.review.status != ReviewStatus::Proposed {
        if sketch.review.by.is_none() {
            issues.push(Issue::error(
                "missing_field",
                "$.review.by",
                "a confirmation or rejection names who made it",
            ));
        }
        if sketch.review.plan_revision != Some(sketch.plan_revision)
            || sketch.review.content_hash.as_deref() != Some(content.as_str())
        {
            issues.push(Issue::warning(
                "stale_confirmation",
                "$.review",
                format!(
                    "the review was made on another revision or content; this revision ({}) counts as proposed",
                    sketch.plan_revision
                ),
            ));
            review = ReviewStatus::Proposed;
        }
    }

    let mut report = SketchValidation::new(issues);
    report.sketch_id = Some(sketch.sketch_id.clone());
    report.plan_revision = Some(sketch.plan_revision);
    report.content_hash = Some(content);
    report.canonical_hash = Some(super::canonical_hash(sketch));
    report.review = Some(review);
    report.profile = options
        .profile
        .map(|profile| format!("{}@{}", profile.adapter_id, profile.capability_version));
    if let Some(profile) = options.profile {
        let mut extra = Vec::new();
        for (index, primitive) in sketch.primitives.iter().enumerate() {
            if !profile.primitives.contains(&primitive.kind) {
                extra.push(
                    Issue::error(
                        "unsupported_primitive",
                        format!("$.primitives[{index}].kind"),
                        format!(
                            "{} does not accept {} primitives; it is not dropped or approximated",
                            profile.adapter_id,
                            primitive.kind.name()
                        ),
                    )
                    .on(&primitive.id),
                );
            }
        }
        if !extra.is_empty() {
            let mut issues = report.issues;
            issues.extend(extra);
            let mut merged = SketchValidation::new(issues);
            merged.sketch_id = report.sketch_id;
            merged.plan_revision = report.plan_revision;
            merged.content_hash = report.content_hash;
            merged.canonical_hash = report.canonical_hash;
            merged.review = report.review;
            merged.profile = report.profile;
            report = merged;
        }
    }
    report
}

fn check_primitive(
    sketch: &RobotSketch,
    primitive: &Primitive,
    path: &str,
    ids: &BTreeMap<&str, PrimitiveKind>,
    issues: &mut Vec<Issue>,
) {
    let id = primitive.id.as_str();
    let missing = |field: &str, issues: &mut Vec<Issue>| {
        issues.push(
            Issue::error(
                "missing_field",
                format!("{path}.{field}"),
                format!("a {} needs {field}", primitive.kind.name()),
            )
            .on(id),
        );
    };
    let mut points: Vec<(String, [f64; 2])> = Vec::new();
    let present = [
        ("xyxy", primitive.xyxy.is_some()),
        ("xy", primitive.xy.is_some()),
        ("fromPointId", primitive.from_point_id.is_some()),
        ("toPointId", primitive.to_point_id.is_some()),
        ("from", primitive.from.is_some()),
        ("to", primitive.to.is_some()),
        ("points", primitive.points.is_some()),
        ("closed", primitive.closed.is_some()),
        ("center", primitive.center.is_some()),
        ("centerPointId", primitive.center_point_id.is_some()),
        ("axis", primitive.axis.is_some()),
        ("axisFrame", primitive.axis_frame.is_some()),
        ("direction", primitive.direction.is_some()),
        ("angleDeg", primitive.angle_deg.is_some()),
    ];
    let allowed: &[&str] = match primitive.kind {
        PrimitiveKind::Box => &["xyxy"],
        PrimitiveKind::Point => &["xy"],
        PrimitiveKind::TranslationArrow => &["fromPointId", "toPointId", "from", "to"],
        PrimitiveKind::Path => &["points", "closed"],
        PrimitiveKind::RotationCue => &[
            "center",
            "centerPointId",
            "axis",
            "axisFrame",
            "direction",
            "angleDeg",
        ],
    };
    for (field, is_present) in present {
        if is_present && !allowed.contains(&field) {
            issues.push(
                Issue::error(
                    "unexpected_field",
                    format!("{path}.{field}"),
                    format!("a {} has no {field}", primitive.kind.name()),
                )
                .on(id),
            );
        }
    }
    let reference = |field: &str, target: &Option<String>, issues: &mut Vec<Issue>| {
        if let Some(target) = target {
            match ids.get(target.as_str()) {
                None => issues.push(
                    Issue::error(
                        "dangling_reference",
                        format!("{path}.{field}"),
                        format!("{id:?} names {target:?}, which is not a primitive"),
                    )
                    .on(id),
                ),
                Some(PrimitiveKind::Point) => {}
                Some(other) => issues.push(
                    Issue::error(
                        "reference_kind_mismatch",
                        format!("{path}.{field}"),
                        format!("{field} names a point; {target:?} is a {}", other.name()),
                    )
                    .on(id),
                ),
            }
        }
    };
    match primitive.kind {
        PrimitiveKind::Box => match primitive.xyxy {
            None => missing("xyxy", issues),
            Some([x0, y0, x1, y1]) => {
                if x1 < x0 || y1 < y0 {
                    issues.push(
                        Issue::error(
                            "inverted_box",
                            format!("{path}.xyxy"),
                            format!("[{x0}, {y0}, {x1}, {y1}] has its corners the wrong way round: x0 <= x1 and y0 <= y1"),
                        )
                        .on(id),
                    );
                } else if x1 == x0 || y1 == y0 {
                    issues.push(
                        Issue::warning(
                            "degenerate_box",
                            format!("{path}.xyxy"),
                            "the box has no area",
                        )
                        .on(id),
                    );
                }
                points.push((format!("{path}.xyxy"), [x0, y0]));
                points.push((format!("{path}.xyxy"), [x1, y1]));
            }
        },
        PrimitiveKind::Point => match primitive.xy {
            None => missing("xy", issues),
            Some(xy) => points.push((format!("{path}.xy"), xy)),
        },
        PrimitiveKind::TranslationArrow => {
            for (literal_name, literal, reference_name, target) in [
                (
                    "from",
                    primitive.from,
                    "fromPointId",
                    &primitive.from_point_id,
                ),
                ("to", primitive.to, "toPointId", &primitive.to_point_id),
            ] {
                match (literal, target) {
                    (Some(_), Some(_)) => issues.push(
                        Issue::error(
                            "conflicting_fields",
                            format!("{path}.{literal_name}"),
                            format!("give {literal_name} or {reference_name}, not both"),
                        )
                        .on(id),
                    ),
                    (None, None) => missing(&format!("{literal_name} or {reference_name}"), issues),
                    (Some(point), None) => points.push((format!("{path}.{literal_name}"), point)),
                    (None, Some(_)) => reference(reference_name, target, issues),
                }
            }
            if let Some((from, to)) = sketch.arrow_ends(primitive)
                && from == to
            {
                issues.push(
                    Issue::error("degenerate_arrow", path, "the arrow starts where it ends").on(id),
                );
            }
        }
        PrimitiveKind::Path => match &primitive.points {
            None => missing("points", issues),
            Some(list) => {
                if list.len() < 2 {
                    issues.push(
                        Issue::error(
                            "missing_field",
                            format!("{path}.points"),
                            "a path has at least two points",
                        )
                        .on(id),
                    );
                }
                if list.len() > limits::MAX_PATH_POINTS {
                    issues.push(
                        Issue::error(
                            "limit_exceeded",
                            format!("{path}.points"),
                            format!(
                                "{} points, more than {}",
                                list.len(),
                                limits::MAX_PATH_POINTS
                            ),
                        )
                        .on(id),
                    );
                }
                for (position, point) in list.iter().enumerate() {
                    points.push((format!("{path}.points[{position}]"), *point));
                }
            }
        },
        PrimitiveKind::RotationCue => {
            match (primitive.center, &primitive.center_point_id) {
                (Some(_), Some(_)) => issues.push(
                    Issue::error(
                        "conflicting_fields",
                        format!("{path}.center"),
                        "give center or centerPointId, not both",
                    )
                    .on(id),
                ),
                (None, None) => missing("center or centerPointId", issues),
                (Some(center), None) => points.push((format!("{path}.center"), center)),
                (None, Some(_)) => reference("centerPointId", &primitive.center_point_id, issues),
            }
            if primitive.axis.is_none() {
                missing("axis", issues);
            }
            if primitive.direction.is_none() {
                missing("direction", issues);
            }
            match &primitive.axis_frame {
                None => issues.push(
                    Issue::error(
                        "missing_frame",
                        format!("{path}.axisFrame"),
                        "a rotation cue names the frame its axis belongs to; an image axis is never taken as a robot axis",
                    )
                    .on(id),
                ),
                Some(frame) if frame.trim().is_empty() => issues.push(
                    Issue::error("missing_frame", format!("{path}.axisFrame"), "axisFrame is empty").on(id),
                ),
                Some(_) => {}
            }
            if let Some(angle) = primitive.angle_deg
                && !angle.is_finite()
            {
                issues.push(
                    Issue::error(
                        "non_finite_number",
                        format!("{path}.angleDeg"),
                        "angleDeg is not finite",
                    )
                    .on(id),
                );
            }
        }
    }
    if let Some(confidence) = primitive.confidence
        && !confidence.is_finite()
    {
        issues.push(
            Issue::error(
                "non_finite_number",
                format!("{path}.confidence"),
                "confidence is not finite",
            )
            .on(id),
        );
    }
    let (width, height) = (sketch.observation.width, sketch.observation.height);
    for (where_, [x, y]) in points {
        if !(x.is_finite() && y.is_finite()) {
            issues.push(
                Issue::error("non_finite_number", where_, "a coordinate is not finite").on(id),
            );
        } else if x.abs() > limits::MAX_COORDINATE || y.abs() > limits::MAX_COORDINATE {
            issues.push(
                Issue::error(
                    "limit_exceeded",
                    where_,
                    format!(
                        "coordinates are at most {} in magnitude",
                        limits::MAX_COORDINATE
                    ),
                )
                .on(id),
            );
        } else if x < 0.0 || y < 0.0 || x > width || y > height {
            issues.push(
                Issue::error(
                    "out_of_bounds",
                    where_,
                    format!(
                        "({x}, {y}) is outside the {width} x {height} {} of observation {:?}",
                        sketch.space.kind.unit(),
                        sketch.observation.id
                    ),
                )
                .on(id),
            );
        }
    }
}

/// A `part-of` relation from a point or box to a box: it must lie inside.
/// A point with no such relation (a goal) may lie anywhere on the image.
fn check_part_of(
    sketch: &RobotSketch,
    relation: &super::model::Relation,
    path: &str,
    issues: &mut Vec<Issue>,
) {
    let (Some(child), Some(parent)) = (
        sketch.primitive(&relation.from),
        sketch.primitive(&relation.to),
    ) else {
        return;
    };
    // An inverted box is reported as such; containment in it means nothing.
    let Some([px0, py0, px1, py1]) = parent
        .xyxy
        .filter(|[x0, y0, x1, y1]| parent.kind == PrimitiveKind::Box && x0 <= x1 && y0 <= y1)
    else {
        return;
    };
    let inside = |[x, y]: [f64; 2]| x >= px0 && x <= px1 && y >= py0 && y <= py1;
    let child_points: Vec<[f64; 2]> = match child.kind {
        PrimitiveKind::Point => child.xy.into_iter().collect(),
        PrimitiveKind::Box => child
            .xyxy
            .map(|[x0, y0, x1, y1]| vec![[x0, y0], [x1, y1]])
            .unwrap_or_default(),
        _ => return,
    };
    if child_points.iter().any(|point| !inside(*point)) {
        issues.push(
            Issue::error(
                "point_outside_parent",
                path,
                format!(
                    "{:?} is declared part of {:?} but lies outside it",
                    relation.from, relation.to
                ),
            )
            .on(&relation.from),
        );
    }
}
