//! Building the index: checks that refuse to join logs of another run,
//! revision or build, spans cut from each instruction stream, and links
//! from exact ids first, then bounded time windows.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};

use super::import::{ImportedActions, ImportedInstructions};
use super::model::{
    ActionRecord, Address, Chunk, ClockDomain, ClockKind, ElementEntry, EventEntry, Flag,
    IndexStatus, InputDigest, InstructionRecord, Interval, Link, LinkMethod, LinkStatus,
    MappingStatus, OperationEntry, OperationStatus, Provenance, ReadStatus, Refusal, Session,
    SourceLine, Span, StreamKind, SymbolStatus, SymbolTable, SyncStatus, TimeBasis, TimeCheck,
    TraceIndex, Unresolved,
};
use super::{INDEX_FORMAT, VERSION};
use crate::sdk::manifest::sha256_hex;

/// Spans per chunk.
pub const CHUNK_SPANS: usize = 256;
/// Distinct addresses kept per span.
pub const SPAN_PCS: usize = 256;

/// Everything the index is built from.
pub struct Inputs<'a> {
    pub session: &'a Session,
    /// The session file's bytes, for its digest.
    pub session_bytes: Option<&'a [u8]>,
    pub actions: &'a ImportedActions,
    pub instructions: &'a [ImportedInstructions],
    /// The symbol table and its file's bytes.
    pub symbols: Option<(&'a SymbolTable, &'a [u8])>,
    /// The drawing, to check its revisions and element ids.
    pub svg: Option<&'a [u8]>,
    pub cancel: Option<&'a AtomicBool>,
}

/// Checks a session on its own.
#[must_use]
pub fn validate_session(session: &Session) -> Vec<Refusal> {
    let mut refusals = Vec::new();
    let mut refuse = |code: &str, subject: Option<&str>, message: String| {
        refusals.push(Refusal::new(code, subject, message));
    };
    if session.format != super::SESSION_FORMAT {
        refuse(
            "invalid_session",
            Some("format"),
            format!("format must be {:?}", super::SESSION_FORMAT),
        );
    }
    if session.version != VERSION {
        refuse(
            "invalid_session",
            Some("version"),
            format!("version must be {VERSION}"),
        );
    }
    let mut seen = BTreeSet::new();
    for clock in &session.clocks {
        if !seen.insert(clock.id.as_str()) {
            refuse(
                "invalid_session",
                Some(&clock.id),
                "a clock id is used twice".into(),
            );
        }
        if clock.unit != "s" {
            refuse(
                "invalid_session",
                Some(&clock.id),
                "clock times are in seconds (unit s)".into(),
            );
        }
        if let Some(sync) = &clock.sync {
            if session.clock(&sync.to).is_none() {
                refuse(
                    "invalid_session",
                    Some(&clock.id),
                    format!("sync.to names no clock {:?}", sync.to),
                );
            }
            if !(sync.offset.is_finite()
                && sync.drift_ppm.is_finite()
                && sync.error.is_finite()
                && sync.error >= 0.0)
            {
                refuse(
                    "invalid_session",
                    Some(&clock.id),
                    "offset, drift_ppm and error must be finite, error not negative".into(),
                );
            }
        }
    }
    let roots: Vec<_> = session
        .clocks
        .iter()
        .filter(|clock| clock.sync.is_none())
        .collect();
    if roots.len() != 1 {
        refuse(
            "invalid_session",
            Some("clocks"),
            format!(
                "exactly one clock must have no sync (the reference clock), not {}",
                roots.len()
            ),
        );
    } else if roots[0].kind == ClockKind::HostReceive {
        refuse(
            "host_clock_order",
            Some(&roots[0].id),
            "a host receive clock cannot be the reference clock".into(),
        );
    }
    for clock in &session.clocks {
        // Follow the chain; a cycle never reaches the reference clock.
        let mut at = clock;
        let mut steps = 0;
        while let Some(sync) = &at.sync {
            steps += 1;
            match session.clock(&sync.to) {
                Some(next) if steps <= session.clocks.len() => at = next,
                _ => break,
            }
        }
        if at.sync.is_some() {
            refuse(
                "invalid_session",
                Some(&clock.id),
                "the clock's sync chain does not reach the reference clock".into(),
            );
        }
    }
    let mut streams = BTreeSet::new();
    for stream in &session.streams {
        if !streams.insert(stream.id.as_str()) {
            refuse(
                "invalid_session",
                Some(&stream.id),
                "a stream id is used twice".into(),
            );
        }
        match session.clock(&stream.clock) {
            None => refuse(
                "invalid_session",
                Some(&stream.id),
                format!("the stream's clock {:?} is not declared", stream.clock),
            ),
            Some(clock) if clock.kind == ClockKind::HostReceive => refuse(
                "host_clock_order",
                Some(&stream.id),
                "a stream's times cannot be host receive times: they do not give the order things happened in"
                    .into(),
            ),
            Some(_) => {}
        }
    }
    if !(session.correlation.window.is_finite() && session.correlation.window >= 0.0) {
        refuse(
            "invalid_session",
            Some("correlation.window"),
            "the window must be a finite number of seconds, not negative".into(),
        );
    }
    refusals
}

/// The reference clock's id.
fn reference_clock(session: &Session) -> String {
    session
        .clocks
        .iter()
        .find(|clock| clock.sync.is_none())
        .map(|clock| clock.id.clone())
        .unwrap_or_default()
}

