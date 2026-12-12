//! Action sketches (RFC #325): points, boxes, arrows, paths and rotation
//! cues drawn on an observation or a document, as one typed contract that
//! a person, a model and a simulator can compare, edit and replay.
//!
//! The canonical form is a `RobotSketchDocument` 0.1 ([`RobotSketch`],
//! `schemas/robot-sketch-0.1.schema.json`). It keeps apart:
//!
//! - **what the sketch points at**: typed primitives with editing ids
//!   (`id`) apart from object track ids (`objectTrackId`), and relations
//!   (`part-of`, `move-to`, `avoid`, `inspect`) that are a meaning layer,
//!   never read from the shapes;
//! - **what it was drawn on**: the source by content hash, the fixed
//!   reference observation (`referenceObservationId`, camera, frame,
//!   capture time in a named clock domain, sequence, size, calibration);
//! - **the spaces**: canonical image pixels (or page points, or drawing
//!   units), the display transform to the preview (`imageToView`, composed
//!   from recorded crop, resize, letterbox, rotation and mirror steps) and
//!   the viewport (zoom, pan, device pixel ratio). Physical frames are
//!   never a sketch space: they are the result of a frame adapter;
//! - **revisions**: `planRevision`, `displayAssetRevision` (the background
//!   and its placement) and `viewportRevision` (the view only);
//! - **who**: provenance (`human-drawn`, `human-edit`, `model-proposed`,
//!   ...) and a review that counts only for the revision and content it
//!   names.
//!
//! [`validate`] checks it and names every failure with a code;
//! [`apply_patch`] applies typed edits on the revision they were made on
//! and refuses a stale one; [`render`] draws the editing overlay (SVG with
//! an element map and the sketch in its metadata) and [`policy_raster`]
//! the separate picture a policy would be given; [`import_svg`] reads a
//! hand-edited overlay back as a typed patch; [`project`] shows the
//! coordinates in view, device or page space without changing them;
//! [`resolve_physical`] asks a [`FrameResolutionAdapter`] for physical
//! coordinates and reports `resolved`, `missing-depth`, `ambiguous`,
//! `stale-calibration` or `unsupported`.
//!
//! [`PolicyAdapter`] is the seam to a sketch-conditioned policy.
//! [`ActionSketcherLiberoAdapter`] maps the contract to the answer JSON
//! the Action-Sketcher reference code is described to read (field shapes
//! unverified) and decodes responses under the rules the RFC lists: an
//! action in reasoning mode is discarded, never read as "stop"; an action
//! in action mode must match the profile's shape, units, normalization and
//! embodiment; a `<BOA>` in text grants nothing; malformed answers are
//! errors. Responses come from a [`RecordedPolicy`] or a [`FakePolicy`];
//! no model is run by this crate. [`replay`] drives a recording through
//! them and checks each event's expected outcome; [`metrics`] computes the
//! offline measures.

mod frame;
pub mod metrics;
mod model;
mod patch;
mod policy;
mod receipt;
mod render;
mod replay;
mod svg_import;
mod transform;
mod validate;

pub use frame::{
    DepthSample, DrawingFrameAdapter, FrameAdapterInfo, FrameResolutionAdapter, PhysicalResolution,
    PinholeCalibration, PinholeDepthAdapter, PlanarCalibration, PlanarFrameAdapter,
    PointResolution, ResolutionStatus, resolve_physical,
};
pub use model::*;
pub use patch::{AppliedSketch, PatchOp, PatchRejection, SketchPatch, apply_patch, parse_patch};
pub use policy::{
    ActionCandidate, ActionSketcherLiberoAdapter, ExecutionMode, FakePolicy, OFFICIAL_MAPPING,
    OfficialMapping, PolicyAdapter, PolicyBackend, PolicyDecision, PolicyInputBundle, PolicyMode,
    PolicyProfile, PolicyRequest, PolicyResponse, RasterProfile, RecordedPolicy, decode_answer,
    extract_answers,
};
pub use receipt::{
    CommandEnvelope, CommandLedger, LedgerOutcome, ReceiptCheck, ReceiptContext, ReceiptStatus,
    ValidationReceipt, check_receipt, issue_receipt,
};
pub use render::{
    DisplayProfile, ElementMapping, PolicyRaster, SKETCH_METADATA_ID, SketchRenderBundle,
    policy_raster, render,
};
pub use replay::{Recording, RecordingEvent, ReplayReport, ReplayStep, parse_recording, replay};
pub use svg_import::{ImportChange, SvgImport, import_svg};
pub use transform::{
    MATRIX_TOLERANCE, PagePlacement, ProjectedPrimitive, ROUND_TRIP_TOLERANCE_PX, SketchProjection,
    Target, compose_steps, project, round_trip_error, unproject, viewport_matrix,
};
pub use validate::{
    Issue, Severity, SketchValidation, ValidateOptions, ValidationStatus, validate, validate_text,
    validate_value,
};

use serde_json::Value;

use crate::sdk::manifest::sha256_hex;

/// The JSON Schema of sketches, patches, recordings, profiles, responses,
/// receipts and reports.
pub const SCHEMA: &str = include_str!("../../schemas/robot-sketch-0.1.schema.json");

/// `value` as compact JSON with every object's keys sorted.
#[must_use]
pub fn canonical_json(value: &Value) -> String {
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                let mut out = serde_json::Map::new();
                for key in keys {
                    out.insert(key.clone(), sorted(&map[key]));
                }
                Value::Object(out)
            }
            Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    serde_json::to_string(&sorted(value)).unwrap_or_default()
}

/// `sha256:` of the whole sketch as canonical JSON.
#[must_use]
pub fn canonical_hash(sketch: &RobotSketch) -> String {
    let value = serde_json::to_value(sketch).unwrap_or(Value::Null);
    format!("sha256:{}", sha256_hex(canonical_json(&value).as_bytes()))
}

/// `sha256:` of what a person confirms and a receipt rests on: the sketch
/// without its `review` and without the viewport (`viewportRevision`,
/// `viewport`, `viewWidth`, `viewHeight`), which only change how it is
/// looked at.
#[must_use]
pub fn content_hash(sketch: &RobotSketch) -> String {
    let mut value = serde_json::to_value(sketch).unwrap_or(Value::Null);
    if let Some(map) = value.as_object_mut() {
        map.remove("review");
        if let Some(display) = map.get_mut("display").and_then(Value::as_object_mut) {
            for key in ["viewportRevision", "viewport", "viewWidth", "viewHeight"] {
                display.remove(key);
            }
        }
    }
    format!("sha256:{}", sha256_hex(canonical_json(&value).as_bytes()))
}

/// Reads a sketch and validates it, returning the sketch only when it is
/// valid.
///
/// # Errors
///
/// The validation report, when the sketch does not read or is invalid.
pub fn parse_sketch(text: &str) -> Result<RobotSketch, Box<SketchValidation>> {
    let (sketch, report) = validate_text(text, &ValidateOptions::default());
    match sketch {
        Some(sketch) if report.is_valid() => Ok(sketch),
        _ => Err(Box::new(report)),
    }
}

/// `sha256:` and the hex digest of `bytes`, as sources are named.
#[must_use]
pub fn source_hash(bytes: &[u8]) -> String {
    format!("sha256:{}", sha256_hex(bytes))
}

#[cfg(test)]
mod tests;
