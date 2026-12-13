//! Improvement goals and scorecards a long-running agent can be judged by.
//!
//! A person writes a goal (`schemas/improvement-goal-1.0.schema.json`,
//! [`Goal`]): the corpus files to convert, with reference pictures of their
//! pages and the kinds of warning to count; kernel-eval plans with the
//! baseline and candidate kernels; docsvg's own safety limits; the checks the
//! caller must run and report; and when to stop. [`score`] measures every
//! item with the build at hand and compares it with a recorded baseline
//! scorecard: each measured value is `improved`, `unchanged` or `worse`, any
//! item that got worse or a failed check makes the whole change `rejected`,
//! and a kernel candidate that is cheaper only by losing quality is rejected
//! by the same rule as `docsvg kernel-eval compare` ([`crate::kernel_eval::compare`]).
//! [`history`] reads a sequence of scorecards into a trend and says whether
//! the goal's stop conditions are met.
//!
//! The scorecard holds no time, absolute path, host name or other value of
//! the environment: the same goal, files, build and caller inputs give the
//! same bytes. docsvg runs no command a goal names and calls no model; the
//! results of required checks and the tokens a change took are recorded as
//! the caller reports them, never measured or estimated.

mod history;
mod model;
mod score;
#[cfg(test)]
mod tests;

pub use history::{history, table};
pub use model::*;
pub use score::{
    CallerInputs, Converter, DefaultConverter, Measurer, parse_goal, score, score_with,
};

use crate::kernel_eval::Refusal;
use crate::sdk::manifest::sha256_hex;

/// The `format` of a goal file.
pub const GOAL_FORMAT: &str = "document-svg/improvement-goal";
/// The `format` of a scorecard.
pub const SCORECARD_FORMAT: &str = "document-svg/goal-scorecard";
/// The `format` of a history.
pub const HISTORY_FORMAT: &str = "document-svg/goal-history";
/// The version of every document above.
pub const VERSION: &str = "1.0";
/// The JSON Schema of goals, scorecards and histories.
pub const SCHEMA: &str = include_str!("../../schemas/improvement-goal-1.0.schema.json");
/// Largest goal file read, in bytes.
pub const MAX_GOAL_BYTES: usize = 1024 * 1024;
/// Largest scorecard read, in bytes.
pub const MAX_SCORECARD_BYTES: usize = 16 * 1024 * 1024;
/// Most items in a goal.
pub const MAX_ITEMS: usize = 64;
/// Most reference pictures of one item.
pub const MAX_REFERENCES: usize = 256;
/// Most required checks or warning kinds in a goal or item.
pub const MAX_NAMED: usize = 64;
/// Most scorecards in a history.
pub const MAX_HISTORY: usize = 10_000;

/// A document as docsvg writes it: pretty JSON with a final newline. The
/// same value gives the same bytes.
#[must_use]
pub fn to_json<T: serde::Serialize>(value: &T) -> String {
    crate::kernel_eval::to_json(value)
}

/// SHA-256 of a scorecard as docsvg writes it ([`to_json`]) with its
/// `digest` empty.
#[must_use]
pub fn scorecard_digest(card: &Scorecard) -> String {
    let mut copy = card.clone();
    copy.digest = String::new();
    sha256_hex(to_json(&copy).as_bytes())
}

/// Reads a scorecard.
///
/// # Errors
///
/// A refusal when the text is not a scorecard of this format and version,
/// or its digest does not match its content (it was changed after docsvg
/// wrote it).
pub fn parse_scorecard(text: &str) -> Result<Scorecard, Refusal> {
    if text.len() > MAX_SCORECARD_BYTES {
        return Err(Refusal::new(
            "invalid_scorecard",
            "$",
            format!("larger than {MAX_SCORECARD_BYTES} bytes"),
        ));
    }
    let card: Scorecard = serde_json::from_str(text)
        .map_err(|problem| Refusal::new("invalid_scorecard", "$", problem.to_string()))?;
    if card.format != SCORECARD_FORMAT || card.version != VERSION {
        return Err(Refusal::new(
            "invalid_scorecard",
            "format",
            format!("not a {SCORECARD_FORMAT} {VERSION} document"),
        ));
    }
    // Checked on the bytes as written: numbers are not printed again.
    let written = format!("\"digest\": \"{}\"", card.digest);
    let unchanged = text.rfind(&written).is_some_and(|at| {
        let blank = format!(
            "{}\"digest\": \"\"{}",
            &text[..at],
            &text[at + written.len()..]
        );
        sha256_hex(blank.as_bytes()) == card.digest
    });
    if !unchanged {
        return Err(Refusal::new(
            "invalid_scorecard",
            "digest",
            "the scorecard was changed after it was written (its digest does not match)",
        ));
    }
    Ok(card)
}
