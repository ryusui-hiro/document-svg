//! The data of a trace session, a symbol table, an action log, an
//! instruction trace, the index and a query result, as they are written in
//! JSON. `schemas/fwtrace-1.0.schema.json` describes the same shapes.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub use crate::simtest::{Calibration, Refusal, SourceRevision};

/// A code address (program counter), written as a hexadecimal string such
/// as `"0x80000104"` so that 64-bit values survive JSON readers that keep
/// numbers as doubles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Address(pub u64);

impl std::fmt::Display for Address {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{:#x}", self.0)
    }
}

impl std::str::FromStr for Address {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let trimmed = text.trim();
        let digits: String = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
            .ok_or_else(|| format!("{trimmed:?} is not an address like 0x80000100"))?
            .chars()
            .filter(|c| *c != '_')
            .collect();
        if digits.is_empty() || digits.len() > 16 {
            return Err(format!("{trimmed:?} is not an address like 0x80000100"));
        }
        u64::from_str_radix(&digits, 16)
            .map(Address)
            .map_err(|_| format!("{trimmed:?} is not an address like 0x80000100"))
    }
}

impl Serialize for Address {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Address {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// The trace session: which run, drawing, robot and firmware build the
/// logs belong to, and the clock domains and streams they were recorded
/// on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Always [`super::SESSION_FORMAT`].
    pub format: String,
    /// Always [`super::VERSION`].
    pub version: String,
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub robot: Robot,
    pub firmware: Firmware,
    /// The drawing: its document revision (`sha256`) and display revision
    /// (`rendition`), as `docsvg simtest bind` records them.
    pub source: SourceRevision,
    /// A revision of the scene or job the drawing belongs to, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_revision: Option<String>,
    pub geometry: GeometryRef,
    pub clocks: Vec<ClockDomain>,
    pub streams: Vec<StreamDecl>,
    #[serde(default)]
    pub correlation: CorrelationSettings,
    #[serde(default)]
    pub limits: Limits,
}

impl Session {
    #[must_use]
    pub fn clock(&self, id: &str) -> Option<&ClockDomain> {
        self.clocks.iter().find(|clock| clock.id == id)
    }

    #[must_use]
    pub fn stream(&self, id: &str) -> Option<&StreamDecl> {
        self.streams.iter().find(|stream| stream.id == id)
    }
}

/// The machine the run was recorded on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Robot {
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// The firmware build that ran.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Firmware {
    /// The build id (such as a GNU build-id note). An instruction trace or
    /// symbol table of another build is never joined to this one.
    pub build_id: String,
    /// SHA-256 of the firmware binary, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_sha256: Option<String>,
    /// SHA-256 of the symbol table file; a table with other bytes is not
    /// used to name functions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbols_sha256: Option<String>,
    /// The instruction set, such as `riscv32` or `armv7e-m`.
    pub isa: String,
    /// The target machine, such as a Renode platform name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// How the drawing's coordinates relate to the machine's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeometryRef {
    /// The frame the action log's positions are in.
    pub frame_id: String,
    /// The unit of that frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// A reference to the source → display → world transform (such as a
    /// simtest contract id); informational. Without it, positions from the
    /// log are not drawn over the drawing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<Calibration>,
}

/// What a clock measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockKind {
    /// Simulation (virtual) time.
    Simulation,
    /// A monotonic clock on the device.
    DeviceMonotonic,
    /// When a host received a record. Never used to order records.
    HostReceive,
}

/// How well a clock is synchronised to the one it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatus {
    /// Offset and drift were measured; `error` bounds the mapping.
    Synced,
    /// Offset and drift were estimated; `error` bounds the mapping, and
    /// links through it are at most `probable`.
    Estimated,
    /// No mapping: times on this clock are not compared with other clocks.
    Unsynced,
}

/// The mapping from one clock to another: `to_time = offset + time × (1 +
/// drift_ppm × 10⁻⁶)`, within ± `error` seconds, except during `lost`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockSync {
    pub to: String,
    pub status: SyncStatus,
    #[serde(default)]
    pub offset: f64,
    #[serde(default)]
    pub drift_ppm: f64,
    /// Bound of the mapping error, seconds.
    #[serde(default)]
    pub error: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// Intervals, in this clock's time, during which synchronisation was
    /// lost: times inside them do not map.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lost: Vec<[f64; 2]>,
}

