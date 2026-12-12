//! `docsvg recipe`: the command line of `document_svg::sdk::recipe`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::Parser;
use document_svg::sdk::recipe::{
    self, ApplyPolicy, DocumentAdapter, DocumentIdentity, ExternalOutput, IndexedAdapter,
    PlanOptions, RecipeDefinition, RecipePackage, RecipeRun, RoleDocument, RunStatus,
    TargetExpectation,
};
use document_svg::sdk::{self, AnnotationSet, DocumentManifest, ElementIndex, IndexOptions};
use serde_json::Value;

use super::ConvertArgs;

#[derive(Debug, Parser)]
#[command(
    name = "docsvg recipe",
    about = "Check an inspection recipe, plan or dry-run it on documents of its family, apply the plan's annotation proposals, and replay a stored run, without any model",
    after_help = "Examples:\n  docsvg recipe validate pump.recipe.json\n  docsvg recipe plan pump.recipe.json --doc report=report.pdf --doc spec=spec.xlsx --output run.json\n  docsvg recipe dry-run pump.recipe.json --doc report=report.pdf --doc spec=spec.xlsx --annotations notes.json\n  docsvg recipe apply run.json --annotations notes.json --doc report=report.pdf --doc spec=spec.xlsx\n  docsvg recipe replay run.json pump.recipe.json --doc report=report.pdf --doc spec=spec.xlsx\n  docsvg recipe export pump.package.json --output shared.json\n\n--doc takes a source file or a manifest.json written by docsvg manifest\n--output; without ROLE= it is the annotated role. Convert options must be\nthe same for plan and apply, or apply refuses the plan as stale.\nExternal steps (model judgements) are never run here: pass their answers\nwith --external, or the run waits for them.\nExit status 0 means valid, planned, applied or reproduced; 1 means\ninvalid, blocked, not applicable, undecided, refused or different; 2 means\na file could not be read."
)]
pub struct RecipeCli {
    #[command(subcommand)]
    command: RecipeCommand,
}

#[derive(Debug, clap::Args)]
struct Documents {
    /// A document under its role: ROLE=PATH, or PATH for the annotated role.
    #[arg(long = "doc", value_name = "[ROLE=]PATH", required = true)]
    docs: Vec<String>,

    #[command(flatten)]
    convert: ConvertArgs,
}

#[derive(Debug, clap::Args)]
struct PlanArgs {
    /// The recipe, or a package holding it.
    recipe: PathBuf,

    #[command(flatten)]
    documents: Documents,

    /// The annotated document's sidecar: its revision is recorded and
    /// proposals that clash with what a person made or decided are reported.
    #[arg(long, value_name = "SIDECAR")]
    annotations: Option<PathBuf>,

    /// Variable values, as a JSON object.
    #[arg(long, value_name = "FILE")]
    variables: Option<PathBuf>,

    /// Answers of external steps, as a JSON list.
    #[arg(long, value_name = "FILE")]
    external: Option<PathBuf>,

    /// The run id. Default: derived from the request, so the same request
    /// is the same run.
    #[arg(long, value_name = "ID")]
    run_id: Option<String>,

    /// The run this one follows, recorded as its parent.
    #[arg(long, value_name = "ID")]
    parent_run: Option<String>,

    /// Write the run record here instead of printing it.
    #[arg(short, long)]
    output: Option<PathBuf>,
}

