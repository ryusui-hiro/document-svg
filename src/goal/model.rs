//! The documents of an improvement goal: the goal file a person writes, the
//! scorecard `docsvg goal score` writes and the history of scorecards.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What a long-running change should improve, what it must not make worse
/// and when to stop. Written by a person; never changed by the agent that
/// works towards it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Goal {
    pub format: String,
    pub version: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// What is measured: conversions of corpus files, kernel evaluations and
    /// docsvg's own safety limits.
    pub items: Vec<GoalItem>,
    /// Named checks the caller runs and reports (`--check ID=passed`).
    /// docsvg never runs them.
    #[serde(default)]
    pub required_checks: Vec<RequiredCheck>,
    #[serde(default)]
    pub stop: StopConditions,
}

/// One thing the goal measures.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalItem {
    pub id: String,
    /// `conversion`, `kernel_eval` or `safety_limits`.
    pub kind: String,
    /// `target` (meant to improve) or `guard` (must not get worse). Both
    /// reject a change that makes them worse.
    #[serde(default = "target")]
    pub role: String,
    /// `conversion`: the corpus file, relative to the goal file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    /// `kernel_eval`: the kernel-eval plan, relative to the goal file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// The SHA-256 the input or plan must have; anything else is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// `conversion`: reference pictures of output pages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<PageReference>,
    /// `conversion`: warnings counted apart, by text they contain.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warning_kinds: Vec<WarningKind>,
    /// `conversion`: the default output must stay byte for byte the same.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unchanged_output: bool,
    /// `conversion`: a similarity score must move by more than this to count
    /// as better or worse. Default 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub similarity_tolerance: Option<f64>,
    /// `kernel_eval`: the baseline kernel, `ID@VERSION`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_kernel: Option<String>,
    /// `kernel_eval`: the candidate kernel, `ID@VERSION`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_kernel: Option<String>,
    /// `kernel_eval`: a report written by `docsvg kernel-eval run` (at the
    /// baseline commit, say) to take the base kernel's rows from instead of
    /// the run at hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_report: Option<String>,
    /// `conversion`: when the item counts as done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_when: Option<DoneWhen>,
}

fn target() -> String {
    "target".into()
}

/// A reference picture of one output page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageReference {
    /// The page number, from 1.
    pub page: usize,
    /// A PNG or JPEG, relative to the goal file.
    pub png: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// Warnings that contain `contains` are counted as `id`; the first kind
/// that matches wins, and warnings no kind matches are `other`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WarningKind {
    pub id: String,
    pub contains: String,
}

/// When a conversion target is reached.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoneWhen {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_warnings: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_pixels: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_structure: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_edges: Option<f64>,
}

/// A check the caller runs, such as a test suite. `description` says how;
/// docsvg only records the result the caller reports.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequiredCheck {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// When the work should stop, judged by `docsvg goal history`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopConditions {
    /// Stop after this many scored changes (the first scorecard, the
    /// baseline, is not a change).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_changes: Option<u64>,
    /// Stop after this many rejected changes in a row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_consecutive_rejections: Option<u64>,
    /// Stop when the tokens the caller reported add up to this many.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    /// Stop when every target is done. Default true.
    #[serde(default = "yes")]
    pub when_done: bool,
}

fn yes() -> bool {
    true
}

impl Default for StopConditions {
    fn default() -> Self {
        Self {
            max_changes: None,
            max_consecutive_rejections: None,
            max_tokens: None,
            when_done: true,
        }
    }
}

/// The goal a scorecard was made for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalRef {
    pub id: String,
    /// SHA-256 of the goal file as read.
    pub sha256: String,
}

/// What wrote the document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generator {
    pub name: String,
    pub version: String,
}

/// The scorecard a change is judged by.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scorecard {
    pub format: String,
    pub version: String,
    pub goal: GoalRef,
    pub generator: Generator,
    /// What the caller called this change (a commit, a step name).
    pub label: Option<String>,
    /// The scorecard this one is compared with.
    pub baseline: Option<BaselineRef>,
    /// `baseline` (nothing to compare with), `accepted`, `no_change`,
    /// `incomplete` (a required check was not reported) or `rejected`.
    pub status: String,
    pub reasons: Vec<String>,
    pub summary: Summary,
    /// Every target item is done (see `done_when`); false when no target
    /// says when it is done.
    pub done: bool,
    pub items: Vec<ItemScore>,
    pub checks: Vec<CheckScore>,
    pub cost: Cost,
    pub not_verified: Vec<String>,
    /// SHA-256 of the scorecard as docsvg writes it with this field empty.
    pub digest: String,
}

