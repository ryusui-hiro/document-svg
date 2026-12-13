//! Annotation sessions: one document opened for a host with the permissions
//! the host grants, typed commands applied by a pure, deterministic reducer,
//! and events for the host to act on.
//!
//! A [`DocumentSession`] is JSON a host can keep, send across an iframe or
//! process boundary and restore. It names three identities and keeps them
//! apart:
//!
//! - the **source** (`source.sourceSha256`): the bytes of the document;
//! - the **display** (`display.displayRevision`): the page layout the
//!   selectors and element ids were taken on. It is a hash of the page sizes,
//!   matrices, text and every element's id, role, box and text
//!   ([`display_revision`]), so a new docsvg version that draws the same
//!   layout keeps it and one that moves a single table row does not. The
//!   converter version and options are kept beside it to trace a change, not
//!   to prove two layouts equal. Zoom, device pixel ratio, scrolling and a
//!   viewer's rotation are not part of it: a selection made in device pixels
//!   is stored in page points;
//! - the **annotation revision** (`annotations.revision`): the revision of
//!   the annotation set, which a command that changes it must name
//!   (`expectedRevision`), beside the display it was made on
//!   (`expectedDisplayRevision`).
//!
//! [`DocumentSession::apply`] takes a [`Command`] and returns an [`Outcome`]:
//! `applied` with events, `duplicate` with the events of the first time when
//! the same request (same `requestId`, same content) is sent again, or
//! `rejected` with a [`RejectCode`]. A command for another session or
//! document, a request id reused for different content, a stale
//! `expectedRevision` (another host changed the set first), a command made on
//! another display, an operation the permissions do not grant, a page outside
//! the granted range and an approval of a target that does not resolve to
//! exactly one place are all rejected, and a rejected command changes
//! nothing. Time is never read from a clock: commands carry `at` and the
//! session expires when a command arrives at or after `expiresAt`.
//!
//! What has not been saved stays recoverable. Changes and decisions are
//! journaled until the host confirms it stored them (`save`, then
//! `confirmSave`); ending, expiry and a new source revision return them in
//! the event. [`DocumentSession::reopen`] re-creates a session on a document,
//! keeping every decision. On the same display the decisions stay in force;
//! on another display they are kept as records but not carried over: each
//! decided annotation is listed in `respecify` with what its selectors find
//! now, set back to `needs_review`, and unsaved changes made on the old
//! display are rolled back into `recovered` instead of being applied to the
//! new layout.
//!
//! Selectors, annotations and the manifest are those of the rest of
//! [`super`]; this module adds no annotation model of its own. The JSON
//! Schemas are `schemas/1.0/session.schema.json`, `command.schema.json` and
//! `event.schema.json`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::capabilities::{self, Runtime};

use super::SCHEMA_VERSION;
use super::annotation::{
    Annotation, AnnotationSet, Body, Origin, Review, ReviewEvent, ReviewStatus, Target,
    merge_candidates,
};
use super::export::{ExportFormat, export};
use super::geometry::{
    CoordinateSpace, Point, Rect, Viewport, apply as apply_matrix, space_to_page, view_to_page,
};
use super::manifest::{DocumentManifest, ElementIndex, PageManifest, sha256_hex};
use super::resolve::{ResolutionStatus, resolve, resolve_all};
use super::selector::{
    Frame, PointSelector, PolygonSelector, PolylineSelector, QuadSelector, RectSelector, Selector,
};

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
    fn new(code: RejectCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            expected: None,
            actual: None,
        }
    }

    fn values(mut self, expected: impl Serialize, actual: impl Serialize) -> Self {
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

    fn page(&self, page_id: &str) -> Option<&PageManifest> {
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

/// The display revision of a document: `sha256:` and the hash of what a
/// selector can land on (source hash; each page's size, `viewBox`, SVG
/// matrix and text; each element's id, parent, type, role, box, quad, text,
/// text range and visibility, numbers to 0.001 pt). The converter's version
/// and options are not part of it.
///
/// # Errors
///
/// When a page of the manifest has no element index.
pub fn display_revision(
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
) -> Result<String, String> {
    let number = |value: f64| -> Value {
        let rounded = (value * 1000.0).round() / 1000.0 + 0.0;
        Value::String(format!("{rounded:.3}"))
    };
    let numbers = |values: &[f64]| -> Value { values.iter().map(|value| number(*value)).collect() };
    let mut pages = Vec::new();
    for page in &manifest.pages {
        let index = indexes
            .iter()
            .find(|index| index.page_id == page.page_id)
            .ok_or_else(|| format!("no element index for {}", page.page_id))?;
        let elements: Vec<Value> = index
            .elements
            .iter()
            .map(|element| {
                Value::Array(vec![
                    Value::String(element.element_id.clone()),
                    element.parent_id.clone().map_or(Value::Null, Value::String),
                    serde_json::to_value(element.node_type).unwrap_or(Value::Null),
                    Value::String(element.role.clone()),
                    element
                        .bbox
                        .map_or(Value::Null, |b| numbers(&[b.x, b.y, b.width, b.height])),
                    element.quad.map_or(Value::Null, |quad| {
                        numbers(&quad.iter().flatten().copied().collect::<Vec<_>>())
                    }),
                    element.text.clone().map_or(Value::Null, Value::String),
                    element.text_range.map_or(Value::Null, |[start, end]| {
                        Value::Array(vec![start.into(), end.into()])
                    }),
                    Value::Bool(element.visible),
                ])
            })
            .collect();
        pages.push(Value::Array(vec![
            Value::String(page.page_id.clone()),
            numbers(&[page.width, page.height]),
            numbers(&page.view_box),
            numbers(&page.transforms.svg_user_to_page),
            Value::String(index.text.clone()),
            Value::Bool(index.truncated),
            Value::Array(elements),
        ]));
    }
    let layout = Value::Array(vec![
        Value::String("document-svg/display/1".into()),
        Value::String(manifest.source_sha256.clone()),
        Value::Array(pages),
    ]);
    let text = serde_json::to_string(&layout).map_err(|error| error.to_string())?;
    Ok(format!("sha256:{}", sha256_hex(text.as_bytes())))
}

/// Canonical JSON: object keys sorted, no spaces.
fn canonical(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let fields: Vec<String> = keys
                .into_iter()
                .map(|key| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(key).unwrap_or_default(),
                        canonical(&map[key])
                    )
                })
                .collect();
            format!("{{{}}}", fields.join(","))
        }
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(canonical).collect();
            format!("[{}]", items.join(","))
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// `sha256:` of a command as canonical JSON: two commands with the same
/// content have the same digest whatever the order of their keys.
#[must_use]
pub fn command_digest(command: &Command) -> String {
    let value = serde_json::to_value(command).unwrap_or(Value::Null);
    format!("sha256:{}", sha256_hex(canonical(&value).as_bytes()))
}

