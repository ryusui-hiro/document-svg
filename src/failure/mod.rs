//! Why a robot's task failed: a model's hypotheses, tried in simulation.
//!
//! A model watches the recording of a failed run and says which condition of
//! the scene would explain it. [`context`] gives it what it may name: the
//! variables a `docsvg counterexample` specification declares, and an answer
//! schema that takes no other. [`test`] then makes a counterexample
//! specification per hypothesis that varies that one variable around the
//! value given, runs it, and sorts the hypotheses into
//!
//! - `reproduced`: a case fails every expectation the recording fails;
//! - `not_reproduced`: cases ran, and none does;
//! - `inexpressible`: the specification has no such variable or value. The
//!   words are kept, nothing is run and no value is moved into range;
//! - `untested`: no case could be judged, so nothing is known.
//!
//! For a reproduced one the recorded run and the simulated one are put side
//! by side at the same seconds: the case becomes a motion document drawn by
//! [`crate::motion::video`], and each recorded frame gets the simulated frame
//! of its second. [`record_gaps`] keeps what a model says differs between
//! them, with what was measured, for a person to review.
//!
//! Decisions, in one place:
//!
//! - **A reproduction is not a cause.** Another condition may give the same
//!   failure; every report says so and nothing is adopted.
//! - **The base scene has to pass** the expectations the recording fails.
//!   When it does not, the contract fails without any hypothesis, and the
//!   test is refused.
//! - **Time.** Second 0 of the simulation is the second of the recording a
//!   person gives, or else the two failures are laid on each other. The
//!   report says which; laid on each other they cannot show a difference in
//!   timing.
//! - **Places.** The recorded position is compared only through a calibrated
//!   map of the same drawing ([`crate::spatial`]). Without one the pair has
//!   no distance.
//! - **Safety.** Nothing is sent anywhere, no model is called and no robot
//!   is commanded. Runs are made on the adapter given, the built-in fake
//!   kinematic one in `docsvg failure`.

mod compare;
mod context;
mod examine;
mod gap;
mod model;
mod recording;
mod report;

pub use context::{INSTRUCTIONS, answer_schema, context};
pub use examine::{Examination, Setting, test};
pub use gap::{
    DIFFERENCES_SCHEMA, Difference, DifferenceKind, Differences, Dropped, Gap, GapRecord,
    record_gaps,
};
pub use model::*;
pub use recording::{RecordedFrame, Recording};

use crate::simtest::Refusal;

/// The `schema` of [`Hypotheses`].
pub const HYPOTHESES_SCHEMA: &str = "document-svg/failure-hypotheses";
/// The `schema` of [`Report`].
pub const REPORT_SCHEMA: &str = "document-svg/failure-report";
/// The `schema` of a folder of frames of an ordinary video, `frames.json`.
pub const FRAMES_SCHEMA: &str = "document-svg/failure-frames";
/// The version of every document here.
pub const SCHEMA_VERSION: &str = "1.0";
/// The JSON Schema of [`Hypotheses`], usable in strict structured output.
pub const HYPOTHESES_JSON_SCHEMA: &str =
    include_str!("../../schemas/failure-hypotheses-1.0.schema.json");
/// The JSON Schema of [`Differences`], usable in strict structured output.
pub const DIFFERENCES_JSON_SCHEMA: &str =
    include_str!("../../schemas/failure-differences-1.0.schema.json");
/// The JSON Schema of [`Report`], and in `$defs` of the other documents.
pub const REPORT_JSON_SCHEMA: &str = include_str!("../../schemas/failure-report-1.0.schema.json");
/// Most hypotheses tried in one test.
pub const MAX_HYPOTHESES: usize = 32;
/// Most pairs of frames per reproduced hypothesis.
pub const MAX_PAIRS: usize = 24;

fn refusal(code: &str, subject: Option<&str>, message: impl Into<String>) -> Refusal {
    Refusal::new(code, subject, message)
}

/// Seconds and lengths as written: to the microunit.
fn micro(value: f64) -> f64 {
    let rounded = (value * 1e6).round() / 1e6;
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// An id that is safe as a folder name.
fn is_id(id: &str) -> bool {
    (1..=48).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !id.starts_with('.')
        && !id.ends_with('.')
}
