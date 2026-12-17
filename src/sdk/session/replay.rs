//! The reducer as a pure function, replay of a command log, and validation
//! of a stored session against its document.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    ChangeKind, Command, DocumentSession, Event, OUTPUTS, Outcome, SessionDocument, major_is_one,
};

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
    let report = crate::sdk::annotation::validate_set(&session.annotations, None, &[]);
    for issue in report
        .issues
        .iter()
        .filter(|issue| issue.severity == crate::sdk::annotation::Severity::Error)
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
