//! Measures over runs: how many completed, how many targets went
//! unresolved, how many proposals landed on the wrong element, and how
//! many corrections people made to what the runs proposed. Everything is
//! counted from run records, the expected targets of a fixture set and
//! sidecars; nothing calls a model.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::locate::TargetStatus;
use super::run::{OperationStatus, RecipeRun, RunStatus};
use crate::sdk::annotation::{AnnotationSet, ReviewStatus};

/// Where a step's target should be on one document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetExpectation {
    pub document_id: String,
    pub step_id: String,
    /// The element's text, or
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
}

impl TargetExpectation {
    fn matches(&self, text: Option<&str>, element_id: Option<&str>) -> bool {
        self.text.as_deref().is_none_or(|text_| Some(text_) == text)
            && self
                .element_id
                .as_deref()
                .is_none_or(|id| Some(id) == element_id)
    }
}

/// The measures. Rates are `null` when there is nothing to divide by;
/// measures that need expectations or sidecars are `null` without them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeMetrics {
    pub runs: usize,
    /// Runs on documents of the recipe's family with no exception
    /// excluding them.
    pub applicable_runs: usize,
    pub not_applicable: usize,
    pub invalid: usize,
    pub blocked: usize,
    pub undecided: usize,
    /// Applicable runs that resolved every required target and decided
    /// every assertion (planned, partial or completed).
    pub completed: usize,
    #[serde(default)]
    pub completion_rate: Option<f64>,
    pub targets: usize,
    pub unresolved_targets: usize,
    #[serde(default)]
    pub unresolved_rate: Option<f64>,
    pub proposals: usize,
    pub applied_operations: usize,
    /// Resolved targets that are not the expected element.
    #[serde(default)]
    pub wrong_targets: Option<usize>,
    /// Applied operations on an element other than the expected one.
    #[serde(default)]
    pub wrong_target_applications: Option<usize>,
    /// Review events in which a person corrected or rejected a proposal
    /// of these runs.
    #[serde(default)]
    pub correction_steps: Option<usize>,
}

fn rate(part: usize, whole: usize) -> Option<f64> {
    (whole > 0).then(|| (part as f64 / whole as f64 * 1e6).round() / 1e6)
}

/// Measures `runs`, against `expectations` and the `sidecars` the runs
/// were applied to when given.
#[must_use]
pub fn measure(
    runs: &[RecipeRun],
    expectations: &[TargetExpectation],
    sidecars: &[AnnotationSet],
) -> RecipeMetrics {
    let mut metrics = RecipeMetrics {
        runs: runs.len(),
        ..RecipeMetrics::default()
    };
    let expected: HashMap<(&str, &str), &TargetExpectation> = expectations
        .iter()
        .map(|expectation| {
            (
                (
                    expectation.document_id.as_str(),
                    expectation.step_id.as_str(),
                ),
                expectation,
            )
        })
        .collect();
    let mut wrong_targets = 0;
    let mut wrong_applications = 0;
    for run in runs {
        match run.status {
            RunStatus::NotApplicable => metrics.not_applicable += 1,
            RunStatus::Invalid => metrics.invalid += 1,
            RunStatus::Blocked => metrics.blocked += 1,
            RunStatus::Undecided => metrics.undecided += 1,
            RunStatus::Planned | RunStatus::Partial | RunStatus::Completed => {
                if run.summary.undecided > 0 {
                    metrics.undecided += 1;
                } else {
                    metrics.completed += 1;
                }
            }
        }
        if !matches!(run.status, RunStatus::NotApplicable | RunStatus::Invalid) {
            metrics.applicable_runs += 1;
        }
        let document_of = |role: &str| {
            run.documents
                .iter()
                .find(|document| document.role == role)
                .map(|document| document.document_id.as_str())
                .unwrap_or_default()
        };
        for target in &run.targets {
            metrics.targets += 1;
            if target.status != TargetStatus::Resolved {
                metrics.unresolved_targets += 1;
                continue;
            }
            if let Some(expectation) =
                expected.get(&(document_of(&target.document), target.step_id.as_str()))
                && !expectation.matches(target.text.as_deref(), target.element_id.as_deref())
            {
                wrong_targets += 1;
            }
        }
        metrics.proposals += run.proposals.len();
        for (proposal, operation) in run.proposals.iter().zip(&run.operations) {
            if !matches!(
                operation.status,
                OperationStatus::Applied | OperationStatus::Conflict
            ) {
                continue;
            }
            metrics.applied_operations += 1;
            if let Some(target) = run.target(&proposal.target_step_id)
                && let Some(expectation) =
                    expected.get(&(document_of(&target.document), target.step_id.as_str()))
                && !expectation.matches(target.text.as_deref(), target.element_id.as_deref())
            {
                wrong_applications += 1;
            }
        }
    }
    metrics.completion_rate = rate(metrics.completed, metrics.applicable_runs);
    metrics.unresolved_rate = rate(metrics.unresolved_targets, metrics.targets);
    if !expectations.is_empty() {
        metrics.wrong_targets = Some(wrong_targets);
        metrics.wrong_target_applications = Some(wrong_applications);
    }
    if !sidecars.is_empty() {
        let run_ids: HashSet<&str> = runs.iter().map(|run| run.run_id.as_str()).collect();
        let mut corrections = 0;
        for set in sidecars {
            for annotation in &set.annotations {
                if !annotation
                    .origin
                    .run_id
                    .as_deref()
                    .is_some_and(|run| run_ids.contains(run))
                {
                    continue;
                }
                let events = annotation
                    .review
                    .history
                    .iter()
                    .filter(|event| {
                        matches!(
                            event.status,
                            ReviewStatus::Corrected | ReviewStatus::Rejected
                        )
                    })
                    .count();
                corrections += if events == 0
                    && matches!(
                        annotation.review.status,
                        ReviewStatus::Corrected | ReviewStatus::Rejected
                    ) {
                    1
                } else {
                    events
                };
            }
        }
        metrics.correction_steps = Some(corrections);
    }
    metrics
}
