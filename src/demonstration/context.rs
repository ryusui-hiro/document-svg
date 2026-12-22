//! What a model is told before it answers.

use serde_json::{Value, json};

use super::examine::look_up;
use super::{Refusal, SCHEMA_VERSION, STEPS_JSON_SCHEMA, Setup};
use crate::failure::Recording;
use crate::workcard::{Action, SourceDocument};

/// The fixed instructions, sent with [`context`].
pub const INSTRUCTIONS: &str = "You are given a recording of a person showing a task, the documents of the task, and the objects, places and actions a robot's work card can name. Divide the demonstration into steps, in order and without overlap. For each step give the seconds it takes in the recording, one action of the list, the object and, for place and move, the destination. When what the person does is none of the actions, keep the step, say it in words and leave action null; do not choose the nearest action. The same holds for an object or place that is not listed. Give the words of a document each step rests on as they are printed there, with the page and the numbers you take from them; a quote is looked up in the document, and a number that is not in it is not accepted. Leave grounds empty when no document says anything about the step. For pick, place and move draw on one frame that was shown to you, named by its timestamp_seconds and inside the step's time: a box around the object, a box around the destination, and an arrow from one to the other. Coordinates are fractions of the frame's width and height from its top left corner, from 0 to 1. A person reviews every step, and nothing you answer moves a robot.";

/// The JSON a model gets beside the recording and the documents.
/// `setup_sha256` is the hash of the setup's file.
///
/// # Errors
///
/// When the setup is not usable: a document is missing, or a quote of it is
/// not in its document.
pub fn context(
    setup: &Setup,
    setup_sha256: &str,
    documents: &[SourceDocument<'_>],
    recording: &Recording,
) -> Result<Value, Vec<Refusal>> {
    look_up(setup, documents, None)?;
    Ok(json!({
        "schema": "document-svg/demonstration-context",
        "schema_version": SCHEMA_VERSION,
        "instructions": INSTRUCTIONS,
        "task": {"card_id": setup.card_id, "title": setup.title, "description": setup.description},
        "actions": Action::ALL.map(|action| json!({
            "action": action,
            "needs_object": action.needs_object(),
            "needs_destination": action.needs_destination(),
        })),
        "objects": setup.objects,
        "locations": setup.locations,
        "limits": setup.limits,
        "documents": documents.iter().map(|document| json!({
            "role": document.role,
            "document_id": document.manifest.document_id,
            "source_sha256": document.manifest.source_sha256,
            "pages": document.manifest.page_count,
        })).collect::<Vec<_>>(),
        "recording": {
            "video_id": recording.video_id,
            "revision": recording.revision,
            "frames": recording.frames.iter().map(|frame| json!({
                "timestamp_seconds": frame.seconds,
                "sha256": frame.sha256,
                "size": frame.size,
            })).collect::<Vec<_>>(),
        },
        "answer_schema": answer_schema(setup, setup_sha256, recording),
    }))
}

/// [`STEPS_JSON_SCHEMA`] for this setup and recording: only its objects,
/// places and documents can be named.
#[must_use]
pub fn answer_schema(setup: &Setup, setup_sha256: &str, recording: &Recording) -> Value {
    let mut schema: Value = serde_json::from_str(STEPS_JSON_SCHEMA).unwrap_or_default();
    let properties = &mut schema["properties"];
    for (name, value) in [
        ("setup_sha256", setup_sha256),
        ("video_id", recording.video_id.as_str()),
        ("revision", &recording.revision),
    ] {
        properties[name]["const"] = value.into();
    }
    let step = &mut properties["steps"]["items"]["properties"];
    let or_null = |ids: Vec<&str>| {
        ids.into_iter()
            .map(Value::from)
            .chain([Value::Null])
            .collect::<Value>()
    };
    step["object"]["enum"] = or_null(setup.objects.iter().map(|o| o.id.as_str()).collect());
    step["destination"]["enum"] = or_null(setup.locations.iter().map(|l| l.id.as_str()).collect());
    step["grounds"]["items"]["properties"]["document"]["enum"] =
        setup.documents.iter().map(|d| d.role.as_str()).collect();
    schema
}
