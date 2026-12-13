//! `docsvg annotate import-remarks`: the command line of
//! `document_svg::sdk::remarks`.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, bail};
use document_svg::motion::video::{self, ReadRecord};
use document_svg::sdk::remarks::{
    self, FrameEntry, FrameList, ImportOptions, ImportReport, PageImage, RecordingFrame,
    RemarkCandidates,
};
use document_svg::sdk::{self, AnnotationSet, IndexOptions};
use sha2::{Digest, Sha256};

use super::ConvertArgs;

/// Largest JSON file read.
const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
/// Largest frame or page picture read.
const MAX_PICTURE_BYTES: u64 = 64 * 1024 * 1024;
/// Most frames read from one list.
const MAX_FRAMES: usize = 10_000;

#[derive(Debug, clap::Args)]
pub struct ImportRemarksArgs {
    /// The model's remark candidates (schemas/1.0/meeting-remarks.schema.json).
    #[arg(required_unless_present = "schema")]
    remarks: Option<PathBuf>,

    /// The recording's frames: a JSON list (document-svg/recording-frames) of PNG or JPEG files with their seconds, or a read.json of docsvg motion read.
    #[arg(long, value_name = "FILE", required_unless_present = "schema")]
    frames: Option<PathBuf>,

    /// The manifest of the revision to annotate (docsvg manifest --output); the element indexes and page SVGs are read from beside it.
    #[arg(long, conflicts_with = "input")]
    manifest: Option<PathBuf>,

    /// Or the document itself, indexed in memory.
    #[arg(long)]
    input: Option<PathBuf>,

    /// Document id to index --input under. Default: the one the remarks name, or doc- and the start of the source hash.
    #[arg(long, value_name = "ID", requires = "input")]
    document_id: Option<String>,

    /// A folder of page pictures named after the pages (page-0001.png ...) to compare the frames with, in place of drawing the page SVGs.
    #[arg(long, value_name = "DIR")]
    page_images: Option<PathBuf>,

    /// The recording itself, only to check its SHA-256 against the remarks; it is read here and never written anywhere.
    #[arg(long, value_name = "FILE")]
    recording: Option<PathBuf>,

    /// Least score (0..1] for a frame to show a page.
    #[arg(long, value_name = "0..1", default_value_t = remarks::DEFAULT_MIN_SCORE)]
    min_score: f64,

    /// Least lead [0..1) of the best page over every other; closer pages are ambiguous.
    #[arg(long, value_name = "0..1", default_value_t = remarks::DEFAULT_MIN_MARGIN)]
    min_margin: f64,

    /// Frames this many seconds before or after a remark count for it too.
    #[arg(long, value_name = "SECONDS", default_value_t = 0.0)]
    slack: f64,

    /// Write the annotations (all needs_review) here as a new sidecar.
    #[arg(short, long, value_name = "FILE", conflicts_with = "into")]
    output: Option<PathBuf>,

    /// Or add them to this sidecar of the same revision, keeping what a person made or decided.
    #[arg(long, value_name = "FILE")]
    into: Option<PathBuf>,

    /// Write the report here as JSON.
    #[arg(long, value_name = "FILE")]
    report: Option<PathBuf>,

    /// Print the report as JSON.
    #[arg(long)]
    json: bool,

    /// A session to queue the annotations in (docsvg session open); see --commands.
    #[arg(long, value_name = "FILE", requires = "commands")]
    session: Option<PathBuf>,

    /// Write propose commands for --session as a JSON array, for docsvg session replay.
    #[arg(long, value_name = "FILE", requires = "session")]
    commands: Option<PathBuf>,

    /// Write one SVG per annotated page into this folder: the page with the annotations over it, marked unconfirmed.
    #[arg(long, value_name = "DIR")]
    overlay: Option<PathBuf>,

    /// Print the JSON Schema of remark candidates (for Structured Outputs) and stop.
    #[arg(long)]
    schema: bool,

    #[command(flatten)]
    convert: ConvertArgs,
}

