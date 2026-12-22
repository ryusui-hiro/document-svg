//! What a model says differs between the recording and the simulation, kept
//! with what was measured at the same second.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::model::{Alignment, Report};
use super::{REPORT_SCHEMA, Refusal, SCHEMA_VERSION, refusal};
use crate::motion::video::FindingsOrigin;

/// The `schema` of [`Differences`].
pub const DIFFERENCES_SCHEMA: &str = "document-svg/failure-differences";
const GAP_SCHEMA: &str = "document-svg/failure-gaps";

/// What differs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DifferenceKind {
    /// Where the robot is.
    Position,
    /// When something happens.
    Timing,
    /// How it moves.
    Motion,
    /// What stands around it.
    Surroundings,
    Other,
}

/// One difference between the frames of a pair.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Difference {
    pub id: String,
    /// The hypothesis whose comparison it is about.
    pub hypothesis: String,
    /// The pair, by the second of its recorded frame.
    pub recorded_seconds: f64,
    pub kind: DifferenceKind,
    pub text: String,
    /// As the model gave it; not a probability.
    #[serde(default)]
    pub confidence: Option<f64>,
}

/// A model's differences about one report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Differences {
    pub schema: String,
    pub schema_version: String,
    /// SHA-256 of the `report.json` the pairs are from.
    pub report_sha256: String,
    #[serde(default)]
    pub origin: FindingsOrigin,
    pub differences: Vec<Difference>,
}

/// A difference with its pair.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gap {
    pub difference: Difference,
    pub simulated_seconds: f64,
    pub recorded_frame: String,
    pub simulated_frame: String,
    pub alignment: Alignment,
    /// Measured, not the model's.
    pub distance: Option<f64>,
    pub unit: String,
    /// Always `needs_review`: a model said it.
    pub review: String,
}

/// A difference that is not kept as a gap, and why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dropped {
    /// `invalid`, `duplicate_id`, `not_compared` or `no_pair`.
    pub reason: String,
    pub message: String,
    pub difference: Difference,
}

/// The gaps between the simulation and the real run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GapRecord {
    pub schema: String,
    pub schema_version: String,
    pub report_sha256: String,
    pub spec_id: String,
    pub spec_sha256: String,
    pub contract_sha256: String,
    pub adapter: String,
    pub video_id: String,
    pub origin: FindingsOrigin,
    pub gaps: Vec<Gap>,
    pub dropped: Vec<Dropped>,
}

/// Keeps the differences that are about a pair of the report.
/// `report_sha256` is the hash of its file.
///
/// # Errors
///
/// When the answer is about another report.
pub fn record_gaps(
    report: &Report,
    report_sha256: &str,
    answer: &Differences,
) -> Result<GapRecord, Refusal> {
    if report.schema != REPORT_SCHEMA || report.schema_version != SCHEMA_VERSION {
        return Err(refusal(
            "invalid_report",
            Some("schema"),
            format!("the report is not {REPORT_SCHEMA} {SCHEMA_VERSION}"),
        ));
    }
    if answer.schema != DIFFERENCES_SCHEMA || answer.schema_version != SCHEMA_VERSION {
        return Err(refusal(
            "invalid_differences",
            Some("schema"),
            format!("the answer is not {DIFFERENCES_SCHEMA} {SCHEMA_VERSION}"),
        ));
    }
    if answer.report_sha256 != report_sha256 {
        return Err(refusal(
            "stale_differences",
            Some("report_sha256"),
            format!(
                "the differences are about report {}, not {report_sha256}",
                answer.report_sha256
            ),
        ));
    }
    let mut seen = HashSet::new();
    let mut gaps = Vec::new();
    let mut dropped = Vec::new();
    for difference in &answer.differences {
        match gap(report, difference, &mut seen) {
            Ok(gap) => gaps.push(gap),
            Err((reason, message)) => dropped.push(Dropped {
                reason: reason.into(),
                message,
                difference: difference.clone(),
            }),
        }
    }
    Ok(GapRecord {
        schema: GAP_SCHEMA.into(),
        schema_version: SCHEMA_VERSION.into(),
        report_sha256: report_sha256.into(),
        spec_id: report.spec_id.clone(),
        spec_sha256: report.spec_sha256.clone(),
        contract_sha256: report.contract_sha256.clone(),
        adapter: report.adapter.clone(),
        video_id: report.recording.video_id.clone(),
        origin: answer.origin.clone(),
        gaps,
        dropped,
    })
}

fn gap<'a>(
    report: &Report,
    difference: &'a Difference,
    seen: &mut HashSet<&'a str>,
) -> Result<Gap, (&'static str, String)> {
    if difference.id.trim().is_empty() || difference.text.trim().is_empty() {
        return Err(("invalid", "a difference needs an id and text".into()));
    }
    if !seen.insert(&difference.id) {
        return Err(("duplicate_id", "another difference has this id".into()));
    }
    let comparison = report
        .hypothesis(&difference.hypothesis)
        .and_then(|tested| tested.comparison.as_ref())
        .ok_or_else(|| {
            (
                "not_compared",
                format!(
                    "hypothesis {:?} has no comparison with the recording",
                    difference.hypothesis
                ),
            )
        })?;
    let pair = comparison
        .pairs
        .iter()
        .find(|pair| (pair.recorded.seconds - difference.recorded_seconds).abs() < 0.000_5)
        .ok_or_else(|| {
            (
                "no_pair",
                format!(
                    "no pair has the recorded second {}",
                    difference.recorded_seconds
                ),
            )
        })?;
    Ok(Gap {
        difference: difference.clone(),
        simulated_seconds: pair.simulated.seconds,
        recorded_frame: pair.recorded.frame.clone(),
        simulated_frame: pair.simulated.frame.clone(),
        alignment: comparison.alignment.clone(),
        distance: pair.distance,
        unit: comparison.unit.clone(),
        review: "needs_review".into(),
    })
}
