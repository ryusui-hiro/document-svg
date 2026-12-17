//! The session's JSON types: the session itself, commands, events, outcomes
//! and the records they carry.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::capabilities::{self, Runtime};

use super::display_revision;
use crate::sdk::annotation::{Annotation, AnnotationSet, ReviewStatus};
use crate::sdk::geometry::{Point, Rect, Viewport};
use crate::sdk::manifest::{DocumentManifest, ElementIndex, PageManifest};
use crate::sdk::resolve::ResolutionStatus;
use crate::sdk::selector::Selector;

/// What a host lets a session do, from least to most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccessLevel {
    /// Read, move the view and export what the outputs allow.
    ReadOnly,
    /// Also select.
    SelectOnly,
    /// Also propose, approve, reject and save.
    Review,
    /// Also edit and remove annotations.
    Edit,
}

impl AccessLevel {
    pub const NAMES: [&'static str; 4] = ["read-only", "select-only", "review", "edit"];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            AccessLevel::ReadOnly => "read-only",
            AccessLevel::SelectOnly => "select-only",
            AccessLevel::Review => "review",
            AccessLevel::Edit => "edit",
        }
    }

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "read-only" => Some(AccessLevel::ReadOnly),
            "select-only" => Some(AccessLevel::SelectOnly),
            "review" => Some(AccessLevel::Review),
            "edit" => Some(AccessLevel::Edit),
            _ => None,
        }
    }

    /// Whether a session at this level may run `kind`.
    #[must_use]
    pub fn allows(self, kind: CommandKind) -> bool {
        self >= kind.required_level()
    }
}

/// The type of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommandKind {
    Read,
    View,
    Select,
    Propose,
    Edit,
    Approve,
    Reject,
    Save,
    ConfirmSave,
    Export,
    Renew,
    SourceRevised,
    End,
    Expire,
}

impl CommandKind {
    pub const ALL: [CommandKind; 14] = [
        CommandKind::Read,
        CommandKind::View,
        CommandKind::Select,
        CommandKind::Propose,
        CommandKind::Edit,
        CommandKind::Approve,
        CommandKind::Reject,
        CommandKind::Save,
        CommandKind::ConfirmSave,
        CommandKind::Export,
        CommandKind::Renew,
        CommandKind::SourceRevised,
        CommandKind::End,
        CommandKind::Expire,
    ];

    /// The JSON `type`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            CommandKind::Read => "read",
            CommandKind::View => "view",
            CommandKind::Select => "select",
            CommandKind::Propose => "propose",
            CommandKind::Edit => "edit",
            CommandKind::Approve => "approve",
            CommandKind::Reject => "reject",
            CommandKind::Save => "save",
            CommandKind::ConfirmSave => "confirmSave",
            CommandKind::Export => "export",
            CommandKind::Renew => "renew",
            CommandKind::SourceRevised => "sourceRevised",
            CommandKind::End => "end",
            CommandKind::Expire => "expire",
        }
    }

    /// The least access level that runs it. Ending, expiring, renewing and
    /// reporting a new source revision are the host's and need none.
    #[must_use]
    pub fn required_level(self) -> AccessLevel {
        match self {
            CommandKind::Read
            | CommandKind::View
            | CommandKind::Export
            | CommandKind::Renew
            | CommandKind::SourceRevised
            | CommandKind::End
            | CommandKind::Expire => AccessLevel::ReadOnly,
            CommandKind::Select => AccessLevel::SelectOnly,
            CommandKind::Propose
            | CommandKind::Approve
            | CommandKind::Reject
            | CommandKind::Save
            | CommandKind::ConfirmSave => AccessLevel::Review,
            CommandKind::Edit => AccessLevel::Edit,
        }
    }

    /// Commands that change the annotation set, or ask to store it: they must
    /// name the annotation revision and the display they were made on.
    #[must_use]
    pub fn changes_annotations(self) -> bool {
        matches!(
            self,
            CommandKind::Propose
                | CommandKind::Edit
                | CommandKind::Approve
                | CommandKind::Reject
                | CommandKind::Save
        )
    }
}