#[derive(Debug, clap::Subcommand)]
enum RecipeCommand {
    /// Check a recipe: schema, references, types, units, limits, step types.
    Validate {
        recipe: PathBuf,
        /// Variable values to check, as a JSON object.
        #[arg(long, value_name = "FILE")]
        variables: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Resolve every target and run the steps; prints the run record.
    Plan(PlanArgs),
    /// Plan, and say what applying would change in the sidecar; writes nothing.
    DryRun(PlanArgs),
    /// Apply a planned run's proposals to the sidecar, each once.
    Apply {
        /// The run record from plan; it is updated with the progress.
        run: PathBuf,
        /// The sidecar to change; created when it does not exist.
        #[arg(long, value_name = "SIDECAR")]
        annotations: PathBuf,
        #[command(flatten)]
        documents: Documents,
        /// Changes allowed: add, update, conflict.
        #[arg(long, value_delimiter = ',', default_values_t = ["add".to_string(), "update".to_string(), "conflict".to_string()])]
        allow: Vec<String>,
        /// Apply at most N operations now; run again to carry on.
        #[arg(long, value_name = "N")]
        max_operations: Option<usize>,
        /// Apply a recipe still marked draft.
        #[arg(long)]
        allow_draft: bool,
        /// Write the updated run record here instead of over RUN.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Plan a stored run again from what it recorded, and compare.
    Replay {
        run: PathBuf,
        recipe: PathBuf,
        #[command(flatten)]
        documents: Documents,
        #[arg(long)]
        json: bool,
    },
    /// Write a package for sharing, without its demonstration logs.
    Export {
        package: PathBuf,
        /// Keep the demonstration logs.
        #[arg(long)]
        with_demonstrations: bool,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Measure runs: completion, unresolved targets, wrong targets, corrections.
    Metrics {
        runs: Vec<PathBuf>,
        /// Expected targets: [{documentId, stepId, text | elementId}].
        #[arg(long, value_name = "FILE")]
        expectations: Option<PathBuf>,
        /// Sidecars the runs were applied to.
        #[arg(long, value_name = "SIDECAR")]
        annotations: Vec<PathBuf>,
    },
}

pub fn recipe(cli: RecipeCli) -> anyhow::Result<()> {
    match cli.command {
        RecipeCommand::Validate {
            recipe: path,
            variables,
            json,
        } => {
            let value = recipe_value(&read_json(&path)?);
            let variables = variables.as_deref().map(read_json).transpose()?;
            let (_, report) = recipe::validate_value(&value, variables.as_ref());
            if json {
                print_json(&report)?;
            } else {
                for issue in &report.issues {
                    println!("{}: {}: {}", issue.severity, issue.path, issue.message);
                }
                println!(
                    "{} revision {}: {} error(s), {} warning(s)",
                    report.recipe_id.as_deref().unwrap_or("recipe"),
                    report
                        .revision
                        .map_or_else(|| "?".into(), |r| r.to_string()),
                    report.errors,
                    report.warnings
                );
            }
            if !report.valid {
                std::process::exit(1);
            }
            Ok(())
        }
        RecipeCommand::Plan(args) => {
            let (run, _) = plan(&args, false)?;
            finish_plan(&run, args.output.as_deref(), None)
        }
        RecipeCommand::DryRun(args) => {
            let (run, set) = plan(&args, true)?;
            let report = set.map(|set| recipe::dry_run(&run, &set));
            finish_plan(&run, args.output.as_deref(), report)
        }
        RecipeCommand::Apply {
            run: run_path,
            annotations,
            documents,
            allow,
            max_operations,
            allow_draft,
            output,
        } => {
            let run: RecipeRun = serde_json::from_value(read_json(&run_path)?)
                .with_context(|| format!("{} is not a run record", run_path.display()))?;
            let annotated = run.annotated().map(|document| document.role.clone());
            let loaded = load_documents(&documents, annotated.as_deref())?;
            let mut set = if annotations.exists() {
                read_set(&annotations)?
            } else {
                let Some((_, manifest, _)) = loaded
                    .iter()
                    .find(|(role, _, _)| Some(role) == annotated.as_ref())
                else {
                    bail!("give the annotated document with --doc");
                };
                AnnotationSet::new(manifest)
            };
            let identities: Vec<(String, DocumentIdentity)> = loaded
                .iter()
                .map(|(role, manifest, indexes)| {
                    (
                        role.clone(),
                        IndexedAdapter::new(manifest, indexes).identity(),
                    )
                })
                .collect();
            let current: Vec<(&str, DocumentIdentity)> = identities
                .iter()
                .map(|(role, identity)| (role.as_str(), identity.clone()))
                .collect();
            let policy = ApplyPolicy {
                allow,
                max_operations,
                allow_draft,
            };
            let report = match recipe::apply(&run, &mut set, &current, &policy) {
                Ok(report) => report,
                Err(error) => {
                    eprintln!("not applied: {error}");
                    std::process::exit(1);
                }
            };
            // The sidecar first: a crash before the run record is written
            // is resumed from the old record, which finds what is there.
            write_json_atomic(&annotations, &set)?;
            write_json_atomic(output.as_deref().unwrap_or(&run_path), &report.run)?;
            println!(
                "{}: {} applied, {} already there, {} unchanged, {} as conflicting candidates, {} refused, {} pending; sidecar revision {}",
                report.status.name(),
                report.applied.len(),
                report.already_applied.len(),
                report.unchanged.len(),
                report.conflicts.len(),
                report.refused.len(),
                report.pending.len(),
                report.annotation_revision
            );
            if report.status != RunStatus::Completed {
                std::process::exit(1);
            }
            Ok(())
        }
        RecipeCommand::Replay {
            run,
            recipe: recipe_path,
            documents,
            json,
        } => {
            let stored: RecipeRun = serde_json::from_value(read_json(&run)?)
                .with_context(|| format!("{} is not a run record", run.display()))?;
            let definition = read_recipe(&recipe_path)?;
            let loaded = load_documents(&documents, definition.annotated_role())?;
            let adapters = adapters(&loaded);
            let report = recipe::replay(&stored, &definition, &roles(&adapters));
            if json {
                print_json(&report)?;
            } else if report.reproduced {
                println!("{}: reproduced", report.run_id);
            } else {
                println!("{}: not reproduced", report.run_id);
                for difference in &report.differences {
                    println!("  {difference}");
                }
            }
            if !report.reproduced {
                std::process::exit(1);
            }
            Ok(())
        }
        RecipeCommand::Export {
            package,
            with_demonstrations,
            output,
        } => {
            let package: RecipePackage = serde_json::from_value(read_json(&package)?)
                .with_context(|| format!("{} is not a recipe package", package.display()))?;
            let exported = recipe::export_package(&package, with_demonstrations);
            match output {
                Some(path) => write_json_atomic(&path, &exported),
                None => print_json(&exported),
            }
        }
        RecipeCommand::Metrics {
            runs,
            expectations,
            annotations,
        } => {
            let runs = runs
                .iter()
                .map(|path| {
                    serde_json::from_value(read_json(path)?)
                        .with_context(|| format!("{} is not a run record", path.display()))
                })
                .collect::<anyhow::Result<Vec<RecipeRun>>>()?;
            let expectations: Vec<TargetExpectation> = match expectations {
                Some(path) => serde_json::from_value(read_json(&path)?)
                    .with_context(|| format!("{} is not a list of expectations", path.display()))?,
                None => Vec::new(),
            };
            let sidecars = annotations
                .iter()
                .map(|path| read_set(path))
                .collect::<anyhow::Result<Vec<_>>>()?;
            print_json(&recipe::measure(&runs, &expectations, &sidecars))
        }
    }
}

/// A recipe file's definition: a package's recipe, or the file itself.
fn recipe_value(value: &Value) -> Value {
    if value.get("kind").and_then(Value::as_str) == Some(recipe::definition::PACKAGE_KIND) {
        value.get("recipe").cloned().unwrap_or(Value::Null)
    } else {
        value.clone()
    }
}

fn read_recipe(path: &Path) -> anyhow::Result<RecipeDefinition> {
    let value = recipe_value(&read_json(path)?);
    let (definition, report) = recipe::validate_value(&value, None);
    match definition {
        Some(definition) => Ok(definition),
        None => {
            for issue in report.issues.iter().filter(|issue| issue.is_error()) {
                eprintln!("error: {}: {}", issue.path, issue.message);
            }
            eprintln!(
                "{} is not a recipe; docsvg recipe validate says why",
                path.display()
            );
            std::process::exit(1);
        }
    }
}

type Loaded = Vec<(String, DocumentManifest, Vec<ElementIndex>)>;

fn load_documents(documents: &Documents, annotated: Option<&str>) -> anyhow::Result<Loaded> {
    let options = documents.convert.clone().options();
    let mut loaded: Loaded = Vec::new();
    for entry in &documents.docs {
        let (role, path) = match entry.split_once('=') {
            Some((role, path)) if !role.is_empty() && !role.contains(['/', '\\']) => {
                (role.to_string(), PathBuf::from(path))
            }
            _ => match annotated {
                Some(role) => (role.to_string(), PathBuf::from(entry)),
                None => bail!("{entry}: say which role it is, as ROLE=PATH"),
            },
        };
        if loaded.iter().any(|(other, _, _)| *other == role) {
            bail!("two documents for the role {role}");
        }
        let is_manifest = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with("manifest.json"));
        if is_manifest {
            let (manifest, indexes) = sdk::manifest::read_indexed(&path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            loaded.push((role, manifest, indexes));
        } else {
            let document = sdk::index_path(&path, &options, IndexOptions::default())
                .with_context(|| format!("failed to index {}", path.display()))?;
            let indexes = document.indexes();
            loaded.push((role, document.manifest, indexes));
        }
    }
    Ok(loaded)
}

fn adapters(loaded: &Loaded) -> Vec<(String, IndexedAdapter<'_>)> {
    loaded
        .iter()
        .map(|(role, manifest, indexes)| (role.clone(), IndexedAdapter::new(manifest, indexes)))
        .collect()
}

fn roles<'a>(adapters: &'a [(String, IndexedAdapter<'a>)]) -> Vec<RoleDocument<'a>> {
    adapters
        .iter()
        .map(|(role, adapter)| RoleDocument {
            role,
            adapter: adapter as &dyn DocumentAdapter,
        })
        .collect()
}

fn plan(args: &PlanArgs, with_set: bool) -> anyhow::Result<(RecipeRun, Option<AnnotationSet>)> {
    let definition = read_recipe(&args.recipe)?;
    let loaded = load_documents(&args.documents, definition.annotated_role())?;
    let variables: BTreeMap<String, Value> = match &args.variables {
        Some(path) => serde_json::from_value(read_json(path)?)
            .with_context(|| format!("{} is not a JSON object", path.display()))?,
        None => BTreeMap::new(),
    };
    let external: Vec<ExternalOutput> = match &args.external {
        Some(path) => serde_json::from_value(read_json(path)?)
            .with_context(|| format!("{} is not a list of external answers", path.display()))?,
        None => Vec::new(),
    };
    let set = match &args.annotations {
        Some(path) if path.exists() => Some(read_set(path)?),
        _ if with_set => loaded
            .iter()
            .find(|(role, _, _)| Some(role.as_str()) == definition.annotated_role())
            .map(|(_, manifest, _)| AnnotationSet::new(manifest)),
        _ => None,
    };
    let options = PlanOptions {
        variables,
        external,
        run_id: args.run_id.clone(),
        parent_run_id: args.parent_run.clone(),
    };
    let adapters = adapters(&loaded);
    let run = recipe::plan(&definition, &roles(&adapters), set.as_ref(), &options, None);
    Ok((run, set))
}

fn finish_plan(
    run: &RecipeRun,
    output: Option<&Path>,
    dry_run: Option<recipe::DryRunReport>,
) -> anyhow::Result<()> {
    match (output, &dry_run) {
        (Some(path), _) => {
            write_json_atomic(path, run)?;
            println!(
                "{} {}: {} target(s), {} resolved, {} finding(s), {} proposal(s)",
                run.run_id,
                run.status.name(),
                run.summary.targets,
                run.summary.resolved,
                run.summary.findings,
                run.summary.proposals
            );
            for reason in &run.reasons {
                println!("  {reason}");
            }
            if let Some(report) = &dry_run {
                print_json(report)?;
            }
        }
        (None, Some(report)) => print_json(&serde_json::json!({"run": run, "dryRun": report}))?,
        (None, None) => print_json(run)?,
    }
    if run.status != RunStatus::Planned {
        std::process::exit(1);
    }
    Ok(())
}

fn read_json(path: &Path) -> anyhow::Result<Value> {
    let bytes =
        std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("{} is not JSON", path.display()))
}

fn read_set(path: &Path) -> anyhow::Result<AnnotationSet> {
    serde_json::from_value(read_json(path)?).with_context(|| {
        format!(
            "{} is not an annotation sidecar; docsvg annotate validate says why",
            path.display()
        )
    })
}

/// Writes beside the file and renames over it, so a reader never sees half.
fn write_json_atomic(path: &Path, value: &impl serde::Serialize) -> anyhow::Result<()> {
    let mut json = serde_json::to_vec_pretty(value)?;
    json.push(b'\n');
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, json)
        .with_context(|| format!("failed to write {}", temporary.display()))?;
    std::fs::rename(&temporary, path).with_context(|| format!("failed to write {}", path.display()))
}

fn print_json(value: &impl serde::Serialize) -> anyhow::Result<()> {
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, value)?;
    stdout.write_all(b"\n")?;
    Ok(())
}
