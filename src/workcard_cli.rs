//! `docsvg workcard`: the command line of `document_svg::workcard`.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::Parser;
use document_svg::sdk::recipe::RecipeDefinition;
use document_svg::sdk::{self, AnnotationSet, IndexOptions, IndexedDocument};
use document_svg::workcard::{
    self, AdapterCapabilities, CardSpec, CardStatus, CardValidation, CurrentDocument, Decision,
    FakeAdapter, FakeScript, GenerationStatus, ObservationSet, RenderDocument, ReviewAction,
    RunOptions, SourceDocument, ValidateOptions, WorkCard, WorkRun, WorkRunStatus,
};
use serde_json::Value;

use super::ConvertArgs;

#[derive(Debug, Parser)]
#[command(
    name = "docsvg workcard",
    about = "Make robot work cards from as-built drawings and procedures, check that every step's evidence still resolves, review and sign them off, draw them, and run them on a fake adapter",
    after_help = "Examples:\n  docsvg workcard generate tray.spec.json --recipe tray.recipe.json --doc drawing=tray.svg --doc procedure=ws12.pdf --annotations procedure=ws12.annotations.json --output card.json\n  docsvg workcard validate card.json --doc drawing=tray.svg --doc procedure=ws12.pdf --adapter adapter.json\n  docsvg workcard review card.json submit --by alice\n  docsvg workcard review card.json approve --by bob --doc drawing=tray.svg --doc procedure=ws12.pdf\n  docsvg workcard sign-off card.json --role operator --by carol\n  docsvg workcard render card.json --doc drawing=tray.svg --doc procedure=ws12.pdf --output card/\n  docsvg workcard evaluate card.json --observation seen.json --calibration cal-1\n  docsvg workcard run card.json --adapter fake.json --doc drawing=tray.svg --doc procedure=ws12.pdf --output run.json\n\n--doc takes ROLE=PATH, a source file or a manifest.json written by docsvg\nmanifest --output. Documents are indexed under the card's document ids.\nA card made on another revision is stale and blocked; generate it again.\nOnly fake adapters (a script of fixed observations) run here: no robot,\nsimulator or model is driven.\nExit status 0 means generated, current, approved, rendered or completed;\n1 means blocked, invalid, stale, broken, refused or not completed; 2 means\na file could not be read."
)]
pub struct WorkcardCli {
    #[command(subcommand)]
    command: WorkcardCommand,
}

#[derive(Debug, Clone, clap::Args)]
pub struct Documents {
    /// A document under its role: ROLE=PATH.
    #[arg(long = "doc", value_name = "ROLE=PATH")]
    docs: Vec<String>,

    #[command(flatten)]
    convert: ConvertArgs,
}

