//! The session and binding tools: read and check an annotation session a
//! host keeps and dry-run commands on a copy, and show field observations
//! on the drawing elements a binding document names.
//!
//! A host applies commands with a runtime that has the reducer; these tools
//! write nothing. Their schemas live here beside them, and
//! [`super::tools`] lists them where they have always been.

use base64::Engine;
use serde_json::{Value, json};

use super::Server;

impl Server {
    /// The document given as `document` / `document_path` (the JSON
    /// indexDocument returns), or the file at `input` indexed under the
    /// session's document id.
    fn session_document(
        &self,
        arguments: &Value,
        document_id: Option<&str>,
    ) -> Result<Option<crate::sdk::SessionDocument>, String> {
        if !arguments["document"].is_null() || arguments["document_path"].is_string() {
            let value = self.json_argument(arguments, "document", "document_path")?;
            return crate::sdk::json::session_document(&value).map(Some);
        }
        if arguments["input"].as_str().is_none() {
            return Ok(None);
        }
        let id = document_id.map(|id| json!({"documentId": id}));
        let indexed = self.indexed(arguments, "input", id.as_ref(), false)?;
        let indexes = indexed.indexes();
        crate::sdk::SessionDocument::new(indexed.manifest, indexes).map(Some)
    }

    pub(super) fn read_session(&self, arguments: &Value) -> Result<Value, String> {
        use crate::sdk::session::{DocumentSession, OutcomeStatus, replay};
        let value = self.json_argument(arguments, "session", "session_path")?;
        let session: DocumentSession = serde_json::from_value(value)
            .map_err(|problem| format!("not a session ({problem}); validate_session says why"))?;
        let document = self.session_document(arguments, Some(&session.source.document_id))?;
        let mut summary = json!({
            "sessionId": session.session_id,
            "status": session.status,
            "source": session.source,
            "displayRevision": session.display.display_revision,
            "renditionId": session.display.rendition_id,
            "permissions": session.permissions,
            "capabilities": session.capabilities,
            "snapshot": session.snapshot(),
            "currentDecisions": session.current_decisions(),
            "otherDecisions": session.decisions.iter()
                .filter(|decision| decision.display_revision != session.display.display_revision)
                .map(|decision| &decision.decision_id).collect::<Vec<_>>(),
            "respecify": session.respecify,
            "unsaved": session.unsaved(),
            "recovered": session.recovered.len(),
        });
        let mut notes = Vec::new();
        if let Some(document) = &document {
            let same = document.display_revision == session.display.display_revision;
            summary["documentDisplayRevision"] = json!(document.display_revision);
            if !same {
                notes.push("the document is another display than the session's: decisions are not in force on it; re-create the session on it (docsvg session reopen) to list what to specify again".to_string());
            }
        }
        if !arguments["commands"].is_null() || arguments["commands_path"].is_string() {
            let commands = self.json_argument(arguments, "commands", "commands_path")?;
            let commands = commands
                .get("commands")
                .unwrap_or(&commands)
                .as_array()
                .cloned()
                .ok_or("commands are a JSON array")?;
            let (after, outcomes) = replay(&session, &commands, document.as_ref());
            let rejected = outcomes
                .iter()
                .filter(|outcome| outcome.status == OutcomeStatus::Rejected)
                .count();
            notes.push(format!(
                "dry run of {} command(s): {rejected} rejected; nothing was written",
                outcomes.len()
            ));
            summary["dryRun"] = json!({"outcomes": outcomes, "snapshot": after.snapshot()});
        }
        let snapshot = session.snapshot();
        Ok(json!([{"type": "text", "text": format!(
            "Session {} is {} ({} access) at annotation revision {} (stored {}), {} decision(s), {} unsaved change(s), {} to specify again.{}\n{}",
            session.session_id,
            serde_json::to_value(session.status).ok().and_then(|value| value.as_str().map(str::to_string)).unwrap_or_default(),
            session.permissions.level.name(),
            snapshot.annotation_revision,
            snapshot.persisted_revision,
            snapshot.decisions,
            snapshot.unsaved_changes,
            snapshot.respecify.len(),
            notes.iter().map(|note| format!("\n{note}")).collect::<String>(),
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        )}]))
    }

