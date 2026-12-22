//! Counterexample scenarios and reproducible evaluation data from an SVG
//! spatial specification.
//!
//! A specification (`schemas/counterexample-1.0.schema.json`, [`Spec`])
//! names a base scene — a drawing, a `docsvg simtest` contract made from it
//! and the frame its numbers are in — and a small, declarative variation
//! space: conditions moved along an axis (`translate`), the gap between two
//! areas such as shelves (`gap`), the start position (`initial_offset`),
//! sensor dropout, noise and delay, the controller's speed and the run
//! seed. No script is embedded in the scene.
//!
//! [`generate`] enumerates cases from the specification and its seed (one
//! at a time, a grid, or seeded random draws), adds the cases proposed by a
//! model or a person with the proposed and adopted values kept apart,
//! checks each scene's placement before running it (constraints, a start or
//! target inside a keep-out area, the adapter's preflight), runs the valid
//! ones on a [`crate::simtest::SimAdapter`] and judges them with the base
//! contract's expectations. A scene that could not be made is `invalid`,
//! one left out on purpose `excluded`, one that ran but stopped early or
//! left an expectation unknown `incomplete`; every case stays in the
//! counts. A falsification search then shrinks the first failing case of
//! each falsified expectation towards the base scene, resetting parameters
//! and bisecting the rest on their grid, and records where the expectation
//! changed from holding to failing.
//!
//! The result is a [`Dataset`]: `manifest.json` (generator, scene and
//! environment, parameters, counts, falsifications and the SHA-256 of
//! every file), `cases.jsonl` (one [`Case`] per line, with its parameters,
//! the JSON Pointer changes from the base contract, the fixed parameters,
//! provenance back to the drawing's elements, the expected and observed
//! outcome), the specification and bound base contract, and per case the
//! contract, trace, result and an SVG overlay over the drawing. The same
//! specification, seed, assets and generator give the same bytes.
//!
//! [`replay`] reads a dataset back: it checks every file's hash and the
//! drawing's revision, makes each case's contract again from the base and
//! its adopted values, and judges the recorded traces again (`replay`) or
//! traces from another runner (`external`) — never a new run.
//!
//! Only the built-in fake kinematic adapter of `docsvg simtest` is run
//! here. No physics engine, robot policy, simulator or robot is connected;
//! a physical property the adapter does not model is refused or listed as
//! omitted, never assumed. Outcomes are judged from the trace by the
//! contract's expectations, never by how a picture looks.

mod generate;
mod model;
mod overlay;
mod replay;
#[cfg(test)]
mod tests;
mod vary;

pub(crate) use generate::boundary;
pub use generate::{Dataset, Inputs, Prepared, check, generate};
pub use model::*;
pub(crate) use overlay::{Pen, insert, number};
pub use replay::{ReadFile, replay};

use crate::simtest::Refusal;

/// The `format` of a specification.
pub const SPEC_FORMAT: &str = "document-svg/counterexample-spec";
/// The `format` of a dataset manifest.
pub const DATASET_FORMAT: &str = "document-svg/counterexample-dataset";
/// The `format` of a replay report.
pub const REPLAY_FORMAT: &str = "document-svg/counterexample-replay";
/// The version of specifications, datasets and replay reports.
pub const VERSION: &str = "1.0";
/// The generator's name, recorded in every manifest.
pub const GENERATOR: &str = "docsvg-counterexample";
/// The generator's version: the same specification, seed and assets give
/// the same cases while it stays the same.
pub const GENERATOR_VERSION: &str = "1";
/// The JSON Schema of specifications, cases, manifests and replay reports.
pub const SCHEMA: &str = include_str!("../../schemas/counterexample-1.0.schema.json");
/// The parameter kinds the generator varies.
pub const PARAMETER_KINDS: [&str; 8] = [
    "translate",
    "gap",
    "initial_offset",
    "sensor_dropout",
    "sensor_noise",
    "sensor_delay",
    "controller_speed",
    "run_seed",
];
/// Largest specification read, in bytes.
pub const MAX_SPEC_BYTES: usize = 4 * 1024 * 1024;

/// Reads a specification from JSON. Shapes the schema does not allow are
/// refused with `invalid_spec`; [`check`] checks the rest against the
/// scene.
///
/// # Errors
///
/// The refusal, when the text is not a specification of this version.
pub fn parse_spec(text: &str) -> Result<Spec, Refusal> {
    if text.len() > MAX_SPEC_BYTES {
        return Err(Refusal::new(
            "invalid_spec",
            None,
            format!("the specification is larger than {MAX_SPEC_BYTES} bytes"),
        ));
    }
    let value: serde_json::Value = serde_json::from_str(text)
        .map_err(|error| Refusal::new("invalid_spec", None, error.to_string()))?;
    if value["format"] != SPEC_FORMAT {
        return Err(Refusal::new(
            "invalid_spec",
            Some("format"),
            format!("format must be {SPEC_FORMAT:?}"),
        ));
    }
    if value["version"] != VERSION {
        return Err(Refusal::new(
            "invalid_spec",
            Some("version"),
            format!(
                "version {} is not read by this build, which reads {VERSION}",
                value["version"]
            ),
        ));
    }
    serde_json::from_value(value)
        .map_err(|error| Refusal::new("invalid_spec", None, error.to_string()))
}

/// Reads one line of `cases.jsonl`.
///
/// # Errors
///
/// When the line is not a case of this version.
pub fn parse_case(line: &str) -> serde_json::Result<Case> {
    serde_json::from_str(line)
}
