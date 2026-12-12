//! Reading action logs and instruction traces line by line, within limits,
//! with corrupt and missing parts recorded instead of guessed.
//!
//! The JSON Lines formats are this crate's own. Traces of other tools come
//! in through an [`InstructionAdapter`]; the one shipped for Renode's
//! execution tracing text was written from its documentation and has not
//! been checked against Renode output.

use std::collections::BTreeMap;
use std::io::BufRead;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::model::{
    ActionHeader, ActionRecord, Address, CorruptLine, InstructionHeader, InstructionRecord, Limits,
    Omitted, ReadStatus, Refusal, Session, StreamKind, StreamReport,
};
use super::{ACTIONS_FORMAT, INSTRUCTIONS_FORMAT, VERSION};

/// What an adapter is told about the stream it reads.
#[derive(Clone, Copy)]
pub struct ReadContext<'a> {
    pub session: &'a Session,
    /// The stream the caller binds the input to. Required for formats that
    /// do not name their stream; checked against the header otherwise.
    pub stream: Option<&'a str>,
    /// Set from another thread to stop reading; what was read is kept and
    /// the rest is reported omitted.
    pub cancel: Option<&'a AtomicBool>,
}

/// An instruction stream after reading: its header (read or declared), its
/// records in `(epoch, sequence)` order and what was read of it.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedInstructions {
    pub header: InstructionHeader,
    pub records: Vec<InstructionRecord>,
    pub report: StreamReport,
}

/// An action log after reading.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedActions {
    pub header: ActionHeader,
    pub records: Vec<ActionRecord>,
    pub report: StreamReport,
    /// Pairs of neighbouring records whose host receive times are in the
    /// other order than their sequence: kept, never used for order.
    pub host_order_inversions: u64,
}

/// What an adapter declares about itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AdapterInfo {
    pub name: &'static str,
    pub description: &'static str,
    /// Whether this build can read it.
    pub implemented: bool,
    /// Whether it was checked against real output of the tool it reads.
    pub verified: bool,
    /// Whether the format records the build id; when not, the session's
    /// stream must declare it.
    pub records_build_id: bool,
    /// Whether the format records times.
    pub records_time: bool,
}

/// Reads one instruction trace format into [`InstructionRecord`]s.
pub trait InstructionAdapter {
    fn info(&self) -> AdapterInfo;

    /// Reads `reader` within the session's limits.
    ///
    /// # Errors
    ///
    /// A refusal when the input cannot be a trace of this format for this
    /// session: no header, another format or version, a stream the caller
    /// did not bind, a missing declared build id, conflicting duplicates.
    fn read(
        &self,
        reader: &mut dyn BufRead,
        context: ReadContext<'_>,
    ) -> Result<ImportedInstructions, Refusal>;
}

/// The adapters this build has, and those that are only documented.
#[must_use]
pub fn adapter_catalog() -> Vec<AdapterInfo> {
    let mut list = vec![JsonlAdapter.info(), RenodeTextAdapter.info()];
    for (name, description) in [
        (
            "itm-swo",
            "ARM ITM packets over SWO (DWT PC sampling, software stimulus ports for operation markers). Not implemented.",
        ),
        (
            "etm",
            "ARM ETM/PTM instruction trace; needs a decoder such as OpenCSD and the image. Not implemented.",
        ),
        (
            "qemu-exec",
            "QEMU -d exec,nochain log lines (Trace ... [cpu/pc/flags]). Not implemented.",
        ),
    ] {
        list.push(AdapterInfo {
            name,
            description,
            implemented: false,
            verified: false,
            records_build_id: false,
            records_time: false,
        });
    }
    list
}

/// The adapter called `name`, if this build has it.
#[must_use]
pub fn adapter(name: &str) -> Option<Box<dyn InstructionAdapter>> {
    match name {
        "jsonl" => Some(Box::new(JsonlAdapter)),
        "renode-text" => Some(Box::new(RenodeTextAdapter)),
        _ => None,
    }
}

