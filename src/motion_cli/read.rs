//! `docsvg motion read` and `docsvg motion findings`: an SVG that moves,
//! read as a video by a reader that runs in the app, and the reader's timed
//! findings saved as annotations.
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use document_svg::motion::video::{
    self, Findings, FrameRequest, ReadRecord, ReadRequest, VideoLimits, VideoSource,
};
use document_svg::motion::{Cancel, Limits};
use serde_json::{Value, json};

const RECORD: &str = "read.json";

fn read_limited(path: &Path, limit: usize) -> anyhow::Result<Vec<u8>> {
    let size = std::fs::metadata(path)
        .with_context(|| format!("failed to read {}", path.display()))?
        .len();
    if size > limit as u64 {
        bail!(
            "{} is {size} bytes; at most {limit} are read",
            path.display()
        );
    }
    std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))
}

/// The asset and motion as given, opened as a video.
pub(super) fn open(
    asset: &Path,
    motion: Option<&Path>,
    state: Option<&str>,
) -> anyhow::Result<VideoSource> {
    let limits = Limits::default();
    let svg = read_limited(asset, limits.max_asset_bytes)?;
    let recipe = motion
        .map(|path| read_limited(path, limits.max_motion_bytes))
        .transpose()?;
    VideoSource::open(&svg, recipe.as_deref(), state, &limits)
        .with_context(|| format!("failed to open {} as a video", asset.display()))
}

/// What `docsvg motion read` asks for.
pub(super) struct ReadArgs {
    pub metadata: bool,
    pub request: Option<PathBuf>,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub fps: Option<f64>,
    pub size: Option<String>,
    pub crop: Vec<f64>,
    pub no_audio: bool,
    pub video_id: Option<String>,
    pub output: Option<PathBuf>,
    pub json: bool,
}

fn request(args: &ReadArgs) -> anyhow::Result<(ReadRequest, Vec<String>)> {
    if let Some(path) = &args.request {
        let value: Value = serde_json::from_slice(&read_limited(path, 1024 * 1024)?)
            .with_context(|| format!("{} is not JSON", path.display()))?;
        return Ok(ReadRequest::from_value(&value)?);
    }
    let (Some(start), Some(end)) = (args.start, args.end) else {
        bail!(
            "give --start and --end (seconds; the end is not drawn), --request FILE or --metadata"
        );
    };
    let size = match &args.size {
        None => None,
        Some(text) if text.contains(['x', 'X']) => video::parse_size(&json!(text))?,
        Some(text) => video::parse_size(&json!({"width": text.trim().parse::<u64>()
            .context("--size is WIDTHxHEIGHT or WIDTH")?}))?,
    };
    let crop = match args.crop.as_slice() {
        [] => None,
        [x, y, w, h] => video::parse_crop(&json!([x, y, w, h]))?,
        _ => bail!("--crop is X,Y,WIDTH,HEIGHT in source pixels"),
    };
    let frames = match args.fps {
        Some(fps) => Some(FrameRequest { fps, size, crop }),
        None if size.is_some() || crop.is_some() => bail!("--size and --crop need --fps"),
        None => None,
    };
    Ok((
        ReadRequest {
            video_id: args.video_id.clone(),
            start_seconds: start,
            end_seconds: end,
            frames,
            audio: !args.no_audio,
        },
        Vec::new(),
    ))
}