fn worse(a: MappingStatus, b: MappingStatus) -> MappingStatus {
    let rank = |m: MappingStatus| match m {
        MappingStatus::Reference => 0,
        MappingStatus::Synced => 1,
        MappingStatus::Estimated => 2,
        MappingStatus::Unsynced => 3,
    };
    if rank(a) >= rank(b) { a } else { b }
}

/// Maps a time on `clock` to the reference clock: the status, the time and
/// the error bound. Unsynced (or lost) mappings give no time.
#[must_use]
pub fn map_time(session: &Session, clock: &str, t: f64) -> (MappingStatus, Option<f64>, f64) {
    map_time_on(&session.clocks, clock, t)
}

/// [`map_time`] over a list of clock domains.
#[must_use]
pub fn map_time_on(
    clocks: &[ClockDomain],
    clock: &str,
    t: f64,
) -> (MappingStatus, Option<f64>, f64) {
    let mut status = MappingStatus::Reference;
    let mut time = t;
    let mut error = 0.0;
    let mut at = clock;
    for _ in 0..=clocks.len() {
        let Some(domain) = clocks.iter().find(|c| c.id == at) else {
            return (MappingStatus::Unsynced, None, 0.0);
        };
        let Some(sync) = &domain.sync else {
            return (status, Some(time), error);
        };
        if sync.status == SyncStatus::Unsynced
            || sync
                .lost
                .iter()
                .any(|[from, to]| time >= *from && time <= *to)
        {
            return (MappingStatus::Unsynced, None, 0.0);
        }
        status = worse(
            status,
            if sync.status == SyncStatus::Estimated {
                MappingStatus::Estimated
            } else {
                MappingStatus::Synced
            },
        );
        // Rounded to the nanosecond, so that the index does not carry the
        // noise of the last bits of a double.
        time = ((sync.offset + time * (1.0 + sync.drift_ppm * 1e-6)) * 1e9).round() / 1e9;
        error = ((error + sync.error) * 1e9).round() / 1e9;
        at = &sync.to;
    }
    (MappingStatus::Unsynced, None, 0.0)
}

/// The status of a clock's mapping chain, ignoring intervals of lost
/// synchronisation.
fn clock_status(session: &Session, clock: &str) -> MappingStatus {
    let mut status = MappingStatus::Reference;
    let mut at = clock;
    for _ in 0..=session.clocks.len() {
        let Some(domain) = session.clock(at) else {
            return MappingStatus::Unsynced;
        };
        let Some(sync) = &domain.sync else {
            return status;
        };
        status = worse(
            status,
            match sync.status {
                SyncStatus::Synced => MappingStatus::Synced,
                SyncStatus::Estimated => MappingStatus::Estimated,
                SyncStatus::Unsynced => MappingStatus::Unsynced,
            },
        );
        at = &sync.to;
    }
    MappingStatus::Unsynced
}

fn interval(
    session: &Session,
    basis: TimeBasis,
    clock: &str,
    from: Option<f64>,
    to: Option<f64>,
) -> Interval {
    let mut mapping = MappingStatus::Reference;
    let mut reference = None;
    let mut error = None;
    if basis == TimeBasis::None {
        mapping = clock_status(session, clock);
    } else {
        let a = from.map(|t| map_time(session, clock, t));
        let b = to.map(|t| map_time(session, clock, t));
        for (status, _, _) in a.iter().chain(b.iter()) {
            mapping = worse(mapping, *status);
        }
        if mapping != MappingStatus::Unsynced {
            match (a, b) {
                (Some((_, Some(ra), ea)), Some((_, Some(rb), eb))) => {
                    reference = Some([ra.min(rb), ra.max(rb)]);
                    error = Some(ea.max(eb));
                }
                // An open interval (an operation still running) is not
                // compared; its start's error is kept.
                (Some((_, Some(_), ea)), None) => error = Some(ea),
                _ => {}
            }
        }
    }
    Interval {
        basis,
        clock: clock.into(),
        from,
        to,
        mapping,
        reference,
        error,
    }
}

/// Element ids an SVG has: every element with an id that holds a path or
/// shape, and every group around one.
fn drawing_ids(svg: &[u8]) -> Result<BTreeSet<String>, Refusal> {
    let outline = crate::fabrication::svg_outline(svg, None).map_err(|error| {
        Refusal::new(
            "invalid_source",
            None,
            format!("the drawing cannot be read: {error}"),
        )
    })?;
    let mut ids = BTreeSet::new();
    for contour in &outline.outline.contours {
        if let Some(id) = &contour.source.element_id {
            ids.insert(id.clone());
        }
        ids.extend(contour.source.groups.iter().cloned());
    }
    Ok(ids)
}

/// How symbols are used, and why not when they are not.
enum Symbols<'a> {
    Use(&'a SymbolTable),
    Not(SymbolStatus),
}

struct Symbolized {
    function: Option<String>,
    status: SymbolStatus,
    inlined: Option<String>,
    line: Option<SourceLine>,
}