/// What `export` may write: the sidecar, the decisions, or one of the
/// formats of [`super::export`].
pub const OUTPUTS: [&str; 6] = ["annotations", "decisions", "jsonl", "w3c", "coco", "yolo"];

/// What the host grants. A running session can only narrow it (`renew`); a
/// wider grant needs a new session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Permissions {
    pub level: AccessLevel,
    /// The pages the session may show and act on. Empty when opening means
    /// every page of the display; the session records them by id.
    #[serde(default)]
    pub pages: Vec<String>,
    /// What `export` may write; see [`OUTPUTS`]. Nothing unless granted.
    #[serde(default)]
    pub outputs: Vec<String>,
}

/// The source identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceIdentity {
    pub document_id: String,
    pub source_sha256: String,
    pub source_name: String,
    pub source_format: String,
}

/// The converter that drew the display: kept to trace a change, never as
/// proof that two layouts are the same.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConverterRef {
    pub name: String,
    pub version: String,
    pub options_digest: String,
}

/// One page of the display, without its SVG: the host fetches that by
/// `svgSha256` from wherever it keeps display assets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayPage {
    pub page_id: String,
    pub number: usize,
    pub width: f64,
    pub height: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg_sha256: Option<String>,
    pub element_count: usize,
    #[serde(default, skip_serializing_if = "is_false")]
    pub elements_truncated: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// The display identity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayIdentity {
    /// `sha256:` and the hash of the layout; see [`display_revision`].
    pub display_revision: String,
    pub rendition_id: String,
    pub converter: ConverterRef,
    pub pages: Vec<DisplayPage>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// How the runtime that opened the session stands on the operations a host
/// may need beside the session, by operation id of
/// [`crate::capabilities`]: `supported`, `approximate`, `optional`,
/// `unsupported` or `unverified`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCapabilities {
    pub runtime: String,
    pub operations: BTreeMap<String, String>,
}

/// The operations [`SessionCapabilities`] reports.
pub const SESSION_OPERATIONS: [&str; 6] = [
    "index_document",
    "annotations",
    "session",
    "render_svg",
    "media",
    "convert_bytes",
];

impl SessionCapabilities {
    /// What `runtime` offers, from the capability table of this build.
    #[must_use]
    pub fn of(runtime: Runtime) -> Self {
        let table = capabilities::capabilities(runtime);
        let operations = SESSION_OPERATIONS
            .iter()
            .filter_map(|id| {
                let operation = table.operation(id)?;
                let status = serde_json::to_value(operation.status).ok()?;
                Some(((*id).to_string(), status.as_str()?.to_string()))
            })
            .collect();
        Self {
            runtime: runtime.name().into(),
            operations,
        }
    }
}

/// How a page is shown: which page, the CSS size of the shown page after
/// the turn and the device pixel ratio, and the viewer's turn in degrees
/// clockwise. None of it changes what a selector points at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub page_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<Viewport>,
    #[serde(default)]
    pub rotation: i32,
}

/// A region drawn in device pixels of a [`View`]: one point, two corners of
/// a rectangle, or the corners of a polygon. It is stored in page points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayRegion {
    pub points: Vec<Point>,
    /// The view it was drawn in; the session's view when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<View>,
}

/// What a target resolved to on one display. `orphaned` is what the RFC
/// calls missing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetCheck {
    pub display_revision: String,
    pub status: ResolutionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_ids: Vec<String>,
    /// The text of those elements, in paint order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// The current selection, in page points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    pub revision: u64,
    pub page_id: String,
    pub selectors: Vec<Selector>,
    pub display_revision: String,
    /// What the selectors find, when the command came with the document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<TargetCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

/// Who sent a command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Actor {
    pub id: String,
    #[serde(default)]
    pub kind: ActorKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActorKind {
    #[default]
    Person,
    Model,
    Rule,
    Host,
}