    pub(super) fn validate_session(&self, arguments: &Value) -> Result<Value, String> {
        let value = self.json_argument(arguments, "value", "path")?;
        let document_id = value["source"]["documentId"]
            .as_str()
            .or_else(|| value["documentId"].as_str())
            .map(str::to_string);
        let document = self.session_document(arguments, document_id.as_deref())?;
        let report =
            crate::sdk::session::validate(&value, arguments["kind"].as_str(), document.as_ref());
        Ok(json!([{"type": "text", "text": format!(
            "{} {}: {} issue(s).\n{}",
            report.kind,
            if report.valid { "is valid" } else { "is not valid" },
            report.issues.len(),
            serde_json::to_string_pretty(&report).unwrap_or_default()
        )}]))
    }
}

impl Server {
    /// A JSON value given inline (object, array or JSON text) or read from
    /// an allowed path, as text: observations may be JSON Lines.
    fn text_argument(
        &self,
        arguments: &Value,
        key: &str,
        path_key: &str,
    ) -> Result<String, String> {
        match (&arguments[key], arguments[path_key].as_str()) {
            (Value::String(text), _) => Ok(text.clone()),
            (Value::Null, Some(path)) => {
                let path = self.allowed(path)?;
                let bytes = crate::convert::read_limited_file(&path, 256 * 1024 * 1024, key)
                    .map_err(|problem| problem.to_string())?;
                String::from_utf8(bytes).map_err(|_| format!("{} is not UTF-8", path.display()))
            }
            (Value::Null, None) => Err(format!("give {key} or {path_key}")),
            (value, _) => Ok(value.to_string()),
        }
    }

    /// Applies observations to a bound drawing and shows the states over it.
    pub(super) fn evaluate_bindings(&self, arguments: &Value) -> Result<Value, String> {
        use crate::binding;
        let document =
            binding::parse_document(&self.text_argument(arguments, "binding", "binding_path")?)
                .map_err(|problem| problem.to_string())?;
        let observations: Vec<binding::Observation> = binding::read_records(
            "observations",
            &self.text_argument(arguments, "observations", "observations_path")?,
        )
        .map_err(|problem| problem.to_string())?;
        let drawing = self.allowed(arguments["drawing"].as_str().unwrap_or(""))?;
        if !drawing.is_file() {
            return Err(format!("{} is not a file", drawing.display()));
        }
        let indexed = crate::sdk::index_path(
            &drawing,
            &self.options.convert,
            crate::sdk::IndexOptions {
                document_id: Some(document.drawing.document_id.clone()),
                include_svg: true,
                ..crate::sdk::IndexOptions::default()
            },
        )
        .map_err(|problem| format!("could not index {}: {problem}", drawing.display()))?;
        let capabilities: Option<Vec<String>> = arguments["capabilities"].as_array().map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        });
        let evaluated = binding::evaluate_drawing(
            &document,
            &indexed,
            &observations,
            &binding::EvaluateOptions {
                now: arguments["now"].as_str().map(str::to_string),
                capabilities,
            },
        )
        .map_err(|problem| problem.to_string())?;
        let evaluation = &evaluated.evaluation;
        let mut content = Vec::new();
        if let Some((page, svg)) = evaluated.overlays.first() {
            let folder = tempfile::tempdir().map_err(|problem| problem.to_string())?;
            let svg_path = folder.path().join("state.svg");
            let png = folder.path().join("state.png");
            std::fs::write(&svg_path, svg).map_err(|problem| problem.to_string())?;
            crate::svg_to_document(&svg_path, &png, &crate::ReverseOptions::default())
                .map_err(|problem| format!("could not draw the overlay: {problem}"))?;
            let image = std::fs::read(&png).map_err(|problem| problem.to_string())?;
            content.push(json!({"type": "image", "mimeType": "image/png",
                "data": base64::engine::general_purpose::STANDARD.encode(image)}));
            content.push(json!({"type": "text", "text": format!(
                "{page} with each bound element in the colour of its state; dashed outlines are inferred or stale readings, and bindings that did not resolve are listed at the foot."
            )}));
        }
        let states: Vec<String> = evaluation
            .summary
            .states
            .iter()
            .map(|(state, count)| format!("{count} {state}"))
            .collect();
        content.push(json!({"type": "text", "text": format!(
            "{} binding(s) at {}: {}. {} re-observation request(s) ready, {} held; the drawing is {}. Requests ask for an observation only; nothing commands equipment or a robot.\n{}",
            evaluation.summary.bindings,
            evaluation.evaluated_at,
            states.join(", "),
            evaluation.summary.requests_ready,
            evaluation.summary.requests_held,
            evaluation.drawing.status,
            serde_json::to_string_pretty(evaluation).unwrap_or_default()
        )}));
        Ok(Value::Array(content))
    }
}

