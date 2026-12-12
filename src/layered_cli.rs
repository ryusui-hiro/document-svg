//! `docsvg layered`: layered design assets made from one picture.

use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::{Args, Parser, Subcommand};
use document_svg::layered::{
    self, DEFAULT_REVIEW_THRESHOLD, Edit, ExportFormat, LayeredAsset, Limits, Severity, SourceKind,
    adapter::{DecomposeRequest, FakeAdapter, propose},
};

#[derive(Debug, Parser)]
#[command(
    name = "docsvg layered",
    about = "Layered design assets from one picture: check a layer document, preview it beside its source, move, hide, recolour and re-word layers, extract one part on its own, and export SVG, PNG or Office",
    after_help = "Examples:\n  docsvg layered import poster.png --output poster --adapter fake\n  docsvg layered import logo.svg --output logo\n  docsvg layered validate poster/layers.json\n  docsvg layered preview poster/layers.json --output poster/preview\n  docsvg layered edit promo.layers.json --output sale.layers.json --text price=\"¥2,480\" --recolor title=#ffd166\n  docsvg layered extract promo.layers.json --id badge --fit --output badge.svg\n  docsvg layered export promo.layers.json --output promo.pptx --json\n  docsvg layered schema > layer-asset-1.0.schema.json\n\nThe source picture is read, never written. Exports say which layers stay\npictures; an embedded PNG is never reported as vectorized."
)]
pub struct LayeredCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Check a layer document and its assets. Exit status 1 on errors.
    Validate {
        document: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Write the source and the composed layers side by side
    /// (preview.svg, preview.png), the layers alone (layers.svg,
    /// layers.png) and preview.json with how alike they look.
    Preview {
        document: PathBuf,
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        #[command(flatten)]
        edits: EditArgs,
        #[arg(long)]
        json: bool,
    },
    /// Apply edits and write a new layer document; changed pictures and
    /// fragments become new asset files beside it.
    Edit {
        document: PathBuf,
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        #[command(flatten)]
        edits: EditArgs,
        #[arg(long)]
        json: bool,
    },
    /// Write one layer on its own as a self-contained SVG, with the
    /// transforms, clips, masks, gradients and pictures it needs.
    Extract {
        document: PathBuf,
        #[arg(long)]
        id: String,
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        /// Crop to the part's bounds.
        #[arg(long)]
        fit: bool,
        /// Also draw it as a PNG.
        #[arg(long, value_name = "FILE")]
        png: Option<PathBuf>,
        #[command(flatten)]
        edits: EditArgs,
        #[arg(long)]
        json: bool,
    },
    /// Write SVG, PNG, PPTX, DOCX, XLSX, draw.io or PDF and say what stays a
    /// picture. An existing file is never overwritten.
    Export {
        document: PathBuf,
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        /// Default: from the output's extension.
        #[arg(long, value_parser = ExportFormat::NAMES)]
        format: Option<String>,
        /// Pixels per canvas unit, for PNG.
        #[arg(long, default_value_t = 1.0)]
        scale: f64,
        #[command(flatten)]
        edits: EditArgs,
        #[arg(long)]
        json: bool,
    },
    /// Make a layer document from a source. An SVG (or a document the
    /// converter reads, such as PPTX, through its first page) keeps its own
    /// groups as source-derived structure; a PNG or JPEG is one picture, or
    /// with --adapter fake is split by colour into inferred parts.
    Import {
        source: PathBuf,
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        /// For a PNG or JPEG: none keeps one picture; fake splits by colour
        /// offline. Model adapters run outside docsvg.
        #[arg(long, default_value = "none", value_parser = ["none", "fake"])]
        adapter: String,
        /// For the fake adapter: at most this many parts.
        #[arg(long, default_value_t = 6)]
        max_layers: usize,
        /// For a converted document: the page to import.
        #[arg(long, default_value_t = 1)]
        page: usize,
        #[arg(long)]
        json: bool,
    },
    /// Print what needs a person: low-confidence text, fonts not installed,
    /// inferred layers and splits, painted-in regions (JSON).
    Review {
        document: PathBuf,
        #[arg(long, default_value_t = DEFAULT_REVIEW_THRESHOLD)]
        threshold: f64,
    },
    /// Measure a decomposition, each measure on its own: visual match with
    /// the source, layer separation and text accuracy against a reference
    /// decomposition, and editing time as given (JSON).
    Evaluate {
        document: PathBuf,
        #[arg(long)]
        reference: Option<PathBuf>,
        /// Seconds a person spent fixing the result.
        #[arg(long)]
        editing_seconds: Option<f64>,
        /// Also write the record here.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Print the JSON Schema of the layer asset format.
    Schema,
}

#[derive(Debug, Args)]
struct EditArgs {
    /// Move a layer: ID=DX,DY in its parent's units. Repeatable.
    #[arg(long = "move", value_name = "ID=DX,DY")]
    moves: Vec<String>,
    /// Hide a layer. Repeatable.
    #[arg(long, value_name = "ID")]
    hide: Vec<String>,
    /// Show a hidden layer. Repeatable.
    #[arg(long, value_name = "ID")]
    show: Vec<String>,
    /// Recolour a layer: ID=TO, or ID=FROM=TO for one colour. Repeatable.
    #[arg(long, value_name = "ID=[FROM=]TO")]
    recolor: Vec<String>,
    /// Replace a text layer's words: ID=TEXT. Repeatable.
    #[arg(long, value_name = "ID=TEXT")]
    text: Vec<String>,
    /// Trace a picture layer's matte into outlines. Repeatable.
    #[arg(long, value_name = "ID")]
    trace: Vec<String>,
    /// Edits as JSON: an array of {"op": "move"|"hide"|"show"|"recolor"|"replaceText"|"trace", ...}.
    #[arg(long, value_name = "FILE")]
    edits: Option<PathBuf>,
}

impl EditArgs {
    fn edits(&self) -> anyhow::Result<Vec<Edit>> {
        let mut out = Vec::new();
        if let Some(path) = &self.edits {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            out.extend(
                serde_json::from_str::<Vec<Edit>>(&text)
                    .with_context(|| format!("{}", path.display()))?,
            );
        }
        for value in &self.moves {
            let (id, delta) = value
                .split_once('=')
                .context("--move is written as ID=DX,DY")?;
            let (dx, dy) = delta
                .split_once(',')
                .context("--move is written as ID=DX,DY")?;
            out.push(Edit::Move {
                id: id.trim().into(),
                dx: dx.trim().parse().context("DX is a number")?,
                dy: dy.trim().parse().context("DY is a number")?,
            });
        }
        out.extend(self.hide.iter().map(|id| Edit::Hide { id: id.clone() }));
        out.extend(self.show.iter().map(|id| Edit::Show { id: id.clone() }));
        for value in &self.recolor {
            let parts: Vec<&str> = value.splitn(3, '=').collect();
            let (id, from, to) = match parts[..] {
                [id, to] => (id, None, to),
                [id, from, to] => (id, Some(from.trim().to_string()), to),
                _ => anyhow::bail!("--recolor is written as ID=TO or ID=FROM=TO"),
            };
            out.push(Edit::Recolor {
                id: id.trim().into(),
                from,
                to: to.trim().into(),
            });
        }
        for value in &self.text {
            let (id, text) = value
                .split_once('=')
                .context("--text is written as ID=TEXT")?;
            out.push(Edit::ReplaceText {
                id: id.trim().into(),
                text: text.into(),
            });
        }
        out.extend(self.trace.iter().map(|id| Edit::Trace { id: id.clone() }));
        Ok(out)
    }
}

fn open(path: &Path, limits: &Limits) -> anyhow::Result<LayeredAsset> {
    LayeredAsset::open(path, limits).with_context(|| format!("{}", path.display()))
}

fn open_edited(
    path: &Path,
    edits: &EditArgs,
    limits: &Limits,
) -> anyhow::Result<(LayeredAsset, Vec<String>)> {
    let asset = open(path, limits)?;
    let edits = edits.edits()?;
    if edits.is_empty() {
        asset
            .ensure_valid(limits)
            .with_context(|| format!("{}", path.display()))?;
        return Ok((asset, Vec::new()));
    }
    let (asset, notes) =
        layered::apply(&asset, &edits, limits).with_context(|| format!("{}", path.display()))?;
    Ok((asset, notes))
}

fn print_pictures(name: &str, fully_vectorized: bool, pictures: &[String], notes: &[String]) {
    if fully_vectorized {
        println!("{name}: every layer is vector art or text");
    } else if !pictures.is_empty() {
        println!(
            "{name}: stays a picture (not vectorized): {}",
            pictures.join(", ")
        );
    }
    for note in notes {
        println!("{name}: note: {note}");
    }
}

pub fn run(cli: LayeredCli) -> anyhow::Result<()> {
    let limits = Limits::default();
    match cli.command {
        Command::Schema => {
            print!("{}", layered::SCHEMA);
            Ok(())
        }
        Command::Validate { document, json } => {
            let asset = open(&document, &limits)?;
            let report = asset.validate(&limits);
            if json {
                crate::write_json_report(&serde_json::json!({
                    "ok": report.ok(),
                    "issues": report.issues,
                    "review": layered::review(&asset, DEFAULT_REVIEW_THRESHOLD),
                }))?;
            } else {
                let name = document.display();
                for issue in &report.issues {
                    println!("{name}: {issue}");
                }
                println!(
                    "{name}: {} layer(s), {} asset(s), {} structure{}",
                    asset.document.walk().len(),
                    asset.document.assets.len(),
                    asset.document.structure.name(),
                    if report.ok() { "" } else { "; not valid" }
                );
            }
            if !report.ok() {
                std::process::exit(1);
            }
            Ok(())
        }
        Command::Review {
            document,
            threshold,
        } => {
            let asset = open(&document, &limits)?;
            crate::write_json_report(&layered::review(&asset, threshold))
        }
        Command::Preview {
            document,
            output,
            edits,
            json,
        } => {
            let (asset, applied) = open_edited(&document, &edits, &limits)?;
            let preview = layered::preview(&asset, &limits)?;
            std::fs::create_dir_all(&output)
                .with_context(|| format!("failed to create {}", output.display()))?;
            std::fs::write(output.join("preview.svg"), &preview.svg)?;
            std::fs::write(output.join("preview.png"), &preview.png)?;
            std::fs::write(output.join("layers.svg"), &preview.composition.svg)?;
            std::fs::write(output.join("layers.png"), &preview.composition_png)?;
            let mut notes = applied;
            notes.extend(preview.notes.iter().cloned());
            notes.extend(preview.composition.notes.iter().cloned());
            let report = serde_json::json!({
                "preview": output.join("preview.png"),
                "layers": output.join("layers.svg"),
                "visualMatch": preview.visual_match,
                "composition": preview.composition,
                "review": layered::review(&asset, DEFAULT_REVIEW_THRESHOLD),
                "notes": notes,
            });
            std::fs::write(
                output.join("preview.json"),
                serde_json::to_string_pretty(&report)? + "\n",
            )?;
            if json {
                return crate::write_json_report(&report);
            }
            println!(
                "wrote {} (source | layers, {} × {})",
                output.join("preview.png").display(),
                preview.width,
                preview.height
            );
            if let Some(m) = &preview.visual_match {
                println!(
                    "{}: looks like the source: pixels {:.3}, structure {:.3}, edges {:.3}",
                    document.display(),
                    m.pixels,
                    m.structure,
                    m.edges
                );
            }
            print_pictures(
                &document.display().to_string(),
                preview.composition.fully_vectorized,
                &preview.composition.picture_layers,
                &notes,
            );
            Ok(())
        }
        Command::Edit {
            document,
            output,
            edits,
            json,
        } => {
            let (asset, notes) = open_edited(&document, &edits, &limits)?;
            if output.exists()
                && std::fs::canonicalize(&output).ok() == std::fs::canonicalize(&document).ok()
            {
                anyhow::bail!(
                    "{} is the document being edited; write the edit to a new file",
                    output.display()
                );
            }
            let written = asset
                .save(&output)
                .with_context(|| format!("failed to write {}", output.display()))?;
            if json {
                return crate::write_json_report(&serde_json::json!({
                    "output": output,
                    "written": written,
                    "notes": notes,
                }));
            }
            for note in &notes {
                println!("{}: {note}", document.display());
            }
            println!("wrote {}", output.display());
            Ok(())
        }
        Command::Extract {
            document,
            id,
            output,
            fit,
            png,
            edits,
            json,
        } => {
            let (asset, mut notes) = open_edited(&document, &edits, &limits)?;
            let part = layered::extract(&asset, &id, fit, &limits)?;
            std::fs::write(&output, &part.svg)
                .with_context(|| format!("failed to write {}", output.display()))?;
            if let Some(png_path) = &png {
                let [_, _, w, h] = part.view_box;
                let bytes = layered::render_png(
                    &part.svg,
                    w.round().max(1.0) as u32,
                    h.round().max(1.0) as u32,
                    &limits,
                )?;
                std::fs::write(png_path, bytes)
                    .with_context(|| format!("failed to write {}", png_path.display()))?;
            }
            notes.extend(part.notes.iter().cloned());
            if json {
                return crate::write_json_report(&serde_json::json!({
                    "output": output,
                    "png": png,
                    "part": part,
                    "notes": notes,
                }));
            }
            println!(
                "wrote {} ({id} on its own, {} × {})",
                output.display(),
                part.view_box[2],
                part.view_box[3]
            );
            print_pictures(
                &output.display().to_string(),
                part.fully_vectorized,
                &part.picture_layers,
                &notes,
            );
            Ok(())
        }
        Command::Export {
            document,
            output,
            format,
            scale,
            edits,
            json,
        } => {
            let (asset, applied) = open_edited(&document, &edits, &limits)?;
            let format = format.as_deref().and_then(ExportFormat::from_name);
            let mut report = layered::export(&asset, &output, format, scale, &limits)?;
            report.notes.splice(0..0, applied);
            if json {
                return crate::write_json_report(&report);
            }
            println!("wrote {}", output.display());
            if let Some(office) = &report.office {
                println!(
                    "{}: rebuilt {} text box(es), {} shape(s), {} picture(s)",
                    output.display(),
                    office.text_boxes,
                    office.shapes,
                    office.images
                );
            }
            print_pictures(
                &output.display().to_string(),
                report.fully_vectorized,
                &report.picture_layers,
                &report.notes,
            );
            Ok(())
        }
        Command::Import {
            source,
            output,
            adapter,
            max_layers,
            page,
            json,
        } => import(&source, &output, &adapter, max_layers, page, json, &limits),
        Command::Evaluate {
            document,
            reference,
            editing_seconds,
            output,
        } => {
            let asset = open(&document, &limits)?;
            let reference = reference
                .as_deref()
                .map(|path| open(path, &limits))
                .transpose()?;
            let evaluation =
                layered::evaluate(&asset, reference.as_ref(), editing_seconds, &limits)?;
            if let Some(path) = output {
                std::fs::write(&path, serde_json::to_string_pretty(&evaluation)? + "\n")
                    .with_context(|| format!("failed to write {}", path.display()))?;
            }
            crate::write_json_report(&evaluation)
        }
    }
}

fn import(
    source: &Path,
    output: &Path,
    adapter: &str,
    max_layers: usize,
    page: usize,
    json: bool,
    limits: &Limits,
) -> anyhow::Result<()> {
    let bytes =
        layered::read_bounded(source, limits.max_asset_bytes).map_err(|e| anyhow::anyhow!(e))?;
    let extension = source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let source_href = format!(
        "source.{}",
        if extension.is_empty() {
            "bin"
        } else {
            &extension
        }
    );
    let is_picture =
        bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.starts_with(&[0xff, 0xd8, 0xff]);
    let is_svg = extension == "svg"
        || String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).contains("<svg");
    let mut notes = Vec::new();
    let mut issues = Vec::new();
    let asset = if is_picture {
        match adapter {
            "fake" => {
                let request = DecomposeRequest {
                    source_href: source_href.clone(),
                    max_layers,
                    prompt: None,
                };
                let proposal = propose(&FakeAdapter, &bytes, &request, limits);
                if let Some(error) = proposal.error {
                    anyhow::bail!("{error}");
                }
                issues = proposal.validation.issues.clone();
                let Some(asset) = proposal.asset.filter(|_| proposal.validation.ok()) else {
                    for issue in &issues {
                        eprintln!("{}: {issue}", source.display());
                    }
                    anyhow::bail!("the fake adapter's layers are not valid");
                };
                notes.extend(asset.document.inference.notes.iter().cloned());
                asset
            }
            _ => {
                notes.push(
                    "one picture with no structure; --adapter fake splits it by colour, a model adapter infers parts".into(),
                );
                layered::import_flat(&bytes, &source_href)?
            }
        }
    } else {
        if adapter != "none" {
            anyhow::bail!(
                "--adapter applies to PNG and JPEG pictures; an SVG or document is imported with its own structure"
            );
        }
        let (svg, kind, media_type) = if is_svg {
            (bytes.clone(), SourceKind::Svg, "image/svg+xml".to_string())
        } else {
            let folder = tempfile::tempdir()?;
            let pages = folder.path().join("pages");
            let report = document_svg::convert_path(
                source,
                &pages,
                &document_svg::ConvertOptions::default(),
            )
            .with_context(|| format!("failed to convert {}", source.display()))?;
            let entry = report
                .pages
                .iter()
                .find(|p| p.number == page)
                .with_context(|| format!("{} has no page {page}", source.display()))?;
            let path = {
                let p = PathBuf::from(&entry.svg);
                if p.is_absolute() { p } else { pages.join(p) }
            };
            let svg = std::fs::read(&path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            notes.push(format!(
                "page {page} was drawn by the {:?} converter first",
                report.source_format
            ));
            (
                svg,
                SourceKind::Document,
                format!("application/{extension}"),
            )
        };
        let (asset, more) = layered::import_svg(
            &svg,
            layered::ImportSource {
                href: source_href.clone(),
                bytes: &bytes,
                media_type,
                kind,
            },
        )
        .with_context(|| format!("failed to import {}", source.display()))?;
        notes.extend(more);
        asset
    };
    std::fs::create_dir_all(output)
        .with_context(|| format!("failed to create {}", output.display()))?;
    let path = output.join("layers.json");
    let written = asset
        .save(&path)
        .with_context(|| format!("failed to write {}", path.display()))?;
    let review = layered::review(&asset, DEFAULT_REVIEW_THRESHOLD);
    if json {
        return crate::write_json_report(&serde_json::json!({
            "document": path,
            "written": written,
            "structure": asset.document.structure,
            "layers": asset.document.walk().len(),
            "issues": issues,
            "review": review,
            "notes": notes,
        }));
    }
    for issue in issues.iter().filter(|i| i.severity == Severity::Warning) {
        println!("{}: {issue}", path.display());
    }
    println!(
        "wrote {} ({} layer(s), {} structure)",
        path.display(),
        asset.document.walk().len(),
        asset.document.structure.name()
    );
    for note in &notes {
        println!("{}: note: {note}", path.display());
    }
    Ok(())
}