/// A person's decision on an annotation, made on one display. Decisions are
/// never removed: a later display that differs lists the annotation for
/// re-specifying and keeps this record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub decision_id: String,
    pub annotation_id: String,
    /// `accepted`, `corrected` or `rejected`.
    pub status: ReviewStatus,
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub source_sha256: String,
    pub display_revision: String,
    pub page_id: String,
    /// The annotation set's revision the decision produced.
    pub annotation_revision: u64,
    /// The annotation's own revision after the decision.
    pub target_revision: u64,
    /// The selectors decided on.
    pub selectors: Vec<Selector>,
    /// Where they resolved on that display: the evidence. Absent for a
    /// rejection made without the document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<TargetCheck>,
    /// True once the host confirmed it stored the decision.
    #[serde(default)]
    pub persisted: bool,
}

/// What a change did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeKind {
    Propose,
    Edit,
    Remove,
    Approve,
    Reject,
    /// `reopen` on another display set a decided annotation back to
    /// `needs_review`, or restored a decision made on this display.
    Respecify,
}

/// One change of the annotation set, kept until the host confirms it stored
/// it, with the annotation before and after so it can be undone or applied
/// again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    /// The annotation set's revision after the change.
    pub revision: u64,
    pub request_id: String,
    pub kind: ChangeKind,
    pub annotation_id: String,
    pub display_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Annotation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Annotation>,
    #[serde(default)]
    pub persisted: bool,
}

/// An annotation decided on another display that must be specified again
/// here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Respecify {
    pub annotation_id: String,
    pub decision_ids: Vec<String>,
    pub from_display_revisions: Vec<String>,
    /// The text the latest decision rested on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_text: Option<String>,
    /// What the annotation's selectors find on this display. Shown to a
    /// person; never applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<TargetCheck>,
    pub reason: String,
}

/// Whether the session still takes commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionStatus {
    Open,
    Ended,
    Expired,
    /// The host reported a new source revision.
    Superseded,
}

/// A session this one was re-created from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionLink {
    pub session_id: String,
    pub status: SessionStatus,
    pub source_sha256: String,
    pub display_revision: String,
    pub annotation_revision: u64,
    pub persisted_revision: u64,
}

/// An applied command, so that sending it again returns the same events.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub request_id: String,
    /// `sha256:` of the command as canonical JSON.
    pub digest: String,
    #[serde(rename = "type")]
    pub kind: CommandKind,
    pub events: Vec<Event>,
}

/// One document opened for a host. See the module documentation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentSession {
    pub schema_version: String,
    pub session_id: String,
    pub status: SessionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<String>,
    pub source: SourceIdentity,
    pub display: DisplayIdentity,
    pub permissions: Permissions,
    pub capabilities: SessionCapabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<View>,
    #[serde(default)]
    pub selection_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<Selection>,
    /// The working annotation set; its `revision` is the annotation
    /// revision commands name.
    pub annotations: AnnotationSet,
    /// The annotation revision the host last confirmed it stored.
    #[serde(default)]
    pub persisted_revision: u64,
    #[serde(default)]
    pub decisions: Vec<Decision>,
    /// Changes since the session opened that the host has not confirmed.
    #[serde(default)]
    pub changes: Vec<Change>,
    #[serde(default)]
    pub respecify: Vec<Respecify>,
    /// Unsaved changes of an earlier session made on another display: kept,
    /// not applied.
    #[serde(default)]
    pub recovered: Vec<Change>,
    #[serde(default)]
    pub history: Vec<SessionLink>,
    /// Number of events so far.
    #[serde(default)]
    pub sequence: u64,
    #[serde(default)]
    pub log: Vec<LogEntry>,
}

/// One request to a session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Command {
    pub schema_version: String,
    pub request_id: String,
    pub session_id: String,
    pub document_id: String,
    /// The annotation revision the sender saw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    /// The display the sender made the command on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_display_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<Actor>,
    /// When the host sent it, RFC 3339. The session reads no clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(flatten)]
    pub action: Action,
}