pub(super) fn read(
    asset: &Path,
    motion: Option<&Path>,
    state: Option<&str>,
    args: ReadArgs,
) -> anyhow::Result<()> {
    let source = open(asset, motion, state)?;
    let limits = VideoLimits::default();
    let metadata = source.metadata(&limits);
    if args.metadata {
        if args.json {
            return crate::write_json_report(&metadata);
        }
        println!(
            "{}: video {} of {} s, {} × {} source pixels, {} fps ({}){}{}",
            asset.display(),
            metadata.video_id,
            metadata.duration_seconds,
            metadata.width,
            metadata.height,
            metadata.source_fps,
            metadata.timeline,
            if metadata.looping { ", loops" } else { "" },
            if metadata.has_audio {
                ", with sound"
            } else {
                ", no sound"
            }
        );
        for note in &metadata.notes {
            println!("{}: note: {note}", asset.display());
        }
        return Ok(());
    }
    let Some(output) = args.output.clone() else {
        bail!("give --output DIR for the frames, the WAV and {RECORD}");
    };
    let (request, ignored) = request(&args)?;
    // Refuse before drawing anything, so a refused read writes nothing.
    if output.try_exists()? && std::fs::read_dir(&output)?.next().transpose()?.is_some() {
        bail!(
            "{} is not empty; use a fresh output folder",
            output.display()
        );
    }
    let read = source.read(&request, &limits, &Cancel::new())?;
    std::fs::create_dir_all(&output)
        .with_context(|| format!("failed to create {}", output.display()))?;
    let mut files = Vec::new();
    for frame in &read.frames {
        let name = format!(
            "frame-{:04}-{:.3}s.png",
            frame.sequence, frame.timestamp_seconds
        );
        write_new(&output.join(&name), &frame.png)?;
        files.push(json!({"timestamp_seconds": frame.timestamp_seconds, "png": name}));
    }
    if let Some(wav) = &read.wav {
        write_new(&output.join("audio.wav"), wav)?;
    }
    let mut text = serde_json::to_vec_pretty(&read.record)?;
    text.push(b'\n');
    write_new(&output.join(RECORD), &text)?;
    if args.json {
        return crate::write_json_report(&json!({
            "output": output,
            "frames": files,
            "audio": read.wav.as_ref().map(|_| "audio.wav"),
            "ignored_fields": ignored,
            "record": read.record,
        }));
    }
    println!(
        "{}: {} frame(s) of [{}, {}) s{} into {}",
        asset.display(),
        read.frames.len(),
        request.start_seconds,
        request.end_seconds,
        if read.wav.is_some() {
            " and its sound"
        } else {
            ""
        },
        output.display()
    );
    for field in &ignored {
        println!("{}: note: {field} is not read", asset.display());
    }
    for note in &read.record.notes {
        println!("{}: note: {note}", asset.display());
    }
    Ok(())
}

fn write_new(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    std::fs::File::create_new(path)
        .and_then(|mut file| file.write_all(bytes))
        .with_context(|| format!("failed to write {}", path.display()))
}

fn read_record(path: &Path) -> anyhow::Result<ReadRecord> {
    let path = if path.is_dir() {
        path.join(RECORD)
    } else {
        path.to_path_buf()
    };
    let bytes = read_limited(&path, 16 * 1024 * 1024)?;
    let record: ReadRecord = serde_json::from_slice(&bytes)
        .with_context(|| format!("{} is not a read record", path.display()))?;
    if record.schema != video::RECORD_SCHEMA {
        bail!(
            "{} is not a {} record",
            path.display(),
            video::RECORD_SCHEMA
        );
    }
    Ok(record)
}

pub(super) fn findings(
    asset: &Path,
    motion: Option<&Path>,
    state: Option<&str>,
    findings: &Path,
    reads: &[PathBuf],
    output: Option<&Path>,
    into: Option<&Path>,
) -> anyhow::Result<()> {
    let source = open(asset, motion, state)?;
    let given: Findings = serde_json::from_slice(&read_limited(findings, 4 * 1024 * 1024)?)
        .with_context(|| format!("{} is not {}", findings.display(), video::FINDINGS_SCHEMA))?;
    let records = reads
        .iter()
        .map(|path| read_record(path))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let report = video::annotate_findings(&source, &given, &records);
    let mut merged = None;
    if report.status != "stale" {
        if let (Some(path), Some(set)) = (output, &report.annotations) {
            let mut text = serde_json::to_vec_pretty(set)?;
            text.push(b'\n');
            write_new(path, &text)?;
        }
        if let Some(path) = into {
            let mut sidecar: document_svg::sdk::AnnotationSet =
                serde_json::from_slice(&read_limited(path, 64 * 1024 * 1024)?)
                    .with_context(|| format!("{} is not an annotation set", path.display()))?;
            merged = Some(video::merge_into(&mut sidecar, &source, &report)?);
            let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
            let mut temp = tempfile::NamedTempFile::new_in(folder.unwrap_or(Path::new(".")))?;
            serde_json::to_writer_pretty(temp.as_file_mut(), &sidecar)?;
            temp.write_all(b"\n")?;
            temp.persist(path)
                .with_context(|| format!("failed to write {}", path.display()))?;
        }
    }
    crate::write_json_report(&json!({"report": report, "merged": merged}))?;
    if report.status == "stale" {
        std::process::exit(1);
    }
    Ok(())
}