fn symbolize(symbols: &Symbols<'_>, pc: Address) -> Symbolized {
    let table = match symbols {
        Symbols::Use(table) => table,
        Symbols::Not(status) => {
            return Symbolized {
                function: None,
                status: *status,
                inlined: None,
                line: None,
            };
        }
    };
    let Some(symbol) = table
        .symbols
        .iter()
        .find(|symbol| pc >= symbol.start && pc < symbol.end)
    else {
        return Symbolized {
            function: None,
            status: SymbolStatus::UnknownSymbol,
            inlined: None,
            line: None,
        };
    };
    let inlined = symbol
        .inlined
        .iter()
        .find(|range| pc >= range.start && pc < range.end);
    let line = symbol
        .lines
        .iter()
        .find(|range| pc >= range.start && pc < range.end)
        .map(|range| SourceLine {
            file: range.file.clone(),
            line: range.line,
        })
        .or_else(|| {
            inlined.and_then(|range| {
                Some(SourceLine {
                    file: range.file.clone()?,
                    line: range.line?,
                })
            })
        })
        .or_else(|| {
            Some(SourceLine {
                file: symbol.file.clone()?,
                line: symbol.line?,
            })
        });
    Symbolized {
        function: Some(symbol.name.clone()),
        status: if inlined.is_some() {
            SymbolStatus::Inlined
        } else {
            SymbolStatus::Resolved
        },
        inlined: inlined.map(|range| range.name.clone()),
        line,
    }
}

/// A span being built.
struct Builder {
    stream: String,
    core: Option<String>,
    build_id: String,
    epoch: u32,
    first: u64,
    last: u64,
    instructions: u64,
    pcs: BTreeSet<Address>,
    pcs_truncated: bool,
    low: Address,
    high: Address,
    function: Option<String>,
    status: SymbolStatus,
    inlined: BTreeSet<String>,
    source: BTreeSet<SourceLine>,
    operation_id: Option<String>,
    cycles: Option<[u64; 2]>,
    instret: Option<[u64; 2]>,
    timed: u64,
    t_min: f64,
    t_max: f64,
    partial: bool,
}

fn widen(range: &mut Option<[u64; 2]>, value: Option<u64>) {
    if let Some(value) = value {
        *range = Some(match *range {
            Some([low, high]) => [low.min(value), high.max(value)],
            None => [value, value],
        });
    }
}