/// `propose` commands that put every annotation of `set` into `session`'s
/// review queue, one per annotation, against the session's current
/// annotation revision and display, sent by the rule `actor`. Request ids
/// are `<request_prefix>-r<revision>-<annotation id>`. A host applies them
/// in order (`docsvg session replay`); a person then approves or rejects
/// each one. Proposals never overwrite what a person made or decided.
///
/// # Errors
///
/// When the session is for another document, revision or rendition than
/// `set`.
pub fn propose_commands(
    set: &AnnotationSet,
    session: &DocumentSession,
    actor: &str,
    request_prefix: &str,
) -> Result<Vec<Command>, String> {
    let set_source = set.source_sha256.as_deref().unwrap_or("");
    let set_rendition = set.rendition_id.as_deref().unwrap_or("");
    if session.source.document_id != set.document_id
        || session.source.source_sha256 != set_source
        || session.display.rendition_id != set_rendition
    {
        return Err(format!(
            "the session is for {} at {} (rendition {}), the annotations for {} at {} (rendition {})",
            session.source.document_id,
            session.source.source_sha256,
            session.display.rendition_id,
            set.document_id,
            set_source,
            set_rendition
        ));
    }
    let revision = session.annotations.revision;
    Ok(set
        .annotations
        .iter()
        .enumerate()
        .map(|(position, annotation)| Command {
            schema_version: SCHEMA_VERSION.into(),
            request_id: format!("{request_prefix}-r{revision}-{}", annotation.id),
            session_id: session.session_id.clone(),
            document_id: session.source.document_id.clone(),
            expected_revision: Some(revision + position as u64),
            expected_display_revision: Some(session.display.display_revision.clone()),
            actor: Some(Actor {
                id: actor.into(),
                kind: ActorKind::Rule,
            }),
            at: None,
            action: Action::Propose {
                annotation: annotation.clone(),
            },
        })
        .collect())
}

/// Milliseconds since 1970 of an RFC 3339 time.
fn instant(text: &str, what: &str) -> Result<i64, String> {
    chrono::DateTime::parse_from_rfc3339(text)
        .map(|time| time.timestamp_millis())
        .map_err(|error| format!("{what} {text:?} is not an RFC 3339 time: {error}"))
}

fn round(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0 + 0.0
}

fn round_point(point: Point) -> Point {
    [round(point[0]), round(point[1])]
}

/// `selector` in page points, when it is written in pixels, 0..1 or SVG
/// user units; other selectors as they are. Numbers to 0.001 pt, so the
/// same place taken at any zoom is the same selector.
fn to_page_points(selector: &Selector, page: &PageManifest) -> Result<Selector, String> {
    let Some(frame) = selector.frame() else {
        return Ok(selector.clone());
    };
    if matches!(
        frame.space,
        CoordinateSpace::PagePt | CoordinateSpace::Source
    ) {
        return Ok(selector.clone());
    }
    let matrix = space_to_page(page, frame.space, frame.viewport.as_ref())?;
    let map = |point: Point| round_point(apply_matrix(matrix, point));
    let maps = |points: &[Point]| points.iter().map(|point| map(*point)).collect::<Vec<_>>();
    Ok(match selector {
        Selector::Rect(rect) => {
            let corners = [
                map([rect.x, rect.y]),
                map([rect.x + rect.width, rect.y]),
                map([rect.x + rect.width, rect.y + rect.height]),
                map([rect.x, rect.y + rect.height]),
            ];
            if matrix[1] == 0.0 && matrix[2] == 0.0 {
                rect_selector(Rect::around(&corners).unwrap_or(Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 0.0,
                    height: 0.0,
                }))
            } else {
                Selector::Quad(QuadSelector {
                    frame: Frame::page(),
                    points: corners,
                })
            }
        }
        Selector::Point(point) => {
            let [x, y] = map([point.x, point.y]);
            Selector::Point(PointSelector {
                frame: Frame::page(),
                x,
                y,
            })
        }
        Selector::Polygon(polygon) => Selector::Polygon(PolygonSelector {
            frame: Frame::page(),
            points: maps(&polygon.points),
        }),
        Selector::Polyline(polyline) => Selector::Polyline(PolylineSelector {
            frame: Frame::page(),
            points: maps(&polyline.points),
        }),
        Selector::Quad(quad) => Selector::Quad(QuadSelector {
            frame: Frame::page(),
            points: [
                map(quad.points[0]),
                map(quad.points[1]),
                map(quad.points[2]),
                map(quad.points[3]),
            ],
        }),
        other => other.clone(),
    })
}

fn rect_selector(rect: Rect) -> Selector {
    Selector::Rect(RectSelector {
        frame: Frame::page(),
        x: round(rect.x),
        y: round(rect.y),
        width: round(rect.width),
        height: round(rect.height),
    })
}

/// The selector for a region drawn in device pixels of `view` on a page of
/// `width` x `height` points.
///
/// # Errors
///
/// When the view has no usable viewport or turn, or there are no points.
pub fn region_selector(
    width: f64,
    height: f64,
    view: &View,
    points: &[Point],
) -> Result<Selector, String> {
    let viewport = view
        .viewport
        .as_ref()
        .ok_or("a region needs a view with a viewport")?;
    let matrix = view_to_page(width, height, viewport, view.rotation)?;
    let points: Vec<Point> = points
        .iter()
        .map(|point| round_point(apply_matrix(matrix, *point)))
        .collect();
    if points.iter().flatten().any(|value| !value.is_finite()) {
        return Err("a region's points must be finite numbers".into());
    }
    match points.as_slice() {
        [] => Err("a region needs at least one point".into()),
        [point] => Ok(Selector::Point(PointSelector {
            frame: Frame::page(),
            x: point[0],
            y: point[1],
        })),
        [a, b] => Ok(rect_selector(Rect::from_corners(a[0], a[1], b[0], b[1]))),
        _ => Ok(Selector::Polygon(PolygonSelector {
            frame: Frame::page(),
            points,
        })),
    }
}

/// An annotation that only carries `selectors`, to resolve a selection.
fn probe(document_id: &str, page_id: &str, selectors: Vec<Selector>) -> Annotation {
    Annotation {
        schema_version: SCHEMA_VERSION.into(),
        id: "selection".into(),
        target: Target {
            document_id: document_id.into(),
            source_sha256: None,
            rendition_id: None,
            page_id: page_id.into(),
            selectors,
        },
        body: Body::default(),
        origin: Origin::manual("session"),
        review: Review {
            status: ReviewStatus::Proposed,
            requires_review: false,
            history: Vec::new(),
        },
        revision: 1,
        created: None,
        modified: None,
        conflicts_with: Vec::new(),
        reanchored: None,
    }
}

/// Where `annotation` resolves on `document`.
#[must_use]
pub fn check_target(annotation: &Annotation, document: &SessionDocument) -> TargetCheck {
    let resolution = resolve(annotation, &document.manifest, &document.indexes);
    let text: Vec<String> = document
        .indexes
        .iter()
        .find(|index| index.page_id == annotation.target.page_id)
        .map(|index| {
            index
                .elements
                .iter()
                .filter(|element| resolution.element_ids.contains(&element.element_id))
                .filter_map(|element| element.text.clone())
                .collect()
        })
        .unwrap_or_default();
    TargetCheck {
        display_revision: document.display_revision.clone(),
        status: resolution.status,
        bbox: resolution.bbox,
        element_ids: resolution.element_ids,
        text: (!text.is_empty()).then(|| text.join(" ")),
        notes: resolution.notes,
    }
}

fn major_is_one(version: &str) -> bool {
    version.split('.').next() == Some("1")
}

