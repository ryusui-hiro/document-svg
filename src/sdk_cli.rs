//! `docsvg manifest` and `docsvg annotate`: the command line of
//! `document_svg::sdk`.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::Parser;
use document_svg::sdk::{
    self, AnnotationSet, CoordinateSpace, DocumentManifest, ElementIndex, ExportFormat,
    HitTestOptions, IndexOptions, OverlayOptions, ResolutionStatus, Viewport,
};

use super::ConvertArgs;

#[derive(Debug, Parser)]
#[command(
    name = "docsvg manifest",
    about = "Convert a file and describe it for anchoring annotations: a manifest (source hash, converter and options, page sizes and coordinate matrices, warnings, which source references exist) and an element index per page",
    after_help = "Examples:\n  docsvg manifest report.pdf\n  docsvg manifest report.pdf --output anchors/report\n\nWith --output the folder receives manifest.json, page-NNNN.svg and\npage-NNNN.elements.json, all drawn from the same page model, so element\nids match the SVG. Without it the manifest is printed.\nText boxes are estimated from font sizes and marked approximate."
)]
pub struct ManifestCli {
    /// Source document, diagram, image, data, or SVG file.
    input: PathBuf,

    /// Empty or new folder for manifest.json, the pages and their element indexes.
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Document id to record. Default: doc- and the start of the source hash.
    #[arg(long, value_name = "ID")]
    document_id: Option<String>,

    /// Most elements indexed per page.
    #[arg(long, value_name = "N", default_value_t = 200_000)]
    max_elements: usize,

    /// Print the element indexes too (without --output).
    #[arg(long)]
    elements: bool,

    #[command(flatten)]
    convert: ConvertArgs,
}

pub fn manifest(cli: ManifestCli) -> anyhow::Result<()> {
    let options = cli.convert.options();
    let document = sdk::index_path(
        &cli.input,
        &options,
        IndexOptions {
            document_id: cli.document_id,
            include_svg: cli.output.is_some(),
            max_elements_per_page: cli.max_elements.max(1),
        },
    )
    .with_context(|| format!("failed to index {}", cli.input.display()))?;
    match &cli.output {
        Some(output) => {
            let written = sdk::manifest::write_indexed(&document, output)
                .with_context(|| format!("failed to write {}", output.display()))?;
            println!(
                "indexed {} page(s), {} element(s) of {} into {} ({} files)",
                document.manifest.page_count,
                document.manifest.source_locators.elements_total,
                document.manifest.source_name,
                output.display(),
                written.len()
            );
            if !document.manifest.source_locators.available {
                eprintln!(
                    "no source references: {}",
                    document.manifest.source_locators.notes
                );
            }
        }
        None if cli.elements => print_json(&serde_json::json!({
            "manifest": document.manifest,
            "elements": document.indexes(),
        }))?,
        None => print_json(&document.manifest)?,
    }
    Ok(())
}

#[derive(Debug, Parser)]
#[command(
    name = "docsvg annotate",
    about = "Check, resolve, draw and export annotations made on a document's manifest, without any model",
    after_help = "Examples:\n  docsvg annotate validate notes.json --manifest anchors/report/manifest.json\n  docsvg annotate resolve notes.json --manifest anchors/report/manifest.json --json\n  docsvg annotate hit-test --manifest anchors/report/manifest.json --page page-0001 --x 120 --y 80\n  docsvg annotate overlay notes.json --manifest anchors/report/manifest.json --page page-0001 --output overlay.svg\n  docsvg annotate reanchor notes.json --from old/manifest.json --to new/manifest.json --output moved.json\n  docsvg annotate export notes.json --manifest anchors/report/manifest.json --format w3c --output notes.w3c.json\n\nThe element indexes are read from beside the manifest (docsvg manifest --output).\nExit status 0 means valid or everything resolved, 1 means errors or unresolved\nannotations, 2 means a file could not be read."
)]
pub struct AnnotateCli {
    #[command(subcommand)]
    command: AnnotateCommand,
}

