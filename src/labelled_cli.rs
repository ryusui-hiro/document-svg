//! `docsvg labelled`: inspected pictures with labels, from a drawing.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use document_svg::condition::Manifest;
use document_svg::labelled::{
    self, GeneratedImages, Inspection, PictureSet, Plan, SceneSet, Unusable,
};
use document_svg::motion::sha256_hex;

use crate::counterexample_cli::{inside, read_limited};

const MAX_JSON_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PICTURE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Parser)]
#[command(
    name = "docsvg labelled",
    about = "Labelled pictures for a robot's perception, made from a drawing: scenes with one thing changed, their masks for your own image model, and only the pictures that passed inspection in the dataset",
    after_help = "Examples:\n  docsvg labelled scenes tray.json --output scenes\n  docsvg labelled prepare scenes --images images.json --output pictures\n  docsvg labelled collect pictures --answers answers/*.json --output dataset\n  docsvg labelled agreement pictures --answers answers/*.json people/*.json\n  docsvg labelled schema inspection\n\nNo model is called: you make the pictures and have them inspected."
)]
pub struct LabelledCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Change the drawing's layout as the plan says and write each scene's layout, outline, masks and manifest.
    Scenes {
        plan: PathBuf,
        /// New folder.
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
    },
    /// Lay the protected parts over your generated pictures, scale the masks to them and write what an inspector is told.
    Prepare {
        /// The folder docsvg labelled scenes wrote.
        scenes: PathBuf,
        /// Which picture is of which scene, and how it was made.
        #[arg(long, value_name = "FILE")]
        images: PathBuf,
        /// New folder.
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
    },
    /// Keep the pictures every inspection let pass, with their masks and where they come from.
    Collect {
        /// The folder docsvg labelled prepare wrote.
        pictures: PathBuf,
        /// Inspections by models or people.
        #[arg(long, value_name = "FILE", required = true, num_args = 1..)]
        answers: Vec<PathBuf>,
        /// New folder.
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
    },
    /// Print how often each model judged as a person did, as JSON.
    Agreement {
        /// The folder docsvg labelled prepare wrote.
        pictures: PathBuf,
        /// Inspections by models and by people of the same pictures.
        #[arg(long, value_name = "FILE", required = true, num_args = 1..)]
        answers: Vec<PathBuf>,
    },
    /// Print a JSON Schema.
    Schema {
        #[arg(value_parser = ["plan", "scenes", "images", "pictures", "inspection", "dataset", "agreement"], default_value = "inspection")]
        name: String,
    },
}

fn parse<T: serde::de::DeserializeOwned>(path: &Path) -> anyhow::Result<(T, String)> {
    let bytes = read_limited(path, MAX_JSON_BYTES)?;
    let value = serde_json::from_slice(&bytes)
        .with_context(|| format!("{} cannot be used", path.display()))?;
    Ok((value, sha256_hex(&bytes)))
}

fn write_new(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    std::fs::File::create_new(path)
        .and_then(|mut file| file.write_all(bytes))
        .with_context(|| format!("failed to write {}", path.display()))
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> anyhow::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    write_new(path, &bytes)
}

fn fresh(output: &Path) -> anyhow::Result<()> {
    if output.try_exists()? && std::fs::read_dir(output)?.next().is_some() {
        bail!(
            "{} is not empty; use a fresh output folder",
            output.display()
        );
    }
    Ok(())
}

/// A file named by a record, as it was when the record was written.
fn recorded(root: &Path, relative: &str, sha256: &str) -> anyhow::Result<Vec<u8>> {
    let path = inside(root, relative)
        .with_context(|| format!("{relative:?} is not a path inside {}", root.display()))?;
    let bytes = read_limited(&path, MAX_PICTURE_BYTES)?;
    if sha256_hex(&bytes) != sha256 {
        bail!("{} was changed after it was written", path.display());
    }
    Ok(bytes)
}

fn answers(paths: &[PathBuf]) -> anyhow::Result<Vec<(String, Inspection)>> {
    paths
        .iter()
        .map(|path| parse(path).map(|(answer, sha256)| (sha256, answer)))
        .collect()
}

