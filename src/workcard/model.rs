//! The work card as JSON: [`WorkCard`], the card a person reviews and a
//! robot adapter may later be asked to carry out, and [`CardSpec`], what
//! [`super::generate`] fills from documents.
//!
//! Every object refuses keys it does not know, so a card never silently
//! loses a hold, a precondition or a piece of evidence an older reader
//! cannot read; an application keeps its own data under `extensions`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::sdk::geometry::Rect;
use crate::sdk::recipe::TypedValue;
use crate::sdk::recipe::definition::{CompareOp, canonical_json};
use crate::sdk::selector::Selector;

/// `kind` of a work card.
pub const CARD_KIND: &str = "document-svg/work-card";
/// `kind` of a work card spec.
pub const SPEC_KIND: &str = "document-svg/work-card-spec";

fn card_kind() -> String {
    CARD_KIND.into()
}

fn spec_kind() -> String {
    SPEC_KIND.into()
}

/// One task for a robot, with the documents and the places in them every
/// step rests on. JSON is the record; the SVG and PDF card are drawn from
/// it. `schemas/1.0/work-card.schema.json` describes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkCard {
    /// `1.0`.
    pub schema_version: String,
    #[serde(default = "card_kind")]
    pub kind: String,
    pub card_id: String,
    /// Starts at 1 and grows with every change to the task.
    pub revision: u64,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub task: TaskInfo,
    /// The documents the evidence was read from, at the revisions read.
    pub documents: Vec<CardDocument>,
    pub evidence: Vec<SourceEvidence>,
    pub objects: Vec<CardObject>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locations: Vec<CardLocation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preconditions: Vec<Precondition>,
    /// Points a person must release before the steps that name them run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub safety_holds: Vec<SafetyHold>,
    pub steps: Vec<WorkStep>,
    /// Every capability a step needs, sorted: what an adapter must offer.
    pub required_capabilities: Vec<String>,
    pub review: CardReview,
    /// Sign-offs, each bound to the card digest it was given for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sign_off: Vec<SignOff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<GenerationInfo>,
    /// The application's own data; carried, never read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Value>,
}

impl WorkCard {
    /// `sha256:` and the hash of the card's content as compact JSON with
    /// sorted keys, leaving out `review` and `signOff`: an approval or a
    /// sign-off names the content it was given for, and any change to the
    /// content makes it no longer hold.
    #[must_use]
    pub fn digest(&self) -> String {
        let mut value = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Value::Object(map) = &mut value {
            map.remove("review");
            map.remove("signOff");
        }
        format!(
            "sha256:{}",
            crate::sdk::manifest::sha256_hex(canonical_json(&value).as_bytes())
        )
    }

    #[must_use]
    pub fn evidence(&self, id: &str) -> Option<&SourceEvidence> {
        self.evidence.iter().find(|item| item.evidence_id == id)
    }

    #[must_use]
    pub fn step(&self, id: &str) -> Option<&WorkStep> {
        self.steps.iter().find(|step| step.step_id == id)
    }

    #[must_use]
    pub fn document(&self, role: &str) -> Option<&CardDocument> {
        self.documents.iter().find(|document| document.role == role)
    }

    /// Whether the card's review approved exactly this content.
    #[must_use]
    pub fn approved(&self) -> bool {
        self.review.status == ReviewState::Approved
            && self.review.approved_digest.as_deref() == Some(self.digest().as_str())
    }

    /// The holds released by a sign-off given for this content.
    #[must_use]
    pub fn released_holds(&self) -> Vec<&str> {
        let digest = self.digest();
        let mut holds: Vec<&str> = self
            .sign_off
            .iter()
            .filter(|sign| sign.card_digest == digest)
            .flat_map(|sign| sign.released_holds.iter().map(String::as_str))
            .collect();
        holds.sort_unstable();
        holds.dedup();
        holds
    }
}