pub fn import_remarks(args: ImportRemarksArgs) -> anyhow::Result<()> {
    if args.schema {
        print!("{}", remarks::CANDIDATES_SCHEMA);
        return Ok(());
    }
    let (Some(remarks_path), Some(frames_path)) = (&args.remarks, &args.frames) else {
        bail!("give the remark candidates and --frames");
    };
    let candidates: RemarkCandidates =
        serde_json::from_slice(&read_limited(remarks_path, MAX_JSON_BYTES)?).with_context(
            || {
                format!(
                    "{} is not {} JSON (docsvg annotate import-remarks --schema prints the schema)",
                    remarks_path.display(),
                    remarks::CANDIDATES
                )
            },
        )?;
    let options = ImportOptions {
        min_score: args.min_score,
        min_margin: args.min_margin,
        slack_seconds: args.slack,
    };
    options.check().map_err(anyhow::Error::msg)?;
    if let Some(recording) = &args.recording {
        let actual = file_sha256(recording)?;
        if !actual.eq_ignore_ascii_case(&candidates.recording.sha256) {
            bail!(
                "{} has SHA-256 {actual}; the remarks are about recording {}",
                recording.display(),
                candidates.recording.sha256
            );
        }
    }
    let (recording_sha256, frames) = read_frames(frames_path)?;

    let (manifest, indexes, page_svgs) = match (&args.manifest, &args.input) {
        (Some(path), _) => {
            let (manifest, indexes) = sdk::manifest::read_indexed(path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            let folder = path.parent().unwrap_or(Path::new("."));
            let svgs: Vec<Option<Vec<u8>>> = manifest
                .pages
                .iter()
                .map(|page| {
                    plain_name(&page.svg)
                        .then(|| std::fs::read(folder.join(&page.svg)).ok())
                        .flatten()
                })
                .collect();
            (manifest, indexes, svgs)
        }
        (None, Some(input)) => {
            let document = sdk::index_path(
                input,
                &args.convert.options(),
                IndexOptions {
                    document_id: args
                        .document_id
                        .clone()
                        .or_else(|| candidates.document.document_id.clone()),
                    include_svg: true,
                    ..IndexOptions::default()
                },
            )
            .with_context(|| format!("failed to index {}", input.display()))?;
            let indexes = document.indexes();
            let svgs = document
                .pages
                .iter()
                .map(|page| page.svg.clone().map(String::into_bytes))
                .collect();
            (document.manifest, indexes, svgs)
        }
        (None, None) => bail!("give --manifest or --input"),
    };
    let pages = match &args.page_images {
        Some(folder) => manifest
            .pages
            .iter()
            .map(|page| {
                let path = folder.join(format!("{}.png", page.page_id));
                let bytes = read_limited(&path, MAX_PICTURE_BYTES)?;
                let image = document_svg::similarity::decode_reference(&bytes)
                    .map_err(anyhow::Error::msg)
                    .with_context(|| format!("failed to read {}", path.display()))?;
                Ok(PageImage {
                    page_id: page.page_id.clone(),
                    image,
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?,
        None => remarks::page_images(&manifest, &page_svgs).map_err(anyhow::Error::msg)?,
    };

    let report = remarks::import_remarks(
        &candidates,
        &manifest,
        &indexes,
        &pages,
        &frames,
        &recording_sha256,
        &options,
    );
    if let Some(path) = &args.report {
        write_json(path, &report)?;
    }
    if let Some(set) = &report.annotations {
        if let Some(path) = &args.output {
            write_json(path, set)?;
        }
        if let Some(path) = &args.into {
            let mut sidecar: AnnotationSet =
                serde_json::from_slice(&read_limited(path, MAX_JSON_BYTES)?)
                    .with_context(|| format!("{} is not an annotation sidecar", path.display()))?;
            let merged = remarks::merge_into(&mut sidecar, &report).map_err(anyhow::Error::msg)?;
            write_json(path, &sidecar)?;
            if !args.json {
                println!(
                    "{}: {} added, {} updated, {} kept, {} conflicting; revision {}",
                    path.display(),
                    merged.added.len(),
                    merged.updated.len(),
                    merged.kept.len(),
                    merged.conflicts.len(),
                    sidecar.revision
                );
            }
        }
        if let (Some(session), Some(path)) = (&args.session, &args.commands) {
            let session: sdk::DocumentSession =
                serde_json::from_slice(&read_limited(session, MAX_JSON_BYTES)?)
                    .with_context(|| format!("{} is not a session", session.display()))?;
            let commands =
                remarks::review_commands(&report, &session).map_err(anyhow::Error::msg)?;
            write_json(path, &commands)?;
        }
        if let Some(folder) = &args.overlay {
            write_overlays(folder, set, &manifest, &indexes, &page_svgs)?;
        }
    }
    if args.json {
        let mut stdout = std::io::stdout().lock();
        serde_json::to_writer_pretty(&mut stdout, &report)?;
        use std::io::Write;
        stdout.write_all(b"\n")?;
    } else {
        print_report(&report);
    }
    if !report.refused.is_empty() || !report.unplaced.is_empty() {
        std::process::exit(1);
    }
    Ok(())
}

fn write_overlays(
    folder: &Path,
    set: &AnnotationSet,
    manifest: &sdk::DocumentManifest,
    indexes: &[sdk::ElementIndex],
    page_svgs: &[Option<Vec<u8>>],
) -> anyhow::Result<()> {
    std::fs::create_dir_all(folder)
        .with_context(|| format!("failed to create {}", folder.display()))?;
    let resolutions = sdk::resolve_all(set, manifest, indexes);
    for (position, page) in manifest.pages.iter().enumerate() {
        let annotations: Vec<&sdk::Annotation> = set
            .annotations
            .iter()
            .filter(|annotation| annotation.target.page_id == page.page_id)
            .collect();
        if annotations.is_empty() {
            continue;
        }
        let options = sdk::OverlayOptions::default();
        let drawn = match page_svgs.get(position).and_then(Option::as_ref) {
            Some(svg) => sdk::compose(page, svg, &annotations, &resolutions, &options),
            None => sdk::render_overlay(page, &annotations, &resolutions, &options),
        };
        let path = folder.join(format!("{}.svg", page.page_id));
        std::fs::write(&path, drawn)
            .with_context(|| format!("failed to write {}", path.display()))?;
    }
    Ok(())
}

/// The frames of a frame list or of a `docsvg motion read` record, and the
/// SHA-256 of the recording they were taken from.
fn read_frames(path: &Path) -> anyhow::Result<(String, Vec<RecordingFrame>)> {
    let record_path = if path.is_dir() {
        path.join("read.json")
    } else {
        path.to_path_buf()
    };
    let folder = record_path.parent().unwrap_or(Path::new("."));
    let value: serde_json::Value =
        serde_json::from_slice(&read_limited(&record_path, MAX_JSON_BYTES)?)
            .with_context(|| format!("{} is not JSON", record_path.display()))?;
    let (recording, entries): (String, Vec<FrameEntry>) =
        match value.get("schema").and_then(serde_json::Value::as_str) {
            Some(remarks::FRAMES) => {
                let list: FrameList = serde_json::from_value(value).with_context(|| {
                    format!(
                        "{} is not a {} list",
                        record_path.display(),
                        remarks::FRAMES
                    )
                })?;
                (list.recording_sha256, list.frames)
            }
            Some(video::RECORD_SCHEMA) => {
                let record: ReadRecord = serde_json::from_value(value)
                    .with_context(|| format!("{} is not a read record", record_path.display()))?;
                (
                    record.source.asset_sha256.clone(),
                    record
                        .frames
                        .iter()
                        .map(|frame| FrameEntry {
                            seconds: frame.timestamp_seconds,
                            path: format!(
                                "frame-{:04}-{:.3}s.png",
                                frame.sequence, frame.timestamp_seconds
                            ),
                            sha256: Some(frame.sha256.clone()),
                            crop: None,
                        })
                        .collect(),
                )
            }
            _ => bail!(
                "{} is neither a {} list nor a {} record",
                record_path.display(),
                remarks::FRAMES,
                video::RECORD_SCHEMA
            ),
        };
    if entries.len() > MAX_FRAMES {
        bail!("{} frames; at most {MAX_FRAMES} are read", entries.len());
    }
    let mut frames = Vec::new();
    for FrameEntry {
        seconds,
        path: name,
        sha256,
        crop,
    } in entries
    {
        if !seconds.is_finite() || seconds < 0.0 {
            bail!("a frame at {seconds} s: seconds are 0 or more");
        }
        if !relative_inside(&name) {
            bail!("{name} is not a path inside the folder of the frame list");
        }
        let file = folder.join(&name);
        let bytes = read_limited(&file, MAX_PICTURE_BYTES)?;
        let actual = sdk::manifest::sha256_hex(&bytes);
        if let Some(expected) = sha256
            && !expected.eq_ignore_ascii_case(&actual)
        {
            bail!("{} has SHA-256 {actual}, not {expected}", file.display());
        }
        let image = document_svg::similarity::decode_reference(&bytes)
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("failed to read {}", file.display()))?;
        frames.push(RecordingFrame {
            seconds,
            image,
            sha256: actual,
            crop,
        });
    }
    Ok((recording, frames))
}

fn plain_name(name: &str) -> bool {
    !name.contains(['/', '\\']) && !name.starts_with('.')
}

/// A relative path that stays inside its folder.
fn relative_inside(name: &str) -> bool {
    let path = Path::new(name);
    !name.is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

fn file_sha256(path: &Path) -> anyhow::Result<String> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("failed to read {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file
            .read(&mut buffer)
            .with_context(|| format!("failed to read {}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn print_report(report: &ImportReport) {
    for problem in &report.refused {
        println!("refused: {problem}");
    }
    for frame in &report.frames {
        let best: Vec<String> = frame
            .scores
            .iter()
            .take(2)
            .map(|score| format!("{} {}", score.page_id, score.score))
            .collect();
        println!(
            "frame {} s: {}{}{}",
            frame.seconds,
            serde_json::to_value(frame.decision)
                .ok()
                .and_then(|value| value.as_str().map(str::to_string))
                .unwrap_or_default(),
            if frame.page_ids.is_empty() {
                String::new()
            } else {
                format!(" {}", frame.page_ids.join(", "))
            },
            if best.is_empty() {
                String::new()
            } else {
                format!(" ({})", best.join(", "))
            }
        );
    }
    for placed in &report.annotated {
        println!(
            "annotated {} on {} at {:?}{}",
            placed.remark_id,
            placed.page_id,
            placed.document_text,
            placed
                .flags
                .iter()
                .map(|flag| format!("; {}", flag.message))
                .collect::<String>()
        );
    }
    for entry in &report.unplaced {
        println!(
            "unplaced {} ({}): {}",
            entry.remark_id,
            serde_json::to_value(entry.reason)
                .ok()
                .and_then(|value| value.as_str().map(str::to_string))
                .unwrap_or_default(),
            entry.message
        );
    }
    let summary = &report.summary;
    println!(
        "{} of {} remark(s) annotated on {} ({} flagged), {} kept without a place; {} frame(s). Every annotation needs a person's review.",
        summary.annotated,
        summary.remarks,
        report.document.document_id,
        summary.flagged,
        summary.unplaced,
        summary.frames
    );
    println!("{}", remarks::MEANING);
}

fn read_limited(path: &Path, limit: u64) -> anyhow::Result<Vec<u8>> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("failed to read {}", path.display()))?;
    if metadata.len() > limit {
        bail!("{} is larger than {limit} bytes", path.display());
    }
    std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> anyhow::Result<()> {
    let mut json = serde_json::to_vec_pretty(value)?;
    json.push(b'\n');
    std::fs::write(path, json).with_context(|| format!("failed to write {}", path.display()))
}
