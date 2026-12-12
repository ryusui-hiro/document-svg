//! Test contracts that connect conditions drawn in an SVG to a virtual MCU
//! and a physical model, and judge a run against them.
//!
//! A contract (`schemas/simtest-1.0.schema.json`, [`Contract`]) keeps apart:
//!
//! - **where the conditions came from**: the drawing's document revision
//!   (SHA-256 of the SVG) and display revision (the SDK rendition id), and
//!   per condition the SVG element id and an SDK selector in the drawing's
//!   source space;
//! - **the frame**: the unit every length is in, the scale from SVG user
//!   units (declared by the drawing or specified, never guessed), the
//!   direction of +y and the calibration the conditions assume;
//! - **the conditions**: regions, keep-out areas, targets and paths with
//!   their geometry and tolerances;
//! - **the scenario**: the physical model and its version, the controller
//!   and the firmware build, the initial state, the sensor channels with
//!   their unit, range and interface, and events that combine a trigger
//!   (a time, entering or leaving a region, another event) with typed input
//!   changes (`set_sensor`, `delay_response`) or an `observe`;
//! - **the expectations**: `reach`, `avoid`, `stay_within`, `enter`,
//!   `follow` and `state`, each judged pass, fail or unknown;
//! - **the simulator**: the adapter that may run it, a seed, the virtual
//!   clock step and the limits.
//!
//! [`bind`] reads the geometry from the SVG elements; [`preflight`] refuses
//! a contract before anything runs when its unit, frame or calibration
//! differs from what the adapter declares, when the drawing has changed
//! since it was bound ([`check_source`]), or when it needs a model,
//! controller, channel, trigger or action the adapter does not offer.
//! [`run`] drives an [`SimAdapter`]'s controller and plant through the same
//! boundaries of virtual time and writes a trace (JSON Lines); [`evaluate`]
//! judges a trace, written by [`run`] or recorded by an external runner,
//! against the contract and returns a [`TestResult`] whose evidence points
//! back at the SVG elements; [`overlay`] draws it over the drawing.
//!
//! The built-in [`KinematicAdapter`] is a fake: a waypoint-following
//! controller and a point or differential-drive kinematic model, with
//! seeded sensor noise and injectable faults, so the whole path from SVG to
//! result runs offline and deterministically. It is not a virtual MCU or a
//! physics engine; a Renode or physics adapter would implement
//! [`SimAdapter`] outside this crate and was not verified here.
//!
//! Virtual time is the only clock. Host time is never recorded, and a delay
//! measured in virtual time is not a worst-case execution time on
//! hardware.

mod adapter;
mod bind;
mod evaluate;
mod geometry;
mod model;
pub(crate) mod overlay;
mod preflight;
#[cfg(test)]
mod tests;

pub use adapter::{
    Controller, ControllerStep, Fault, KinematicAdapter, Participants, Plant, Run, SimAdapter, run,
};
pub use bind::{BindOptions, bind, check_source, display_revision};
pub(crate) use evaluate::refused;
pub use evaluate::{Trace, evaluate, read_trace};
pub use model::*;
pub use overlay::overlay;
pub use preflight::{preflight, validate};

use crate::sdk::manifest::sha256_hex;

/// The `format` of a contract.
pub const CONTRACT_FORMAT: &str = "document-svg/simtest";
/// The `format` of a trace header.
pub const TRACE_FORMAT: &str = "document-svg/simtest-trace";
/// The `format` of a result.
pub const RESULT_FORMAT: &str = "document-svg/simtest-result";
/// The version of contracts, traces and results this build reads and
/// writes.
pub const VERSION: &str = "1.0";
/// The JSON Schema of contracts, traces, results and adapter capabilities.
pub const SCHEMA: &str = include_str!("../../schemas/simtest-1.0.schema.json");
/// Largest contract or trace read, in bytes.
pub const MAX_DOCUMENT_BYTES: usize = 64 * 1024 * 1024;

/// Reads a contract from JSON. Shapes the schema does not allow are
/// refused with `invalid_contract`; [`validate`] checks the rest.
///
/// # Errors
///
/// The refusal, when the text is not a contract of this version.
pub fn parse_contract(text: &str) -> Result<Contract, Refusal> {
    if text.len() > MAX_DOCUMENT_BYTES {
        return Err(Refusal::new(
            "invalid_contract",
            None,
            format!("the contract is larger than {MAX_DOCUMENT_BYTES} bytes"),
        ));
    }
    let value: serde_json::Value = serde_json::from_str(text)
        .map_err(|error| Refusal::new("invalid_contract", None, error.to_string()))?;
    if value["format"] != CONTRACT_FORMAT {
        return Err(Refusal::new(
            "invalid_contract",
            Some("format"),
            format!("format must be {CONTRACT_FORMAT:?}"),
        ));
    }
    if value["version"] != VERSION {
        return Err(Refusal::new(
            "invalid_contract",
            Some("version"),
            format!(
                "version {} is not read by this build, which reads {VERSION}",
                value["version"]
            ),
        ));
    }
    serde_json::from_value(value)
        .map_err(|error| Refusal::new("invalid_contract", None, error.to_string()))
}

/// SHA-256 of the contract's JSON as [`Contract::to_json`] writes it: the
/// identity a trace and a result name.
#[must_use]
pub fn contract_sha256(contract: &Contract) -> String {
    sha256_hex(contract.to_json().unwrap_or_default().as_bytes())
}

/// Preflight, run on `adapter`, and judge the run: the trace as JSON Lines
/// and the result. With `svg`, the drawing is first checked against the
/// contract's revisions ([`check_source`]) and the result says so. A
/// refused contract gives no trace and a result with the refusals.
#[must_use]
pub fn simulate(
    contract: &Contract,
    adapter: &dyn SimAdapter,
    svg: Option<&[u8]>,
) -> (Option<String>, TestResult) {
    let mut refusals = Vec::new();
    if let Some(svg) = svg {
        refusals.extend(check_source(contract, svg));
    }
    if refusals.is_empty() {
        match run(contract, adapter) {
            Ok(done) => {
                let mut result = evaluate(contract, &done.trace);
                if svg.is_some() {
                    result.source_check = "checked".into();
                }
                return (Some(done.trace), result);
            }
            Err(more) => refusals.extend(more),
        }
    }
    let mut result = evaluate::refused(contract, refusals);
    if svg.is_some() {
        result.source_check = "checked".into();
    }
    (None, result)
}