impl DocumentSession {
    /// Opens `document` for a host.
    ///
    /// # Errors
    ///
    /// When the session id is empty, a granted page or output does not
    /// exist, a time is not RFC 3339, or the annotations are for another
    /// document.
    pub fn open(document: &SessionDocument, options: OpenOptions) -> Result<Self, String> {
        let manifest = &document.manifest;
        if options.session_id.trim().is_empty() {
            return Err("a session needs a sessionId".into());
        }
        let mut permissions = options.permissions;
        if permissions.pages.is_empty() {
            permissions.pages = manifest
                .pages
                .iter()
                .map(|page| page.page_id.clone())
                .collect();
        }
        for page in &permissions.pages {
            if manifest.page(page).is_none() {
                return Err(format!("the document has no page {page}"));
            }
        }
        for output in &permissions.outputs {
            if !OUTPUTS.contains(&output.as_str()) {
                return Err(format!(
                    "{output:?} is not an output; use {}",
                    OUTPUTS.join(", ")
                ));
            }
        }
        permissions.pages.dedup();
        permissions.outputs.dedup();
        for (what, time) in [
            ("createdAt", &options.created_at),
            ("expiresAt", &options.expires_at),
        ] {
            if let Some(time) = time {
                instant(time, what)?;
            }
        }
        let annotations = match options.annotations {
            Some(set) => {
                if set.document_id != manifest.document_id {
                    return Err(format!(
                        "the annotations are for {}, the document is {}",
                        set.document_id, manifest.document_id
                    ));
                }
                if !major_is_one(&set.schema_version) {
                    return Err(format!(
                        "annotation schema {} is not read by this version",
                        set.schema_version
                    ));
                }
                set
            }
            None => AnnotationSet::new(manifest),
        };
        Ok(Self {
            schema_version: SCHEMA_VERSION.into(),
            session_id: options.session_id,
            status: SessionStatus::Open,
            created_at: options.created_at,
            expires_at: options.expires_at,
            closed_at: None,
            source: SourceIdentity {
                document_id: manifest.document_id.clone(),
                source_sha256: manifest.source_sha256.clone(),
                source_name: manifest.source_name.clone(),
                source_format: manifest.source_format.clone(),
            },
            display: DisplayIdentity {
                display_revision: document.display_revision.clone(),
                rendition_id: manifest.rendition_id.clone(),
                converter: ConverterRef {
                    name: manifest.converter.name.clone(),
                    version: manifest.converter.version.clone(),
                    options_digest: manifest.converter.options_digest.clone(),
                },
                pages: manifest
                    .pages
                    .iter()
                    .map(|page| DisplayPage {
                        page_id: page.page_id.clone(),
                        number: page.number,
                        width: page.width,
                        height: page.height,
                        svg_sha256: page.svg_sha256.clone(),
                        element_count: page.element_count,
                        elements_truncated: page.elements_truncated,
                    })
                    .collect(),
                warnings: manifest.warnings.clone(),
            },
            permissions,
            capabilities: SessionCapabilities::of(options.runtime),
            view: None,
            selection_revision: 0,
            selection: None,
            persisted_revision: annotations.revision,
            annotations,
            decisions: Vec::new(),
            changes: Vec::new(),
            respecify: Vec::new(),
            recovered: Vec::new(),
            history: Vec::new(),
            sequence: 0,
            log: Vec::new(),
        })
    }

    /// Re-creates this session on `document` (the same layout restored, a
    /// new rendition, or a new source revision) as a new session, keeping
    /// every decision. See the module documentation.
    ///
    /// # Errors
    ///
    /// When the document is another document, the new session id is this
    /// session's, or [`DocumentSession::open`] refuses the options.
    pub fn reopen(
        &self,
        document: &SessionDocument,
        options: OpenOptions,
    ) -> Result<(Self, ReopenReport), String> {
        if document.manifest.document_id != self.source.document_id {
            return Err(format!(
                "the session is for {}, the document is {}",
                self.source.document_id, document.manifest.document_id
            ));
        }
        if options.session_id == self.session_id {
            return Err("a re-created session needs a new sessionId".into());
        }
        let mut next = Self::open(
            document,
            OpenOptions {
                annotations: None,
                ..options
            },
        )?;
        let current = next.display.display_revision.clone();
        let same_display = self.display.display_revision == current;
        let same_source = self.source.source_sha256 == next.source.source_sha256;
        let mut set = self.annotations.clone();
        let unsaved: Vec<Change> = self
            .changes
            .iter()
            .filter(|change| !change.persisted)
            .cloned()
            .collect();
        let mut recovered = self.recovered.clone();
        let mut changes = Vec::new();
        let mut report = ReopenReport {
            same_source,
            same_display,
            decisions: self.decisions.len(),
            current_decisions: Vec::new(),
            needs_respecify: Vec::new(),
            restored: Vec::new(),
            recovered: 0,
        };
        if same_display {
            changes = unsaved;
        } else {
            // Changes made on the old layout are not applied to the new one.
            for change in unsaved.iter().rev() {
                let position = set
                    .annotations
                    .iter()
                    .position(|annotation| annotation.id == change.annotation_id);
                match (&change.before, position) {
                    (Some(before), Some(position)) => set.annotations[position] = before.clone(),
                    (Some(before), None) => set.annotations.push(before.clone()),
                    (None, Some(position)) => {
                        set.annotations.remove(position);
                    }
                    (None, None) => {}
                }
            }
            set.revision = self.persisted_revision;
            // Bookkeeping of an earlier re-creation is redone below, not
            // recovered.
            let work: Vec<Change> = unsaved
                .into_iter()
                .filter(|change| change.kind != ChangeKind::Respecify)
                .collect();
            report.recovered = work.len();
            recovered.extend(work);
        }
        next.persisted_revision = self.persisted_revision;
        let decisions = self.decisions.clone();
        let reopen_request = format!("reopen-{}", next.session_id);
        let mut touched: Vec<(Annotation, Annotation)> = Vec::new();
        let mut respecify = Vec::new();
        for annotation in &mut set.annotations {
            let made: Vec<&Decision> = decisions
                .iter()
                .filter(|decision| decision.annotation_id == annotation.id)
                .collect();
            if made.is_empty() {
                continue;
            }
            let before = annotation.clone();
            // A decision made on this display is in force only while the
            // annotation still points where it pointed then.
            match made.iter().rev().find(|decision| {
                decision.display_revision == current
                    && decision.page_id == annotation.target.page_id
                    && decision.selectors == annotation.target.selectors
            }) {
                Some(decision) => {
                    report.current_decisions.push(decision.decision_id.clone());
                    if annotation.review.status != decision.status {
                        annotation.review.status = decision.status;
                        annotation.review.requires_review = false;
                        annotation.review.history.push(ReviewEvent {
                            status: decision.status,
                            by: decision.by.clone(),
                            at: next.created_at.clone(),
                            note: Some(format!(
                                "restored {} made on this display",
                                decision.decision_id
                            )),
                        });
                        report.restored.push(annotation.id.clone());
                        touched.push((before, annotation.clone()));
                    }
                }
                None => {
                    let mut displays: Vec<String> = Vec::new();
                    for decision in &made {
                        if !displays.contains(&decision.display_revision) {
                            displays.push(decision.display_revision.clone());
                        }
                    }
                    let latest = made.last().expect("not empty");
                    let reason = if made
                        .iter()
                        .any(|decision| decision.display_revision == current)
                    {
                        "changed since it was decided on this display; specify the target again and decide again".to_string()
                    } else if same_source {
                        "decided on another layout of the same source; the decision is kept but not carried over, so specify the target again on this display".to_string()
                    } else {
                        "decided on another revision of the source; the decision is kept but not carried over, so re-anchor or specify the target again".to_string()
                    };
                    respecify.push(Respecify {
                        annotation_id: annotation.id.clone(),
                        decision_ids: made
                            .iter()
                            .map(|decision| decision.decision_id.clone())
                            .collect(),
                        from_display_revisions: displays,
                        evidence_text: latest
                            .evidence
                            .as_ref()
                            .and_then(|evidence| evidence.text.clone()),
                        check: Some(check_target(annotation, document)),
                        reason,
                    });
                    report.needs_respecify.push(annotation.id.clone());
                    if annotation.review.status.is_decided() {
                        annotation.review.status = ReviewStatus::NeedsReview;
                        annotation.review.requires_review = true;
                        annotation.review.history.push(ReviewEvent {
                            status: ReviewStatus::NeedsReview,
                            by: None,
                            at: next.created_at.clone(),
                            note: Some(format!(
                                "{} was made on display {}; this display differs, so decide again",
                                latest.decision_id, latest.display_revision
                            )),
                        });
                        touched.push((before, annotation.clone()));
                    }
                }
            }
        }
        if !touched.is_empty() {
            set.revision += 1;
            for (before, after) in touched {
                let mut after = after;
                after.revision = before.revision + 1;
                if let Some(annotation) = set
                    .annotations
                    .iter_mut()
                    .find(|annotation| annotation.id == after.id)
                {
                    *annotation = after.clone();
                }
                changes.push(Change {
                    revision: set.revision,
                    request_id: reopen_request.clone(),
                    kind: ChangeKind::Respecify,
                    annotation_id: after.id.clone(),
                    display_revision: current.clone(),
                    by: None,
                    at: next.created_at.clone(),
                    before: Some(before),
                    after: Some(after),
                    persisted: false,
                });
            }
        }
        next.annotations = set;
        next.decisions = decisions;
        next.changes = changes;
        next.respecify = respecify;
        next.recovered = recovered;
        next.history = self.history.clone();
        next.history.push(SessionLink {
            session_id: self.session_id.clone(),
            status: self.status,
            source_sha256: self.source.source_sha256.clone(),
            display_revision: self.display.display_revision.clone(),
            annotation_revision: self.annotations.revision,
            persisted_revision: self.persisted_revision,
        });
        Ok((next, report))
    }