/// The scorecard compared with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaselineRef {
    pub digest: String,
    pub label: Option<String>,
}

/// How many items moved which way.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub improved: u64,
    pub unchanged: u64,
    pub worse: u64,
    pub new: u64,
}

/// One item of the goal as measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemScore {
    pub id: String,
    pub kind: String,
    pub role: String,
    /// `improved`, `unchanged`, `worse` or `new` (not in the baseline).
    pub verdict: String,
    pub reasons: Vec<String>,
    /// The files measured, with the revision read.
    pub files: Vec<FileRef>,
    pub metrics: Vec<Metric>,
    /// Whether the target is done; absent when it says nothing about it.
    pub done: Option<bool>,
}

/// A file an item read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRef {
    /// `input`, `reference`, `plan` or `base_report`.
    pub role: String,
    /// As written in the goal, relative to it.
    pub path: String,
    pub sha256: String,
}

/// One measured value and how it moved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metric {
    pub name: String,
    /// `lower_is_better`, `higher_is_better`, `must_not_change`,
    /// `must_not_increase`, `conversion_status`, `kernel_eval_status` or
    /// `recorded` (shown, never judged).
    pub rule: String,
    pub current: Value,
    /// The baseline's value; absent when the baseline had none (`null` is
    /// a value: not measured).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub baseline: Option<Value>,
    /// `improved`, `unchanged`, `worse`, `changed` (a recorded value moved,
    /// or a limit was lowered) or `new`.
    pub verdict: String,
}

fn present<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(from).map(Some)
}

/// A required check as the caller reported it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckScore {
    pub id: String,
    /// `passed`, `failed` or `not_reported`.
    pub status: String,
    /// Always `caller`: docsvg runs no command.
    pub reported_by: String,
}

/// What the change cost, as the caller reported it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cost {
    /// Tokens the caller says this change took (`--tokens`); never counted
    /// or estimated by docsvg.
    pub tokens: Option<u64>,
    /// Items that improved, when the change is accepted; 0 otherwise.
    pub improvements: u64,
    /// `tokens / improvements`, when both are known and improvements > 0.
    pub tokens_per_improvement: Option<f64>,
    pub reported_by: String,
}

/// A sequence of scorecards of one goal and whether to stop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct History {
    pub format: String,
    pub version: String,
    pub goal: GoalRef,
    pub steps: Vec<Step>,
    /// Each item's verdict per step, in step order.
    pub trends: Vec<Trend>,
    pub totals: Totals,
    pub stop: StopVerdict,
    pub not_verified: Vec<String>,
}

/// One scorecard in a history.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub index: u64,
    pub label: Option<String>,
    pub digest: String,
    pub baseline: Option<String>,
    pub status: String,
    pub improved: u64,
    pub worse: u64,
    pub done: bool,
    pub tokens: Option<u64>,
    /// Whether the baseline is the last scorecard kept before it (the
    /// first one, or the last accepted).
    pub chained: bool,
}

/// How one item moved over the history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trend {
    pub id: String,
    pub verdicts: Vec<String>,
}

/// Counts over the whole history.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Totals {
    /// Scorecards after the first.
    pub changes: u64,
    pub accepted: u64,
    pub rejected: u64,
    pub no_change: u64,
    pub incomplete: u64,
    /// Improvements of accepted changes.
    pub improvements: u64,
    /// Tokens reported over every step, rejected ones included; absent when
    /// no step reported any.
    pub tokens: Option<u64>,
    /// Steps that reported no tokens.
    pub steps_without_tokens: u64,
    /// `tokens / improvements` over the history.
    pub tokens_per_improvement: Option<f64>,
}

/// Whether the goal's stop conditions are met.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopVerdict {
    pub stop: bool,
    pub reasons: Vec<String>,
}