/// The type of a command and what it carries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Action {
    /// A snapshot of the session.
    Read,
    /// Show a page with this viewport and turn.
    View {
        view: View,
    },
    /// Select on a page: selectors, a region drawn in device pixels, or
    /// both. No selectors and no region clears the selection.
    Select {
        page_id: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        selectors: Vec<Selector>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<DisplayRegion>,
    },
    /// Add a proposal (undecided), as [`merge_candidates`] does: a proposal
    /// never overwrites what a person made or decided.
    Propose {
        annotation: Annotation,
    },
    /// Add or change an annotation, or remove one.
    Edit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        annotation: Option<Annotation>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remove: Option<String>,
    },
    /// A person accepts an annotation (`corrected` when they changed it).
    Approve {
        annotation_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        corrected: bool,
    },
    /// A person rejects an annotation.
    Reject {
        annotation_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Ask the host to store the working set: answered by `saveRequested`.
    Save,
    /// The host stored the set up to `revision`.
    ConfirmSave {
        revision: u64,
    },
    /// Write one of the granted outputs.
    Export {
        format: String,
    },
    /// New credentials: a later expiry, and permissions that may only narrow.
    Renew {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expires_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        permissions: Option<Permissions>,
    },
    /// The source has a new revision: the session stops taking changes.
    SourceRevised {
        source_sha256: String,
    },
    End,
    Expire,
}

impl Action {
    #[must_use]
    pub fn kind(&self) -> CommandKind {
        match self {
            Action::Read => CommandKind::Read,
            Action::View { .. } => CommandKind::View,
            Action::Select { .. } => CommandKind::Select,
            Action::Propose { .. } => CommandKind::Propose,
            Action::Edit { .. } => CommandKind::Edit,
            Action::Approve { .. } => CommandKind::Approve,
            Action::Reject { .. } => CommandKind::Reject,
            Action::Save => CommandKind::Save,
            Action::ConfirmSave { .. } => CommandKind::ConfirmSave,
            Action::Export { .. } => CommandKind::Export,
            Action::Renew { .. } => CommandKind::Renew,
            Action::SourceRevised { .. } => CommandKind::SourceRevised,
            Action::End => CommandKind::End,
            Action::Expire => CommandKind::Expire,
        }
    }
}

/// Why a command was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectCode {
    /// Malformed, or missing what its type needs.
    InvalidCommand,
    /// A schema version other than 1.x.
    UnsupportedVersion,
    /// For another session.
    SessionMismatch,
    /// For another document.
    DocumentMismatch,
    /// A request id already used for a different command.
    RequestConflict,
    /// The session ended, expired or was superseded.
    SessionClosed,
    /// The command arrived at or after the session's expiry.
    SessionExpired,
    /// The permissions do not grant it.
    PermissionDenied,
    /// The page is not in the display or not in the granted range.
    PageOutOfRange,
    /// The output is not granted.
    OutputNotAllowed,
    /// A change without `expectedRevision` or `expectedDisplayRevision`.
    RevisionRequired,
    /// `expectedRevision` is not the current annotation revision: someone
    /// changed the set first.
    StaleRevision,
    /// Made on, or sent with, another display than the session's.
    DisplayMismatch,
    /// The command needs the document to check its target.
    DocumentRequired,
    /// The target is orphaned, ambiguous, stale or unsupported here.
    TargetUnresolved,
    /// No annotation with that id.
    NotFound,
    /// The annotation does not pass validation, or carries a decision.
    InvalidAnnotation,
}

/// A refusal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rejection {
    pub code: RejectCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<Value>,
}

impl Rejection {
    pub(super) fn new(code: RejectCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            expected: None,
            actual: None,
        }
    }

    pub(super) fn values(mut self, expected: impl Serialize, actual: impl Serialize) -> Self {
        self.expected = serde_json::to_value(expected).ok();
        self.actual = serde_json::to_value(actual).ok();
        self
    }
}