/// One clock domain. Exactly one clock has no `sync`: the reference clock
/// every other one maps to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockDomain {
    pub id: String,
    pub kind: ClockKind,
    /// Always `s`.
    #[serde(default = "seconds")]
    pub unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<ClockSync>,
}

fn seconds() -> String {
    "s".into()
}

/// What a stream records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamKind {
    /// The action log: operations on drawing elements.
    Action,
    /// An instruction trace of one core.
    Instruction,
}

/// A stream the session expects.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamDecl {
    pub id: String,
    pub kind: StreamKind,
    /// The clock its times are on.
    pub clock: String,
    /// The CPU or core, for an instruction stream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core: Option<String>,
    /// The adapter that reads it: `jsonl` (default) or another name from
    /// `docsvg trace adapters`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// The build id, for formats that do not record one. It is then
    /// declared, not read from the trace, and the index says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_id: Option<String>,
}

/// How time-window correlation is bounded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrelationSettings {
    /// Slack, seconds of the reference clock, added on both sides of an
    /// operation's interval beside the clocks' error bounds.
    #[serde(default)]
    pub window: f64,
}

impl Default for CorrelationSettings {
    fn default() -> Self {
        Self { window: 0.0 }
    }
}

/// What the importer and correlator read and return at most.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Bytes read from one input file; the rest is omitted.
    #[serde(default = "default_max_input_bytes")]
    pub max_input_bytes: u64,
    /// Records read from one stream; the rest is omitted.
    #[serde(default = "default_max_records")]
    pub max_records: u64,
    /// Spans kept in the index; later ones are omitted.
    #[serde(default = "default_max_spans")]
    pub max_spans: u64,
    /// Spans one query returns at most; the rest is paged.
    #[serde(default = "default_max_results")]
    pub max_results: u64,
}

fn default_max_input_bytes() -> u64 {
    256 * 1024 * 1024
}
fn default_max_records() -> u64 {
    10_000_000
}
fn default_max_spans() -> u64 {
    1_000_000
}
fn default_max_results() -> u64 {
    1_000
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: default_max_input_bytes(),
            max_records: default_max_records(),
            max_spans: default_max_spans(),
            max_results: default_max_results(),
        }
    }
}

// ---------------------------------------------------------------------------
// Symbols

/// A symbol table exported from the firmware's ELF (for example with
/// `llvm-objdump` or `nm` and `addr2line`). docsvg never reads the binary or
/// runs a tool on it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SymbolTable {
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Always [`super::SYMBOLS_FORMAT`].
    pub format: String,
    pub version: String,
    pub build_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_sha256: Option<String>,
    /// The binary had no symbols: addresses are kept, names are not made
    /// up.
    #[serde(default)]
    pub stripped: bool,
    #[serde(default)]
    pub symbols: Vec<Symbol>,
}

/// A function, `start` inclusive to `end` exclusive.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Symbol {
    pub name: String,
    pub start: Address,
    pub end: Address,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// Address ranges of source lines inside the function.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<LineRange>,
    /// Ranges where another function was inlined.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inlined: Vec<InlinedRange>,
}

/// Addresses that belong to one source line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineRange {
    pub start: Address,
    pub end: Address,
    pub file: String,
    pub line: u32,
}

/// Addresses where `name` was inlined into the enclosing function.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InlinedRange {
    pub name: String,
    pub start: Address,
    pub end: Address,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

// ---------------------------------------------------------------------------
// Action log

/// The first line of an action log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionHeader {
    /// Always [`super::ACTIONS_FORMAT`].
    pub format: String,
    pub version: String,
    pub run_id: String,
    pub stream: String,
    /// The clock `start`, `end` and `t` are on.
    pub clock: String,
    /// The drawing revision the operations were planned on.
    pub source: SourceRevision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<Calibration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_revision: Option<String>,
}

/// How an operation ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationStatus {
    Done,
    /// Stopped before the end of its path.
    Stopped,
    Aborted,
    /// Not finished when the log ends; it has no `end`.
    Running,
}

/// A part of an element's path, as fractions of its length from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathInterval {
    pub from: f64,
    pub to: f64,
}

