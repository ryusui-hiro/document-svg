//! A visual workspace for reasoning: an editable one-page scene that a
//! model, a person or a rule changes through typed geometry operations, and
//! measures with exact computations instead of guesses.
//!
//! The scene is a [`crate::visual_spec::VisualSpec`]: the same rectangles,
//! text, lines (path shapes), groups and connectors `docsvg compose` draws,
//! laid out and drawn by the same code, with the same element ids in the
//! SVG. A [`Workspace`] adds what working on it needs:
//!
//! - a **revision** that every accepted call raises by one. A call names the
//!   revision it was made on ([`ApplyRequest::expected_revision`]); a call
//!   made on an older one is refused as a [`Conflict`] that lists what
//!   changed since, so a model never overwrites what a person did in the
//!   meantime;
//! - typed **operations** ([`Op`]): add a rectangle, text, a line or a
//!   connector, group and ungroup, move, resize, remove, restyle, take and
//!   restore named snapshots, set the task, write a note. Coordinates are in
//!   the scene's units on the canvas (top-left origin, y down), and a call
//!   names its units so a mismatch is refused, not guessed;
//! - a **log** of every accepted call, with the actor (manual, ai,
//!   imported, rule) and the SHA-256 of the scene it produced, so
//!   [`replay`] rebuilds the same state and the same drawing from the base;
//! - **queries** ([`Query`]): boxes, distances, intersections and
//!   containment with margins, angles, lengths, areas, connectivity and
//!   overlapping pairs, each with an [`Exactness`]. Shapes the core cannot
//!   measure exactly (ellipses, rounded corners, curves, text ink, groups as
//!   a whole) are answered as `approximate` or `unknown` with the reason;
//! - a **task**, [`Task::PlaceOnSheet`]: place rectangles on a sheet of a
//!   given size without overlaps, inside a margin and apart by a gap, which
//!   [`evaluate`] checks with the same geometry;
//! - **views** ([`render`]): the SVG, optionally cropped to a region, with a
//!   bounded list of elements and the task report, for a model that looks,
//!   reads, or both.
//!
//! The core never calls a model and runs no code from the scene or from a
//! model: it executes only the operations and queries listed here, from
//! JSON. [`WorkspaceAgent`] is the seam an app puts its model behind;
//! [`run_agent`] drives one task under an [`Observe`] condition (structure
//! without a drawing, the drawing only, or both) and records turns, calls,
//! conflicts, time and the usage the app reports; [`FakeAgent`] answers
//! from a list, so tests and CI need no model, key or download.
//!
//! The JSON Schema is [`SCHEMA`] (`schemas/workspace-1.0.schema.json` in the
//! repository).

mod agent;
mod apply;
mod geometry;
mod model;
mod render;
mod task;

pub use agent::{
    AgentTurn, CallOutcome, FakeAgent, Observation, Observe, RunOptions, RunReport, ToolCall,
    Usage, WorkspaceAgent, run_agent,
};
pub use apply::{
    Applied, ApplyError, Conflict, ConflictEntry, Diff, Divergence, ElementChange, ReplayReport,
    parse_queries, replay,
};
pub use geometry::{
    Answer, ElementInfo, Exactness, Margins, Measurement, OverlapPair, Query, Relation,
};
pub use model::{
    ApplyRequest, Base, ForkOrigin, LogEntry, Note, Op, Snapshot, Workspace, parse_request,
    parse_workspace,
};
pub use render::{RenderOptions, View, render};
pub use task::{ItemReport, PairReport, Task, TaskReport, evaluate};

/// The `format` every workspace document carries.
pub const FORMAT: &str = "document-svg/workspace";
/// The workspace format version this crate reads and writes.
pub const WORKSPACE_VERSION: &str = "1.0";
/// The JSON Schema of workspace documents, calls, queries and tasks.
pub const SCHEMA: &str = include_str!("../../schemas/workspace-1.0.schema.json");

/// Most operations one call may carry.
pub const MAX_OPS_PER_CALL: usize = 200;
/// Most queries one call may carry.
pub const MAX_QUERIES_PER_CALL: usize = 100;
/// Most entries the log keeps; fork the workspace to go on.
pub const MAX_LOG_ENTRIES: usize = 10_000;
/// Most named snapshots a workspace keeps.
pub const MAX_SNAPSHOTS: usize = 64;
/// Most notes a workspace keeps.
pub const MAX_NOTES: usize = 1_000;
/// Elements listed in one answer unless the caller asks for fewer.
pub const DEFAULT_ELEMENT_LIMIT: usize = 200;
/// Most elements listed in one answer.
pub const MAX_ELEMENT_LIMIT: usize = 1_000;
/// Most pairs an overlap query lists.
pub const MAX_PAIRS: usize = 1_000;
/// The largest workspace document read, in bytes.
pub const MAX_WORKSPACE_BYTES: usize = 32 * 1024 * 1024;
/// The largest SVG a view returns unless the caller allows more.
pub const DEFAULT_MAX_SVG_BYTES: usize = 2 * 1024 * 1024;
/// Distance, in the scene's units, within which edges count as touching
/// rather than apart or overlapping, unless a query gives its own. Frames
/// are kept to 1/1000 of a unit, so this is the finest tolerance that means
/// anything.
pub const DEFAULT_TOLERANCE: f64 = 0.001;
