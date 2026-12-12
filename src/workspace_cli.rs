//! `docsvg workspace`: an editable scene changed through typed geometry
//! operations, measured exactly, replayed and run with a scripted agent.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::{Parser, Subcommand};
use document_svg::visual_spec::{Diagnostic, Units};
use document_svg::workspace::{
    AgentTurn, ApplyError, FakeAgent, Observe, RenderOptions, RunOptions, Task, Workspace,
    parse_queries, parse_request, parse_workspace, render, replay, run_agent,
};

#[derive(Debug, Parser)]
#[command(
    name = "docsvg workspace",
    about = "An editable scene for reasoning with geometry: apply typed operations on a revision, measure exactly, render, replay the log, fork, and run a scripted agent",
    after_help = "Examples:\n  docsvg workspace init --canvas 480x360 --output plan.workspace.json\n  docsvg workspace apply plan.workspace.json call.json\n  docsvg workspace query plan.workspace.json queries.json\n  docsvg workspace render plan.workspace.json --output plan.svg --png plan.png\n  docsvg workspace replay plan.workspace.json\n  docsvg workspace run plan.workspace.json --turns turns.json --observe structure\n\nA call names the revision it was made on; a call on another revision is a\nconflict (exit status 3) and changes nothing. Measurements say whether they\nare exact, approximate or unknown. No model is called and no code runs."
)]
pub struct WorkspaceCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Start a workspace at revision 0 from a visual spec, or a blank canvas.
    Init {
        /// A visual spec to start from.
        scene: Option<PathBuf>,
        /// A blank canvas instead, WIDTHxHEIGHT in --units.
        #[arg(long, value_name = "WxH", conflicts_with = "scene")]
        canvas: Option<String>,
        #[arg(long, default_value = "px", value_parser = ["px", "pt", "mm", "in"])]
        units: String,
        /// A task as JSON, such as {"kind": "place_on_sheet", ...}.
        #[arg(long, value_name = "FILE")]
        task: Option<PathBuf>,
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
    },
    /// Apply a call (expected_revision, units, actor, ops) and write the
    /// workspace back, or to --output. Prints the revision, diff, warnings
    /// and task report as JSON.
    Apply {
        workspace: PathBuf,
        /// The call as JSON, or - for standard input.
        call: PathBuf,
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Answer queries (a JSON array of {"query": ...}) as JSON.
    Query {
        workspace: PathBuf,
        /// The queries as JSON, or - for standard input.
        queries: PathBuf,
    },
    /// Draw the scene as SVG, and PNG with --png; print its structure as JSON.
    Render {
        workspace: PathBuf,
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
        #[arg(long, value_name = "FILE")]
        png: Option<PathBuf>,
        /// Only this part of the canvas: X,Y,WIDTH,HEIGHT in the scene's units.
        #[arg(long, value_name = "X,Y,W,H")]
        region: Option<String>,
        /// Most elements listed.
        #[arg(long, default_value_t = document_svg::workspace::DEFAULT_ELEMENT_LIMIT)]
        limit: usize,
    },
    /// Apply the log again to the base and check that every call gives the
    /// scene it recorded and the same SVG. Exit status 1 when it does not.
    Replay {
        workspace: PathBuf,
        /// Write the replayed workspace here.
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Start a new workspace whose log begins at the current scene or a
    /// snapshot, to try another option.
    Fork {
        workspace: PathBuf,
        #[arg(long)]
        snapshot: Option<String>,
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
    },
    /// Run a scripted agent (a JSON array of turns) on the workspace's task
    /// and print turns, calls, conflicts, time and usage as JSON.
    Run {
        workspace: PathBuf,
        #[arg(long, value_name = "FILE")]
        turns: PathBuf,
        /// What the agent is shown: structure (no drawing), image, or
        /// image_and_structure.
        #[arg(long, default_value = "image_and_structure", value_parser = Observe::NAMES)]
        observe: String,
        #[arg(long, default_value_t = 20)]
        max_turns: u32,
        /// Write the workspace as the run left it.
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Print the JSON Schema of workspaces, calls, queries, tasks and turns.
    Schema,
}

fn read(path: &Path) -> anyhow::Result<String> {
    if path.as_os_str() == "-" {
        let mut text = String::new();
        std::io::stdin()
            .take(document_svg::workspace::MAX_WORKSPACE_BYTES as u64 + 1)
            .read_to_string(&mut text)?;
        return Ok(text);
    }
    let metadata =
        std::fs::metadata(path).with_context(|| format!("failed to read {}", path.display()))?;
    if metadata.len() > document_svg::workspace::MAX_WORKSPACE_BYTES as u64 {
        anyhow::bail!(
            "{} is larger than {} bytes",
            path.display(),
            document_svg::workspace::MAX_WORKSPACE_BYTES
        );
    }
    std::fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))
}