/// The adapter for the stream `stream` of the session (default `jsonl`).
///
/// # Errors
///
/// `unsupported_format` when the session names an adapter this build does
/// not have.
pub fn adapter_for(
    session: &Session,
    stream: Option<&str>,
) -> Result<Box<dyn InstructionAdapter>, Refusal> {
    let format = stream
        .and_then(|id| session.stream(id))
        .and_then(|decl| decl.format.as_deref())
        .unwrap_or("jsonl");
    adapter(format).ok_or_else(|| {
        Refusal::new(
            "unsupported_format",
            stream,
            format!("no adapter {format:?} in this build; docsvg trace adapters lists them"),
        )
    })
}

enum Next {
    Line {
        text: String,
        number: u64,
        terminated: bool,
    },
    Corrupt {
        number: u64,
        reason: String,
    },
    End,
    Stop(Omitted),
}

struct Lines<'a> {
    reader: &'a mut dyn BufRead,
    limits: &'a Limits,
    cancel: Option<&'a AtomicBool>,
    hasher: Sha256,
    bytes: u64,
    line: u64,
    buffer: Vec<u8>,
    cancelled: bool,
}

impl<'a> Lines<'a> {
    fn new(
        reader: &'a mut dyn BufRead,
        limits: &'a Limits,
        cancel: Option<&'a AtomicBool>,
    ) -> Self {
        Self {
            reader,
            limits,
            cancel,
            hasher: Sha256::new(),
            bytes: 0,
            line: 0,
            buffer: Vec::new(),
            cancelled: false,
        }
    }