/// Builds the index.
///
/// # Errors
///
/// Every refusal: an invalid session; an action log or instruction trace of
/// another run, revision, calibration, frame or build; a stream the session
/// does not declare or on another clock; a drawing that is not the
/// revision the session names. Logs that are refused are not joined: index
/// them as another run.
#[allow(clippy::too_many_lines)]
pub fn correlate(inputs: &Inputs<'_>) -> Result<TraceIndex, Vec<Refusal>> {
    let session = inputs.session;
    let mut refusals = validate_session(session);
    if !refusals.is_empty() {
        return Err(refusals);
    }
    let cancelled = || {
        inputs
            .cancel
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    };

    // The action log must be of this run and drawing revision.
    let header = &inputs.actions.header;
    if header.run_id != session.run_id {
        refusals.push(Refusal::new(
            "run_mismatch",
            Some(&header.stream),
            format!(
                "the action log is of run {:?}, the session of {:?}: index it as its own run",
                header.run_id, session.run_id
            ),
        ));
    }
    match session.stream(&header.stream) {
        Some(decl) if decl.kind == StreamKind::Action => {
            if decl.clock != header.clock {
                refusals.push(Refusal::new(
                    "clock_mismatch",
                    Some(&header.stream),
                    format!(
                        "the action log is on clock {:?}, the session declares {:?}",
                        header.clock, decl.clock
                    ),
                ));
            }
        }
        _ => refusals.push(Refusal::new(
            "unknown_stream",
            Some(&header.stream),
            "the session declares no action stream of this id".to_string(),
        )),
    }
    for (field, ours, theirs) in [
        (
            "source.sha256",
            &session.source.sha256,
            &header.source.sha256,
        ),
        (
            "source.rendition",
            &session.source.rendition,
            &header.source.rendition,
        ),
        (
            "scene_revision",
            &session.scene_revision,
            &header.scene_revision,
        ),
    ] {
        if ours != theirs {
            refusals.push(Refusal::new(
                "revision_mismatch",
                Some(field),
                format!(
                    "the action log was made on {field} {theirs:?}, the session is {ours:?}: logs of another revision are kept as a separate run, not joined"
                ),
            ));
        }
    }
    if header.calibration != session.geometry.calibration {
        refusals.push(Refusal::new(
            "calibration_mismatch",
            Some("calibration"),
            "the action log and the session name different calibrations: kept as a separate run",
        ));
    }
    if let Some(frame) = &header.frame_id
        && *frame != session.geometry.frame_id
    {
        refusals.push(Refusal::new(
            "frame_mismatch",
            Some("frame_id"),
            format!(
                "the action log is in frame {frame:?}, the session in {:?}",
                session.geometry.frame_id
            ),
        ));
    }

    // Each instruction trace must be of this run and build.
    let mut seen_streams = BTreeSet::new();
    for trace in inputs.instructions {
        let id = trace.header.stream.as_str();
        if !seen_streams.insert(id) {
            refusals.push(Refusal::new(
                "duplicate_stream",
                Some(id),
                "two traces name the same stream",
            ));
        }
        if trace.header.run_id != session.run_id {
            refusals.push(Refusal::new(
                "run_mismatch",
                Some(id),
                format!(
                    "the trace is of run {:?}, the session of {:?}",
                    trace.header.run_id, session.run_id
                ),
            ));
        }
        if trace.header.build_id != session.firmware.build_id {
            refusals.push(Refusal::new(
                "build_id_mismatch",
                Some(id),
                format!(
                    "the trace is of build {:?}, the session's firmware is {:?}: the same address in another build is other code",
                    trace.header.build_id, session.firmware.build_id
                ),
            ));
        }
        match session.stream(id) {
            Some(decl) if decl.kind == StreamKind::Instruction => {
                if trace.report.clock != decl.clock {
                    refusals.push(Refusal::new(
                        "clock_mismatch",
                        Some(id),
                        format!(
                            "the trace is on clock {:?}, the session declares {:?}",
                            trace.report.clock, decl.clock
                        ),
                    ));
                }
            }
            _ => refusals.push(Refusal::new(
                "unknown_stream",
                Some(id),
                "the session declares no instruction stream of this id",
            )),
        }
    }

    // The drawing must be the revision the session names.
    let mut drawing = None;
    if let Some(svg) = inputs.svg {
        let (sha256, rendition) = crate::simtest::display_revision(svg);
        if session.source.sha256.as_deref() != Some(sha256.as_str()) {
            refusals.push(Refusal::new(
                "stale_document",
                Some("source.sha256"),
                "the drawing is not the revision the session names",
            ));
        } else if session
            .source
            .rendition
            .as_deref()
            .is_some_and(|recorded| recorded != rendition)
        {
            refusals.push(Refusal::new(
                "stale_display",
                Some("source.rendition"),
                "the drawing displays differently with this build than when the session was made",
            ));
        }
        match drawing_ids(svg) {
            Ok(ids) => drawing = Some(ids),
            Err(refusal) => refusals.push(refusal),
        }
    }
    if !refusals.is_empty() {
        return Err(refusals);
    }

    let mut flags = Vec::new();
    let mut unresolved = Vec::new();
    let mut status = IndexStatus::Complete;

    // Symbols.
    let symbols = match inputs.symbols {
        None => {
            flags.push(Flag {
                code: "no_symbols".into(),
                subject: None,
                message: "no symbol table: spans keep addresses without function names".into(),
            });
            Symbols::Not(SymbolStatus::NoSymbols)
        }
        Some((table, bytes)) => {
            let digest = sha256_hex(bytes);
            if table.build_id != session.firmware.build_id
                || session
                    .firmware
                    .symbols_sha256
                    .as_deref()
                    .is_some_and(|recorded| recorded != digest)
                || table
                    .binary_sha256
                    .as_ref()
                    .zip(session.firmware.binary_sha256.as_ref())
                    .is_some_and(|(a, b)| a != b)
            {
                flags.push(Flag {
                    code: "symbols_mismatch".into(),
                    subject: Some(table.build_id.clone()),
                    message: "the symbol table is of another build or has other bytes than the session names: functions are not named".into(),
                });
                Symbols::Not(SymbolStatus::SymbolsMismatch)
            } else if table.stripped {
                flags.push(Flag {
                    code: "stripped".into(),
                    subject: None,
                    message: "the binary was stripped: addresses are kept, no names".into(),
                });
                Symbols::Not(SymbolStatus::Stripped)
            } else {
                Symbols::Use(table)
            }
        }
    };

    // Inputs and their digests.
    let mut digests = Vec::new();
    if let Some(bytes) = inputs.session_bytes {
        digests.push(InputDigest {
            role: "session".into(),
            stream: None,
            sha256: sha256_hex(bytes),
        });
    }
    if let Some((_, bytes)) = inputs.symbols {
        digests.push(InputDigest {
            role: "symbols".into(),
            stream: None,
            sha256: sha256_hex(bytes),
        });
    }
    if let Some(svg) = inputs.svg {
        digests.push(InputDigest {
            role: "drawing".into(),
            stream: None,
            sha256: sha256_hex(svg),
        });
    }
    digests.push(InputDigest {
        role: "actions".into(),
        stream: Some(header.stream.clone()),
        sha256: inputs.actions.report.sha256.clone(),
    });
    let mut traces: Vec<&ImportedInstructions> = inputs.instructions.iter().collect();
    traces.sort_by(|a, b| a.header.stream.cmp(&b.header.stream));
    for trace in &traces {
        digests.push(InputDigest {
            role: "instructions".into(),
            stream: Some(trace.header.stream.clone()),
            sha256: trace.report.sha256.clone(),
        });
    }

    // Stream reports and their flags.
    let mut streams = vec![inputs.actions.report.clone()];
    streams.extend(traces.iter().map(|trace| trace.report.clone()));
    for report in &streams {
        match report.status {
            ReadStatus::Complete => {}
            ReadStatus::Partial => {
                status = IndexStatus::Partial;
                flags.push(Flag {
                    code: "stream_partial".into(),
                    subject: Some(report.stream.clone()),
                    message: format!(
                        "read in part (records the source says it lost, corrupt lines or a limit): {} corrupt lines, {} missing sequence ranges{}",
                        report.corrupt.len(),
                        report.sequence_gaps.len(),
                        report
                            .omitted
                            .as_ref()
                            .map(|o| format!(", omitted from line {} ({})", o.from_line, o.reason))
                            .unwrap_or_default()
                    ),
                });
            }
            ReadStatus::Cancelled => status = IndexStatus::Cancelled,
        }
        if report.reordered > 0 {
            flags.push(Flag {
                code: "reordered".into(),
                subject: Some(report.stream.clone()),
                message: format!(
                    "{} records came after a larger sequence in the file and were put back in sequence order",
                    report.reordered
                ),
            });
        }
        if report.build_id_source.as_deref() == Some("declared") {
            flags.push(Flag {
                code: "declared_build_id".into(),
                subject: Some(report.stream.clone()),
                message: "the trace records no build id; the session declares it".into(),
            });
        }
        if !report.verified {
            flags.push(Flag {
                code: "unverified_adapter".into(),
                subject: Some(report.stream.clone()),
                message: format!(
                    "read by {}, which was not checked against real output of its tool",
                    report.adapter
                ),
            });
        }
    }
    if inputs.actions.host_order_inversions > 0 {
        flags.push(Flag {
            code: "host_order_differs".into(),
            subject: Some(header.stream.clone()),
            message: format!(
                "{} neighbouring records arrived at the host in another order than their sequence; the sequence was used",
                inputs.actions.host_order_inversions
            ),
        });
    }
    for clock in &session.clocks {
        if let Some(sync) = &clock.sync {
            let used = session.streams.iter().any(|s| s.clock == clock.id);
            if used && sync.status == SyncStatus::Unsynced {
                flags.push(Flag {
                    code: "clock_unsynced".into(),
                    subject: Some(clock.id.clone()),
                    message: "this clock does not map to the reference clock: its times are not compared with other clocks".into(),
                });
            }
            if used && !sync.lost.is_empty() {
                flags.push(Flag {
                    code: "sync_lost".into(),
                    subject: Some(clock.id.clone()),
                    message: format!(
                        "synchronisation was lost for {} interval(s); times inside them are not compared",
                        sync.lost.len()
                    ),
                });
            }
        }
    }

    // Operations, events and gaps of the action log.
    let clock = header.clock.as_str();
    let mut operations: Vec<OperationEntry> = Vec::new();
    let mut events = Vec::new();
    let mut action_gaps = Vec::new();
    let mut by_id: BTreeMap<String, usize> = BTreeMap::new();
    for record in &inputs.actions.records {
        match record {
            ActionRecord::Header(_) => {}
            ActionRecord::Operation {
                epoch,
                sequence,
                operation_id,
                element_id,
                path,
                kind,
                start,
                end,
                status: op_status,
                ..
            } => {
                if by_id.contains_key(operation_id) {
                    return Err(vec![Refusal::new(
                        "duplicate_operation",
                        Some(operation_id),
                        "the action log has two operations with this id",
                    )]);
                }
                by_id.insert(operation_id.clone(), operations.len());
                if end.is_none() {
                    unresolved.push(Unresolved {
                        subject_kind: "operation".into(),
                        subject: operation_id.clone(),
                        reason: "open_operation".into(),
                        message: format!(
                            "the operation has no end ({}): only exact ids link to it",
                            if *op_status == OperationStatus::Running {
                                "still running when the log ends"
                            } else {
                                "end missing"
                            }
                        ),
                    });
                }
                operations.push(OperationEntry {
                    operation_id: operation_id.clone(),
                    element_id: element_id.clone(),
                    path: *path,
                    kind: kind.clone(),
                    epoch: *epoch,
                    sequence: *sequence,
                    status: *op_status,
                    time: interval(session, TimeBasis::Measured, clock, Some(*start), *end),
                });
            }
            ActionRecord::Event {
                epoch,
                sequence,
                kind,
                t,
                operation_id,
                element_id,
                path_at,
                position,
                label,
                ..
            } => events.push(EventEntry {
                kind: kind.clone(),
                epoch: *epoch,
                sequence: *sequence,
                operation_id: operation_id.clone(),
                element_id: element_id.clone(),
                path_at: *path_at,
                position: *position,
                label: label.clone(),
                time: interval(session, TimeBasis::Measured, clock, Some(*t), Some(*t)),
            }),
            ActionRecord::Gap { from, to, .. } => action_gaps.push(interval(
                session,
                TimeBasis::Measured,
                clock,
                Some(*from),
                Some(*to),
            )),
        }
    }

    // Elements.
    let mut element_ops: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for op in &operations {
        if let Some(element) = &op.element_id {
            element_ops
                .entry(element.clone())
                .or_default()
                .push(op.operation_id.clone());
        }
    }
    for event in &events {
        if let Some(element) = &event.element_id {
            element_ops.entry(element.clone()).or_default();
        }
    }
    let elements: Vec<ElementEntry> = element_ops
        .into_iter()
        .map(|(element_id, operations)| {
            let in_drawing = drawing.as_ref().map(|ids| ids.contains(&element_id));
            if in_drawing == Some(false) {
                unresolved.push(Unresolved {
                    subject_kind: "element".into(),
                    subject: element_id.clone(),
                    reason: "missing_element".into(),
                    message: "the drawing has no element with this id".into(),
                });
            }
            ElementEntry {
                element_id,
                in_drawing,
                operations,
            }
        })
        .collect();

    // Spans.
    let mut spans: Vec<Span> = Vec::new();
    let mut omitted_spans = 0u64;
    let mut unknown_markers: BTreeSet<(String, String)> = BTreeSet::new();
    'streams: for trace in &traces {
        let stream = trace.header.stream.clone();
        let stream_clock = trace.report.clock.clone();
        // Timed records per epoch, for anchoring.
        let mut anchors: BTreeMap<u32, Vec<(u64, f64)>> = BTreeMap::new();
        for record in &trace.records {
            if let InstructionRecord::Insn {
                epoch,
                sequence,
                t: Some(t),
                ..
            }
            | InstructionRecord::Marker {
                epoch,
                sequence,
                t: Some(t),
                ..
            } = record
            {
                anchors.entry(*epoch).or_default().push((*sequence, *t));
            }
        }
        let mut built: Vec<Builder> = Vec::new();
        let mut current: Option<Builder> = None;
        let mut context: Vec<String> = Vec::new();
        let mut previous: Option<(u32, u64)> = None;
        let mut after_gap = false;
        for (count, record) in trace.records.iter().enumerate() {
            if count % 1024 == 0 && cancelled() {
                status = IndexStatus::Cancelled;
                if let Some(done) = current.take() {
                    built.push(done);
                }
                finish_spans(
                    session,
                    &stream_clock,
                    &anchors,
                    built,
                    &mut spans,
                    &mut omitted_spans,
                );
                break 'streams;
            }
            let Some((epoch, sequence)) = record.order() else {
                continue;
            };
            let jumped = previous.is_some_and(|(e, s)| e != epoch || sequence > s + 1);
            if previous.is_some_and(|(e, _)| e != epoch) {
                context.clear();
            }
            let lost = previous.is_some_and(|(e, s)| e == epoch && sequence > s + 1);
            previous = Some((epoch, sequence));
            if jumped && let Some(mut done) = current.take() {
                done.partial |= lost;
                built.push(done);
            }
            if lost {
                after_gap = true;
            }
            match record {
                InstructionRecord::Header(_) => {}
                InstructionRecord::Gap { .. } => {
                    if let Some(mut done) = current.take() {
                        done.partial = true;
                        built.push(done);
                    }
                    after_gap = true;
                }
                InstructionRecord::Marker {
                    operation_id, edge, ..
                } => {
                    if let Some(done) = current.take() {
                        built.push(done);
                    }
                    if !by_id.contains_key(operation_id)
                        && unknown_markers.insert((stream.clone(), operation_id.clone()))
                    {
                        unresolved.push(Unresolved {
                            subject_kind: "marker".into(),
                            subject: format!("{stream}:{operation_id}"),
                            reason: "operation_not_in_log".into(),
                            message:
                                "the firmware marked an operation the action log does not have"
                                    .into(),
                        });
                    }
                    match edge {
                        super::model::Edge::Begin => context.push(operation_id.clone()),
                        super::model::Edge::End => {
                            if context.last() == Some(operation_id) {
                                context.pop();
                            } else {
                                flags.push(Flag {
                                    code: "marker_unmatched".into(),
                                    subject: Some(format!("{stream}:{epoch}:{sequence}")),
                                    message: format!(
                                        "end of {operation_id:?} without its begin in the stream"
                                    ),
                                });
                            }
                        }
                    }
                }
                InstructionRecord::Insn {
                    pc,
                    t,
                    cycle,
                    instret,
                    ..
                } => {
                    let named = symbolize(&symbols, *pc);
                    let operation = context.last().cloned();
                    let same = current.as_ref().is_some_and(|b| {
                        b.function == named.function
                            && (b.function.is_some() || b.status == named.status)
                            && b.operation_id == operation
                    });
                    if !same {
                        if let Some(done) = current.take() {
                            built.push(done);
                        }
                        current = Some(Builder {
                            stream: stream.clone(),
                            core: trace.header.core.clone(),
                            build_id: trace.header.build_id.clone(),
                            epoch,
                            first: sequence,
                            last: sequence,
                            instructions: 0,
                            pcs: BTreeSet::new(),
                            pcs_truncated: false,
                            low: *pc,
                            high: *pc,
                            function: named.function.clone(),
                            status: named.status,
                            inlined: BTreeSet::new(),
                            source: BTreeSet::new(),
                            operation_id: operation,
                            cycles: None,
                            instret: None,
                            timed: 0,
                            t_min: f64::INFINITY,
                            t_max: f64::NEG_INFINITY,
                            partial: after_gap,
                        });
                        after_gap = false;
                    }
                    let Some(builder) = current.as_mut() else {
                        continue;
                    };
                    builder.last = sequence;
                    builder.instructions += 1;
                    builder.low = builder.low.min(*pc);
                    builder.high = builder.high.max(*pc);
                    if builder.pcs.len() < SPAN_PCS || builder.pcs.contains(pc) {
                        builder.pcs.insert(*pc);
                    } else {
                        builder.pcs_truncated = true;
                    }
                    if named.status == SymbolStatus::Inlined {
                        builder.status = SymbolStatus::Inlined;
                    }
                    if let Some(name) = named.inlined {
                        builder.inlined.insert(name);
                    }
                    if let Some(line) = named.line {
                        builder.source.insert(line);
                    }
                    widen(&mut builder.cycles, *cycle);
                    widen(&mut builder.instret, *instret);
                    if let Some(t) = t {
                        builder.timed += 1;
                        builder.t_min = builder.t_min.min(*t);
                        builder.t_max = builder.t_max.max(*t);
                    }
                }
            }
        }
        if let Some(mut done) = current.take() {
            done.partial |= trace.report.omitted.is_some();
            built.push(done);
        }
        for open in &context {
            flags.push(Flag {
                code: "marker_unmatched".into(),
                subject: Some(format!("{stream}:{open}")),
                message: "the operation was begun and not ended in the stream".into(),
            });
        }
        finish_spans(
            session,
            &stream_clock,
            &anchors,
            built,
            &mut spans,
            &mut omitted_spans,
        );
    }
    if omitted_spans > 0 {
        if status == IndexStatus::Complete {
            status = IndexStatus::Partial;
        }
        flags.push(Flag {
            code: "spans_omitted".into(),
            subject: None,
            message: format!(
                "{omitted_spans} spans beyond max_spans ({}) were omitted",
                session.limits.max_spans
            ),
        });
    }
    if status == IndexStatus::Cancelled {
        flags.push(Flag {
            code: "cancelled".into(),
            subject: None,
            message: "building the index was cancelled: what is here is valid, the rest is missing"
                .into(),
        });
    }

    // Links: exact ids first, then bounded time windows.
    let window = session.correlation.window;
    let mut links = Vec::new();
    for span in &spans {
        if let Some(op_id) = &span.operation_id {
            let Some(&index) = by_id.get(op_id) else {
                unresolved.push(Unresolved {
                    subject_kind: "span".into(),
                    subject: span.id.clone(),
                    reason: "operation_not_in_log".into(),
                    message: format!("marked {op_id:?}, which the action log does not have"),
                });
                continue;
            };
            let op = &operations[index];
            let time_check = match (span.time.reference, op.time.reference) {
                (Some([a, b]), Some([s, e])) if span.epoch == op.epoch => {
                    let slack =
                        span.time.error.unwrap_or(0.0) + op.time.error.unwrap_or(0.0) + window;
                    if a >= s - slack && b <= e + slack {
                        TimeCheck::Consistent
                    } else {
                        TimeCheck::Inconsistent
                    }
                }
                _ => TimeCheck::NotChecked,
            };
            links.push(Link {
                element_id: op.element_id.clone(),
                operation_id: op_id.clone(),
                span_id: span.id.clone(),
                method: LinkMethod::ExactId,
                status: LinkStatus::Confirmed,
                confidence: 1.0,
                time_check,
                provenance: Provenance {
                    evidence: format!(
                        "the firmware marked sequences {}..{} of {} with operation {op_id}",
                        span.sequence[0], span.sequence[1], span.stream
                    ),
                    window: None,
                    error: None,
                    alternatives: Vec::new(),
                },
            });
            continue;
        }
        let reason = |code: &str, message: String| Unresolved {
            subject_kind: "span".into(),
            subject: span.id.clone(),
            reason: code.into(),
            message,
        };
        if span.time.basis == TimeBasis::None {
            unresolved.push(reason(
                "no_time",
                "no operation marker and no time: the span is not linked".into(),
            ));
            continue;
        }
        let Some([a, b]) = span.time.reference else {
            unresolved.push(reason(
                "clock_unsynced",
                format!(
                    "clock {:?} does not map to the reference clock here: not compared by time",
                    span.time.clock
                ),
            ));
            continue;
        };
        let span_error = span.time.error.unwrap_or(0.0);
        let mut candidates: Vec<(&OperationEntry, bool, f64)> = Vec::new();
        let mut other_epoch = false;
        for op in &operations {
            let Some([s, e]) = op.time.reference else {
                continue;
            };
            let slack = span_error + op.time.error.unwrap_or(0.0) + window;
            if a >= s - slack && b <= e + slack {
                if op.epoch != span.epoch {
                    other_epoch = true;
                    continue;
                }
                candidates.push((op, a >= s && b <= e, slack));
            }
        }
        let in_gap = action_gaps.iter().any(|gap| {
            gap.reference.is_some_and(|[s, e]| {
                let slack = span_error + gap.error.unwrap_or(0.0) + window;
                a <= e + slack && b >= s - slack
            })
        });
        let method = if span.time.basis == TimeBasis::Measured {
            LinkMethod::TimeWindow
        } else {
            LinkMethod::Inferred
        };
        if candidates.len() == 1 && !in_gap {
            let (op, strict, slack) = candidates[0];
            let estimated = span.time.mapping == MappingStatus::Estimated
                || op.time.mapping == MappingStatus::Estimated;
            let mut confidence = match (method, strict) {
                (LinkMethod::TimeWindow, true) => 0.8,
                (LinkMethod::TimeWindow, false) => 0.6,
                (_, true) => 0.4,
                (_, false) => 0.3,
            };
            if estimated {
                confidence -= 0.2;
            }
            links.push(Link {
                element_id: op.element_id.clone(),
                operation_id: op.operation_id.clone(),
                span_id: span.id.clone(),
                method,
                status: LinkStatus::Probable,
                confidence,
                time_check: TimeCheck::Consistent,
                provenance: Provenance {
                    evidence: format!(
                        "the span's {} time [{a}, {b}] s on {} is inside only this operation's interval{}",
                        if method == LinkMethod::TimeWindow {
                            "measured"
                        } else {
                            "anchored"
                        },
                        reference_clock(session),
                        if strict {
                            String::new()
                        } else {
                            " once the clocks' error and the window are allowed".into()
                        }
                    ),
                    window: Some(window),
                    error: Some(((slack - window) * 1e9).round() / 1e9),
                    alternatives: Vec::new(),
                },
            });
        } else if !candidates.is_empty() {
            let mut names: Vec<String> = candidates
                .iter()
                .map(|(op, _, _)| op.operation_id.clone())
                .collect();
            if in_gap {
                names.push("action_log_gap".into());
            }
            for (op, _, slack) in &candidates {
                links.push(Link {
                    element_id: op.element_id.clone(),
                    operation_id: op.operation_id.clone(),
                    span_id: span.id.clone(),
                    method,
                    status: LinkStatus::Ambiguous,
                    confidence: 0.0,
                    time_check: TimeCheck::NotChecked,
                    provenance: Provenance {
                        evidence: format!(
                            "the span's time [{a}, {b}] s fits {} candidates; none was chosen",
                            names.len()
                        ),
                        window: Some(window),
                        error: Some(((slack - window) * 1e9).round() / 1e9),
                        alternatives: names
                            .iter()
                            .filter(|name| **name != op.operation_id)
                            .cloned()
                            .collect(),
                    },
                });
            }
        } else if in_gap {
            unresolved.push(reason(
                "action_log_gap",
                "the span's time falls where the action log lost records: not linked".into(),
            ));
        } else if other_epoch {
            unresolved.push(reason(
                "epoch_mismatch",
                "only operations of another epoch fit the span's time: times of different epochs are not compared".into(),
            ));
        } else {
            unresolved.push(reason(
                "no_operation_in_window",
                format!("no operation's interval holds the span's time [{a}, {b}] s"),
            ));
        }
    }
    for op in &operations {
        if !links
            .iter()
            .any(|link| link.operation_id == op.operation_id)
        {
            unresolved.push(Unresolved {
                subject_kind: "operation".into(),
                subject: op.operation_id.clone(),
                reason: "no_trace".into(),
                message: "no firmware span is linked to this operation".into(),
            });
        }
    }

    // Chunks.
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < spans.len() {
        let stream = &spans[start].stream;
        let epoch = spans[start].epoch;
        let mut end = start;
        while end < spans.len()
            && end - start < CHUNK_SPANS
            && spans[end].stream == *stream
            && spans[end].epoch == epoch
        {
            end += 1;
        }
        let slice = &spans[start..end];
        let mut reference: Option<[f64; 2]> = None;
        for span in slice {
            if let Some([a, b]) = span.time.reference {
                let e = span.time.error.unwrap_or(0.0);
                reference = Some(match reference {
                    Some([low, high]) => [low.min(a - e), high.max(b + e)],
                    None => [a - e, b + e],
                });
            }
        }
        chunks.push(Chunk {
            stream: stream.clone(),
            epoch,
            first_span: start,
            span_count: end - start,
            sequence: [slice[0].sequence[0], slice[end - start - 1].sequence[1]],
            reference,
        });
        start = end;
    }

    Ok(TraceIndex {
        format: INDEX_FORMAT.into(),
        version: VERSION.into(),
        run_id: session.run_id.clone(),
        status,
        source: session.source.clone(),
        scene_revision: session.scene_revision.clone(),
        geometry: session.geometry.clone(),
        robot: session.robot.clone(),
        firmware: session.firmware.clone(),
        reference_clock: reference_clock(session),
        clocks: session.clocks.clone(),
        source_check: if inputs.svg.is_some() {
            "checked".into()
        } else {
            "not_checked".into()
        },
        inputs: digests,
        streams,
        elements,
        operations,
        events,
        action_gaps,
        spans,
        chunks,
        links,
        unresolved,
        flags,
        correlation: session.correlation.clone(),
        limits: session.limits.clone(),
    })
}