fn findings(what: &str, diagnostics: &[Diagnostic]) -> anyhow::Error {
    for diagnostic in diagnostics {
        eprintln!("{diagnostic}");
    }
    anyhow::anyhow!("{what}")
}

fn load(path: &Path) -> anyhow::Result<Workspace> {
    parse_workspace(&read(path)?).map_err(|diagnostics| {
        findings(
            &format!("{} is not a usable workspace", path.display()),
            &diagnostics,
        )
    })
}

/// Writes `text` next to `path` and renames it over, so a reader never sees
/// half a file.
fn write_atomically(path: &Path, text: &str) -> anyhow::Result<()> {
    let folder = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(folder)
        .with_context(|| format!("failed to write in {}", folder.display()))?;
    file.write_all(text.as_bytes())?;
    // Keep the permissions of the file replaced; a new one gets the usual
    // read-for-everyone mode rather than the temporary file's private one.
    match std::fs::metadata(path) {
        Ok(existing) => std::fs::set_permissions(file.path(), existing.permissions())?,
        Err(_) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o644))?;
            }
        }
    }
    file.persist(path)
        .with_context(|| format!("failed to write {}", path.display()))?;
    Ok(())
}

fn print_json<T: serde::Serialize>(value: &T) -> anyhow::Result<()> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    std::io::stdout().write_all(text.as_bytes())?;
    Ok(())
}

fn units(name: &str) -> Units {
    match name {
        "pt" => Units::Pt,
        "mm" => Units::Mm,
        "in" => Units::In,
        _ => Units::Px,
    }
}

fn numbers(text: &str, count: usize, what: &str) -> anyhow::Result<Vec<f64>> {
    let values = text
        .split([',', 'x'])
        .map(|part| part.trim().parse::<f64>())
        .collect::<Result<Vec<_>, _>>()
        .ok()
        .filter(|values| values.len() == count && values.iter().all(|value| value.is_finite()));
    values.ok_or_else(|| anyhow::anyhow!("{what} is not {count} numbers: {text:?}"))
}