    /// What has not been stored.
    #[must_use]
    pub fn unsaved(&self) -> Unsaved {
        Unsaved {
            base_revision: self.persisted_revision,
            revision: self.annotations.revision,
            changes: self
                .changes
                .iter()
                .filter(|change| !change.persisted)
                .cloned()
                .collect(),
            decisions: self
                .decisions
                .iter()
                .filter(|decision| !decision.persisted)
                .cloned()
                .collect(),
        }
    }

    /// The summary `read` returns.
    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        let unsaved = self.unsaved();
        Snapshot {
            status: self.status,
            level: self.permissions.level,
            annotation_revision: self.annotations.revision,
            persisted_revision: self.persisted_revision,
            selection_revision: self.selection_revision,
            view: self.view.clone(),
            selection: self.selection.clone(),
            annotations: self.annotations.annotations.len(),
            decisions: self.decisions.len(),
            unsaved_changes: unsaved.changes.len(),
            unsaved_decisions: unsaved.decisions.len(),
            respecify: self
                .respecify
                .iter()
                .map(|entry| entry.annotation_id.clone())
                .collect(),
        }
    }

    /// The decisions made on the current display, latest per annotation.
    #[must_use]
    pub fn current_decisions(&self) -> Vec<&Decision> {
        let mut latest: BTreeMap<&str, &Decision> = BTreeMap::new();
        for decision in &self.decisions {
            if decision.display_revision == self.display.display_revision {
                latest.insert(&decision.annotation_id, decision);
            }
        }
        latest.into_values().collect()
    }

    /// Applies one command given as JSON; a command that does not parse is
    /// rejected as `invalid_command`.
    pub fn apply_value(&mut self, command: &Value, document: Option<&SessionDocument>) -> Outcome {
        match serde_json::from_value::<Command>(command.clone()) {
            Ok(command) => self.apply(&command, document),
            Err(error) => {
                let request_id = command
                    .get("requestId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                self.refuse(
                    &request_id,
                    Vec::new(),
                    Rejection::new(
                        RejectCode::InvalidCommand,
                        format!("not a session command: {error}"),
                    ),
                )
            }
        }
    }

    /// Applies one command. `document` is the document of the session's
    /// display; approving, editing and the export formats that resolve
    /// annotations need it, and a document of another display is refused.
    /// A rejected command changes nothing, except that a command arriving
    /// at or after `expiresAt` expires the session.
    pub fn apply(&mut self, command: &Command, document: Option<&SessionDocument>) -> Outcome {
        let kind = command.action.kind();
        let request = command.request_id.as_str();
        if request.trim().is_empty() {
            return self.refuse(
                request,
                Vec::new(),
                Rejection::new(RejectCode::InvalidCommand, "a command needs a requestId"),
            );
        }
        if !major_is_one(&command.schema_version) {
            return self.refuse(
                request,
                Vec::new(),
                Rejection::new(
                    RejectCode::UnsupportedVersion,
                    format!(
                        "command schema {} is not read by this version",
                        command.schema_version
                    ),
                ),
            );
        }
        if command.session_id != self.session_id {
            let replaced = self
                .history
                .iter()
                .any(|link| link.session_id == command.session_id);
            let message = if replaced {
                format!(
                    "the command is for {}, which this session replaced; its target may be outdated, so make it again on {}",
                    command.session_id, self.session_id
                )
            } else {
                format!(
                    "the command is for session {}, this is {}",
                    command.session_id, self.session_id
                )
            };
            return self.refuse(
                request,
                Vec::new(),
                Rejection::new(RejectCode::SessionMismatch, message)
                    .values(&command.session_id, &self.session_id),
            );
        }
        if command.document_id != self.source.document_id {
            return self.refuse(
                request,
                Vec::new(),
                Rejection::new(
                    RejectCode::DocumentMismatch,
                    format!(
                        "the command is for document {}, the session's is {}",
                        command.document_id, self.source.document_id
                    ),
                )
                .values(&command.document_id, &self.source.document_id),
            );
        }
        let digest = command_digest(command);
        if let Some(entry) = self.log.iter().find(|entry| entry.request_id == request) {
            if entry.digest == digest {
                return Outcome {
                    request_id: request.into(),
                    status: OutcomeStatus::Duplicate,
                    events: entry.events.clone(),
                    rejection: None,
                };
            }
            return self.refuse(
                request,
                Vec::new(),
                Rejection::new(
                    RejectCode::RequestConflict,
                    format!(
                        "request {request} was already applied with different content; give a new request a new id"
                    ),
                )
                .values(&entry.digest, &digest),
            );
        }
        if self.status != SessionStatus::Open && kind != CommandKind::Read {
            let status = self.status;
            return self.refuse(
                request,
                Vec::new(),
                Rejection::new(
                    RejectCode::SessionClosed,
                    format!(
                        "the session is {}; open or re-create one to continue",
                        serde_json::to_value(status)
                            .ok()
                            .and_then(|value| value.as_str().map(str::to_string))
                            .unwrap_or_default()
                    ),
                ),
            );
        }
        let at = match command.at.as_deref().map(|text| instant(text, "at")) {
            Some(Err(message)) => {
                return self.refuse(
                    request,
                    Vec::new(),
                    Rejection::new(RejectCode::InvalidCommand, message),
                );
            }
            Some(Ok(at)) => Some(at),
            None => None,
        };
        if self.status == SessionStatus::Open
            && let (Some(at), Some(expires)) = (at, self.expires_at.as_deref())
            && instant(expires, "expiresAt").is_ok_and(|expires| at >= expires)
        {
            self.status = SessionStatus::Expired;
            self.closed_at = command.at.clone();
            let unsaved = self.unsaved();
            let event = self.event(Some(request), EventBody::SessionExpired { unsaved });
            return self.refuse(
                request,
                vec![event],
                Rejection::new(
                    RejectCode::SessionExpired,
                    format!("the session expired at {expires}; what was not saved is in the sessionExpired event", expires = self.expires_at.clone().unwrap_or_default()),
                ),
            );
        }
        if !self.permissions.level.allows(kind) {
            return self.refuse(
                request,
                Vec::new(),
                Rejection::new(
                    RejectCode::PermissionDenied,
                    format!(
                        "{} needs {} access; the host granted {}",
                        kind.name(),
                        kind.required_level().name(),
                        self.permissions.level.name()
                    ),
                )
                .values(kind.required_level(), self.permissions.level),
            );
        }
        match &command.expected_display_revision {
            Some(expected) if *expected != self.display.display_revision => {
                return self.refuse(
                    request,
                    Vec::new(),
                    Rejection::new(
                        RejectCode::DisplayMismatch,
                        "the command was made on another display; nothing was applied to the current layout. Specify the target again on this display",
                    )
                    .values(expected, &self.display.display_revision),
                );
            }
            None if kind.changes_annotations() => {
                return self.refuse(
                    request,
                    Vec::new(),
                    Rejection::new(
                        RejectCode::RevisionRequired,
                        format!("{} needs expectedDisplayRevision", kind.name()),
                    ),
                );
            }
            _ => {}
        }
        match command.expected_revision {
            Some(expected) if expected != self.annotations.revision => {
                return self.refuse(
                    request,
                    Vec::new(),
                    Rejection::new(
                        RejectCode::StaleRevision,
                        format!(
                            "the annotations are at revision {}, not {expected}: another change came first. Read the session and decide again",
                            self.annotations.revision
                        ),
                    )
                    .values(expected, self.annotations.revision),
                );
            }
            None if kind.changes_annotations() => {
                return self.refuse(
                    request,
                    Vec::new(),
                    Rejection::new(
                        RejectCode::RevisionRequired,
                        format!("{} needs expectedRevision", kind.name()),
                    ),
                );
            }
            _ => {}
        }
        if let Some(document) = document
            && (document.display_revision != self.display.display_revision
                || document.manifest.document_id != self.source.document_id)
        {
            return self.refuse(
                request,
                Vec::new(),
                Rejection::new(
                    RejectCode::DisplayMismatch,
                    "the document given is not the session's display; nothing was applied",
                )
                .values(&self.display.display_revision, &document.display_revision),
            );
        }
        let mut next = self.clone();
        match next.dispatch(command, document) {
            Ok(bodies) => {
                let events: Vec<Event> = bodies
                    .into_iter()
                    .map(|body| next.event(Some(request), body))
                    .collect();
                if kind != CommandKind::Read {
                    next.log.push(LogEntry {
                        request_id: request.into(),
                        digest,
                        kind,
                        events: events.clone(),
                    });
                }
                *self = next;
                Outcome {
                    request_id: request.into(),
                    status: OutcomeStatus::Applied,
                    events,
                    rejection: None,
                }
            }
            Err(rejection) => self.refuse(request, Vec::new(), rejection),
        }
    }

    fn event(&mut self, request: Option<&str>, body: EventBody) -> Event {
        self.sequence += 1;
        Event {
            schema_version: SCHEMA_VERSION.into(),
            session_id: self.session_id.clone(),
            sequence: Some(self.sequence),
            request_id: request.map(str::to_string),
            annotation_revision: self.annotations.revision,
            display_revision: self.display.display_revision.clone(),
            body,
        }
    }

    fn refuse(&self, request: &str, mut events: Vec<Event>, rejection: Rejection) -> Outcome {
        events.push(Event {
            schema_version: SCHEMA_VERSION.into(),
            session_id: self.session_id.clone(),
            sequence: None,
            request_id: (!request.is_empty()).then(|| request.to_string()),
            annotation_revision: self.annotations.revision,
            display_revision: self.display.display_revision.clone(),
            body: EventBody::CommandRejected {
                rejection: rejection.clone(),
            },
        });
        Outcome {
            request_id: request.into(),
            status: OutcomeStatus::Rejected,
            events,
            rejection: Some(rejection),
        }
    }

    fn page_allowed(&self, page_id: &str) -> Result<&DisplayPage, Rejection> {
        let page = self
            .display
            .pages
            .iter()
            .find(|page| page.page_id == page_id)
            .ok_or_else(|| {
                Rejection::new(
                    RejectCode::PageOutOfRange,
                    format!("the display has no page {page_id}"),
                )
            })?;
        if !self.permissions.pages.iter().any(|page| page == page_id) {
            return Err(Rejection::new(
                RejectCode::PageOutOfRange,
                format!("the host did not grant {page_id}"),
            )
            .values(page_id, &self.permissions.pages));
        }
        Ok(page)
    }

    fn require(
        document: Option<&SessionDocument>,
        kind: CommandKind,
    ) -> Result<&SessionDocument, Rejection> {
        document.ok_or_else(|| {
            Rejection::new(
                RejectCode::DocumentRequired,
                format!(
                    "{} checks its target on the display: pass the document (manifest and element indexes)",
                    kind.name()
                ),
            )
        })
    }

    /// Fills in the source and rendition of a target made in this session,
    /// and refuses one made on another.
    fn stamp(&self, annotation: &mut Annotation) -> Result<(), Rejection> {
        let target = &mut annotation.target;
        if target.document_id != self.source.document_id {
            return Err(Rejection::new(
                RejectCode::DocumentMismatch,
                format!(
                    "the annotation is for {}, the session's document is {}",
                    target.document_id, self.source.document_id
                ),
            ));
        }
        if let Some(sha) = &target.source_sha256
            && *sha != self.source.source_sha256
        {
            return Err(Rejection::new(
                RejectCode::DisplayMismatch,
                "the annotation was made on another revision of the source",
            )
            .values(sha, &self.source.source_sha256));
        }
        if let Some(rendition) = &target.rendition_id
            && *rendition != self.display.rendition_id
        {
            return Err(Rejection::new(
                RejectCode::DisplayMismatch,
                "the annotation was made on another rendition; re-anchor it first",
            )
            .values(rendition, &self.display.rendition_id));
        }
        target.source_sha256 = Some(self.source.source_sha256.clone());
        target.rendition_id = Some(self.display.rendition_id.clone());
        Ok(())
    }

    fn validate_annotation(
        &self,
        annotation: &Annotation,
        document: Option<&SessionDocument>,
    ) -> Result<(), Rejection> {
        let value = serde_json::json!({
            "schemaVersion": SCHEMA_VERSION,
            "documentId": self.source.document_id,
            "annotations": [annotation],
        });
        let report = match document {
            Some(document) => {
                super::annotation::validate(&value, Some(&document.manifest), &document.indexes)
            }
            None => super::annotation::validate(&value, None, &[]),
        };
        if report.valid {
            return Ok(());
        }
        let messages: Vec<String> = report
            .issues
            .iter()
            .filter(|issue| issue.severity == super::annotation::Severity::Error)
            .take(3)
            .map(|issue| format!("{}: {}", issue.path, issue.message))
            .collect();
        Err(Rejection::new(
            RejectCode::InvalidAnnotation,
            messages.join("; "),
        ))
    }

    fn change(
        &self,
        command: &Command,
        kind: ChangeKind,
        annotation_id: &str,
        before: Option<Annotation>,
        after: Option<Annotation>,
    ) -> Change {
        Change {
            revision: self.annotations.revision,
            request_id: command.request_id.clone(),
            kind,
            annotation_id: annotation_id.into(),
            display_revision: self.display.display_revision.clone(),
            by: command.actor.as_ref().map(|actor| actor.id.clone()),
            at: command.at.clone(),
            before,
            after,
            persisted: false,
        }
    }

    fn dispatch(
        &mut self,
        command: &Command,
        document: Option<&SessionDocument>,
    ) -> Result<Vec<EventBody>, Rejection> {
        let by = command.actor.as_ref().map(|actor| actor.id.clone());
        let revision = self.annotations.revision;
        match &command.action {
            Action::Read => Ok(vec![EventBody::SessionRead {
                snapshot: self.snapshot(),
            }]),
            Action::View { view } => {
                self.page_allowed(&view.page_id)?;
                if let Some(viewport) = &view.viewport {
                    view_to_page(1.0, 1.0, viewport, view.rotation)
                        .map_err(|message| Rejection::new(RejectCode::InvalidCommand, message))?;
                } else if !matches!(view.rotation.rem_euclid(360), 0 | 90 | 180 | 270) {
                    return Err(Rejection::new(
                        RejectCode::InvalidCommand,
                        "a view turns the page by 0, 90, 180 or 270 degrees",
                    ));
                }
                let mut view = view.clone();
                view.rotation = view.rotation.rem_euclid(360);
                self.view = Some(view.clone());
                Ok(vec![EventBody::ViewChanged { view }])
            }
            Action::Select {
                page_id,
                selectors,
                region,
            } => {
                let page = self.page_allowed(page_id)?.clone();
                let mut chosen = Vec::new();
                for selector in selectors {
                    match document.and_then(|document| document.page(page_id)) {
                        Some(manifest) => {
                            chosen.push(to_page_points(selector, manifest).map_err(|message| {
                                Rejection::new(RejectCode::InvalidCommand, message)
                            })?)
                        }
                        None => chosen.push(selector.clone()),
                    }
                }
                if let Some(region) = region {
                    let view = region
                        .view
                        .clone()
                        .or_else(|| self.view.clone())
                        .ok_or_else(|| {
                            Rejection::new(
                                RejectCode::InvalidCommand,
                                "a region needs a view: give region.view or send view first",
                            )
                        })?;
                    if view.page_id != *page_id {
                        return Err(Rejection::new(
                            RejectCode::InvalidCommand,
                            format!(
                                "the region was drawn on {}, the selection is on {page_id}",
                                view.page_id
                            ),
                        ));
                    }
                    chosen.push(
                        region_selector(page.width, page.height, &view, &region.points).map_err(
                            |message| Rejection::new(RejectCode::InvalidCommand, message),
                        )?,
                    );
                }
                self.selection_revision += 1;
                self.selection = if chosen.is_empty() {
                    None
                } else {
                    let check = document.map(|document| {
                        check_target(
                            &probe(&self.source.document_id, page_id, chosen.clone()),
                            document,
                        )
                    });
                    Some(Selection {
                        revision: self.selection_revision,
                        page_id: page_id.clone(),
                        selectors: chosen,
                        display_revision: self.display.display_revision.clone(),
                        check,
                        by,
                        at: command.at.clone(),
                    })
                };
                Ok(vec![EventBody::SelectionChanged {
                    selection_revision: self.selection_revision,
                    selection: self.selection.clone(),
                }])
            }
            Action::Propose { annotation } => {
                let mut annotation = annotation.clone();
                self.stamp(&mut annotation)?;
                self.page_allowed(&annotation.target.page_id)?;
                if annotation.review.status.is_decided() {
                    return Err(Rejection::new(
                        RejectCode::InvalidAnnotation,
                        "a proposal cannot carry a decision; propose it undecided and approve or reject it",
                    ));
                }
                self.validate_annotation(&annotation, document)?;
                let before = self.annotations.clone();
                let report = merge_candidates(&mut self.annotations, vec![annotation], revision)
                    .map_err(|conflict| {
                        Rejection::new(RejectCode::StaleRevision, conflict.to_string())
                    })?;
                let mut ids: Vec<String> = Vec::new();
                for id in report
                    .added
                    .iter()
                    .chain(&report.updated)
                    .chain(&report.conflicts)
                {
                    if ids.contains(id) {
                        continue;
                    }
                    ids.push(id.clone());
                    let change = self.change(
                        command,
                        ChangeKind::Propose,
                        id,
                        before.get(id).cloned(),
                        self.annotations.get(id).cloned(),
                    );
                    self.changes.push(change);
                }
                Ok(vec![EventBody::ProposalChanged {
                    change: ChangeKind::Propose,
                    annotation_ids: ids,
                    conflicts: report.conflicts,
                }])
            }
            Action::Edit { annotation, remove } => match (annotation, remove) {
                (None, Some(id)) => {
                    let existing = self.annotations.get(id).cloned().ok_or_else(|| {
                        Rejection::new(RejectCode::NotFound, format!("no annotation {id}"))
                    })?;
                    self.page_allowed(&existing.target.page_id)?;
                    self.annotations.remove(id, revision).map_err(|conflict| {
                        Rejection::new(RejectCode::StaleRevision, conflict.to_string())
                    })?;
                    let change = self.change(command, ChangeKind::Remove, id, Some(existing), None);
                    self.changes.push(change);
                    self.respecify.retain(|entry| entry.annotation_id != *id);
                    Ok(vec![EventBody::ProposalChanged {
                        change: ChangeKind::Remove,
                        annotation_ids: vec![id.clone()],
                        conflicts: Vec::new(),
                    }])
                }
                (Some(annotation), None) => {
                    let document = Self::require(document, CommandKind::Edit)?;
                    let mut annotation = annotation.clone();
                    self.stamp(&mut annotation)?;
                    self.page_allowed(&annotation.target.page_id)?;
                    self.validate_annotation(&annotation, Some(document))?;
                    let check = check_target(&annotation, document);
                    if check.status != ResolutionStatus::Resolved {
                        return Err(unresolved(&annotation.id, &check));
                    }
                    let existing = self.annotations.get(&annotation.id).cloned();
                    match &existing {
                        Some(existing) => {
                            annotation.review = existing.review.clone();
                            annotation.created = existing.created.clone();
                            let changed = existing.target.selectors != annotation.target.selectors
                                || existing.target.page_id != annotation.target.page_id
                                || existing.body != annotation.body;
                            if changed && existing.review.status.is_decided() {
                                annotation.review.status = ReviewStatus::NeedsReview;
                                annotation.review.requires_review = true;
                                annotation.review.history.push(ReviewEvent {
                                    status: ReviewStatus::NeedsReview,
                                    by: by.clone(),
                                    at: command.at.clone(),
                                    note: Some("changed after it was decided; decide again".into()),
                                });
                            }
                        }
                        None if annotation.review.status.is_decided() => {
                            return Err(Rejection::new(
                                RejectCode::InvalidAnnotation,
                                "a new annotation cannot carry a decision; add it undecided and approve or reject it",
                            ));
                        }
                        None => {}
                    }
                    if command.at.is_some() {
                        annotation.modified = command.at.clone();
                    }
                    let id = annotation.id.clone();
                    self.annotations
                        .upsert(annotation, revision)
                        .map_err(|conflict| {
                            Rejection::new(RejectCode::StaleRevision, conflict.to_string())
                        })?;
                    let change = self.change(
                        command,
                        ChangeKind::Edit,
                        &id,
                        existing,
                        self.annotations.get(&id).cloned(),
                    );
                    self.changes.push(change);
                    Ok(vec![EventBody::ProposalChanged {
                        change: ChangeKind::Edit,
                        annotation_ids: vec![id],
                        conflicts: Vec::new(),
                    }])
                }
                _ => Err(Rejection::new(
                    RejectCode::InvalidCommand,
                    "edit takes either annotation or remove",
                )),
            },
            Action::Approve {
                annotation_id,
                note,
                corrected,
            } => {
                let document = Self::require(document, CommandKind::Approve)?;
                let status = if *corrected {
                    ReviewStatus::Corrected
                } else {
                    ReviewStatus::Accepted
                };
                self.decide(command, annotation_id, status, note, Some(document))
            }
            Action::Reject {
                annotation_id,
                note,
            } => self.decide(
                command,
                annotation_id,
                ReviewStatus::Rejected,
                note,
                document,
            ),
            Action::Save => Ok(vec![EventBody::SaveRequested {
                annotations: self.annotations.clone(),
                unsaved: self.unsaved(),
            }]),
            Action::ConfirmSave { revision: stored } => {
                if *stored > self.annotations.revision || *stored < self.persisted_revision {
                    return Err(Rejection::new(
                        RejectCode::StaleRevision,
                        format!(
                            "a stored revision is between {} and {}",
                            self.persisted_revision, self.annotations.revision
                        ),
                    )
                    .values(stored, self.annotations.revision));
                }
                for change in &mut self.changes {
                    if change.revision <= *stored {
                        change.persisted = true;
                    }
                }
                for decision in &mut self.decisions {
                    if decision.annotation_revision <= *stored {
                        decision.persisted = true;
                    }
                }
                self.persisted_revision = *stored;
                Ok(vec![EventBody::Saved { revision: *stored }])
            }
            Action::Export { format } => {
                if !self
                    .permissions
                    .outputs
                    .iter()
                    .any(|output| output == format)
                {
                    return Err(Rejection::new(
                        RejectCode::OutputNotAllowed,
                        format!("the host did not grant the {format} output"),
                    )
                    .values(format, &self.permissions.outputs));
                }
                match format.as_str() {
                    "annotations" => Ok(vec![EventBody::Exported {
                        format: format.clone(),
                        content: pretty(&self.annotations),
                        files: BTreeMap::new(),
                        warnings: Vec::new(),
                    }]),
                    "decisions" => Ok(vec![EventBody::Exported {
                        format: format.clone(),
                        content: pretty(&self.decisions),
                        files: BTreeMap::new(),
                        warnings: Vec::new(),
                    }]),
                    name => {
                        let export_format = ExportFormat::from_name(name).ok_or_else(|| {
                            Rejection::new(
                                RejectCode::InvalidCommand,
                                format!("{name} is not an output"),
                            )
                        })?;
                        let document = Self::require(document, CommandKind::Export)?;
                        let resolutions =
                            resolve_all(&self.annotations, &document.manifest, &document.indexes);
                        let written = export(
                            &self.annotations,
                            &document.manifest,
                            &resolutions,
                            export_format,
                        );
                        Ok(vec![EventBody::Exported {
                            format: written.format,
                            content: written.content,
                            files: written.files,
                            warnings: written.warnings,
                        }])
                    }
                }
            }
            Action::Renew {
                expires_at,
                permissions,
            } => {
                if let Some(time) = expires_at {
                    instant(time, "expiresAt")
                        .map_err(|message| Rejection::new(RejectCode::InvalidCommand, message))?;
                    self.expires_at = Some(time.clone());
                }
                if let Some(narrower) = permissions {
                    let mut narrower = narrower.clone();
                    if narrower.pages.is_empty() {
                        narrower.pages = self.permissions.pages.clone();
                    }
                    let wider = narrower.level > self.permissions.level
                        || narrower
                            .pages
                            .iter()
                            .any(|page| !self.permissions.pages.contains(page))
                        || narrower
                            .outputs
                            .iter()
                            .any(|output| !self.permissions.outputs.contains(output));
                    if wider {
                        return Err(Rejection::new(
                            RejectCode::PermissionDenied,
                            "a running session's permissions can only narrow; open a new session to grant more",
                        )
                        .values(&self.permissions, &narrower));
                    }
                    if self
                        .view
                        .as_ref()
                        .is_some_and(|view| !narrower.pages.contains(&view.page_id))
                    {
                        self.view = None;
                    }
                    if self
                        .selection
                        .as_ref()
                        .is_some_and(|selection| !narrower.pages.contains(&selection.page_id))
                    {
                        self.selection = None;
                        self.selection_revision += 1;
                    }
                    self.permissions = narrower;
                }
                Ok(vec![EventBody::PermissionsChanged {
                    permissions: self.permissions.clone(),
                    expires_at: self.expires_at.clone(),
                }])
            }
            Action::SourceRevised { source_sha256 } => {
                if *source_sha256 == self.source.source_sha256 {
                    return Err(Rejection::new(
                        RejectCode::InvalidCommand,
                        "that is the session's own source revision",
                    ));
                }
                self.status = SessionStatus::Superseded;
                self.closed_at = command.at.clone();
                Ok(vec![EventBody::SourceRevised {
                    source_sha256: source_sha256.clone(),
                    unsaved: self.unsaved(),
                }])
            }
            Action::End => {
                self.status = SessionStatus::Ended;
                self.closed_at = command.at.clone();
                Ok(vec![EventBody::SessionEnded {
                    unsaved: self.unsaved(),
                }])
            }
            Action::Expire => {
                self.status = SessionStatus::Expired;
                self.closed_at = command.at.clone();
                Ok(vec![EventBody::SessionExpired {
                    unsaved: self.unsaved(),
                }])
            }
        }
    }

    fn decide(
        &mut self,
        command: &Command,
        annotation_id: &str,
        status: ReviewStatus,
        note: &Option<String>,
        document: Option<&SessionDocument>,
    ) -> Result<Vec<EventBody>, Rejection> {
        let revision = self.annotations.revision;
        let existing = self
            .annotations
            .get(annotation_id)
            .cloned()
            .ok_or_else(|| {
                Rejection::new(
                    RejectCode::NotFound,
                    format!("no annotation {annotation_id}"),
                )
            })?;
        self.page_allowed(&existing.target.page_id)?;
        let evidence = document.map(|document| check_target(&existing, document));
        if status != ReviewStatus::Rejected
            && let Some(check) = &evidence
            && check.status != ResolutionStatus::Resolved
        {
            return Err(unresolved(annotation_id, check));
        }
        let by = command.actor.as_ref().map(|actor| actor.id.clone());
        let mut decided = existing.clone();
        decided.review.status = status;
        decided.review.requires_review = false;
        decided.review.history.push(ReviewEvent {
            status,
            by: by.clone(),
            at: command.at.clone(),
            note: note.clone(),
        });
        if command.at.is_some() {
            decided.modified = command.at.clone();
        }
        self.annotations
            .upsert(decided, revision)
            .map_err(|conflict| Rejection::new(RejectCode::StaleRevision, conflict.to_string()))?;
        let after = self.annotations.get(annotation_id).cloned();
        let decision = Decision {
            decision_id: format!("decision-{}", command.request_id),
            annotation_id: annotation_id.into(),
            status,
            request_id: command.request_id.clone(),
            by,
            at: command.at.clone(),
            note: note.clone(),
            source_sha256: self.source.source_sha256.clone(),
            display_revision: self.display.display_revision.clone(),
            page_id: existing.target.page_id.clone(),
            annotation_revision: self.annotations.revision,
            target_revision: after.as_ref().map_or(0, |annotation| annotation.revision),
            selectors: existing.target.selectors.clone(),
            evidence,
            persisted: false,
        };
        let kind = if status == ReviewStatus::Rejected {
            ChangeKind::Reject
        } else {
            ChangeKind::Approve
        };
        let change = self.change(command, kind, annotation_id, Some(existing), after);
        self.changes.push(change);
        self.decisions.push(decision.clone());
        self.respecify
            .retain(|entry| entry.annotation_id != annotation_id);
        Ok(vec![EventBody::DecisionMade { decision }])
    }
}

