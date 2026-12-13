//! A sequence of scorecards as a trend, the stop conditions, and a
//! scorecard as a Markdown table for a pull request draft.

use super::model::{GoalRef, History, Scorecard, Step, StopVerdict, Totals, Trend};
use super::score::parse_goal;
use super::{HISTORY_FORMAT, MAX_HISTORY, VERSION};
use crate::kernel_eval::Refusal;
use crate::sdk::manifest::sha256_hex;

/// The trend of `cards`, in the order they were scored, and whether the
/// goal (`goal_text`, the goal file's bytes as text) says to stop.
///
/// # Errors
///
/// The refusals when the goal is invalid, there is no scorecard or too
/// many, or a scorecard was made for another goal file.
pub fn history(goal_text: &str, cards: &[Scorecard]) -> Result<History, Vec<Refusal>> {
    let goal = parse_goal(goal_text)?;
    let goal_sha = sha256_hex(goal_text.as_bytes());
    let mut refusals = Vec::new();
    if cards.is_empty() || cards.len() > MAX_HISTORY {
        refusals.push(Refusal::new(
            "invalid_history",
            "scorecards",
            format!("1 to {MAX_HISTORY} scorecards"),
        ));
    }
    for (k, card) in cards.iter().enumerate() {
        if card.goal.sha256 != goal_sha {
            refusals.push(Refusal::new(
                "goal_mismatch",
                format!("scorecards[{k}]"),
                format!(
                    "made for goal {} revision {}, not this goal file",
                    card.goal.id, card.goal.sha256
                ),
            ));
        }
    }
    if !refusals.is_empty() {
        return Err(refusals);
    }

    let mut steps = Vec::new();
    let mut kept: Option<&str> = None;
    for (k, card) in cards.iter().enumerate() {
        let baseline = card.baseline.as_ref().map(|b| b.digest.clone());
        let chained = match (k, &baseline) {
            (0, None) => true,
            (_, Some(digest)) => kept == Some(digest.as_str()),
            _ => false,
        };
        if matches!(card.status.as_str(), "baseline" | "accepted") {
            kept = Some(card.digest.as_str());
        }
        steps.push(Step {
            index: k as u64,
            label: card.label.clone(),
            digest: card.digest.clone(),
            baseline,
            status: card.status.clone(),
            improved: card.summary.improved,
            worse: card.summary.worse,
            done: card.done,
            tokens: card.cost.tokens,
            chained,
        });
    }

    let trends = goal
        .items
        .iter()
        .map(|item| Trend {
            id: item.id.clone(),
            verdicts: cards
                .iter()
                .map(|card| {
                    card.items
                        .iter()
                        .find(|i| i.id == item.id)
                        .map_or_else(|| "-".into(), |i| i.verdict.clone())
                })
                .collect(),
        })
        .collect();

    let changes = cards.len().saturating_sub(1) as u64;
    let count = |status: &str| cards.iter().skip(1).filter(|c| c.status == status).count() as u64;
    let improvements: u64 = cards.iter().map(|c| c.cost.improvements).sum();
    let reported: Vec<u64> = cards.iter().filter_map(|c| c.cost.tokens).collect();
    let tokens = (!reported.is_empty()).then(|| reported.iter().sum::<u64>());
    let totals = Totals {
        changes,
        accepted: count("accepted"),
        rejected: count("rejected"),
        no_change: count("no_change"),
        incomplete: count("incomplete"),
        improvements,
        tokens,
        steps_without_tokens: (cards.len() - reported.len()) as u64,
        tokens_per_improvement: tokens.filter(|_| improvements > 0).map(|tokens| {
            let value = tokens as f64 / improvements as f64;
            (value * 1e6).round() / 1e6
        }),
    };

    let mut reasons = Vec::new();
    let latest_kept = cards
        .iter()
        .rev()
        .find(|c| matches!(c.status.as_str(), "baseline" | "accepted"));
    if goal.stop.when_done && latest_kept.is_some_and(|c| c.done) {
        reasons.push("every target is done in the last kept scorecard".to_string());
    }
    if let Some(max) = goal.stop.max_changes
        && changes >= max
    {
        reasons.push(format!("{changes} changes scored (max_changes {max})"));
    }
    if let Some(max) = goal.stop.max_consecutive_rejections {
        let run = cards
            .iter()
            .skip(1)
            .rev()
            .take_while(|c| c.status == "rejected")
            .count() as u64;
        if run >= max {
            reasons.push(format!(
                "{run} rejected changes in a row (max_consecutive_rejections {max})"
            ));
        }
    }
    if let (Some(max), Some(spent)) = (goal.stop.max_tokens, tokens)
        && spent >= max
    {
        reasons.push(format!("{spent} tokens reported (max_tokens {max})"));
    }
    let mut not_verified = vec![
        "token counts are the caller's; steps that reported none are left out of the total, not estimated".to_string(),
        "a wall-clock deadline is not judged: docsvg reads no clock".to_string(),
    ];
    if steps.iter().any(|s| !s.chained) {
        not_verified.push(
            "some scorecards were not compared with the last kept scorecard before them (see chained)".into(),
        );
    }
    Ok(History {
        format: HISTORY_FORMAT.into(),
        version: VERSION.into(),
        goal: GoalRef {
            id: goal.id,
            sha256: goal_sha,
        },
        steps,
        trends,
        totals,
        stop: StopVerdict {
            stop: !reasons.is_empty(),
            reasons,
        },
        not_verified,
    })
}

