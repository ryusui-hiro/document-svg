//! Versioned bindings between equipment drawings and field observations,
//! and the contract for asking for a new observation.
//!
//! A [`BindingDocument`] ties elements of a drawing (found with the SDK's
//! [selectors](crate::sdk::Selector), usually the instrument tag as a text
//! quote) to equipment and data points of one site, with the unit,
//! expected range or states, staleness threshold and the basis and
//! confirmation of each mapping. The drawing (its SHA-256 and printed
//! revision), the set of bindings, each binding and the view settings each
//! have their own revision.
//!
//! [`evaluate`] applies [`Observation`]s (values or states with their
//! observation and arrival times, clock status, evidence pictures,
//! calibration revision and [`Provenance`]: measured, device reported,
//! inferred from an image, manual) to the drawing and gives each binding a
//! [`PointState`]: `ok`, `out_of_range`, `unexpected_state`, `stale`,
//! `missing`, `unreadable`, `unit_mismatch` or `unresolved`. Readings are
//! ordered by observation time, never by arrival alone; units are converted
//! by a fixed table ([`units`]) or reported as a mismatch; a missing or
//! unreadable reading is never shown as zero. Each binding that is not `ok`
//! yields a [`ReobserveRequest`] with an id that the same inputs always
//! reproduce; requests for a binding that did not resolve, is unconfirmed,
//! was made on another drawing revision or needs a capability the executor
//! lacks are held. [`overlay`] draws the states over the page, and
//! [`to_annotations`] writes them as an SDK annotation sidecar.
//!
//! [`reanchor_bindings`] carries bindings to a new drawing revision with
//! the SDK's re-anchoring: resolved bindings move, orphaned and ambiguous
//! ones are left for a person, and every binding's revision goes up, so
//! requests made for the old mapping are not sent. [`reconcile`] keeps a
//! [`Ledger`] of requests and results matched by request id: a request or
//! result sent twice counts once, and no result is dropped.
//!
//! [`video`] asks a video-reading model for the instruments of a drawing in
//! a recording of an inspection round (tags and units, never the normal
//! range), turns its answers into inferred observations whose evidence is
//! the recording's hash and seconds, and lists requests as what to film on
//! the next round.
//!
//! Where observations come from and who carries out requests are adapters
//! ([`adapter`]): this crate has a recorded JSONL stream and deterministic
//! fakes only. Nothing here commands equipment or moves a robot, and the
//! drawing coordinates are page positions, not positions in the plant.
//! The JSON Schema is `schemas/observation-binding-1.0.schema.json`.

pub mod adapter;
mod evaluate;
mod ledger;
pub mod model;
pub mod overlay;
mod reanchor;
pub mod units;
pub mod video;

pub use adapter::{
    FakeExecutor, FakeObservationSource, FakeOutcome, FakeReading, LineError, ObservationSource,
    RecordedObservations, ReobserveExecutor, read_jsonl, write_jsonl,
};
pub use evaluate::{
    AnchorState, BindingState, DrawingCheck, EvaluateOptions, Evaluation, Finding, LastValid,
    ObservationRef, PointState, SetAside, Summary, TimeBasis, binding_annotation, check_document,
    evaluate, has_errors, request_id, to_annotations,
};
pub use ledger::{Ledger, LedgerEntry, RequestStatus, reconcile};
pub use model::{
    AnchorReview, BindingDocument, ClockStatus, Dispatch, DrawingRef, EquipmentBinding, Evidence,
    ExpectedRange, FORMAT, LEDGER_FORMAT, MappingBasis, Needed, Observation, Provenance,
    ReadStatus, ReobserveRequest, ReobserveResult, RequestReason, ResultStatus, STATE_FORMAT,
    VERSION, ValueKind, ViewSettings,
};
pub use reanchor::{BindingReanchor, ReanchorReport, reanchor_bindings};
pub use video::{
    FilmingList, QuestionOptions, Recording, VideoImport, VideoImportOptions, VideoImportReport,
    VideoQuestion, VideoReadings, import_readings, parse_readings, video_question, video_requests,
};

use crate::sdk::{IndexOptions, IndexedDocument};

/// The JSON Schema of the binding contract, version 1.0.
pub const SCHEMA: &str = include_str!("../../schemas/observation-binding-1.0.schema.json");

/// Reads a binding document.
///
/// # Errors
///
/// When it is not JSON of this contract, or has another major version.
pub fn parse_document(text: &str) -> crate::Result<BindingDocument> {
    let document: BindingDocument = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|problem| crate::Error::InvalidInput(format!("binding document: {problem}")))?;
    if document.version.split('.').next() != VERSION.split('.').next() {
        return Err(crate::Error::InvalidInput(format!(
            "binding document version {} is not {VERSION}",
            document.version
        )));
    }
    Ok(document)
}

/// Reads JSON Lines, or a JSON array, of observations, results or
/// requests.
///
/// # Errors
///
/// When any line is not one; the message lists every such line.
pub fn read_records<T: serde::de::DeserializeOwned>(
    what: &str,
    text: &str,
) -> crate::Result<Vec<T>> {
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with('[') {
        return serde_json::from_str(trimmed)
            .map_err(|problem| crate::Error::InvalidInput(format!("{what}: {problem}")));
    }
    let (values, errors) = read_jsonl(trimmed);
    if errors.is_empty() {
        Ok(values)
    } else {
        Err(crate::Error::InvalidInput(format!(
            "{what}: {}",
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        )))
    }
}

/// The evaluation of a drawing with the state overlay of each page that
/// holds a binding.
#[derive(Clone, Debug)]
pub struct EvaluatedDrawing {
    pub evaluation: Evaluation,
    /// `(page_id, svg)`: the page with the overlay above it, or the overlay
    /// alone when the page SVG was not kept.
    pub overlays: Vec<(String, String)>,
    pub annotations: crate::sdk::AnnotationSet,
}

/// [`evaluate`] on an indexed drawing, with the overlays drawn.
///
/// # Errors
///
/// As [`evaluate`].
pub fn evaluate_drawing(
    document: &BindingDocument,
    drawing: &IndexedDocument,
    observations: &[Observation],
    options: &EvaluateOptions,
) -> crate::Result<EvaluatedDrawing> {
    let indexes = drawing.indexes();
    let evaluation = evaluate(document, &drawing.manifest, &indexes, observations, options)?;
    let mut overlays = Vec::new();
    for (page, manifest_page) in drawing.pages.iter().zip(&drawing.manifest.pages) {
        if !evaluation
            .states
            .iter()
            .any(|state| state.page_id == manifest_page.page_id)
        {
            continue;
        }
        let svg = match &page.svg {
            Some(svg) => overlay::compose(manifest_page, svg.as_bytes(), &evaluation),
            None => overlay::render_overlay(manifest_page, &evaluation),
        };
        overlays.push((manifest_page.page_id.clone(), svg));
    }
    let annotations = to_annotations(document, &drawing.manifest, &evaluation);
    Ok(EvaluatedDrawing {
        evaluation,
        overlays,
        annotations,
    })
}

/// Converts and indexes a drawing under the binding document's id, with
/// its page SVG kept for the overlay.
///
/// # Errors
///
/// As [`crate::sdk::index_path`].
#[cfg(not(target_arch = "wasm32"))]
pub fn index_drawing(
    path: &std::path::Path,
    document: &BindingDocument,
) -> crate::Result<IndexedDocument> {
    crate::sdk::index_path(
        path,
        &crate::ConvertOptions::default(),
        IndexOptions {
            document_id: Some(document.drawing.document_id.clone()),
            include_svg: true,
            ..IndexOptions::default()
        },
    )
}
