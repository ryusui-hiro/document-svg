//! From a person's demonstration to a draft of a robot work card.
//!
//! A person shows a task in front of a camera and a model watches it.
//! [`context`] tells the model what it may name: the objects, places and
//! actions a person listed in a [`Setup`], and the frames it was shown.
//! [`draft()`] checks every step it answers and makes
//!
//! - a draft [`crate::workcard::WorkCard`], filled through
//!   [`crate::workcard::generate()`] so that every quote resolves again,
//! - an action sketch ([`crate::action_sketch`]) per step on the frame named,
//!   as a model's proposal,
//! - annotations that tie each step's quotes to its seconds of the recording,
//! - a report with what became of each step.
//!
//! What becomes of a step:
//!
//! - `drafted`: its quotes and numbers are in the documents and no limit is
//!   broken. It is still a proposal;
//! - `unconfirmed`: something could not be checked. The step is on the card
//!   behind a safety hold of its own that says what;
//! - `unmapped`: what the person did is no action of a work card, or names
//!   nothing the setup lists. Left out for a person to decide;
//! - `rejected`: it breaks a limit of the work standard, or its sketch
//!   reaches a keepout area. Left out.
//!
//! Decisions, in one place:
//!
//! - **A gap is held.** A step after one that was left out may make no sense
//!   any more, so it waits behind a hold that names the missing step.
//! - **Nothing runs.** The card is a draft: [`crate::workcard::run()`] refuses
//!   it until a person approves this content, and each hold needs its own
//!   sign-off after that.
//! - **Limits come from a person.** The setup says which limits of the work
//!   standard matter, with their quotes; a quote that is not in the document
//!   stops everything. A model's reading never sets a limit.
//! - **Places.** A sketch is compared with keepout areas only through a
//!   calibrated plane ([`crate::action_sketch::PlanarCalibration`]) and a map
//!   ([`crate::spatial`]). Without them the steps that touch something wait
//!   behind a hold: not checked is not the same as clear.
//! - **Safety.** No model is called, nothing is sent and no robot is
//!   commanded. Nothing is learned from how the person moved.

mod context;
mod examine;
mod model;
mod place;
mod report;

pub use context::{INSTRUCTIONS, answer_schema, context};
pub use examine::{Draft, Setting, draft};
pub use model::*;
pub use place::Ground;

use crate::simtest::Refusal;

/// The `schema` of [`Setup`].
pub const SETUP_SCHEMA: &str = "document-svg/demonstration-setup";
/// The `schema` of [`Steps`].
pub const STEPS_SCHEMA: &str = "document-svg/demonstration-steps";
/// The `schema` of [`Report`].
pub const REPORT_SCHEMA: &str = "document-svg/demonstration-report";
/// The version of every document here.
pub const SCHEMA_VERSION: &str = "1.0";
/// The JSON Schema of [`Setup`].
pub const SETUP_JSON_SCHEMA: &str =
    include_str!("../../schemas/demonstration-setup-1.0.schema.json");
/// The JSON Schema of [`Steps`], usable in strict structured output.
pub const STEPS_JSON_SCHEMA: &str =
    include_str!("../../schemas/demonstration-steps-1.0.schema.json");
/// The JSON Schema of [`Report`].
pub const REPORT_JSON_SCHEMA: &str =
    include_str!("../../schemas/demonstration-report-1.0.schema.json");
/// Most steps in one answer.
pub const MAX_STEPS: usize = 64;
/// Most quotes or parameters of a step, and most of each list of a setup.
pub const MAX_ITEMS: usize = 64;
/// Most characters of a text a model or a setup gives.
pub const MAX_TEXT_CHARS: usize = 1000;

fn refusal(code: &str, subject: Option<&str>, message: impl Into<String>) -> Refusal {
    Refusal::new(code, subject, message)
}

/// An id that is safe as a file name and in every document made here.
fn is_id(id: &str) -> bool {
    (1..=48).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !id.starts_with('.')
        && !id.ends_with('.')
}

fn is_text(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= MAX_TEXT_CHARS
}

/// Text for a card: braces are placeholders there, and this is not one.
fn plain(text: &str) -> String {
    text.replace('{', "(").replace('}', ")")
}
