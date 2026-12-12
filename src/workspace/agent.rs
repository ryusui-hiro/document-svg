//! The seam between an app's model and the workspace, and a loop that runs
//! one task under a fixed observation condition and records what it took.
//!
//! The core never calls a model, holds a key or writes a prompt. An app
//! implements [`WorkspaceAgent`] around its model: it receives an
//! [`Observation`] and answers with tool calls. [`run_agent`] applies them,
//! answers queries, checks the task with the core's own geometry after
//! every turn, and stops when it is solved, the agent says it is done, or a
//! limit is reached. [`FakeAgent`] answers from a list, so the loop runs in
//! tests and CI without a model.

#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use super::apply::{ApplyError, Diff};
use super::geometry::{Measurement, Query};
use super::model::{ApplyRequest, Workspace};
use super::render::{RenderOptions, View, render};
use super::task::{Task, TaskReport};

/// What the agent is shown each turn: the three conditions a live
/// evaluation compares on the same task.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Observe {
    /// No drawing: the element list, the task's report and query answers.
    Structure,
    /// The drawing only. Queries are refused, and no report is given.
    Image,
    /// The drawing, the element list, the task's report and query answers.
    #[default]
    ImageAndStructure,
}

impl Observe {
    pub const NAMES: [&'static str; 3] = ["structure", "image", "image_and_structure"];

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "structure" | "none" => Some(Self::Structure),
            "image" => Some(Self::Image),
            "image_and_structure" | "both" => Some(Self::ImageAndStructure),
            _ => None,
        }
    }

    fn image(self) -> bool {
        self != Self::Structure
    }

    fn structure(self) -> bool {
        self != Self::Image
    }
}

/// One tool call from the agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case", deny_unknown_fields)]
pub enum ToolCall {
    Apply { request: ApplyRequest },
    Query { query: Query },
}

/// What an app's model reported using for one turn, as the app measured it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// The cost the provider billed, as the app computed it; 0 when unknown.
    pub cost_usd: f64,
}

/// The agent's answer for one turn.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentTurn {
    pub calls: Vec<ToolCall>,
    /// The agent believes it is finished. The core still checks the task.
    pub done: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
}

/// How one call of the previous turn went.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum CallOutcome {
    Applied { revision: u64, diff: Diff },
    Refused { error: ApplyError },
    Answered { measurement: Box<Measurement> },
    NotAllowed { message: String },
}

/// What the agent sees at the start of a turn.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Observation {
    /// 1 for the first turn.
    pub turn: u32,
    pub revision: u64,
    pub observe: Observe,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<Task>,
    /// The drawing and, unless the condition is `image`, the structure.
    pub view: View,
    /// How the previous turn's calls went.
    pub results: Vec<CallOutcome>,
}

/// An app's model behind the workspace.
pub trait WorkspaceAgent {
    /// The calls for this turn, or why the model gave none.
    fn next(&mut self, observation: &Observation) -> Result<AgentTurn, String>;
}

/// An agent that answers from a list of turns and records what it saw.
#[derive(Clone, Debug, Default)]
pub struct FakeAgent {
    turns: VecDeque<AgentTurn>,
    /// Every observation received, in order.
    pub observations: Vec<Observation>,
}

impl FakeAgent {
    #[must_use]
    pub fn new(turns: impl IntoIterator<Item = AgentTurn>) -> Self {
        Self {
            turns: turns.into_iter().collect(),
            observations: Vec::new(),
        }
    }
}

impl WorkspaceAgent for FakeAgent {
    fn next(&mut self, observation: &Observation) -> Result<AgentTurn, String> {
        self.observations.push(observation.clone());
        Ok(self.turns.pop_front().unwrap_or(AgentTurn {
            calls: Vec::new(),
            done: true,
            usage: None,
        }))
    }
}

/// Limits of one run.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RunOptions {
    pub observe: Observe,
    pub max_turns: u32,
    pub max_calls: usize,
    /// Most elements listed per observation.
    pub element_limit: usize,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            observe: Observe::ImageAndStructure,
            max_turns: 20,
            max_calls: 200,
            element_limit: super::DEFAULT_ELEMENT_LIMIT,
        }
    }
}

/// What a run took and how it ended.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RunReport {
    pub observe: Observe,
    /// The core's own check of the task at the end, not the agent's claim.
    pub solved: bool,
    /// `solved`, `agent_done`, `max_turns`, `max_calls`, `agent_error` or
    /// `no_task`.
    pub stopped: &'static str,
    pub turns: u32,
    pub calls: usize,
    pub applied: usize,
    pub rejected: usize,
    pub conflicts: usize,
    pub queries: usize,
    /// Calls refused because the condition does not allow them.
    pub not_allowed: usize,
    pub start_revision: u64,
    pub final_revision: u64,
    /// Wall time of the run, including the agent's own time. It is the
    /// only value that differs between two runs of the same calls.
    pub elapsed_ms: f64,
    /// The sum of what the agent reported.
    pub usage: Usage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskReport>,
}