/// One line of an action log after the header. Lines are put in order by
/// `epoch`, then `sequence`, never by `host_t`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "snake_case", deny_unknown_fields)]
pub enum ActionRecord {
    Header(Box<ActionHeader>),
    /// The machine worked on (part of) a drawing element.
    Operation {
        epoch: u32,
        sequence: u64,
        operation_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        element_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<PathInterval>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
        start: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end: Option<f64>,
        status: OperationStatus,
        /// When the host received the line, on a host clock; kept, never
        /// used for order.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_t: Option<f64>,
    },
    /// Something happened at a moment: a stop, a sensor trip.
    Event {
        epoch: u32,
        sequence: u64,
        kind: String,
        t: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operation_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        element_id: Option<String>,
        /// Where on the element's path, as a fraction of its length.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path_at: Option<f64>,
        /// Where in the frame, in its unit; drawn only with a transform.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        position: Option<[f64; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_t: Option<f64>,
    },
    /// The log lost records between `from` and `to`.
    Gap {
        epoch: u32,
        sequence: u64,
        from: f64,
        to: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

// ---------------------------------------------------------------------------
// Instruction trace

/// The first line of a JSON Lines instruction trace.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstructionHeader {
    /// Always [`super::INSTRUCTIONS_FORMAT`].
    pub format: String,
    pub version: String,
    pub run_id: String,
    pub stream: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core: Option<String>,
    pub build_id: String,
    /// The clock `t` is on; default the stream's clock in the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isa: Option<String>,
}

/// Which side of an operation a marker is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Edge {
    Begin,
    End,
}

/// One line of an instruction trace after the header. `sequence` orders a
/// stream; it says nothing about the order of two streams.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "snake_case", deny_unknown_fields)]
pub enum InstructionRecord {
    Header(Box<InstructionHeader>),
    /// One retired instruction.
    Insn {
        epoch: u32,
        sequence: u64,
        pc: Address,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        opcode: Option<String>,
        /// Time on the stream's clock, if the tracer recorded one. Never
        /// made up when it did not.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        t: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cycle: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instret: Option<u64>,
    },
    /// The firmware said it began or ended an operation (an id it was
    /// given): the basis of an exact link.
    Marker {
        epoch: u32,
        sequence: u64,
        operation_id: String,
        edge: Edge,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        t: Option<f64>,
    },
    /// The tracer lost records here.
    Gap {
        epoch: u32,
        sequence: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lost: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

impl InstructionRecord {
    /// `(epoch, sequence)`, except for the header.
    #[must_use]
    pub fn order(&self) -> Option<(u32, u64)> {
        match self {
            Self::Header(_) => None,
            Self::Insn {
                epoch, sequence, ..
            }
            | Self::Marker {
                epoch, sequence, ..
            }
            | Self::Gap {
                epoch, sequence, ..
            } => Some((*epoch, *sequence)),
        }
    }
}

// ---------------------------------------------------------------------------
// Import reports

/// How much of a stream was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadStatus {
    Complete,
    /// Corrupt lines were skipped, records were lost, or a limit stopped
    /// reading: `omitted` says what is missing.
    Partial,
    /// Reading was cancelled.
    Cancelled,
}

/// A line that could not be read and was skipped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorruptLine {
    pub line: u64,
    pub reason: String,
}

/// What of a stream was not read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Omitted {
    /// The first line not read.
    pub from_line: u64,
    /// `max_input_bytes`, `max_records`, `cancelled` or `truncated`.
    pub reason: String,
}

/// One input stream as it was read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamReport {
    pub stream: String,
    pub kind: StreamKind,
    /// The adapter that read it.
    pub adapter: String,
    /// Whether the adapter was checked against real output of its tool.
    pub verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_id: Option<String>,
    /// `trace` when the trace records the build id, `declared` when only
    /// the session states it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_id_source: Option<String>,
    pub clock: String,
    /// SHA-256 of the bytes read.
    pub sha256: String,
    pub lines: u64,
    pub records: u64,
    pub status: ReadStatus,
    /// Identical repeats of a record, dropped.
    #[serde(default)]
    pub duplicates: u64,
    /// Records whose `sequence` came after a larger one in the file; they
    /// were put back in order.
    #[serde(default)]
    pub reordered: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub corrupt: Vec<CorruptLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omitted: Option<Omitted>,
    /// Sequence numbers missing between records, as `[after, before]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sequence_gaps: Vec<[u64; 2]>,
}

// ---------------------------------------------------------------------------
// Index

/// How far the index got.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexStatus {
    Complete,
    /// Some input was partial or a limit omitted spans.
    Partial,
    Cancelled,
}

/// How the function of a span was named.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolStatus {
    Resolved,
    /// Resolved, with code inlined from other functions in the span.
    Inlined,
    /// No symbol covers the address.
    UnknownSymbol,
    /// The binary was stripped.
    Stripped,
    /// The symbol table belongs to another build or has other bytes.
    SymbolsMismatch,
    /// No symbol table was given.
    NoSymbols,
}

