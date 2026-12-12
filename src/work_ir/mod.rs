//! Work plans (RFC #319): the lines, points and regions of an SVG turned
//! into a typed plan of physical work (trace a path, move without drawing,
//! capture at a point) for a calibrated two-axis machine, with every
//! operation tied back to the SVG element and segment it came from.
//!
//! The pieces, in the order they are used:
//!
//! 1. [`WorkDocument::open`] reads an SVG: its manifest, element index and
//!    display revision from the SDK ([`crate::sdk`]), and its shapes with
//!    their curves.
//! 2. [`plan`] takes a [`WorkJob`] (the surface, how the drawing is placed
//!    on it, the tool, the flattening tolerance and point limits, the
//!    order) and a [`MachineProfile`] (axes, tools, calibration) and makes
//!    a [`MotionRecipe`]: the RFC's MotionRecipe, the physical-work payload
//!    of a recipe (RFC #139). Its frames go SVG user units → surface →
//!    machine, each matrix stored; document `pt` and `px` are never read as
//!    millimetres. Curves are flattened to a tolerance in machine units
//!    with a point limit; closed contours, duplicate lines and moves are
//!    told apart; drawing order and work order are kept separately. A plan
//!    that cannot be made safely (no physical size, a bad or missing
//!    calibration, another unit, an unknown tool, an element that cannot be
//!    worked, a target out of reach, too many points, a stale display) is
//!    `blocked` with the reasons and no operations.
//! 3. [`execute`] sends the plan through a [`WorkAdapter`] after
//!    [`preflight`] has checked it against the machine as it is now, and
//!    keeps a [`WorkRun`]: operation ids stay the same from plan to result,
//!    a resend or a resume does nothing twice (run id, operation id and
//!    input digest identify a send; the same ids with another digest are a
//!    conflict), and an operation whose result was lost is `uncertain`
//!    until [`reconcile`] settles it from the machine's log or an
//!    observation. Statuses and refusals are the recipe run's
//!    ([`crate::sdk::recipe::RunStatus`], [`crate::sdk::recipe::ApplyError`]).
//! 4. Adapters: [`SimulationAdapter`] (a two-axis machine with speed and
//!    acceleration limits, its own journal, and a [`WorkTrace`] mapped back
//!    to the page, element and segment; [`compare`] and [`overlay`] check
//!    it against the SVG) and [`write_gcode`] (a G-code program with the
//!    profile's units, feeds and tool lines, unlike the fixed values of
//!    `docsvg reverse --format gcode`).
//!
//! Path planning beyond straight segments, inverse kinematics, joint
//! limits, contact force and servo timing belong to the machine side; this
//! module hands over geometry and conditions. The JSON Schemas are
//! `schemas/1.0/work-recipe.schema.json` and
//! `schemas/1.0/work-run.schema.json`.

pub mod document;
pub mod gcode;
pub(crate) mod geometry;
pub mod model;
pub mod plan;
pub mod run;
pub mod simulate;
pub(crate) mod source;

pub use document::WorkDocument;
pub use gcode::{GcodeProgram, write_gcode};
pub use model::*;
pub use plan::{CODES, KINEMATICS, plan};
pub use run::{
    ExecuteOptions, ExecuteReport, Refusal, SendOutcome, WorkAdapter, derive_run_id,
    evidence_from_journal, execute, new_run, preflight, reconcile, resume_run,
};
pub use simulate::{Faults, SimulationAdapter, compare, overlay};

use serde_json::Value;

/// The version of the work schemas this crate writes and reads.
pub const SCHEMA_VERSION: &str = "1.0";

/// `sha256:` and the hash of `value` as compact JSON with sorted keys and
/// numbers to 1e-6, so a record read back from JSON digests the same.
#[must_use]
pub fn digest_of(value: &Value) -> String {
    let rounded = crate::sdk::recipe::apply::rounded(value);
    format!(
        "sha256:{}",
        crate::sdk::manifest::sha256_hex(
            crate::sdk::recipe::definition::canonical_json(&rounded).as_bytes()
        )
    )
}

pub(crate) fn short_id(parts: &[&str]) -> String {
    crate::sdk::manifest::sha256_hex(parts.join("\u{1f}").as_bytes())[..12].to_string()
}

pub(crate) fn round6(value: f64) -> f64 {
    (value * 1e6).round() / 1e6 + 0.0
}

/// Checks a job and a profile on their own, before any drawing: the
/// issues found (codes as in [`CODES`]).
#[must_use]
pub fn validate(
    job: Option<&WorkJob>,
    profile: Option<&MachineProfile>,
) -> Vec<crate::sdk::recipe::run::Issue> {
    let mut issues = Vec::new();
    if let Some(profile) = profile {
        issues.extend(plan::check_profile(profile));
    }
    if let Some(job) = job {
        issues.extend(plan::check_job(job));
    }
    issues
}