fn unresolved(annotation_id: &str, check: &TargetCheck) -> Rejection {
    let status = serde_json::to_value(check.status)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default();
    let mut message = format!(
        "{annotation_id} is {status} on this display; nothing was applied. Point it at one place first"
    );
    if !check.notes.is_empty() {
        message.push_str(": ");
        message.push_str(&check.notes.join("; "));
    }
    Rejection::new(RejectCode::TargetUnresolved, message).values("resolved", status)
}

fn pretty(value: &impl Serialize) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

/// Applies `command` to a copy of `session`: the reducer as a pure function.
#[must_use]
pub fn reduce(
    session: &DocumentSession,
    command: &Command,
    document: Option<&SessionDocument>,
) -> (DocumentSession, Outcome) {
    let mut next = session.clone();
    let outcome = next.apply(command, document);
    (next, outcome)
}

/// Applies commands in order, each as JSON, and returns the final session
/// and every outcome. A rejected command does not stop the ones after it.
#[must_use]
pub fn replay(
    session: &DocumentSession,
    commands: &[Value],
    document: Option<&SessionDocument>,
) -> (DocumentSession, Vec<Outcome>) {
    let mut next = session.clone();
    let outcomes = commands
        .iter()
        .map(|command| next.apply_value(command, document))
        .collect();
    (next, outcomes)
}

