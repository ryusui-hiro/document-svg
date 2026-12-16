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

use super::SCHEMA_VERSION;
use super::annotation::{Annotation, AnnotationSet, ReviewEvent, ReviewStatus, merge_candidates};
use super::export::{ExportFormat, export};
use super::geometry::view_to_page;
use super::resolve::{ResolutionStatus, resolve_all};

mod model;
mod target;

pub use model::{
    AccessLevel, Action, Actor, ActorKind, Change, ChangeKind, Command, CommandKind, ConverterRef,
    Decision, DisplayIdentity, DisplayPage, DisplayRegion, DocumentSession, Event, EventBody,
    LogEntry, OUTPUTS, OpenOptions, Outcome, OutcomeStatus, Permissions, RejectCode, Rejection,
    ReopenReport, Respecify, SESSION_OPERATIONS, Selection, SessionCapabilities, SessionDocument,
    SessionLink, SessionStatus, Snapshot, SourceIdentity, TargetCheck, Unsaved, View,
};
pub use target::{
    check_target, command_digest, display_revision, propose_commands, region_selector,
};
use target::{instant, probe, to_page_points};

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