fn cell(value: &serde_json::Value) -> String {
    let text = match value {
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let text = if text.len() > 16 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
        format!("{}…", &text[..12])
    } else {
        text
    };
    text.replace('|', "\\|")
}

/// A scorecard as Markdown for a pull request draft: the status, its
/// reasons, every value that moved, the checks and the reported cost.
#[must_use]
pub fn table(card: &Scorecard) -> String {
    let mut text = format!("### Scorecard `{}`: **{}**\n\n", card.goal.id, card.status);
    if let Some(label) = &card.label {
        text.push_str(&format!("Change: {}\n", label.replace('|', "\\|")));
    }
    if let Some(baseline) = &card.baseline {
        text.push_str(&format!(
            "Baseline: {} (`{}`)\n",
            baseline.label.as_deref().unwrap_or("-"),
            &baseline.digest[..baseline.digest.len().min(12)]
        ));
    }
    text.push('\n');
    for reason in &card.reasons {
        text.push_str(&format!("- {reason}\n"));
    }
    text.push_str(&format!(
        "\n{} improved, {} unchanged, {} worse, {} new; done: {}\n\n",
        card.summary.improved,
        card.summary.unchanged,
        card.summary.worse,
        card.summary.new,
        card.done
    ));
    let moved: Vec<_> = card
        .items
        .iter()
        .flat_map(|item| {
            item.metrics
                .iter()
                .filter(|m| m.verdict != "unchanged")
                .map(move |m| (item, m))
        })
        .collect();
    if moved.is_empty() {
        text.push_str("No measured value moved.\n");
    } else {
        text.push_str(
            "| Item | Role | Metric | Baseline | Now | Verdict |\n|---|---|---|---|---|---|\n",
        );
        for (item, metric) in moved {
            text.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} |\n",
                item.id,
                item.role,
                metric.name,
                metric.baseline.as_ref().map_or_else(|| "-".into(), cell),
                cell(&metric.current),
                metric.verdict
            ));
        }
    }
    if !card.checks.is_empty() {
        text.push_str("\nChecks (as reported by the caller): ");
        let checks: Vec<String> = card
            .checks
            .iter()
            .map(|c| format!("{} {}", c.id, c.status))
            .collect();
        text.push_str(&checks.join(", "));
        text.push('\n');
    }
    text.push_str(&format!(
        "\nTokens (as reported by the caller): {}; per improvement: {}\n",
        card.cost
            .tokens
            .map_or_else(|| "not reported".into(), |t| t.to_string()),
        card.cost
            .tokens_per_improvement
            .map_or_else(|| "-".into(), |t| t.to_string())
    ));
    text
}
