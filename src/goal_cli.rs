//! `docsvg goal`: score a change against an improvement goal and a
//! baseline scorecard, and follow the scorecards of a long-running run.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::{Parser, Subcommand};
use document_svg::goal::{
    CallerInputs, MAX_GOAL_BYTES, MAX_SCORECARD_BYTES, SCHEMA, Scorecard, history, parse_scorecard,
    score, table, to_json,
};
use document_svg::kernel_eval::Refusal;

#[derive(Debug, Parser)]
#[command(
    name = "docsvg goal",
    about = "Score a change against an improvement goal: convert the goal's corpus with the default options, compare warnings (by kind), pages, output and similarity to reference pictures, run kernel-eval comparisons and check docsvg's safety limits, then judge every value against a baseline scorecard. Anything worse rejects the change",
    after_help = "Examples:\n  docsvg goal score goal.json --label base --output cards/0000.json\n  docsvg goal score goal.json --baseline cards/0000.json --label step-1 \\\n      --check tests=passed --tokens 182000 --output cards/0001.json\n  docsvg goal table cards/0001.json\n  docsvg goal history goal.json cards/*.json\n\nExit status of score: 0 for baseline, accepted or no_change; 1 for\nrejected or incomplete; 3 when the goal, a file or the baseline was\nrefused (nothing is measured). docsvg runs no command a goal names and\ncalls no model: check results and tokens are recorded as reported.\nThe scorecard holds no time, absolute path or host name: the same goal,\nfiles, build and options give the same bytes."
)]
pub struct GoalCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Measure the goal and judge it against a baseline scorecard; print the
    /// scorecard as JSON.
    Score {
        goal: PathBuf,
        /// The scorecard to compare with: the first one, or the last accepted.
        #[arg(long, value_name = "SCORECARD")]
        baseline: Option<PathBuf>,
        /// What to call this change in the scorecard (a commit, a step name).
        #[arg(long)]
        label: Option<String>,
        /// The result of a required check the caller ran, as ID=passed or
        /// ID=failed. Repeatable.
        #[arg(long = "check", value_name = "ID=passed|failed")]
        checks: Vec<String>,
        /// Tokens this change took, as the caller counted them (docsvg does
        /// not count or estimate them).
        #[arg(long)]
        tokens: Option<u64>,
        /// Also write the scorecard here.
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
        /// Keep the conversions in this new folder, one folder per item.
        #[arg(long, value_name = "DIR")]
        work_dir: Option<PathBuf>,
    },
    /// Read scorecards in the order they were scored: the trend of every
    /// item, the reported tokens per improvement and whether to stop.
    History {
        goal: PathBuf,
        #[arg(required = true)]
        scorecards: Vec<PathBuf>,
        /// Also write the history here.
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Print a scorecard as Markdown, for a pull request draft.
    Table { scorecard: PathBuf },
    /// Print the JSON Schema of goals, scorecards and histories.
    Schema,
}

fn read_text(path: &Path, limit: usize) -> anyhow::Result<String> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("failed to read {}", path.display()))?;
    if metadata.len() > limit as u64 {
        anyhow::bail!("{} is larger than {limit} bytes", path.display());
    }
    std::fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))
}

fn write(path: &Path, text: &str) -> anyhow::Result<()> {
    std::fs::write(path, text).with_context(|| format!("failed to write {}", path.display()))
}

fn refuse(refusals: &[Refusal]) -> ! {
    println!(
        "{}",
        to_json(&serde_json::json!({"ok": false, "refusals": refusals})).trim_end()
    );
    for refusal in refusals {
        eprintln!("refused: {refusal}");
    }
    std::process::exit(3);
}

fn load_card(path: &Path) -> anyhow::Result<Scorecard> {
    match parse_scorecard(&read_text(path, MAX_SCORECARD_BYTES)?) {
        Ok(card) => Ok(card),
        Err(refusal) => refuse(&[refusal]),
    }
}

fn folder_of(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

pub fn run(cli: GoalCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Score {
            goal,
            baseline,
            label,
            checks,
            tokens,
            output,
            work_dir,
        } => {
            let text = read_text(&goal, MAX_GOAL_BYTES)?;
            let baseline = baseline.as_deref().map(load_card).transpose()?;
            let mut reported = BTreeMap::new();
            for check in &checks {
                let Some((id, status)) = check.split_once('=') else {
                    anyhow::bail!("--check takes ID=passed or ID=failed, not {check:?}");
                };
                if reported
                    .insert(id.to_string(), status.to_string())
                    .is_some()
                {
                    anyhow::bail!("--check {id} is given twice");
                }
            }
            if let Some(dir) = &work_dir {
                if dir.exists() && std::fs::read_dir(dir)?.next().is_some() {
                    anyhow::bail!("{} must be a new or empty folder", dir.display());
                }
                std::fs::create_dir_all(dir)
                    .with_context(|| format!("failed to create {}", dir.display()))?;
            }
            let inputs = CallerInputs {
                label,
                checks: reported,
                tokens,
            };
            let card = match score(
                &text,
                folder_of(&goal),
                baseline.as_ref(),
                &inputs,
                work_dir.as_deref(),
            ) {
                Ok(card) => card,
                Err(refusals) => refuse(&refusals),
            };
            let json = to_json(&card);
            if let Some(output) = &output {
                write(output, &json)?;
            }
            print!("{json}");
            eprintln!(
                "{}: {} improved, {} unchanged, {} worse, {} new{}",
                card.status,
                card.summary.improved,
                card.summary.unchanged,
                card.summary.worse,
                card.summary.new,
                if card.done {
                    "; every target is done"
                } else {
                    ""
                }
            );
            for reason in &card.reasons {
                eprintln!("  {reason}");
            }
            if matches!(card.status.as_str(), "rejected" | "incomplete") {
                std::process::exit(1);
            }
            Ok(())
        }
        Command::History {
            goal,
            scorecards,
            output,
        } => {
            let text = read_text(&goal, MAX_GOAL_BYTES)?;
            let cards = scorecards
                .iter()
                .map(|path| load_card(path))
                .collect::<anyhow::Result<Vec<_>>>()?;
            let history = match history(&text, &cards) {
                Ok(history) => history,
                Err(refusals) => refuse(&refusals),
            };
            let json = to_json(&history);
            if let Some(output) = &output {
                write(output, &json)?;
            }
            print!("{json}");
            if history.stop.stop {
                eprintln!("stop: {}", history.stop.reasons.join("; "));
            }
            Ok(())
        }
        Command::Table { scorecard } => {
            print!("{}", table(&load_card(&scorecard)?));
            Ok(())
        }
        Command::Schema => {
            print!("{SCHEMA}");
            Ok(())
        }
    }
}