fn prepare(scenes: &Path, images: &Path, output: &Path) -> anyhow::Result<()> {
    let (set, scenes_sha256): (SceneSet, _) = parse(&scenes.join("scenes.json"))?;
    labelled::check_schema((&set.schema, &set.schema_version), labelled::SCENES_SCHEMA)?;
    let (list, _): (GeneratedImages, _) = parse(images)?;
    labelled::check_images(&list, &set)?;
    let folder = images.parent().unwrap_or(Path::new("."));
    let mut record = PictureSet {
        schema: labelled::PICTURES_SCHEMA.into(),
        schema_version: labelled::SCHEMA_VERSION.into(),
        plan_sha256: set.plan_sha256.clone(),
        scenes_sha256,
        drawing: set.drawing.clone(),
        pictures: Vec::new(),
        unusable: Vec::new(),
        notes: Vec::new(),
    };
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for image in &list.images {
        let Some(scene) = set.scenes.iter().find(|one| one.id == image.scene) else {
            continue;
        };
        let from = scenes.join(&scene.id);
        let file = |name: &str| {
            let sha256 = scene
                .files
                .get(name)
                .with_context(|| format!("scene {:?} has no {name}", scene.id))?;
            recorded(&from, name, sha256)
        };
        let layout = file("layout.svg")?;
        let manifest = Manifest::from_json(std::str::from_utf8(&file("manifest.json")?)?)?;
        let mask = file(&manifest.conditions.id_mask.file)?;
        let made = read_limited(&folder.join(&image.file), MAX_PICTURE_BYTES).and_then(|bytes| {
            if let Some(first) = seen.insert(sha256_hex(&bytes), image.id.clone()) {
                bail!("it is the same file as {first:?}");
            }
            Ok(labelled::picture(
                scene, &layout, &manifest, &mask, image, &bytes,
            )?)
        });
        match made {
            Ok(made) => {
                write_new(&output.join(&made.record.file), &made.png)?;
                write_new(&output.join(&made.record.mask_file), &made.mask)?;
                write_json(
                    &output.join(format!("contexts/{}.json", image.id)),
                    &labelled::context(&made.record),
                )?;
                record.pictures.push(made.record);
            }
            Err(problem) => {
                eprintln!("warning: {}: {problem:#}", image.id);
                record.unusable.push(Unusable {
                    id: image.id.clone(),
                    reason: format!("{problem:#}"),
                });
            }
        }
    }
    write_json(&output.join("pictures.json"), &record)?;
    println!(
        "{} picture(s) to inspect, {} unusable",
        record.pictures.len(),
        record.unusable.len()
    );
    Ok(())
}

pub fn run(cli: LabelledCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Scenes { plan: path, output } => {
            fresh(&output)?;
            let (plan, sha256): (Plan, _) = parse(&path)?;
            let drawing = path
                .parent()
                .unwrap_or(Path::new("."))
                .join(&plan.drawing.path);
            let svg = String::from_utf8(crate::read_svg_page(&drawing)?)
                .with_context(|| format!("{} is not UTF-8", drawing.display()))?;
            let mut problem = None;
            let set = labelled::scenes(&plan, &sha256, &svg, |made| {
                for (name, bytes) in &made.files {
                    if let Err(error) = write_new(&output.join(&made.scene.id).join(name), bytes) {
                        let message = format!("{error:#}");
                        problem = Some(error);
                        return Err(document_svg::Error::InvalidInput(message));
                    }
                }
                Ok(())
            });
            if let Some(problem) = problem {
                return Err(problem);
            }
            let set = set?;
            write_json(&output.join("scenes.json"), &set)?;
            println!("{} scene(s) in {}", set.scenes.len(), output.display());
        }
        Command::Prepare {
            scenes,
            images,
            output,
        } => {
            fresh(&output)?;
            prepare(&scenes, &images, &output)?;
        }
        Command::Collect {
            pictures,
            answers: paths,
            output,
        } => {
            fresh(&output)?;
            let (set, sha256): (PictureSet, _) = parse(&pictures.join("pictures.json"))?;
            let record = labelled::collect(&set, &sha256, &answers(&paths)?)?;
            for image in &record.images {
                let picture = &image.picture;
                for (name, sha256) in [
                    (&picture.file, &picture.sha256),
                    (&picture.mask_file, &picture.mask_sha256),
                ] {
                    write_new(&output.join(name), &recorded(&pictures, name, sha256)?)?;
                }
            }
            write_json(&output.join("dataset.json"), &record)?;
            let counts = &record.counts;
            println!(
                "{} of {} picture(s) accepted, {} rejected, {} not inspected, {} unusable",
                counts.accepted,
                counts.generated,
                counts.rejected,
                counts.uninspected,
                counts.unusable
            );
            if !record.without_terms.is_empty() {
                eprintln!(
                    "warning: {} accepted image(s) name no terms of their generator",
                    record.without_terms.len()
                );
            }
        }
        Command::Agreement {
            pictures,
            answers: paths,
        } => {
            let (set, sha256): (PictureSet, _) = parse(&pictures.join("pictures.json"))?;
            crate::write_json_report(&labelled::agreement(&set, &sha256, &answers(&paths)?)?)?;
        }
        Command::Schema { name } => {
            if let Some((_, text)) = labelled::JSON_SCHEMAS.iter().find(|(n, _)| *n == name) {
                print!("{text}");
            }
        }
    }
    Ok(())
}