/// What has not been stored: returned when a session ends, expires or is
/// superseded, and with `saveRequested`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Unsaved {
    /// The revision the host last stored.
    pub base_revision: u64,
    /// The working revision.
    pub revision: u64,
    pub changes: Vec<Change>,
    pub decisions: Vec<Decision>,
}

/// A summary for `read`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub status: SessionStatus,
    pub level: AccessLevel,
    pub annotation_revision: u64,
    pub persisted_revision: u64,
    pub selection_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<View>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<Selection>,
    pub annotations: usize,
    pub decisions: usize,
    pub unsaved_changes: usize,
    pub unsaved_decisions: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub respecify: Vec<String>,
}

/// What happened, for the host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EventBody {
    SessionRead {
        snapshot: Snapshot,
    },
    ViewChanged {
        view: View,
    },
    SelectionChanged {
        selection_revision: u64,
        selection: Option<Selection>,
    },
    ProposalChanged {
        change: ChangeKind,
        annotation_ids: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        conflicts: Vec<String>,
    },
    DecisionMade {
        decision: Decision,
    },
    SaveRequested {
        annotations: AnnotationSet,
        unsaved: Unsaved,
    },
    Saved {
        revision: u64,
    },
    Exported {
        format: String,
        content: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        files: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        warnings: Vec<String>,
    },
    PermissionsChanged {
        permissions: Permissions,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expires_at: Option<String>,
    },
    SessionEnded {
        unsaved: Unsaved,
    },
    SessionExpired {
        unsaved: Unsaved,
    },
    SourceRevised {
        source_sha256: String,
        unsaved: Unsaved,
    },
    CommandRejected {
        rejection: Rejection,
    },
}

/// One event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub schema_version: String,
    pub session_id: String,
    /// Position in the session's events; absent for a rejection, which
    /// changes nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub annotation_revision: u64,
    pub display_revision: String,
    #[serde(flatten)]
    pub body: EventBody,
}

/// How a command was taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutcomeStatus {
    Applied,
    /// The same request again: nothing changed, the first events are
    /// returned.
    Duplicate,
    Rejected,
}

/// The answer to one command.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub request_id: String,
    pub status: OutcomeStatus,
    pub events: Vec<Event>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection: Option<Rejection>,
}

/// A document as a session uses it: the manifest, every page's element
/// index, and the display revision computed once.
#[derive(Clone, Debug)]
pub struct SessionDocument {
    pub manifest: DocumentManifest,
    pub indexes: Vec<ElementIndex>,
    pub display_revision: String,
}

impl SessionDocument {
    /// # Errors
    ///
    /// When a page has no element index.
    pub fn new(manifest: DocumentManifest, indexes: Vec<ElementIndex>) -> Result<Self, String> {
        let display_revision = display_revision(&manifest, &indexes)?;
        Ok(Self {
            manifest,
            indexes,
            display_revision,
        })
    }

    pub(super) fn page(&self, page_id: &str) -> Option<&PageManifest> {
        self.manifest.page(page_id)
    }
}

/// What a host chooses when it opens a session.
#[derive(Clone, Debug)]
pub struct OpenOptions {
    pub session_id: String,
    pub permissions: Permissions,
    pub created_at: Option<String>,
    pub expires_at: Option<String>,
    /// The runtime whose capabilities the session reports.
    pub runtime: Runtime,
    /// The stored annotation set to start from; empty when left out.
    pub annotations: Option<AnnotationSet>,
}

/// What [`DocumentSession::reopen`] did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReopenReport {
    pub same_source: bool,
    pub same_display: bool,
    /// Every decision carried, made on any display.
    pub decisions: usize,
    /// Decisions made on this display, in force.
    pub current_decisions: Vec<String>,
    /// Annotations decided only on other displays: specify them again.
    pub needs_respecify: Vec<String>,
    /// Annotations whose decision on this display was restored.
    pub restored: Vec<String>,
    /// Unsaved changes of the earlier session rolled back and kept in
    /// `recovered`.
    pub recovered: usize,
}