/// What [`validate`] found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionValidation {
    /// `session`, `command`, `commands` or `event`.
    pub kind: String,
    pub valid: bool,
    pub issues: Vec<String>,
}

/// Checks a session, a command, an array of commands or an event given as
/// JSON: that it parses as this version's contract and, for a session,
/// that its revisions, decisions, pages and log agree with each other and,
/// with `document`, that the document is the session's display. `kind`
/// may be left out to tell by the fields.
#[must_use]
pub fn validate(
    value: &Value,
    kind: Option<&str>,
    document: Option<&SessionDocument>,
) -> SessionValidation {
    let kind = kind.unwrap_or_else(|| {
        if value.is_array() {
            "commands"
        } else if value.get("display").is_some() && value.get("permissions").is_some() {
            "session"
        } else if value.get("annotationRevision").is_some() {
            "event"
        } else {
            "command"
        }
    });
    let mut issues = Vec::new();
    match kind {
        "session" => match serde_json::from_value::<DocumentSession>(value.clone()) {
            Ok(session) => check_session(&session, document, &mut issues),
            Err(error) => issues.push(format!("not a session: {error}")),
        },
        "command" => {
            if let Err(error) = serde_json::from_value::<Command>(value.clone()) {
                issues.push(format!("not a command: {error}"));
            }
        }
        "commands" => match value.as_array() {
            Some(commands) => {
                for (position, command) in commands.iter().enumerate() {
                    if let Err(error) = serde_json::from_value::<Command>(command.clone()) {
                        issues.push(format!("[{position}]: not a command: {error}"));
                    }
                }
            }
            None => issues.push("commands are a JSON array".into()),
        },
        "event" => {
            if let Err(error) = serde_json::from_value::<Event>(value.clone()) {
                issues.push(format!("not an event: {error}"));
            }
        }
        other => issues.push(format!(
            "{other} is not a kind; use session, command, commands or event"
        )),
    }
    SessionValidation {
        kind: kind.into(),
        valid: issues.is_empty(),
        issues,
    }
}