pub fn run(cli: WorkspaceCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Schema => {
            print!("{}", document_svg::workspace::SCHEMA);
            Ok(())
        }
        Command::Init {
            scene,
            canvas,
            units: unit,
            task,
            output,
        } => {
            let task = match task {
                None => None,
                Some(path) => Some(
                    serde_json::from_str::<Task>(&read(&path)?)
                        .with_context(|| format!("{} is not a task", path.display()))?,
                ),
            };
            let mut workspace = match (scene, canvas) {
                (Some(path), _) => Workspace::from_scene_json(&read(&path)?, task.clone())
                    .map_err(|diagnostics| {
                        findings(
                            &format!("{} is not a visual spec", path.display()),
                            &diagnostics,
                        )
                    })?,
                (None, Some(canvas)) => {
                    let size = numbers(&canvas, 2, "--canvas")?;
                    Workspace::blank(size[0], size[1], units(&unit))
                }
                (None, None) => anyhow::bail!("give a visual spec or --canvas WIDTHxHEIGHT"),
            };
            workspace.task.clone_from(&task);
            workspace.base.task = task;
            render(&workspace, &RenderOptions::default())
                .map_err(|diagnostics| findings("the scene cannot be laid out", &diagnostics))?;
            write_atomically(&output, &workspace.to_json()?)?;
            eprintln!(
                "wrote {} at revision {}",
                output.display(),
                workspace.revision
            );
            Ok(())
        }
        Command::Apply {
            workspace: path,
            call,
            output,
        } => {
            let workspace = load(&path)?;
            let request = parse_request(&read(&call)?).map_err(|diagnostics| {
                findings(&format!("{} is not a call", call.display()), &diagnostics)
            })?;
            match workspace.apply(&request) {
                Ok(applied) => {
                    if output.is_none() {
                        // Someone may have changed the file since it was read.
                        let now = load(&path)?;
                        if now.revision != workspace.revision {
                            let error = now.apply(&request).err().unwrap_or_else(|| {
                                unreachable!("a call on an older revision is a conflict")
                            });
                            print_json(&error)?;
                            eprintln!("{error}");
                            std::process::exit(3);
                        }
                    }
                    let target = output.as_deref().unwrap_or(&path);
                    write_atomically(target, &applied.workspace.to_json()?)?;
                    print_json(&applied)
                }
                Err(error) => {
                    print_json(&error)?;
                    eprintln!("{error}");
                    std::process::exit(if matches!(error, ApplyError::Conflict(_)) {
                        3
                    } else {
                        1
                    });
                }
            }
        }
        Command::Query {
            workspace: path,
            queries,
        } => {
            let workspace = load(&path)?;
            let queries = parse_queries(&read(&queries)?)
                .map_err(|diagnostics| findings("the queries cannot be read", &diagnostics))?;
            let answers = workspace
                .query(&queries)
                .map_err(|diagnostics| findings("the queries were not answered", &diagnostics))?;
            print_json(&answers)
        }
        Command::Render {
            workspace: path,
            output,
            png,
            region,
            limit,
        } => {
            let workspace = load(&path)?;
            let region = region
                .map(|text| {
                    numbers(&text, 4, "--region").map(|values| document_svg::visual_spec::Frame {
                        x: values[0],
                        y: values[1],
                        width: values[2],
                        height: values[3],
                    })
                })
                .transpose()?;
            let mut view = render(
                &workspace,
                &RenderOptions {
                    region,
                    image: true,
                    structure: true,
                    limit,
                    max_svg_bytes: usize::MAX,
                },
            )
            .map_err(|diagnostics| findings("the scene was not drawn", &diagnostics))?;
            let svg = view.svg.take().unwrap_or_default();
            if let Some(output) = &output {
                std::fs::write(output, &svg)
                    .with_context(|| format!("failed to write {}", output.display()))?;
            }
            if let Some(png) = &png {
                let drawn = document_svg::review::render_png(
                    svg.as_bytes(),
                    &document_svg::review::RenderOptions::default(),
                )?;
                std::fs::write(png, &drawn.png)
                    .with_context(|| format!("failed to write {}", png.display()))?;
            }
            print_json(&view)
        }
        Command::Replay {
            workspace: path,
            output,
        } => {
            let workspace = load(&path)?;
            let report = replay(&workspace);
            if let Some(output) = output {
                write_atomically(&output, &report.workspace.to_json()?)?;
            }
            print_json(&report)?;
            if !report.matches {
                anyhow::bail!("the replay does not give the recorded workspace");
            }
            Ok(())
        }
        Command::Fork {
            workspace: path,
            snapshot,
            output,
        } => {
            let workspace = load(&path)?;
            let fork = workspace
                .fork(snapshot.as_deref())
                .map_err(|diagnostic| findings("the workspace was not forked", &[diagnostic]))?;
            write_atomically(&output, &fork.to_json()?)?;
            eprintln!(
                "wrote {} at revision {}, forked from revision {}",
                output.display(),
                fork.revision,
                workspace.revision
            );
            Ok(())
        }
        Command::Run {
            workspace: path,
            turns,
            observe,
            max_turns,
            output,
        } => {
            let workspace = load(&path)?;
            let turns: Vec<AgentTurn> = serde_json::from_str(&read(&turns)?)
                .with_context(|| format!("{} is not a list of turns", turns.display()))?;
            let mut agent = FakeAgent::new(turns);
            let (ended, report) = run_agent(
                workspace,
                &mut agent,
                &RunOptions {
                    observe: Observe::from_name(&observe)
                        .expect("the argument parser accepts only known names"),
                    max_turns,
                    ..RunOptions::default()
                },
            );
            if let Some(output) = output {
                write_atomically(&output, &ended.to_json()?)?;
            }
            print_json(&report)
        }
    }
}