#[derive(Debug, clap::Subcommand)]
enum AnnotateCommand {
    /// Check a sidecar against the schema and, with --manifest, against the document.
    Validate {
        sidecar: PathBuf,
        #[arg(long)]
        manifest: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Find each annotation on its page: its box in page points and its elements.
    Resolve {
        sidecar: PathBuf,
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// List the elements under a point, topmost first.
    HitTest {
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long)]
        page: String,
        #[arg(long)]
        x: f64,
        #[arg(long)]
        y: f64,
        /// Coordinate space of x and y.
        #[arg(long, default_value = "page-pt",
              value_parser = ["page-pt", "normalized", "svg-user", "pixel", "source"])]
        space: String,
        /// For pixel coordinates: the CSS size of the rendered page and the
        /// device pixel ratio, as WIDTHxHEIGHT or WIDTHxHEIGHT@RATIO.
        #[arg(long, value_name = "WxH[@DPR]")]
        viewport: Option<String>,
        /// Also list groups.
        #[arg(long)]
        groups: bool,
        #[arg(long)]
        json: bool,
    },
    /// Draw the annotations of one page as an SVG overlay.
    Overlay {
        sidecar: PathBuf,
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long)]
        page: String,
        #[arg(short, long)]
        output: PathBuf,
        /// Put the page itself under the overlay (embedded unchanged).
        #[arg(long)]
        compose: bool,
        /// Leave labels out.
        #[arg(long)]
        no_labels: bool,
    },
    /// Carry annotations made on one revision to another: resolved, orphaned or ambiguous.
    Reanchor {
        sidecar: PathBuf,
        /// Manifest of the revision the annotations were made on.
        #[arg(long)]
        from: PathBuf,
        /// Manifest of the new revision.
        #[arg(long)]
        to: PathBuf,
        /// Write the re-anchored sidecar here (resolved annotations moved,
        /// the others kept as they were for a person to place).
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Add a model's or rule's proposals to a sidecar without overwriting what a person made or decided.
    Merge {
        sidecar: PathBuf,
        /// A sidecar or a JSON array of proposed annotations.
        #[arg(long)]
        candidates: PathBuf,
        /// The sidecar revision the proposals were made against. Default: the current one.
        #[arg(long)]
        expected_revision: Option<u64>,
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Export as JSON Lines, W3C Web Annotation, COCO or YOLO.
    Export {
        sidecar: PathBuf,
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(ExportFormat::NAMES))]
        format: String,
        /// File, or for yolo a folder.
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Experimental: the layers and timed captions of SVG that moves or plays sound, and what a still loses.
    Media {
        svg: PathBuf,
        /// With --end: resolve this time range, in seconds.
        #[arg(long, requires = "end")]
        start: Option<f64>,
        #[arg(long, requires = "start")]
        end: Option<f64>,
        /// Resolve a layer: image, language, motion or audio.
        #[arg(long, conflicts_with = "start")]
        layer: Option<String>,
        /// Element ids to measure at the start and end of the range.
        #[arg(long = "id", value_name = "ID")]
        ids: Vec<String>,
    },
    /// Measure anchoring on the repository's fixtures: explicit-id accuracy,
    /// coordinate round trips, re-anchoring, unintended edits.
    Bench {
        /// The fixture folder. Default: tests/fixtures/sdk.
        fixtures: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

pub fn annotate(cli: AnnotateCli) -> anyhow::Result<()> {
    match cli.command {
        AnnotateCommand::Validate {
            sidecar,
            manifest,
            json,
        } => {
            let value = read_json(&sidecar)?;
            let (manifest, indexes) = match &manifest {
                Some(path) => {
                    let (manifest, indexes) = read_manifest(path)?;
                    (Some(manifest), indexes)
                }
                None => (None, Vec::new()),
            };
            let report = sdk::validate(&value, manifest.as_ref(), &indexes);
            if json {
                print_json(&report)?;
            } else {
                for issue in &report.issues {
                    println!(
                        "{}: {}{}: {}",
                        match issue.severity {
                            sdk::annotation::Severity::Error => "error",
                            sdk::annotation::Severity::Warning => "warning",
                        },
                        issue.path,
                        issue
                            .annotation_id
                            .as_deref()
                            .map(|id| format!(" ({id})"))
                            .unwrap_or_default(),
                        issue.message
                    );
                }
                println!(
                    "{} annotation(s): {} error(s), {} warning(s)",
                    report.annotations, report.errors, report.warnings
                );
            }
            if !report.valid {
                std::process::exit(1);
            }
        }
        AnnotateCommand::Resolve {
            sidecar,
            manifest,
            json,
        } => {
            let set = read_set(&sidecar)?;
            let (manifest, indexes) = read_manifest(&manifest)?;
            let resolutions = sdk::resolve_all(&set, &manifest, &indexes);
            if json {
                print_json(&resolutions)?;
            } else {
                for resolution in &resolutions {
                    println!(
                        "{} {:?} on {}{}{}",
                        resolution.annotation_id,
                        resolution.status,
                        resolution.page_id,
                        resolution
                            .bbox
                            .map(|b| format!(
                                " at {:.1},{:.1} {:.1}x{:.1} pt",
                                b.x, b.y, b.width, b.height
                            ))
                            .unwrap_or_default(),
                        if resolution.element_ids.is_empty() {
                            String::new()
                        } else {
                            format!(" [{}]", resolution.element_ids.join(", "))
                        }
                    );
                    for note in &resolution.notes {
                        println!("  {note}");
                    }
                }
            }
            if resolutions
                .iter()
                .any(|resolution| resolution.status != ResolutionStatus::Resolved)
            {
                std::process::exit(1);
            }
        }
        AnnotateCommand::HitTest {
            manifest,
            page,
            x,
            y,
            space,
            viewport,
            groups,
            json,
        } => {
            let (manifest, indexes) = read_manifest(&manifest)?;
            let page_manifest = manifest
                .page(&page)
                .with_context(|| format!("the document has no page {page}"))?;
            let index = indexes
                .iter()
                .find(|index| index.page_id == page)
                .with_context(|| format!("no element index for {page} beside the manifest"))?;
            let space: CoordinateSpace = serde_json::from_value(serde_json::json!(space))?;
            let viewport = viewport.as_deref().map(parse_viewport).transpose()?;
            let matrix = sdk::space_to_page(page_manifest, space, viewport.as_ref())
                .map_err(anyhow::Error::msg)?;
            let at = sdk::geometry::apply(matrix, [x, y]);
            let hits = sdk::hit_test(
                index,
                at,
                &HitTestOptions {
                    include_groups: groups,
                    ..HitTestOptions::default()
                },
            );
            if json {
                print_json(&serde_json::json!({"page": page, "point": at, "hits": hits}))?;
            } else {
                println!(
                    "{} element(s) at {:.2}, {:.2} pt on {page}",
                    hits.len(),
                    at[0],
                    at[1]
                );
                for hit in &hits {
                    println!(
                        "  {} ({:?}, {}){}{}",
                        hit.element_id,
                        hit.node_type,
                        hit.role,
                        hit.source_id
                            .as_deref()
                            .map(|id| format!(" source {id}"))
                            .unwrap_or_default(),
                        hit.text
                            .as_deref()
                            .map(|text| format!(" {text:?}"))
                            .unwrap_or_default()
                    );
                }
            }
        }
        AnnotateCommand::Overlay {
            sidecar,
            manifest: manifest_path,
            page,
            output,
            compose,
            no_labels,
        } => {
            let set = read_set(&sidecar)?;
            let (manifest, indexes) = read_manifest(&manifest_path)?;
            let page_manifest = manifest
                .page(&page)
                .with_context(|| format!("the document has no page {page}"))?;
            let resolutions = sdk::resolve_all(&set, &manifest, &indexes);
            let annotations: Vec<_> = set.annotations.iter().collect();
            let options = OverlayOptions {
                labels: !no_labels,
                ..OverlayOptions::default()
            };
            let svg = if compose {
                let page_path = sibling(&manifest_path, &page_manifest.svg)?;
                let page_svg = std::fs::read(&page_path)
                    .with_context(|| format!("failed to read {}", page_path.display()))?;
                sdk::compose(
                    page_manifest,
                    &page_svg,
                    &annotations,
                    &resolutions,
                    &options,
                )
            } else {
                sdk::render_overlay(page_manifest, &annotations, &resolutions, &options)
            };
            std::fs::write(&output, svg)
                .with_context(|| format!("failed to write {}", output.display()))?;
            let drawn = resolutions
                .iter()
                .filter(|r| r.page_id == page && r.status == ResolutionStatus::Resolved)
                .count();
            let skipped = resolutions
                .iter()
                .filter(|r| r.page_id == page && r.status != ResolutionStatus::Resolved)
                .count();
            println!(
                "drew {drawn} annotation(s) on {page} into {}",
                output.display()
            );
            if skipped > 0 {
                eprintln!(
                    "{skipped} annotation(s) on {page} did not resolve and are not drawn; see docsvg annotate resolve"
                );
            }
        }
        AnnotateCommand::Reanchor {
            sidecar,
            from,
            to,
            output,
            json,
        } => {
            let set = read_set(&sidecar)?;
            let (old_manifest, old_indexes) = read_manifest(&from)?;
            let (new_manifest, new_indexes) = read_manifest(&to)?;
            let results = sdk::reanchor_all(
                &set,
                (&old_manifest, &old_indexes),
                (&new_manifest, &new_indexes),
            );
            if let Some(output) = &output {
                let mut moved = set.clone();
                moved.document_id = new_manifest.document_id.clone();
                moved.source_sha256 = Some(new_manifest.source_sha256.clone());
                moved.rendition_id = Some(new_manifest.rendition_id.clone());
                moved.revision += 1;
                for (annotation, result) in moved.annotations.iter_mut().zip(&results) {
                    if let Some(updated) = &result.annotation {
                        *annotation = updated.clone();
                        annotation.revision += 1;
                    }
                }
                write_json(output, &moved)?;
            }
            if json {
                print_json(&results)?;
            } else {
                for result in &results {
                    println!(
                        "{} {:?} by {}",
                        result.annotation_id, result.status, result.method
                    );
                    for note in &result.notes {
                        println!("  {note}");
                    }
                    for candidate in &result.candidates {
                        println!(
                            "  candidate on {}: {}",
                            candidate.page_id,
                            candidate.element_ids.join(", ")
                        );
                    }
                }
            }
            if results
                .iter()
                .any(|result| result.status != ResolutionStatus::Resolved)
            {
                std::process::exit(1);
            }
        }
        AnnotateCommand::Merge {
            sidecar,
            candidates,
            expected_revision,
            output,
        } => {
            let mut set = read_set(&sidecar)?;
            let value = read_json(&candidates)?;
            let proposals: Vec<sdk::Annotation> = match value.get("annotations") {
                Some(list) => serde_json::from_value(list.clone()),
                None => serde_json::from_value(value),
            }
            .with_context(|| format!("{} holds no annotations", candidates.display()))?;
            let expected = expected_revision.unwrap_or(set.revision);
            let report =
                sdk::merge_candidates(&mut set, proposals, expected).map_err(anyhow::Error::msg)?;
            write_json(&output, &set)?;
            print_json(&report)?;
        }
        AnnotateCommand::Export {
            sidecar,
            manifest,
            format,
            output,
        } => {
            let set = read_set(&sidecar)?;
            let (manifest, indexes) = read_manifest(&manifest)?;
            let resolutions = sdk::resolve_all(&set, &manifest, &indexes);
            let format = ExportFormat::from_name(&format).expect("the parser accepts known names");
            let export = sdk::export(&set, &manifest, &resolutions, format);
            if format == ExportFormat::Yolo {
                std::fs::create_dir_all(&output)?;
                for (name, content) in &export.files {
                    std::fs::write(output.join(name), content)?;
                }
            } else {
                std::fs::write(&output, &export.content)
                    .with_context(|| format!("failed to write {}", output.display()))?;
            }
            println!(
                "exported {} annotation(s) as {} to {}",
                set.annotations.len(),
                export.format,
                output.display()
            );
            for warning in &export.warnings {
                eprintln!("warning: {warning}");
            }
        }
        AnnotateCommand::Media {
            svg,
            start,
            end,
            layer,
            ids,
        } => {
            let bytes =
                std::fs::read(&svg).with_context(|| format!("failed to read {}", svg.display()))?;
            let bytes = if document_svg::svgz::is_compressed(&bytes) {
                document_svg::svgz::decompress(&bytes, 256 * 1024 * 1024)?
            } else {
                bytes
            };
            let text = String::from_utf8_lossy(&bytes);
            let selector = match (start, end, layer) {
                (Some(start), Some(end), _) => {
                    Some(sdk::Selector::TimeRange(sdk::selector::TimeRangeSelector {
                        start,
                        end,
                    }))
                }
                (_, _, Some(layer)) => Some(sdk::Selector::Layer(sdk::selector::LayerSelector {
                    layer,
                    id: None,
                })),
                _ => None,
            };
            match selector {
                Some(selector) => print_json(&sdk::media::resolve_time(&text, &selector, &ids))?,
                None => print_json(&sdk::media::layer_manifest(&text))?,
            }
        }
        AnnotateCommand::Bench { fixtures, json } => {
            let fixtures = fixtures.unwrap_or_else(|| PathBuf::from("tests/fixtures/sdk"));
            let report = sdk::bench::run(&fixtures)
                .with_context(|| format!("failed to run the fixtures in {}", fixtures.display()))?;
            if json {
                print_json(&report)?;
            } else {
                print!("{}", report.to_markdown());
            }
            if !report.passed() {
                std::process::exit(1);
            }
        }
    }
    Ok(())
}

fn parse_viewport(text: &str) -> anyhow::Result<Viewport> {
    let (size, ratio) = match text.split_once('@') {
        Some((size, ratio)) => (
            size,
            ratio
                .parse::<f64>()
                .context("the device pixel ratio is a number")?,
        ),
        None => (text, 1.0),
    };
    let (width, height) = size
        .split_once(['x', 'X'])
        .context("the viewport is WIDTHxHEIGHT")?;
    Ok(Viewport {
        width: width.parse().context("the viewport width is a number")?,
        height: height.parse().context("the viewport height is a number")?,
        device_pixel_ratio: ratio,
    })
}

fn sibling(manifest: &Path, name: &str) -> anyhow::Result<PathBuf> {
    if name.contains(['/', '\\']) || name.starts_with('.') {
        bail!("{name} is not a plain file name");
    }
    Ok(manifest.parent().unwrap_or(Path::new(".")).join(name))
}

fn read_json(path: &Path) -> anyhow::Result<serde_json::Value> {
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

fn read_manifest(path: &Path) -> anyhow::Result<(DocumentManifest, Vec<ElementIndex>)> {
    sdk::manifest::read_indexed(path).with_context(|| format!("failed to read {}", path.display()))
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> anyhow::Result<()> {
    let mut json = serde_json::to_vec_pretty(value)?;
    json.push(b'\n');
    std::fs::write(path, json).with_context(|| format!("failed to write {}", path.display()))
}

fn print_json(value: &impl serde::Serialize) -> anyhow::Result<()> {
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, value)?;
    stdout.write_all(b"\n")?;
    Ok(())
}