/// What the card is for and the recipe its evidence was read with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskInfo {
    pub description: String,
    /// The inspection recipe (RFC #139) that read the evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<RecipeBinding>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecipeBinding {
    pub recipe_id: String,
    pub revision: u64,
    /// The recipe's digest, when the card was generated with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// The recipe run the evidence came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

/// One document, at the revision the evidence was read on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CardDocument {
    pub role: String,
    /// The caller's stable id for the document, the same across revisions.
    pub document_id: String,
    /// The source revision: SHA-256 of the bytes read.
    pub source_sha256: String,
    /// The rendition (converter version and options) element ids and page
    /// geometry belong to.
    pub rendition_id: String,
    /// The display revision (RFC #138): what a selector can land on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_revision: Option<String>,
    pub source_format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Whether a piece of evidence was read from the document or inferred.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceBasis {
    /// Read from the document's own text.
    #[default]
    Document,
    /// Inferred by a model or service (an external recipe step that said
    /// so): never the same as read.
    Inferred,
}

/// How a piece of evidence was found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum EvidenceSource {
    /// A step of the card's recipe.
    RecipeStep {
        step: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        via: Option<String>,
    },
    /// An annotation (RFC #120) in the document's sidecar.
    Annotation {
        #[serde(rename = "annotationId")]
        annotation_id: String,
    },
}

/// One place in one document a step rests on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceEvidence {
    pub evidence_id: String,
    /// The document's role on the card.
    pub document: String,
    pub document_id: String,
    pub source_sha256: String,
    pub rendition_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_revision: Option<String>,
    pub page_id: String,
    /// From 1.
    pub page_number: usize,
    /// SDK selectors (RFC #120), in order of preference: element ids are
    /// only comparable within one rendition; the text quote is not.
    pub selectors: Vec<Selector>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotation_ids: Vec<String>,
    /// The text as the document has it.
    pub quote: String,
    /// The typed value read from it, with its unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<TypedValue>,
    /// The page-point box, for display only; never a robot position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    pub basis: EvidenceBasis,
    pub source: EvidenceSource,
}

impl SourceEvidence {
    /// The value as a person reads it, else the quote.
    #[must_use]
    pub fn display(&self) -> String {
        self.value
            .as_ref()
            .map_or_else(|| self.quote.clone(), TypedValue::display)
    }
}

/// A position in a robot's world, kept apart from page coordinates: a
/// document's display coordinates locate evidence, never a part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pose {
    /// The coordinate frame, such as `cell-1/base`.
    pub frame: String,
    /// The length unit of `position`.
    pub unit: String,
    /// The calibration the pose was measured under.
    pub calibration_revision: String,
    pub position: [f64; 3],
    /// A quaternion `[x, y, z, w]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<[f64; 4]>,
}

/// A part, fixture, tool or piece of equipment the task handles.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CardObject {
    pub object_id: String,
    pub label: String,
    /// `part`, `fixture`, `tool`, `equipment`, as the application names it.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equipment_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    /// Where it is, once something outside the card resolved it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose: Option<Pose>,
}

/// A place objects go to, such as a slot of a tray.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CardLocation {
    pub location_id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose: Option<Pose>,
}

/// A condition checked against an observation, never against a model's
/// claim that something happened.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Check {
    /// The object is observed once, at the location.
    ObjectAt { object: String, location: String },
    /// No object is observed at any of these locations.
    LocationsEmpty { locations: Vec<String> },
    /// A measurement compares so with a value (units converted explicitly).
    Quantity {
        measurement: String,
        op: CompareOp,
        value: f64,
        unit: String,
    },
    /// A sign-off for this card's content released the hold.
    HoldReleased { hold: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Precondition {
    pub condition_id: String,
    pub description: String,
    pub check: Check,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SafetyHold {
    pub hold_id: String,
    pub description: String,
    /// Who may release it, such as `operator`.
    pub release_role: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
}

/// What a step asks the robot to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Observe,
    Pick,
    Place,
    Move,
    Inspect,
    Wait,
}

impl Action {
    pub const ALL: [Action; 6] = [
        Action::Observe,
        Action::Pick,
        Action::Place,
        Action::Move,
        Action::Inspect,
        Action::Wait,
    ];

    /// The capability an adapter needs for it, the same as its name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Action::Observe => "observe",
            Action::Pick => "pick",
            Action::Place => "place",
            Action::Move => "move",
            Action::Inspect => "inspect",
            Action::Wait => "wait",
        }
    }

    /// Whether the step must name an object.
    #[must_use]
    pub fn needs_object(self) -> bool {
        matches!(self, Action::Pick | Action::Place | Action::Move)
    }

    /// Whether the step must name a destination.
    #[must_use]
    pub fn needs_destination(self) -> bool {
        matches!(self, Action::Place | Action::Move)
    }
}