/// A source line.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceLine {
    pub file: String,
    pub line: u32,
}

/// Where a span's time came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeBasis {
    /// Every instruction in the span carries a time.
    Measured,
    /// Bounded by the nearest timed records before and after it in the
    /// stream; no instruction time was made up.
    Anchored,
    /// No time.
    None,
}

/// The state of a clock mapping for a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MappingStatus {
    /// The reference clock itself.
    Reference,
    Synced,
    Estimated,
    /// No mapping to the reference clock (or synchronisation was lost).
    Unsynced,
}

/// A time interval on a stream's clock and, when it maps, on the
/// reference clock.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interval {
    pub basis: TimeBasis,
    pub clock: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<f64>,
    pub mapping: MappingStatus,
    /// `[from, to]` on the reference clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<[f64; 2]>,
    /// Bound of the mapping error, seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<f64>,
}

/// A run of instructions of one stream in one function and one operation
/// context, without a gap inside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    /// `STREAM:EPOCH:FIRST_SEQUENCE`.
    pub id: String,
    pub stream: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core: Option<String>,
    pub build_id: String,
    pub epoch: u32,
    /// First and last sequence.
    pub sequence: [u64; 2],
    pub instructions: u64,
    /// Lowest and highest address executed.
    pub pc: [Address; 2],
    /// The distinct addresses executed, ascending, up to 256.
    pub pcs: Vec<Address>,
    #[serde(default)]
    pub pcs_truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    pub symbol: SymbolStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inlined: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source: Vec<SourceLine>,
    /// The operation the firmware marked this span with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycles: Option<[u64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instret: Option<[u64; 2]>,
    pub time: Interval,
    /// Next to lost or corrupt records: the span may be cut short.
    #[serde(default)]
    pub partial: bool,
}

/// A slice of the spans of one stream and epoch, to find spans by
/// sequence or time without reading all of them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chunk {
    pub stream: String,
    pub epoch: u32,
    /// Index of the first span in `spans`.
    pub first_span: usize,
    pub span_count: usize,
    pub sequence: [u64; 2],
    /// The reference-clock interval its mapped spans cover, if any map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<[f64; 2]>,
}

/// An operation from the action log, with its time on the reference
/// clock.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationEntry {
    pub operation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathInterval>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub epoch: u32,
    pub sequence: u64,
    pub status: OperationStatus,
    pub time: Interval,
}

/// An event from the action log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventEntry {
    pub kind: String,
    pub epoch: u32,
    pub sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub time: Interval,
}

/// An element the action log names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElementEntry {
    pub element_id: String,
    /// Whether the drawing has it: `true` or `false` when the drawing was
    /// given, absent when it was not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_drawing: Option<bool>,
    pub operations: Vec<String>,
}

/// How a link was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkMethod {
    /// The firmware marked the span with the operation's id.
    ExactId,
    /// The span's measured time falls in one operation's interval.
    TimeWindow,
    /// The span's time is only bounded by anchors, and falls in one
    /// operation's interval.
    Inferred,
}

/// How far a link can be relied on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkStatus {
    /// Observed: an exact id match.
    Confirmed,
    /// The only candidate in a bounded window; a correlation, not a cause.
    Probable,
    /// One of several candidates: not chosen.
    Ambiguous,
}

/// Whether a span's time agrees with its linked operation's interval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeCheck {
    Consistent,
    /// The span's time falls outside the operation's interval beyond the
    /// error bounds: a clock or log problem to look at.
    Inconsistent,
    NotChecked,
}

/// Why a link was made.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub evidence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<f64>,
    /// The other candidates of an ambiguous link.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<String>,
}

/// An SVG element ↔ operation ↔ firmware span correspondence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    pub operation_id: String,
    pub span_id: String,
    pub method: LinkMethod,
    pub status: LinkStatus,
    /// 1 for an exact id, lower for correlations; fixed per rule, not a
    /// probability.
    pub confidence: f64,
    pub time_check: TimeCheck,
    pub provenance: Provenance,
}

/// Something that could not be linked, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unresolved {
    /// `span`, `operation`, `element` or `marker`.
    pub subject_kind: String,
    pub subject: String,
    /// Such as `clock_unsynced`, `no_time`, `no_operation_in_window`,
    /// `action_log_gap`, `operation_not_in_log`, `no_trace`,
    /// `missing_element`, `open_operation`, `epoch_mismatch`.
    pub reason: String,
    pub message: String,
}