fn finish_spans(
    session: &Session,
    clock: &str,
    anchors: &BTreeMap<u32, Vec<(u64, f64)>>,
    built: Vec<Builder>,
    spans: &mut Vec<Span>,
    omitted: &mut u64,
) {
    for builder in built {
        if spans.len() as u64 >= session.limits.max_spans {
            *omitted += 1;
            continue;
        }
        let (basis, from, to) = if builder.timed == builder.instructions && builder.timed > 0 {
            (
                TimeBasis::Measured,
                Some(builder.t_min),
                Some(builder.t_max),
            )
        } else {
            let list = anchors.get(&builder.epoch);
            let before = list.and_then(|list| {
                list.iter()
                    .rfind(|(sequence, _)| *sequence <= builder.first)
                    .map(|(_, t)| *t)
            });
            let after = list.and_then(|list| {
                list.iter()
                    .find(|(sequence, _)| *sequence >= builder.last)
                    .map(|(_, t)| *t)
            });
            match (before, after) {
                (Some(a), Some(b)) => (TimeBasis::Anchored, Some(a.min(b)), Some(a.max(b))),
                _ => (TimeBasis::None, None, None),
            }
        };
        spans.push(Span {
            id: format!("{}:{}:{}", builder.stream, builder.epoch, builder.first),
            stream: builder.stream,
            core: builder.core,
            build_id: builder.build_id,
            epoch: builder.epoch,
            sequence: [builder.first, builder.last],
            instructions: builder.instructions,
            pc: [builder.low, builder.high],
            pcs: builder.pcs.into_iter().collect(),
            pcs_truncated: builder.pcs_truncated,
            function: builder.function,
            symbol: builder.status,
            inlined: builder.inlined.into_iter().collect(),
            source: builder.source.into_iter().collect(),
            operation_id: builder.operation_id,
            cycles: builder.cycles,
            instret: builder.instret,
            time: interval(session, basis, clock, from, to),
            partial: builder.partial,
        });
    }
}