/// A step's parameter: a typed value and the evidence it was read from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Parameter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<TypedValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExpectedResult {
    pub result_id: String,
    pub description: String,
    pub check: Check,
}

/// One step. Order is given by `after`, never by position in the list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkStep {
    pub step_id: String,
    pub action: Action,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    /// A location id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameters: BTreeMap<String, Parameter>,
    /// Evidence ids the step rests on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    /// Capabilities beyond the action's own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    /// Steps that must be completed first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preconditions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holds: Vec<String>,
    /// What must be observed afterwards for the step to count as done.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expected: Vec<ExpectedResult>,
}

impl WorkStep {
    /// The capabilities the step needs: its action's and `requires`.
    #[must_use]
    pub fn capabilities(&self) -> Vec<String> {
        let mut all = vec![self.action.name().to_string()];
        all.extend(self.requires.iter().cloned());
        all.sort();
        all.dedup();
        all
    }
}

/// Where the review stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewState {
    /// Made, not yet submitted.
    #[default]
    Draft,
    InReview,
    /// A person approved the content named by `approvedDigest`.
    Approved,
    Rejected,
}

impl ReviewState {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ReviewState::Draft => "draft",
            ReviewState::InReview => "in_review",
            ReviewState::Approved => "approved",
            ReviewState::Rejected => "rejected",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewEvent {
    /// `submit`, `approve`, `reject` or `sign_off`.
    pub action: String,
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The card digest it was given for.
    pub card_digest: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CardReview {
    pub status: ReviewState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<ReviewEvent>,
}

/// A person's sign-off of a role, releasing the holds of that role.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignOff {
    pub role: String,
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    pub card_digest: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub released_holds: Vec<String>,
}

/// How the card was generated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GenerationInfo {
    pub engine: String,
    pub version: String,
    /// The digest of the spec it was filled from.
    pub spec_digest: String,
}

// ---------------------------------------------------------------------------
// The spec.

/// What a card is generated from: the card with `{evidence-id}`
/// placeholders where values read from the documents go, and where each
/// piece of evidence is found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CardSpec {
    pub schema_version: String,
    #[serde(default = "spec_kind")]
    pub kind: String,
    pub card_id: String,
    pub revision: u64,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The recipe the evidence steps belong to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<RecipeBinding>,
    pub documents: Vec<SpecDocument>,
    pub evidence: Vec<EvidenceSpec>,
    pub objects: Vec<CardObject>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locations: Vec<CardLocation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preconditions: Vec<Precondition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub safety_holds: Vec<SafetyHold>,
    pub steps: Vec<WorkStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Value>,
}

impl CardSpec {
    /// `sha256:` and the hash of the spec as compact JSON with sorted keys.
    #[must_use]
    pub fn digest(&self) -> String {
        let value = serde_json::to_value(self).unwrap_or(Value::Null);
        format!(
            "sha256:{}",
            crate::sdk::manifest::sha256_hex(canonical_json(&value).as_bytes())
        )
    }
}

/// A document role and the stable id its revisions share.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpecDocument {
    pub role: String,
    pub document_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Where one piece of evidence is found: a recipe step, or an annotation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EvidenceSpec {
    pub evidence_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation: Option<AnnotationRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnnotationRef {
    /// The document role whose sidecar holds it.
    pub document: String,
    pub annotation_id: String,
}