    fn next(&mut self) -> Next {
        if self.cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            self.cancelled = true;
            return Next::Stop(Omitted {
                from_line: self.line + 1,
                reason: "cancelled".into(),
            });
        }
        self.buffer.clear();
        // Read at most one byte past the limit, so a line longer than what
        // is left is not held whole in memory.
        let left = self
            .limits
            .max_input_bytes
            .saturating_sub(self.bytes)
            .saturating_add(1);
        let read = {
            let mut limited = std::io::Read::take(&mut *self.reader, left);
            match limited.read_until(b'\n', &mut self.buffer) {
                Ok(read) => read as u64,
                Err(problem) => {
                    return Next::Stop(Omitted {
                        from_line: self.line + 1,
                        reason: format!("read error: {problem}"),
                    });
                }
            }
        };
        if read == 0 {
            return Next::End;
        }
        if self.bytes + read > self.limits.max_input_bytes {
            return Next::Stop(Omitted {
                from_line: self.line + 1,
                reason: "max_input_bytes".into(),
            });
        }
        self.bytes += read;
        self.line += 1;
        self.hasher.update(&self.buffer);
        let terminated = self.buffer.last() == Some(&b'\n');
        match std::str::from_utf8(&self.buffer) {
            Ok(text) => Next::Line {
                text: text.trim_end_matches(['\n', '\r']).to_string(),
                number: self.line,
                terminated,
            },
            Err(_) => Next::Corrupt {
                number: self.line,
                reason: "not UTF-8".into(),
            },
        }
    }

    fn sha256(self) -> String {
        self.hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

/// What reading left behind, before the records are put in order.
struct Raw<T> {
    records: Vec<(u32, u64, T)>,
    corrupt: Vec<CorruptLine>,
    omitted: Option<Omitted>,
    lines: u64,
    cancelled: bool,
    sha256: String,
}

/// Puts records in `(epoch, sequence)` order, drops identical repeats and
/// refuses conflicting ones; returns the sorted records, the repeats, the
/// records that came after a larger sequence in the file, and the missing
/// sequence ranges.
#[allow(clippy::type_complexity)]
fn order<T: PartialEq + Clone>(
    records: Vec<(u32, u64, T)>,
    stream: &str,
) -> Result<(Vec<(u32, u64, T)>, u64, u64, Vec<[u64; 2]>), Refusal> {
    let mut reordered = 0;
    let mut highest: Option<(u32, u64)> = None;
    for (epoch, sequence, _) in &records {
        if let Some(top) = highest
            && (*epoch, *sequence) < top
        {
            reordered += 1;
        }
        highest = highest.max(Some((*epoch, *sequence)));
    }
    let mut map: BTreeMap<(u32, u64), T> = BTreeMap::new();
    let mut duplicates = 0;
    for (epoch, sequence, record) in records {
        match map.get(&(epoch, sequence)) {
            Some(existing) if *existing == record => duplicates += 1,
            Some(_) => {
                return Err(Refusal::new(
                    "conflicting_record",
                    Some(stream),
                    format!(
                        "epoch {epoch} sequence {sequence} appears twice with different content"
                    ),
                ));
            }
            None => {
                map.insert((epoch, sequence), record);
            }
        }
    }
    let mut gaps = Vec::new();
    let mut previous: Option<(u32, u64)> = None;
    for (epoch, sequence) in map.keys() {
        if let Some((last_epoch, last)) = previous
            && last_epoch == *epoch
            && *sequence > last + 1
        {
            gaps.push([last, *sequence]);
        }
        previous = Some((*epoch, *sequence));
    }
    let sorted = map
        .into_iter()
        .map(|((epoch, sequence), record)| (epoch, sequence, record))
        .collect();
    Ok((sorted, duplicates, reordered, gaps))
}

fn status(raw_cancelled: bool, partial: bool) -> ReadStatus {
    if raw_cancelled {
        ReadStatus::Cancelled
    } else if partial {
        ReadStatus::Partial
    } else {
        ReadStatus::Complete
    }
}

/// Reads JSON Lines whose first line is a header, the rest records.
/// `parse_header` takes the first non-empty line; `parse` each other one.
fn read_jsonl<H, T: PartialEq + Clone>(
    reader: &mut dyn BufRead,
    limits: &Limits,
    cancel: Option<&AtomicBool>,
    parse_header: impl Fn(&str) -> Result<H, Refusal>,
    parse: impl Fn(&str) -> Result<(u32, u64, T), String>,
) -> Result<(H, Raw<T>), Refusal> {
    let mut lines = Lines::new(reader, limits, cancel);
    let mut header = None;
    let mut records = Vec::new();
    let mut corrupt = Vec::new();
    let mut omitted = None;
    loop {
        match lines.next() {
            Next::End => break,
            Next::Stop(stop) => {
                omitted = Some(stop);
                break;
            }
            Next::Corrupt { number, reason } => {
                if header.is_none() {
                    return Err(Refusal::new(
                        "invalid_trace",
                        None,
                        format!("line {number}: {reason}"),
                    ));
                }
                corrupt.push(CorruptLine {
                    line: number,
                    reason,
                });
            }
            Next::Line {
                text,
                number,
                terminated,
            } => {
                if text.trim().is_empty() {
                    continue;
                }
                if header.is_none() {
                    header = Some(parse_header(&text)?);
                    continue;
                }
                if records.len() as u64 >= limits.max_records {
                    omitted = Some(Omitted {
                        from_line: number,
                        reason: "max_records".into(),
                    });
                    break;
                }
                match parse(&text) {
                    Ok(record) => records.push(record),
                    Err(_) if !terminated => {
                        // The last line was cut off mid-write.
                        omitted = Some(Omitted {
                            from_line: number,
                            reason: "truncated".into(),
                        });
                    }
                    Err(reason) => corrupt.push(CorruptLine {
                        line: number,
                        reason,
                    }),
                }
            }
        }
    }
    let cancelled = lines.cancelled;
    let count = lines.line;
    let sha256 = lines.sha256();
    let header = header.ok_or_else(|| {
        Refusal::new(
            if cancelled {
                "cancelled"
            } else {
                "invalid_trace"
            },
            None,
            "the input has no header line",
        )
    })?;
    Ok((
        header,
        Raw {
            records,
            corrupt,
            omitted,
            lines: count,
            cancelled,
            sha256,
        },
    ))
}

fn check_format(value: &serde_json::Value, format: &str) -> Result<(), Refusal> {
    if value["format"] != format {
        return Err(Refusal::new(
            "invalid_trace",
            Some("format"),
            format!("the header's format must be {format:?}"),
        ));
    }
    if value["version"] != VERSION {
        return Err(Refusal::new(
            "invalid_trace",
            Some("version"),
            format!(
                "version {} is not read by this build, which reads {VERSION}",
                value["version"]
            ),
        ));
    }
    Ok(())
}

/// Reads an action log (JSON Lines, header first).
///
/// # Errors
///
/// A refusal when the first line is not an action log header of this
/// version, or a record repeats with other content.
pub fn read_actions(
    reader: &mut dyn BufRead,
    limits: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<ImportedActions, Refusal> {
    let (header, raw) = read_jsonl(
        reader,
        limits,
        cancel,
        |text| {
            let value: serde_json::Value = serde_json::from_str(text)
                .map_err(|e| Refusal::new("invalid_trace", None, format!("header: {e}")))?;
            check_format(&value, ACTIONS_FORMAT)?;
            match serde_json::from_value::<ActionRecord>(value) {
                Ok(ActionRecord::Header(header)) => Ok(*header),
                Ok(_) => Err(Refusal::new(
                    "invalid_trace",
                    None,
                    "the first line must be the header",
                )),
                Err(e) => Err(Refusal::new("invalid_trace", None, format!("header: {e}"))),
            }
        },
        |text| {
            let record: ActionRecord = serde_json::from_str(text).map_err(|e| e.to_string())?;
            let (epoch, sequence) = match &record {
                ActionRecord::Header(_) => return Err("a second header".into()),
                ActionRecord::Operation {
                    epoch,
                    sequence,
                    start,
                    end,
                    ..
                } => {
                    if !start.is_finite() || end.is_some_and(|end| !end.is_finite() || end < *start)
                    {
                        return Err("start and end must be finite, end not before start".into());
                    }
                    (*epoch, *sequence)
                }
                ActionRecord::Event {
                    epoch, sequence, t, ..
                } => {
                    if !t.is_finite() {
                        return Err("t must be finite".into());
                    }
                    (*epoch, *sequence)
                }
                ActionRecord::Gap {
                    epoch,
                    sequence,
                    from,
                    to,
                    ..
                } => {
                    if !(from.is_finite() && to.is_finite() && to >= from) {
                        return Err("a gap's from and to must be finite, to not before from".into());
                    }
                    (*epoch, *sequence)
                }
            };
            Ok((epoch, sequence, record))
        },
    )?;
    let (sorted, duplicates, reordered, gaps) = order(raw.records, &header.stream)?;
    let mut inversions = 0;
    let mut last_host: Option<f64> = None;
    for (_, _, record) in &sorted {
        let host = match record {
            ActionRecord::Operation { host_t, .. } | ActionRecord::Event { host_t, .. } => *host_t,
            _ => None,
        };
        if let Some(host) = host {
            if last_host.is_some_and(|last| host < last) {
                inversions += 1;
            }
            last_host = Some(host);
        }
    }
    let partial = !raw.corrupt.is_empty()
        || raw.omitted.is_some()
        || !gaps.is_empty()
        || sorted
            .iter()
            .any(|(_, _, r)| matches!(r, ActionRecord::Gap { .. }));
    let report = StreamReport {
        stream: header.stream.clone(),
        kind: StreamKind::Action,
        adapter: "jsonl".into(),
        verified: true,
        core: None,
        build_id: None,
        build_id_source: None,
        clock: header.clock.clone(),
        sha256: raw.sha256,
        lines: raw.lines,
        records: sorted.len() as u64,
        status: status(raw.cancelled, partial),
        duplicates,
        reordered,
        corrupt: raw.corrupt,
        omitted: raw.omitted,
        sequence_gaps: gaps,
    };
    Ok(ImportedActions {
        header,
        records: sorted.into_iter().map(|(_, _, r)| r).collect(),
        report,
        host_order_inversions: inversions,
    })
}

fn finish_instructions(
    header: InstructionHeader,
    raw: Raw<InstructionRecord>,
    adapter: &AdapterInfo,
    build_id_source: &str,
    clock: String,
) -> Result<ImportedInstructions, Refusal> {
    let (sorted, duplicates, reordered, gaps) = order(raw.records, &header.stream)?;
    let partial = !raw.corrupt.is_empty()
        || raw.omitted.is_some()
        || !gaps.is_empty()
        || sorted
            .iter()
            .any(|(_, _, r)| matches!(r, InstructionRecord::Gap { .. }));
    let report = StreamReport {
        stream: header.stream.clone(),
        kind: StreamKind::Instruction,
        adapter: adapter.name.into(),
        verified: adapter.verified,
        core: header.core.clone(),
        build_id: Some(header.build_id.clone()),
        build_id_source: Some(build_id_source.into()),
        clock,
        sha256: raw.sha256,
        lines: raw.lines,
        records: sorted.len() as u64,
        status: status(raw.cancelled, partial),
        duplicates,
        reordered,
        corrupt: raw.corrupt,
        omitted: raw.omitted,
        sequence_gaps: gaps,
    };
    Ok(ImportedInstructions {
        header,
        records: sorted.into_iter().map(|(_, _, r)| r).collect(),
        report,
    })
}

/// This crate's JSON Lines instruction trace: a header naming the run,
/// stream, core, build id and clock, then `insn`, `marker` and `gap`
/// records with `epoch` and a `sequence` that rises by one per record.
pub struct JsonlAdapter;

impl InstructionAdapter for JsonlAdapter {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            name: "jsonl",
            description: "docsvg's own JSON Lines instruction trace (document-svg/fwtrace-instructions 1.0): header, then insn, marker and gap records.",
            implemented: true,
            verified: true,
            records_build_id: true,
            records_time: true,
        }
    }

    fn read(
        &self,
        reader: &mut dyn BufRead,
        context: ReadContext<'_>,
    ) -> Result<ImportedInstructions, Refusal> {
        let limits = &context.session.limits;
        let (header, raw) = read_jsonl(
            reader,
            limits,
            context.cancel,
            |text| {
                let value: serde_json::Value = serde_json::from_str(text)
                    .map_err(|e| Refusal::new("invalid_trace", None, format!("header: {e}")))?;
                check_format(&value, INSTRUCTIONS_FORMAT)?;
                match serde_json::from_value::<InstructionRecord>(value) {
                    Ok(InstructionRecord::Header(header)) => Ok(*header),
                    Ok(_) => Err(Refusal::new(
                        "invalid_trace",
                        None,
                        "the first line must be the header",
                    )),
                    Err(e) => Err(Refusal::new("invalid_trace", None, format!("header: {e}"))),
                }
            },
            |text| {
                let record: InstructionRecord =
                    serde_json::from_str(text).map_err(|e| e.to_string())?;
                if let InstructionRecord::Insn { t: Some(t), .. }
                | InstructionRecord::Marker { t: Some(t), .. } = &record
                    && !t.is_finite()
                {
                    return Err("t must be finite".into());
                }
                let (epoch, sequence) = record.order().ok_or("a second header")?;
                Ok((epoch, sequence, record))
            },
        )?;
        if let Some(bound) = context.stream
            && bound != header.stream
        {
            return Err(Refusal::new(
                "stream_mismatch",
                Some(bound),
                format!(
                    "the trace's header names stream {:?}, not {bound:?}",
                    header.stream
                ),
            ));
        }
        let clock = header
            .clock
            .clone()
            .or_else(|| {
                context
                    .session
                    .stream(&header.stream)
                    .map(|decl| decl.clock.clone())
            })
            .unwrap_or_default();
        finish_instructions(header, raw, &self.info(), "trace", clock)
    }
}

