//! What a model is told before it answers: the variables it may name, what
//! the run was expected to do, and the frames and trace entries it may cite.

use serde_json::{Value, json};

use super::{HYPOTHESES_JSON_SCHEMA, Recording, Refusal, SCHEMA_VERSION, refusal};
use crate::counterexample::Prepared;
use crate::fwtrace::TraceIndex;

/// The fixed instructions, sent with [`context`].
pub const INSTRUCTIONS: &str = "You are given the recording of a robot's run that failed and the variables a simulation of the same scene can change. Say at which second the failure shows and which of the listed expectations the run did not meet. Then give hypotheses: one condition each that would explain the failure, with the variable it is, the value it would have had in the variable's unit, and the frames or firmware trace entries it rests on. Name only listed variables. When the condition you suspect is not listed (a slippery floor, a person in the way), keep the hypothesis, say it in words and leave variable and value null; do not choose the nearest variable instead. Leave value null when you cannot tell it. Cite frames by the timestamp_seconds of a frame that was returned to you. Several hypotheses are welcome, the most likely first. A simulation tries each of them; do not say that one is the cause.";

/// The entries of an index a model is shown, at most.
const MAX_ENTRIES: usize = 500;

/// Whether the index is of a run with the drawing of the scene.
pub(super) fn check_trace(trace: &TraceIndex, drawing: &str) -> Result<(), Refusal> {
    match &trace.source.sha256 {
        Some(source) if source != drawing => Err(refusal(
            "stale_trace",
            Some("trace"),
            format!(
                "the firmware trace index is of drawing {source}, the specification's is {drawing}"
            ),
        )),
        _ => Ok(()),
    }
}

/// The JSON a model gets beside the recording. `spec_sha256` is the hash of
/// the specification's file.
///
/// # Errors
///
/// When the index is of another drawing.
pub fn context(
    prepared: &Prepared,
    spec_sha256: &str,
    recording: &Recording,
    trace: Option<&TraceIndex>,
) -> Result<Value, Refusal> {
    let base = &prepared.base;
    let variables: Vec<Value> = prepared
        .parameters
        .iter()
        .map(|resolved| {
            let info = &resolved.info;
            json!({
                "id": info.id,
                "kind": info.kind,
                "effect": info.effect,
                "unit": info.unit,
                "base": info.base,
                "range": info.range,
                "whole_numbers": info.integer,
                "acts_on": resolved.provenance.iter().map(|p| json!({
                    "target": p.target, "id": p.id, "element_id": p.element_id,
                })).collect::<Vec<_>>(),
                "from_second": resolved.parameter.at,
                "note": resolved.parameter.note,
            })
        })
        .collect();
    let expectations: Vec<Value> = base
        .expectations
        .iter()
        .map(|expectation| serde_json::to_value(expectation).unwrap_or_default())
        .collect();
    let mut value = json!({
        "schema": "document-svg/failure-context",
        "schema_version": SCHEMA_VERSION,
        "instructions": INSTRUCTIONS,
        "spec": {"id": prepared.spec.id, "title": prepared.spec.title, "sha256": spec_sha256},
        "scene": {
            "drawing_sha256": prepared.scene.drawing_sha256,
            "contract_id": base.id,
            "title": base.title,
            "frame": prepared.scene.frame_id,
            "unit": prepared.scene.unit,
            "y_axis": prepared.scene.y_axis,
            "conditions": base.conditions.iter().map(|condition| json!({
                "id": condition.id,
                "kind": condition.kind,
                "element_id": condition.source.element_id,
                "geometry": condition.geometry,
            })).collect::<Vec<_>>(),
            "controller": base.scenario.controller,
        },
        "expectations": expectations,
        "variables": variables,
        "not_modelled": prepared.omitted,
        "recording": {
            "video_id": recording.video_id,
            "revision": recording.revision,
            "frames": recording.frames.iter().map(|frame| json!({
                "timestamp_seconds": frame.seconds,
                "sha256": frame.sha256,
                "pose": frame.pose,
            })).collect::<Vec<_>>(),
        },
    });
    if let Some(trace) = trace {
        check_trace(trace, &prepared.scene.drawing_sha256)?;
        value["trace"] = json!({
            "run_id": trace.run_id,
            "reference_clock": trace.reference_clock,
            "note": "seconds here are of the trace's own clock, not of the recording",
            "operations": trace.operations.iter().take(MAX_ENTRIES).collect::<Vec<_>>(),
            "operations_left_out": trace.operations.len().saturating_sub(MAX_ENTRIES),
            "events": trace.events.iter().take(MAX_ENTRIES).collect::<Vec<_>>(),
            "events_left_out": trace.events.len().saturating_sub(MAX_ENTRIES),
            "flags": trace.flags.iter().take(MAX_ENTRIES).collect::<Vec<_>>(),
            "gaps": trace.action_gaps,
        });
    }
    value["answer_schema"] = answer_schema(prepared, spec_sha256, recording);
    Ok(value)
}

/// [`HYPOTHESES_JSON_SCHEMA`] for this specification and recording: only
/// its variables and expectations can be named.
#[must_use]
pub fn answer_schema(prepared: &Prepared, spec_sha256: &str, recording: &Recording) -> Value {
    let mut schema: Value = serde_json::from_str(HYPOTHESES_JSON_SCHEMA).unwrap_or_default();
    let properties = &mut schema["properties"];
    for (name, value) in [
        ("spec_id", prepared.spec.id.as_str()),
        ("spec_sha256", spec_sha256),
        ("video_id", &recording.video_id),
        ("revision", &recording.revision),
    ] {
        properties[name]["const"] = value.into();
    }
    properties["failure"]["properties"]["expectations"]["items"]["enum"] = prepared
        .base
        .expectations
        .iter()
        .map(|expectation| expectation.id())
        .collect();
    let mut names: Vec<Value> = prepared
        .parameters
        .iter()
        .map(|resolved| resolved.info.id.clone().into())
        .collect();
    names.push(Value::Null);
    properties["hypotheses"]["items"]["properties"]["variable"]["enum"] = names.into();
    schema
}
