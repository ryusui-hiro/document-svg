//! An index that links SVG elements, the action log of a machine working
//! on them, and firmware instruction traces of the same run, and answers
//! questions in both directions.
//!
//! The inputs (`schemas/fwtrace-1.0.schema.json`):
//!
//! - a **session** ([`Session`]): the run, the drawing's document and
//!   display revisions (as [`crate::simtest`] records them), the robot, the
//!   firmware build id and digests, the frame and calibration, the clock
//!   domains with how each maps to the reference clock (offset, drift,
//!   error bound, intervals of lost synchronisation) and the streams;
//! - an **action log** (JSON Lines): operations on drawing elements by
//!   `element_id`, with the part of the path, their interval and status,
//!   events such as a stop with their place along the path, and gaps;
//! - one or more **instruction traces**: this crate's JSON Lines
//!   ([`JsonlAdapter`]) with `insn`, operation `marker` and `gap` records,
//!   or another tool's output read by an [`InstructionAdapter`];
//! - a **symbol table** exported from the firmware's ELF: functions,
//!   source lines and inlined ranges by address.
//!
//! [`correlate`] refuses to join logs of another run, drawing revision,
//! calibration, frame or build, cuts each trace into [`Span`]s (one
//! function, one operation context, no gap inside), and links spans to
//! operations: first by the operation ids the firmware marked
//! (`exact_id`, confirmed), then by a bounded time window on the reference
//! clock (`time_window`, probable; `inferred` when the span's time is only
//! bounded by neighbouring timed records). A span that fits more than one
//! operation, or the place where the action log lost records, is
//! `ambiguous` and no candidate is chosen; a span on an unsynced clock or
//! without time is unresolved with its reason. Records are ordered by
//! `epoch` and `sequence` only; host receive times are kept and never used
//! for order. [`query()`] answers element → operations → spans and code
//! (address, range, function, source line) → spans → operations →
//! elements, with paging and the reason for an empty answer;
//! [`overlay()`] draws the activity over the drawing.
//!
//! Nothing here runs a binary, a debugger or an emulator, and a link is a
//! correspondence with its evidence, not a cause.

mod correlate;
mod import;
mod model;
mod overlay;
mod query;
#[cfg(test)]
mod tests;

pub use correlate::{
    CHUNK_SPANS, Inputs, SPAN_PCS, correlate, map_time, map_time_on, validate_session,
};
pub use import::{
    AdapterInfo, ImportedActions, ImportedInstructions, InstructionAdapter, JsonlAdapter,
    ReadContext, RenodeTextAdapter, adapter, adapter_catalog, adapter_for, read_actions, to_jsonl,
};
pub use model::*;
pub use overlay::{OVERLAY_GROUP_ID, OverlayOptions, overlay};
pub use query::{check_index, query, query_address, query_element, query_operation, query_time};

use std::sync::atomic::AtomicBool;

/// The `format` of a session.
pub const SESSION_FORMAT: &str = "document-svg/fwtrace-session";
/// The `format` of a symbol table.
pub const SYMBOLS_FORMAT: &str = "document-svg/fwtrace-symbols";
/// The `format` of an action log header.
pub const ACTIONS_FORMAT: &str = "document-svg/fwtrace-actions";
/// The `format` of an instruction trace header.
pub const INSTRUCTIONS_FORMAT: &str = "document-svg/fwtrace-instructions";
/// The `format` of an index.
pub const INDEX_FORMAT: &str = "document-svg/fwtrace-index";
/// The `format` of a query result.
pub const QUERY_FORMAT: &str = "document-svg/fwtrace-query";
/// The version of every document above that this build reads and writes.
pub const VERSION: &str = "1.0";
/// The JSON Schema of every document above.
pub const SCHEMA: &str = include_str!("../../schemas/fwtrace-1.0.schema.json");
/// Largest session, symbol table or index read, in bytes.
pub const MAX_DOCUMENT_BYTES: usize = 256 * 1024 * 1024;