/// Renode's execution tracing text (`CreateExecutionTracing` with the `PC`
/// or `PCAndOpcode` mode): one instruction per line, `0x…` with an optional
/// `: 0x…` opcode and text after it. The format records no build id, run,
/// time or operation marker: the session's stream declares the build id,
/// each line becomes epoch 0 with its line order as the sequence.
///
/// Written from Renode's documentation, not checked against Renode output.
pub struct RenodeTextAdapter;

fn parse_renode_line(text: &str) -> Result<(Address, Option<String>), String> {
    let text = text.trim();
    let (pc, rest) = match text.split_once(|c: char| c == ':' || c.is_whitespace()) {
        Some((pc, rest)) => (pc, rest.trim()),
        None => (text, ""),
    };
    let pc: Address = pc.parse()?;
    let opcode = rest
        .split_whitespace()
        .next()
        .filter(|word| word.starts_with("0x") || word.starts_with("0X"))
        .map(|word| word.trim_end_matches(',').to_ascii_lowercase());
    if let Some(opcode) = &opcode
        && opcode.parse::<Address>().is_err()
    {
        return Err(format!("{opcode:?} is not a hexadecimal opcode"));
    }
    Ok((pc, opcode))
}

impl InstructionAdapter for RenodeTextAdapter {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            name: "renode-text",
            description: "Renode execution tracing text, PC or PCAndOpcode mode (0xPC[: 0xOPCODE] per line). Unverified: written from the documentation, not checked against Renode output. No build id, time or operation markers.",
            implemented: true,
            verified: false,
            records_build_id: false,
            records_time: false,
        }
    }

    fn read(
        &self,
        reader: &mut dyn BufRead,
        context: ReadContext<'_>,
    ) -> Result<ImportedInstructions, Refusal> {
        let stream = context.stream.ok_or_else(|| {
            Refusal::new(
                "stream_required",
                None,
                "a Renode trace names no stream; bind it as STREAM=FILE",
            )
        })?;
        let decl = context.session.stream(stream).ok_or_else(|| {
            Refusal::new(
                "unknown_stream",
                Some(stream),
                "the session declares no such stream",
            )
        })?;
        let build_id = decl.build_id.clone().ok_or_else(|| {
            Refusal::new(
                "build_id_required",
                Some(stream),
                "a Renode trace records no build id: the session's stream must declare build_id",
            )
        })?;
        let limits = &context.session.limits;
        let mut lines = Lines::new(reader, limits, context.cancel);
        let mut records = Vec::new();
        let mut corrupt = Vec::new();
        let mut omitted = None;
        let mut sequence = 0u64;
        loop {
            match lines.next() {
                Next::End => break,
                Next::Stop(stop) => {
                    omitted = Some(stop);
                    break;
                }
                Next::Corrupt { number, reason } => {
                    corrupt.push(CorruptLine {
                        line: number,
                        reason,
                    });
                    // A line was there: its sequence is lost.
                    sequence += 1;
                }
                Next::Line {
                    text,
                    number,
                    terminated,
                } => {
                    let trimmed = text.trim();
                    if trimmed.is_empty() || trimmed.starts_with('#') {
                        continue;
                    }
                    if records.len() as u64 >= limits.max_records {
                        omitted = Some(Omitted {
                            from_line: number,
                            reason: "max_records".into(),
                        });
                        break;
                    }
                    match parse_renode_line(trimmed) {
                        Ok((pc, opcode)) => records.push((
                            0,
                            sequence,
                            InstructionRecord::Insn {
                                epoch: 0,
                                sequence,
                                pc,
                                opcode,
                                t: None,
                                cycle: None,
                                instret: None,
                            },
                        )),
                        Err(_) if !terminated => {
                            omitted = Some(Omitted {
                                from_line: number,
                                reason: "truncated".into(),
                            });
                        }
                        Err(reason) => corrupt.push(CorruptLine {
                            line: number,
                            reason,
                        }),
                    }
                    sequence += 1;
                }
            }
        }
        let cancelled = lines.cancelled;
        let count = lines.line;
        let raw = Raw {
            records,
            corrupt,
            omitted,
            lines: count,
            cancelled,
            sha256: lines.sha256(),
        };
        let header = InstructionHeader {
            format: INSTRUCTIONS_FORMAT.into(),
            version: VERSION.into(),
            run_id: context.session.run_id.clone(),
            stream: stream.into(),
            core: decl.core.clone(),
            build_id,
            clock: Some(decl.clock.clone()),
            isa: None,
        };
        finish_instructions(header, raw, &self.info(), "declared", decl.clock.clone())
    }
}

/// Writes an imported stream as this crate's JSON Lines trace.
#[must_use]
pub fn to_jsonl(imported: &ImportedInstructions) -> String {
    let mut out = String::new();
    let header = InstructionRecord::Header(Box::new(imported.header.clone()));
    out.push_str(&serde_json::to_string(&header).unwrap_or_default());
    out.push('\n');
    for record in &imported.records {
        out.push_str(&serde_json::to_string(record).unwrap_or_default());
        out.push('\n');
    }
    out
}