fn check_session(
    session: &DocumentSession,
    document: Option<&SessionDocument>,
    issues: &mut Vec<String>,
) {
    if !major_is_one(&session.schema_version) {
        issues.push(format!(
            "schemaVersion {} is not read by this version",
            session.schema_version
        ));
    }
    if session.annotations.document_id != session.source.document_id {
        issues.push(format!(
            "annotations.documentId is {}, source.documentId {}",
            session.annotations.document_id, session.source.document_id
        ));
    }
    if session.persisted_revision > session.annotations.revision {
        issues.push(format!(
            "persistedRevision {} is past the annotation revision {}",
            session.persisted_revision, session.annotations.revision
        ));
    }
    let pages: Vec<&str> = session
        .display
        .pages
        .iter()
        .map(|page| page.page_id.as_str())
        .collect();
    for page in &session.permissions.pages {
        if !pages.contains(&page.as_str()) {
            issues.push(format!(
                "permissions.pages names {page}, not in the display"
            ));
        }
    }
    for output in &session.permissions.outputs {
        if !OUTPUTS.contains(&output.as_str()) {
            issues.push(format!("permissions.outputs names {output}, not an output"));
        }
    }
    if let Some(view) = &session.view
        && !pages.contains(&view.page_id.as_str())
    {
        issues.push(format!(
            "the view is on {}, not in the display",
            view.page_id
        ));
    }
    if let Some(selection) = &session.selection {
        if !pages.contains(&selection.page_id.as_str()) {
            issues.push(format!(
                "the selection is on {}, not in the display",
                selection.page_id
            ));
        }
        if selection.revision != session.selection_revision {
            issues.push("selection.revision is not selectionRevision".into());
        }
        if selection.display_revision != session.display.display_revision {
            issues.push("the selection was made on another display".into());
        }
    }
    for change in &session.changes {
        if change.revision > session.annotations.revision {
            issues.push(format!(
                "change {} of {} is past the annotation revision",
                change.request_id, change.annotation_id
            ));
        }
        if change.persisted != (change.revision <= session.persisted_revision)
            && change.kind != ChangeKind::Respecify
        {
            issues.push(format!(
                "change {} of {} is marked {} but the stored revision is {}",
                change.request_id,
                change.annotation_id,
                if change.persisted {
                    "stored"
                } else {
                    "unsaved"
                },
                session.persisted_revision
            ));
        }
    }
    let mut seen = std::collections::HashSet::new();
    for decision in &session.decisions {
        if !seen.insert(decision.decision_id.as_str()) {
            issues.push(format!("decision {} appears twice", decision.decision_id));
        }
        if !decision.status.is_decided() {
            issues.push(format!(
                "decision {} has an undecided status",
                decision.decision_id
            ));
        }
    }
    let mut requests = std::collections::HashSet::new();
    for entry in &session.log {
        if !requests.insert(entry.request_id.as_str()) {
            issues.push(format!("request {} is logged twice", entry.request_id));
        }
    }
    let report = super::annotation::validate_set(&session.annotations, None, &[]);
    for issue in report
        .issues
        .iter()
        .filter(|issue| issue.severity == super::annotation::Severity::Error)
    {
        issues.push(format!("annotations.{}: {}", issue.path, issue.message));
    }
    if let Some(document) = document {
        if document.manifest.document_id != session.source.document_id {
            issues.push(format!(
                "the document is {}, the session's {}",
                document.manifest.document_id, session.source.document_id
            ));
        }
        if document.display_revision != session.display.display_revision {
            issues.push(format!(
                "the document is display {}, the session's {}; re-create the session on it with reopen",
                document.display_revision, session.display.display_revision
            ));
        }
    }
}