/// A condition of the index as a whole a reader should know about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Flag {
    /// Such as `clock_unsynced`, `sync_lost`, `stream_partial`,
    /// `reordered`, `symbols_mismatch`, `stripped`, `no_symbols`,
    /// `declared_build_id`, `unverified_adapter`, `spans_omitted`,
    /// `marker_unmatched`.
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub message: String,
}

/// An input by role and digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputDigest {
    /// `session`, `symbols`, `actions`, `instructions` or `drawing`.
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
    pub sha256: String,
}

/// The index that links SVG elements, action-log operations and firmware
/// instruction spans of one run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceIndex {
    /// Always [`super::INDEX_FORMAT`].
    pub format: String,
    pub version: String,
    pub run_id: String,
    pub status: IndexStatus,
    pub source: SourceRevision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_revision: Option<String>,
    pub geometry: GeometryRef,
    pub robot: Robot,
    pub firmware: Firmware,
    pub reference_clock: String,
    pub clocks: Vec<ClockDomain>,
    /// Whether the drawing was checked against `source`.
    pub source_check: String,
    pub inputs: Vec<InputDigest>,
    pub streams: Vec<StreamReport>,
    pub elements: Vec<ElementEntry>,
    pub operations: Vec<OperationEntry>,
    pub events: Vec<EventEntry>,
    /// Intervals the action log lost.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub action_gaps: Vec<Interval>,
    pub spans: Vec<Span>,
    pub chunks: Vec<Chunk>,
    pub links: Vec<Link>,
    pub unresolved: Vec<Unresolved>,
    pub flags: Vec<Flag>,
    pub correlation: CorrelationSettings,
    pub limits: Limits,
}

impl TraceIndex {
    /// The index as pretty JSON with a final newline.
    ///
    /// # Errors
    ///
    /// Never in practice; serialisation of these types cannot fail.
    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self).map(|mut text| {
            text.push('\n');
            text
        })
    }

    #[must_use]
    pub fn span(&self, id: &str) -> Option<&Span> {
        self.spans.iter().find(|span| span.id == id)
    }

    #[must_use]
    pub fn operation(&self, id: &str) -> Option<&OperationEntry> {
        self.operations.iter().find(|op| op.operation_id == id)
    }
}

// ---------------------------------------------------------------------------
// Queries

/// A question to the index.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Query {
    /// A drawing element → its operations, events and firmware spans
    /// (queryGeometry).
    Element { element_id: String },
    /// An operation → its element and spans (queryOperation).
    Operation { operation_id: String },
    /// A time interval → operations, events and spans in it
    /// (queryTimeRange). Default clock: the reference clock.
    Time {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clock: Option<String>,
        from: f64,
        to: f64,
    },
    /// Code → the spans that executed it, their operations and elements
    /// (queryInstruction). Give one of `pc`, `range`, `function` or `line`;
    /// `build_id`, when given, must be the index's build.
    Code {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pc: Option<Address>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<[Address; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        function: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<SourceLine>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        build_id: Option<String>,
    },
}

/// Paging for a query.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryOptions {
    /// Spans to return at most; default and ceiling the index's
    /// `max_results`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Matched spans to skip (from `next_cursor`).
    #[serde(default)]
    pub cursor: usize,
}

/// Whether a query found something.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryStatus {
    Found,
    /// Nothing matched; `reasons` says why. Nothing near is offered in
    /// its place.
    Empty,
    Refused,
}

/// Why a query came back empty or limited.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reason {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub message: String,
}

/// The answer to a query: related records and the evidence for each
/// relation, never a cause.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryResult {
    /// Always [`super::QUERY_FORMAT`].
    pub format: String,
    pub version: String,
    pub run_id: String,
    pub query: Query,
    pub status: QueryStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<Reason>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refusals: Vec<Refusal>,
    pub elements: Vec<String>,
    pub operations: Vec<OperationEntry>,
    pub events: Vec<EventEntry>,
    pub spans: Vec<Span>,
    pub links: Vec<Link>,
    /// Spans matched in all.
    pub total: usize,
    pub returned: usize,
    pub omitted: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<usize>,
    /// Streams that were read only in part, so an answer may be missing
    /// records.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub partial_streams: Vec<String>,
}

impl QueryResult {
    /// The result as pretty JSON with a final newline.
    ///
    /// # Errors
    ///
    /// Never in practice.
    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self).map(|mut text| {
            text.push('\n');
            text
        })
    }
}