#[derive(Debug, clap::Subcommand)]
enum WorkcardCommand {
    /// Fill a card spec from documents: evidence by recipe steps and annotations.
    Generate {
        spec: PathBuf,
        /// The inspection recipe the spec's evidence steps belong to.
        #[arg(long, value_name = "FILE")]
        recipe: Option<PathBuf>,
        #[command(flatten)]
        documents: Documents,
        /// A document's annotation sidecar: ROLE=PATH.
        #[arg(long, value_name = "ROLE=SIDECAR")]
        annotations: Vec<String>,
        /// Write the card here; the report goes to standard output.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Check a card, and with --doc that its evidence resolves on the documents now.
    Validate {
        card: PathBuf,
        #[command(flatten)]
        documents: Documents,
        /// The card's recipe, to say where stale evidence would be now.
        #[arg(long, value_name = "FILE")]
        recipe: Option<PathBuf>,
        /// Adapter capabilities, or a fake adapter script.
        #[arg(long, value_name = "FILE")]
        adapter: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Submit, approve or reject a card; approving checks it on its documents.
    Review {
        card: PathBuf,
        #[arg(value_enum)]
        action: ReviewArg,
        #[arg(long)]
        by: String,
        #[arg(long)]
        at: Option<String>,
        #[arg(long)]
        note: Option<String>,
        #[command(flatten)]
        documents: Documents,
        #[arg(long, value_name = "FILE")]
        recipe: Option<PathBuf>,
        /// Write the card here instead of over CARD.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Sign an approved card off for a role, releasing that role's safety holds.
    SignOff {
        card: PathBuf,
        #[arg(long)]
        role: String,
        #[arg(long)]
        by: String,
        #[arg(long)]
        at: Option<String>,
        /// Release only these holds.
        #[arg(long = "hold")]
        holds: Vec<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Draw the card (SVG and PDF) with evidence crops, into a bundle folder.
    Render {
        card: PathBuf,
        #[command(flatten)]
        documents: Documents,
        #[arg(long, value_name = "FILE")]
        recipe: Option<PathBuf>,
        #[arg(long, value_name = "FILE")]
        adapter: Option<PathBuf>,
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Read a bundle back: hashes, the JSON and the card the SVG carries.
    Load { bundle: PathBuf },
    /// Decide the preconditions and expected results on a fixed observation.
    Evaluate {
        card: PathBuf,
        #[arg(long, value_name = "FILE")]
        observation: PathBuf,
        /// The calibration the observation must have been made under.
        #[arg(long)]
        calibration: Option<String>,
    },
    /// Run the card on a fake adapter script; resume with --resume.
    Run {
        card: PathBuf,
        /// A fake adapter script: capabilities, initial observation, per-step answers.
        #[arg(long, value_name = "FILE")]
        adapter: PathBuf,
        #[command(flatten)]
        documents: Documents,
        #[arg(long, value_name = "FILE")]
        recipe: Option<PathBuf>,
        /// The run record of an earlier call, to resume.
        #[arg(long, value_name = "RUN")]
        resume: Option<PathBuf>,
        /// Send at most N steps now.
        #[arg(long, value_name = "N")]
        max_steps: Option<usize>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum ReviewArg {
    Submit,
    Approve,
    Reject,
}

pub fn workcard(cli: WorkcardCli) -> anyhow::Result<()> {
    match cli.command {
        WorkcardCommand::Generate {
            spec,
            recipe,
            documents,
            annotations,
            output,
        } => {
            let spec: CardSpec = serde_json::from_value(read_json(&spec)?)
                .with_context(|| format!("{} is not a work card spec", spec.display()))?;
            let recipe = recipe.as_deref().map(read_recipe).transpose()?;
            let ids: Vec<(String, String)> = spec
                .documents
                .iter()
                .map(|document| (document.role.clone(), document.document_id.clone()))
                .collect();
            let loaded = load_documents(&documents, &ids, false)?;
            let mut sidecars: Vec<(String, AnnotationSet)> = Vec::new();
            for entry in &annotations {
                let (role, path) = split_role(entry)?;
                sidecars.push((role, read_set(&path)?));
            }
            let sources: Vec<SourceDocument<'_>> = loaded
                .iter()
                .map(|(role, document)| SourceDocument {
                    role,
                    manifest: &document.manifest,
                    indexes: &document.indexes,
                    annotations: sidecars
                        .iter()
                        .find(|(sidecar_role, _)| sidecar_role == role)
                        .map(|(_, set)| set),
                })
                .collect();
            let report = workcard::generate(&spec, recipe.as_ref(), &sources);
            if let (Some(path), Some(card)) = (&output, &report.card)
                && report.status == GenerationStatus::Generated
            {
                write_json(path, card)?;
                let mut summary = report.clone();
                summary.card = None;
                print_json(&summary)?;
            } else {
                print_json(&report)?;
            }
            if report.status != GenerationStatus::Generated {
                std::process::exit(1);
            }
            Ok(())
        }
        WorkcardCommand::Validate {
            card,
            documents,
            recipe,
            adapter,
            json,
        } => {
            let value = read_json(&card)?;
            let (ids, card_value) = card_ids(&value);
            let loaded = load_documents(&documents, &ids, false)?;
            let recipe = recipe.as_deref().map(read_recipe).transpose()?;
            let adapter = adapter.as_deref().map(read_adapter).transpose()?;
            let current = current(&loaded);
            let options = ValidateOptions {
                documents: &current,
                recipe: recipe.as_ref(),
                adapter: adapter.as_ref().map(|(capabilities, _)| capabilities),
            };
            let (_, report) = workcard::validate_value(&card_value, &options);
            if json {
                print_json(&report)?;
            } else {
                for issue in &report.issues {
                    println!(
                        "{}: {}: {} ({})",
                        issue.severity, issue.path, issue.message, issue.code
                    );
                }
                for check in &report.evidence {
                    if check.status != workcard::EvidenceStatus::Resolved {
                        println!(
                            "evidence {}: {}{}",
                            check.evidence_id,
                            check.status.name(),
                            check
                                .relocation
                                .as_ref()
                                .map(|relocation| format!(
                                    "; on the current revision it is {} by {}{}",
                                    relocation.status.name(),
                                    relocation.via,
                                    if relocation.value_changed {
                                        format!(
                                            " and reads {}",
                                            relocation
                                                .value
                                                .as_ref()
                                                .map_or_else(String::new, |value| value.display())
                                        )
                                    } else {
                                        String::new()
                                    }
                                ))
                                .unwrap_or_default()
                        );
                    }
                }
                println!(
                    "{} revision {}: {}, {} of {} evidence resolved, executable: {}",
                    report.card_id.as_deref().unwrap_or("card"),
                    report
                        .revision
                        .map_or_else(|| "?".into(), |revision| revision.to_string()),
                    report.status.name(),
                    report.summary.resolved,
                    report.summary.evidence,
                    report.executable
                );
                for reason in &report.reasons {
                    println!("  {reason}");
                }
            }
            let fine = match report.status {
                CardStatus::Current => true,
                CardStatus::Unchecked => documents.docs.is_empty(),
                _ => false,
            };
            if !fine {
                std::process::exit(1);
            }
            Ok(())
        }
        WorkcardCommand::Review {
            card: path,
            action,
            by,
            at,
            note,
            documents,
            recipe,
            output,
        } => {
            let mut card = read_card(&path)?;
            let validation = if matches!(action, ReviewArg::Approve) {
                let loaded = load_documents(&documents, &document_ids(&card), false)?;
                if loaded.is_empty() {
                    bail!("approving checks the card on its documents: give them with --doc");
                }
                let recipe = recipe.as_deref().map(read_recipe).transpose()?;
                let current = current(&loaded);
                Some(workcard::validate(
                    &card,
                    &ValidateOptions {
                        documents: &current,
                        recipe: recipe.as_ref(),
                        adapter: None,
                    },
                ))
            } else {
                None
            };
            let action = match action {
                ReviewArg::Submit => ReviewAction::Submit,
                ReviewArg::Approve => ReviewAction::Approve,
                ReviewArg::Reject => ReviewAction::Reject,
            };
            let decision = Decision { by, at, note };
            if let Err(problem) =
                workcard::review(&mut card, action, &decision, validation.as_ref())
            {
                eprintln!("not changed: {problem}");
                std::process::exit(1);
            }
            write_json(output.as_deref().unwrap_or(&path), &card)?;
            println!(
                "{} revision {}: {} ({})",
                card.card_id,
                card.revision,
                card.review.status.name(),
                card.digest()
            );
            Ok(())
        }
        WorkcardCommand::SignOff {
            card: path,
            role,
            by,
            at,
            holds,
            output,
        } => {
            let mut card = read_card(&path)?;
            let decision = Decision { by, at, note: None };
            match workcard::sign_off(&mut card, &role, &decision, &holds) {
                Ok(released) => {
                    write_json(output.as_deref().unwrap_or(&path), &card)?;
                    println!("{} released by {role}", released.join(", "));
                    Ok(())
                }
                Err(problem) => {
                    eprintln!("not signed: {problem}");
                    std::process::exit(1);
                }
            }
        }
        WorkcardCommand::Render {
            card: path,
            documents,
            recipe,
            adapter,
            output,
        } => {
            let card = read_card(&path)?;
            let loaded = load_documents(&documents, &document_ids(&card), true)?;
            let recipe = recipe.as_deref().map(read_recipe).transpose()?;
            let adapter = adapter.as_deref().map(read_adapter).transpose()?;
            let validation = (!loaded.is_empty()).then(|| {
                let current = current(&loaded);
                workcard::validate(
                    &card,
                    &ValidateOptions {
                        documents: &current,
                        recipe: recipe.as_ref(),
                        adapter: adapter.as_ref().map(|(capabilities, _)| capabilities),
                    },
                )
            });
            let render_documents: Vec<RenderDocument<'_>> = loaded
                .iter()
                .map(|(role, document)| RenderDocument {
                    role,
                    document: &document.document,
                })
                .collect();
            let bundle =
                workcard::export_bundle(&card, validation.as_ref(), &render_documents, &output)
                    .map_err(anyhow::Error::msg)?;
            println!(
                "{}: {} file(s) in {}; {} evidence crop(s), {} not drawn",
                bundle.card_id,
                bundle.files.len(),
                output.display(),
                bundle.crops.len(),
                bundle.not_drawn.len()
            );
            for (id, reason) in &bundle.not_drawn {
                println!("  {id}: {reason}");
            }
            for finding in &bundle.findings {
                println!("  {finding}");
            }
            println!(
                "card.json is the record; card.svg carries it in metadata; card.pdf keeps the appearance only."
            );
            Ok(())
        }
        WorkcardCommand::Load { bundle } => match workcard::load_bundle(&bundle) {
            Ok((card, bundle)) => {
                println!(
                    "{} revision {}: {} file(s) intact, card.svg carries card.json ({})",
                    card.card_id,
                    card.revision,
                    bundle.files.len(),
                    bundle.card_digest
                );
                Ok(())
            }
            Err(problem) => {
                eprintln!("{problem}");
                std::process::exit(1);
            }
        },
        WorkcardCommand::Evaluate {
            card,
            observation,
            calibration,
        } => {
            let card = read_card(&card)?;
            let observation: ObservationSet = serde_json::from_value(read_json(&observation)?)
                .with_context(|| format!("{} is not an observation", observation.display()))?;
            let evaluation = workcard::evaluate(&card, &observation, calibration.as_deref());
            print_json(&evaluation)?;
            if !evaluation.complete {
                std::process::exit(1);
            }
            Ok(())
        }
        WorkcardCommand::Run {
            card,
            adapter,
            documents,
            recipe,
            resume,
            max_steps,
            output,
        } => {
            let card = read_card(&card)?;
            let (_, script) = read_adapter(&adapter)?;
            let Some(script) = script else {
                bail!(
                    "{} holds capabilities only; docsvg workcard run drives fake adapter scripts, never a robot",
                    adapter.display()
                );
            };
            let loaded = load_documents(&documents, &document_ids(&card), false)?;
            let recipe = recipe.as_deref().map(read_recipe).transpose()?;
            let current = current(&loaded);
            let validation: CardValidation = workcard::validate(
                &card,
                &ValidateOptions {
                    documents: &current,
                    recipe: recipe.as_ref(),
                    adapter: Some(&script.capabilities),
                },
            );
            let previous: Option<WorkRun> = resume
                .as_deref()
                .map(|path| {
                    serde_json::from_value(read_json(path)?)
                        .with_context(|| format!("{} is not a work run", path.display()))
                })
                .transpose()?;
            let mut fake = FakeAdapter::new(script);
            let record = workcard::run(
                &card,
                &validation,
                &mut fake,
                previous.as_ref(),
                &RunOptions {
                    run_id: None,
                    max_steps,
                },
            );
            match &output {
                Some(path) => {
                    write_json(path, &record)?;
                    println!(
                        "{} {}: {} step(s), {} completed",
                        record.run_id,
                        record.status.name(),
                        record.steps.len(),
                        record
                            .steps
                            .iter()
                            .filter(|step| step.status == workcard::StepRunStatus::Completed)
                            .count()
                    );
                    for reason in &record.reasons {
                        println!("  {reason}");
                    }
                }
                None => print_json(&record)?,
            }
            if record.status != WorkRunStatus::Completed {
                std::process::exit(1);
            }
            Ok(())
        }
    }
}

/// A document indexed under its role.
pub struct Loaded {
    document: IndexedDocument,
    pub manifest: sdk::DocumentManifest,
    pub indexes: Vec<sdk::ElementIndex>,
}

fn split_role(entry: &str) -> anyhow::Result<(String, PathBuf)> {
    match entry.split_once('=') {
        Some((role, path)) if !role.is_empty() && !role.contains(['/', '\\']) => {
            Ok((role.to_string(), PathBuf::from(path)))
        }
        _ => bail!("{entry}: say which role it is, as ROLE=PATH"),
    }
}

/// Indexes every `--doc` under the document id the card or spec gives its
/// role, so another revision keeps the id and is told apart by its hash.
pub fn load_documents(
    documents: &Documents,
    ids: &[(String, String)],
    with_svg: bool,
) -> anyhow::Result<Vec<(String, Loaded)>> {
    let options = documents.convert.clone().options();
    let mut loaded: Vec<(String, Loaded)> = Vec::new();
    for entry in &documents.docs {
        let (role, path) = split_role(entry)?;
        if loaded.iter().any(|(other, _)| *other == role) {
            bail!("two documents for the role {role}");
        }
        let document_id = ids
            .iter()
            .find(|(known, _)| *known == role)
            .map(|(_, id)| id.clone());
        let is_manifest = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with("manifest.json"));
        let document = if is_manifest {
            if with_svg {
                bail!(
                    "{}: drawing evidence crops needs the source document, not a manifest",
                    path.display()
                );
            }
            let (manifest, indexes) = sdk::manifest::read_indexed(&path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            IndexedDocument {
                manifest,
                pages: indexes
                    .into_iter()
                    .map(|elements| sdk::manifest::IndexedPage {
                        elements,
                        svg: None,
                    })
                    .collect(),
            }
        } else {
            sdk::index_path(
                &path,
                &options,
                IndexOptions {
                    document_id,
                    include_svg: with_svg,
                    ..IndexOptions::default()
                },
            )
            .with_context(|| format!("failed to index {}", path.display()))?
        };
        let indexes = document.indexes();
        let manifest = document.manifest.clone();
        loaded.push((
            role,
            Loaded {
                document,
                manifest,
                indexes,
            },
        ));
    }
    Ok(loaded)
}

fn current(loaded: &[(String, Loaded)]) -> Vec<CurrentDocument<'_>> {
    loaded
        .iter()
        .map(|(role, document)| CurrentDocument {
            role,
            manifest: &document.manifest,
            indexes: &document.indexes,
        })
        .collect()
}

fn document_ids(card: &WorkCard) -> Vec<(String, String)> {
    card.documents
        .iter()
        .map(|document| (document.role.clone(), document.document_id.clone()))
        .collect()
}

/// The document ids a card JSON names, read leniently so that a card that
/// does not parse is still reported by the validator.
fn card_ids(value: &Value) -> (Vec<(String, String)>, Value) {
    let ids = value
        .get("documents")
        .and_then(Value::as_array)
        .map(|documents| {
            documents
                .iter()
                .filter_map(|document| {
                    Some((
                        document.get("role")?.as_str()?.to_string(),
                        document.get("documentId")?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    (ids, value.clone())
}

fn read_json(path: &Path) -> anyhow::Result<Value> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(problem) => {
            eprintln!("failed to read {}: {problem}", path.display());
            std::process::exit(2);
        }
    };
    serde_json::from_slice(&bytes).with_context(|| format!("{} is not JSON", path.display()))
}

fn read_card(path: &Path) -> anyhow::Result<WorkCard> {
    serde_json::from_value(read_json(path)?).with_context(|| {
        format!(
            "{} is not a work card; docsvg workcard validate says why",
            path.display()
        )
    })
}

fn read_recipe(path: &Path) -> anyhow::Result<RecipeDefinition> {
    let mut value = read_json(path)?;
    if value.get("kind").and_then(Value::as_str) == Some(sdk::recipe::definition::PACKAGE_KIND) {
        value = value.get("recipe").cloned().unwrap_or(Value::Null);
    }
    let (definition, report) = sdk::recipe::validate_value(&value, None);
    definition.ok_or_else(|| {
        anyhow::anyhow!(
            "{} is not a valid recipe: {}",
            path.display(),
            report
                .issues
                .iter()
                .filter(|issue| issue.is_error())
                .map(|issue| format!("{} {}", issue.path, issue.message))
                .collect::<Vec<_>>()
                .join("; ")
        )
    })
}

/// Adapter capabilities, or a fake adapter script and its capabilities.
fn read_adapter(path: &Path) -> anyhow::Result<(AdapterCapabilities, Option<FakeScript>)> {
    let value = read_json(path)?;
    if value.get("initial").is_some() {
        let script: FakeScript = serde_json::from_value(value)
            .with_context(|| format!("{} is not a fake adapter script", path.display()))?;
        Ok((script.capabilities.clone(), Some(script)))
    } else {
        let capabilities: AdapterCapabilities = serde_json::from_value(value)
            .with_context(|| format!("{} is not adapter capabilities", path.display()))?;
        Ok((capabilities, None))
    }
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
fn write_json(path: &Path, value: &impl serde::Serialize) -> anyhow::Result<()> {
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