fn parse<T: serde::de::DeserializeOwned>(
    text: &str,
    format: &str,
    code: &str,
) -> Result<T, Refusal> {
    if text.len() > MAX_DOCUMENT_BYTES {
        return Err(Refusal::new(
            code,
            None,
            format!("larger than {MAX_DOCUMENT_BYTES} bytes"),
        ));
    }
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| Refusal::new(code, None, error.to_string()))?;
    if value["format"] != format {
        return Err(Refusal::new(
            code,
            Some("format"),
            format!("format must be {format:?}"),
        ));
    }
    if value["version"] != VERSION {
        return Err(Refusal::new(
            code,
            Some("version"),
            format!(
                "version {} is not read by this build, which reads {VERSION}",
                value["version"]
            ),
        ));
    }
    serde_json::from_value(value).map_err(|error| Refusal::new(code, None, error.to_string()))
}

/// Reads a session.
///
/// # Errors
///
/// `invalid_session` when the text is not a session of this version;
/// [`validate_session`] checks the rest.
pub fn parse_session(text: &str) -> Result<Session, Refusal> {
    parse(text, SESSION_FORMAT, "invalid_session")
}

/// Reads a symbol table.
///
/// # Errors
///
/// `invalid_symbols` when the text is not a symbol table of this version.
pub fn parse_symbols(text: &str) -> Result<SymbolTable, Refusal> {
    parse(text, SYMBOLS_FORMAT, "invalid_symbols")
}

/// Reads an index.
///
/// # Errors
///
/// `invalid_index` when the text is not an index of this version.
pub fn parse_index(text: &str) -> Result<TraceIndex, Refusal> {
    parse(text, INDEX_FORMAT, "invalid_index")
}

/// An instruction trace given as bytes: `stream` binds it to a session
/// stream (required for formats that do not name one).
pub struct TraceInput<'a> {
    pub stream: Option<&'a str>,
    pub bytes: &'a [u8],
}

/// Everything [`build_index`] reads, as bytes.
pub struct IndexSources<'a> {
    pub session: &'a [u8],
    pub actions: &'a [u8],
    pub instructions: Vec<TraceInput<'a>>,
    pub symbols: Option<&'a [u8]>,
    pub svg: Option<&'a [u8]>,
    pub cancel: Option<&'a AtomicBool>,
}

/// Reads every input and builds the index.
///
/// # Errors
///
/// Every refusal of reading the inputs and of [`correlate`].
pub fn build_index(sources: &IndexSources<'_>) -> Result<TraceIndex, Vec<Refusal>> {
    let text = std::str::from_utf8(sources.session)
        .map_err(|_| vec![Refusal::new("invalid_session", None, "not UTF-8")])?;
    let session = parse_session(text).map_err(|refusal| vec![refusal])?;
    let refusals = validate_session(&session);
    if !refusals.is_empty() {
        return Err(refusals);
    }
    let symbols = match sources.symbols {
        Some(bytes) => {
            let text = std::str::from_utf8(bytes)
                .map_err(|_| vec![Refusal::new("invalid_symbols", None, "not UTF-8")])?;
            Some(parse_symbols(text).map_err(|refusal| vec![refusal])?)
        }
        None => None,
    };
    let mut reader = sources.actions;
    let actions = read_actions(&mut reader, &session.limits, sources.cancel)
        .map_err(|refusal| vec![refusal])?;
    let mut traces = Vec::new();
    let mut refusals = Vec::new();
    for input in &sources.instructions {
        let result = adapter_for(&session, input.stream).and_then(|adapter| {
            let mut reader = input.bytes;
            adapter.read(
                &mut reader,
                ReadContext {
                    session: &session,
                    stream: input.stream,
                    cancel: sources.cancel,
                },
            )
        });
        match result {
            Ok(trace) => traces.push(trace),
            Err(refusal) => refusals.push(refusal),
        }
    }
    if !refusals.is_empty() {
        return Err(refusals);
    }
    correlate(&Inputs {
        session: &session,
        session_bytes: Some(sources.session),
        actions: &actions,
        instructions: &traces,
        symbols: symbols.as_ref().zip(sources.symbols),
        svg: sources.svg,
        cancel: sources.cancel,
    })
}