/// The session and binding tool schemas, listed after compare_annotations.
pub(super) fn tools(read_only: &Value) -> Vec<Value> {
    let tools = json!([
    {
        "name": "evaluate_bindings",
        "title": "Show observations on an equipment drawing",
        "description": "Apply field observations (values or states with observation and arrival times, evidence pictures and provenance: measured, device_reported, inferred from an image, manual) to the drawing elements a binding document ties to equipment and data points, and return the drawing with each bound element in the colour of its state as a PNG, plus the evaluation as JSON: per binding ok, out_of_range, unexpected_state, stale, missing, unreadable, unit_mismatch or unresolved, the observation used and its evidence, and re-observation requests (ready or held, with idempotent ids). Readings are ordered by observation time, not arrival; units are converted by a fixed table or reported as a mismatch; nothing is written, and nothing commands equipment or a robot.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "binding": {"type": ["object", "string"], "description": "The binding document (schemas/observation-binding-1.0.schema.json)."},
                "binding_path": {"type": "string"},
                "drawing": {"type": "string", "description": "Path to the drawing the bindings were made on (SVG, PDF or any format docsvg reads)."},
                "observations": {"type": ["array", "string"], "description": "Observations as an array or JSON Lines text."},
                "observations_path": {"type": "string", "description": "An observation JSONL file."},
                "now": {"type": "string", "description": "RFC 3339 time to judge at. Default: the latest received_at."},
                "capabilities": {"type": "array", "items": {"type": "string"}, "description": "What the re-observation executor can do; requests needing anything else are held."}
            },
            "required": ["drawing"]
        },
        "annotations": read_only
    },
    {
        "name": "read_session",
        "title": "Read an annotation session",
        "description": "Summarize an annotation session (schema 1.0 session JSON a host keeps): its status, permissions, source and display identities, annotation revision and what is stored, the decisions in force on its display and those made on other displays, what must be specified again, and the unsaved changes and decisions. With input, compares the document's display with the session's. With commands, applies them to a copy and returns every outcome (applied, duplicate or rejected with a code) without writing anything.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "session": {"type": ["object", "string"], "description": "The session JSON."},
                "session_path": {"type": "string", "description": "Or a path to it."},
                "input": {"type": "string", "description": "The document the session is on, to check its display and to resolve targets in a dry run."},
                "document": {"type": ["object", "string"], "description": "Or the document already indexed: {manifest, pages}."},
                "document_path": {"type": "string"},
                "commands": {"type": ["array", "string"], "description": "Commands to dry-run, in order."},
                "commands_path": {"type": "string"}
            }
        },
        "annotations": read_only
    },
    {
        "name": "validate_session",
        "title": "Check session, command or event JSON",
        "description": "Check a session, a command, a list of commands or an event against the session contract (schemas/1.0/session, command and event): that it parses and, for a session, that its revisions, decisions, pages and log agree. With input, also that the document is the session's display.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "value": {"type": ["object", "array", "string"], "description": "The JSON to check."},
                "path": {"type": "string", "description": "Or a path to it."},
                "kind": {"type": "string", "enum": ["session", "command", "commands", "event"]},
                "input": {"type": "string", "description": "The document, for a session."},
                "document": {"type": ["object", "string"], "description": "Or the document already indexed: {manifest, pages}."},
                "document_path": {"type": "string"}
            }
        },
        "annotations": read_only
    },
    ]);
    match tools {
        Value::Array(tools) => tools,
        _ => unreachable!("the session tools are a list"),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::super::tests::{call, session, session_replies};

    #[test]
    fn sessions_are_read_validated_and_dry_run_without_writing() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sdk-session");
        for name in [
            "sessions/review.json",
            "documents/layout-a.json",
            "documents/layout-b.json",
        ] {
            let target = folder.path().join(name.replace('/', "-"));
            std::fs::copy(fixtures.join(name), &target).unwrap();
        }
        let session: Value = serde_json::from_slice(
            &std::fs::read(folder.path().join("sessions-review.json")).unwrap(),
        )
        .unwrap();
        let before = std::fs::read(folder.path().join("sessions-review.json")).unwrap();
        let display = session["display"]["displayRevision"].clone();
        let replies = session_replies(
            folder.path(),
            &[
                call(
                    1,
                    "read_session",
                    json!({"session_path": "sessions-review.json",
                    "document_path": "documents-layout-b.json",
                    "commands": [
                        {"schemaVersion": "1.0", "requestId": "m-1", "sessionId": "session-a",
                         "documentId": "pump-record", "type": "read"},
                        {"schemaVersion": "1.0", "requestId": "m-2", "sessionId": "session-a",
                         "documentId": "pump-record", "type": "approve", "annotationId": "p-85",
                         "expectedRevision": 4, "expectedDisplayRevision": display}
                    ]}),
                ),
                call(
                    2,
                    "validate_session",
                    json!({"value": session, "document_path": "documents-layout-a.json"}),
                ),
                call(
                    3,
                    "validate_session",
                    json!({"value": {"sessionId": "x"}, "kind": "session"}),
                ),
                call(4, "read_session", json!({"session": {"not": "a session"}})),
            ],
        );
        let text = replies[0]["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(replies[0]["result"]["isError"], false, "{text}");
        assert!(
            text.contains("review access") && text.contains("another display"),
            "{text}"
        );
        assert!(text.contains("2 rejected; nothing was written"), "{text}");
        assert!(text.contains("display_mismatch"), "{text}");
        let valid = replies[1]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(valid.starts_with("session is valid"), "{valid}");
        let invalid = replies[2]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(invalid.starts_with("session is not valid"), "{invalid}");
        assert_eq!(replies[3]["result"]["isError"], true);
        assert_eq!(
            std::fs::read(folder.path().join("sessions-review.json")).unwrap(),
            before
        );
    }

    #[test]
    fn evaluate_bindings_draws_states_and_lists_requests() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/binding");
        for name in ["plant-rev-a.svg", "binding.json", "observations.jsonl"] {
            std::fs::copy(fixtures.join(name), folder.path().join(name)).unwrap();
        }
        let binding: Value =
            serde_json::from_str(&std::fs::read_to_string(fixtures.join("binding.json")).unwrap())
                .unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "evaluate_bindings",
                    json!({"binding_path": "binding.json", "drawing": "plant-rev-a.svg",
                           "observations_path": "observations.jsonl", "now": "2026-12-01T10:00:00Z",
                           "capabilities": ["gauge-photo"]}),
                ),
                call(
                    2,
                    "evaluate_bindings",
                    json!({"binding": binding, "drawing": "plant-rev-a.svg",
                           "observations": [], "now": "2026-12-01T10:00:00Z"}),
                ),
                call(
                    3,
                    "evaluate_bindings",
                    json!({"binding_path": "binding.json", "drawing": "/etc/hosts", "observations": []}),
                ),
            ],
        );
        let first = &replies[0]["result"];
        assert_eq!(first["isError"], false, "{first}");
        assert_eq!(first["content"][0]["type"], "image");
        let text = first["content"][2]["text"].as_str().unwrap();
        assert!(
            text.contains(
                "1 missing, 1 ok, 1 stale, 1 unreadable. 3 re-observation request(s) ready, 0 held"
            ),
            "{text}"
        );
        let second = replies[1]["result"]["content"][2]["text"].as_str().unwrap();
        assert!(second.contains("4 missing"), "{second}");
        assert_eq!(replies[2]["result"]["isError"], true);
    }
}