fn view(workspace: &Workspace, options: &RunOptions) -> View {
    render(
        workspace,
        &RenderOptions {
            region: None,
            image: options.observe.image(),
            structure: options.observe.structure(),
            limit: options.element_limit,
            ..RenderOptions::default()
        },
    )
    .unwrap_or_else(|diagnostics| View {
        revision: workspace.revision,
        units: workspace.scene.units.name(),
        canvas: crate::visual_spec::Frame {
            x: 0.0,
            y: 0.0,
            width: workspace.scene.canvas.width,
            height: workspace.scene.canvas.height,
        },
        region: crate::visual_spec::Frame {
            x: 0.0,
            y: 0.0,
            width: workspace.scene.canvas.width,
            height: workspace.scene.canvas.height,
        },
        svg: None,
        svg_omitted: Some("the scene cannot be laid out".into()),
        elements: None,
        total_elements: None,
        truncated: false,
        task: None,
        diagnostics,
    })
}

fn task_report(workspace: &Workspace) -> Option<TaskReport> {
    let task = workspace.task.as_ref()?;
    super::task::evaluate(&workspace.scene, task).ok()
}

/// Runs `agent` on `workspace` until the task is solved, the agent says it
/// is done, or a limit is reached. Returns the workspace as it ended and
/// the report.
pub fn run_agent(
    workspace: Workspace,
    agent: &mut dyn WorkspaceAgent,
    options: &RunOptions,
) -> (Workspace, RunReport) {
    let started = Instant::now();
    let mut workspace = workspace;
    let mut report = RunReport {
        observe: options.observe,
        solved: false,
        stopped: "max_turns",
        turns: 0,
        calls: 0,
        applied: 0,
        rejected: 0,
        conflicts: 0,
        queries: 0,
        not_allowed: 0,
        start_revision: workspace.revision,
        final_revision: workspace.revision,
        elapsed_ms: 0.0,
        usage: Usage::default(),
        agent_error: None,
        task: None,
    };
    let mut results = Vec::new();
    'turns: while report.turns < options.max_turns {
        if task_report(&workspace).is_some_and(|task| task.solved) {
            report.stopped = "solved";
            break;
        }
        report.turns += 1;
        let observation = Observation {
            turn: report.turns,
            revision: workspace.revision,
            observe: options.observe,
            task: workspace.task.clone(),
            view: view(&workspace, options),
            results: std::mem::take(&mut results),
        };
        let turn = match agent.next(&observation) {
            Ok(turn) => turn,
            Err(message) => {
                report.stopped = "agent_error";
                report.agent_error = Some(message);
                break;
            }
        };
        if let Some(usage) = turn.usage {
            report.usage.input_tokens += usage.input_tokens;
            report.usage.output_tokens += usage.output_tokens;
            report.usage.cost_usd += usage.cost_usd;
        }
        for call in turn.calls {
            if report.calls == options.max_calls {
                report.stopped = "max_calls";
                break 'turns;
            }
            report.calls += 1;
            match call {
                ToolCall::Apply { request } => match workspace.apply(&request) {
                    Ok(applied) => {
                        report.applied += 1;
                        results.push(CallOutcome::Applied {
                            revision: applied.revision,
                            diff: applied.diff,
                        });
                        workspace = applied.workspace;
                    }
                    Err(error) => {
                        if matches!(error, ApplyError::Conflict(_)) {
                            report.conflicts += 1;
                        } else {
                            report.rejected += 1;
                        }
                        results.push(CallOutcome::Refused { error });
                    }
                },
                ToolCall::Query { query } => {
                    if !options.observe.structure() {
                        report.not_allowed += 1;
                        results.push(CallOutcome::NotAllowed {
                            message: "queries are not offered under the image condition".into(),
                        });
                        continue;
                    }
                    report.queries += 1;
                    match workspace.query(std::slice::from_ref(&query)) {
                        Ok(mut answers) => results.push(CallOutcome::Answered {
                            measurement: Box::new(answers.remove(0)),
                        }),
                        Err(diagnostics) => results.push(CallOutcome::Refused {
                            error: ApplyError::Rejected { diagnostics },
                        }),
                    }
                }
            }
        }
        if turn.done {
            report.stopped = "agent_done";
            break;
        }
    }
    report.task = task_report(&workspace);
    report.solved = report.task.as_ref().is_some_and(|task| task.solved);
    if report.solved {
        report.stopped = "solved";
    } else if workspace.task.is_none() && report.stopped != "agent_error" {
        report.stopped = "no_task";
    }
    report.final_revision = workspace.revision;
    report.elapsed_ms = (started.elapsed().as_secs_f64() * 1_000_000.0).round() / 1000.0;
    (workspace, report)
}
