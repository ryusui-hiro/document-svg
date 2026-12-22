//! `docsvg motion`: validate, sample, draw and export editable motion for a
//! still SVG asset.

mod fit;
mod read;
mod review;

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::{Args, Parser, Subcommand};
use document_svg::motion::{
    self, Cancel, Edits, FrameOptions, Limits, Motion, Severity,
    adapter::{FakeAdapter, MotionRequest, propose},
};

#[derive(Debug, Parser)]
#[command(
    name = "docsvg motion",
    about = "Editable motion for a still SVG: bind element ids to translate, rotate, scale and opacity keyframes, check it against the asset, draw frames and export animated SVG or Lottie",
    after_help = "Examples:\n  docsvg motion validate logo.svg logo.motion.json\n  docsvg motion frames logo.svg logo.motion.json --output frames --state idle\n  docsvg motion frames caption.svg caption.motion.json --output review --at 0.4001,0.4002 --index\n  docsvg motion export logo.svg logo.motion.json --output logo-animated.svg\n  docsvg motion export logo.svg logo.motion.json --output logo.json --format lottie\n  docsvg motion export caption.svg caption.motion.json --output out.svg --text name=\"佐藤 太郎\" --recolor \"#14213d=#7b1e3c\"\n  docsvg motion schema > motion-1.0.schema.json\n  docsvg motion schema --frame-index > motion-frame-index-1.0.schema.json\n  docsvg motion read logo.svg logo.motion.json --metadata\n  docsvg motion read logo.svg logo.motion.json --start 0.5 --end 1.5 --fps 4 --size 768x432 --output read-1\n  docsvg motion read scene.svg --start 1 --end 3 --fps 2 --crop 0,0,160,90 --output read-2\n\nThe asset's scripts and event handlers are never run; app states change on\nevents the host passes in. Exports list what they leave out or draw as a still."
)]
pub struct MotionCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Check a motion against its asset: version, times, values, states and
    /// that every bound id is in the asset. Exit status 1 on errors.
    Validate {
        asset: PathBuf,
        motion: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Print where each bound element is at the given seconds, as JSON.
    Sample {
        motion: PathBuf,
        /// Seconds, such as 0,0.5,1.
        #[arg(long, value_delimiter = ',', required = true)]
        at: Vec<f64>,
        #[arg(long)]
        state: Option<String>,
    },
    /// Draw PNG frames, as frame-0001-0.000s.png, from the same animated SVG
    /// a browser plays.
    Frames {
        asset: PathBuf,
        motion: PathBuf,
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        /// The state to draw. Default: the initial state.
        #[arg(long)]
        state: Option<String>,
        /// Seconds to draw, such as 0,0.5,1. Default: every 1/fps to the end.
        #[arg(long, value_delimiter = ',')]
        at: Vec<f64>,
        /// Sample at this rate instead of the motion's fps. Not video PTS.
        #[arg(long, conflicts_with = "at")]
        fps: Option<f64>,
        /// Also write frames.index.json, with each frame's exact seconds,
        /// after all PNGs succeed. Use a fresh folder. Schema:
        /// `docsvg motion schema --frame-index`.
        #[arg(long)]
        index: bool,
        /// Frame width in pixels. Default: the asset's size.
        #[arg(long)]
        width: Option<u32>,
        #[command(flatten)]
        edits: EditArgs,
        #[arg(long)]
        json: bool,
    },
    /// Check a timed review against exact source and frame-index bytes.
    /// Intervals are [start,end) in index sample seconds, never video PTS.
    Review {
        asset: PathBuf,
        motion: PathBuf,
        index: PathBuf,
        /// Review JSON with observations, evidence and optional SVG IDs.
        #[arg(required_unless_present = "template", conflicts_with = "template")]
        sidecar: Option<PathBuf>,
        /// Print an empty review pinned to this exact export, instead of checking.
        #[arg(long)]
        template: bool,
    },
    /// Answer a video reader's request without encoding a video: PNG frames
    /// every 1/fps seconds of [start, end) (the end is not drawn), drawn at
    /// their exact seconds as `frames --at` draws them, the interval's sound
    /// as audio.wav when the SVG plays sound as code, and read.json, a record
    /// of what was returned with the source hashes and render settings. With
    /// --metadata, print the length, size, rate and sound only. Requests over
    /// a limit are refused, never made smaller.
    Read {
        asset: PathBuf,
        /// A motion document for a still SVG. Without it, the SVG's own
        /// animation and sound are the video.
        motion: Option<PathBuf>,
        /// The motion state that is the video. Default: the initial state.
        #[arg(long)]
        state: Option<String>,
        /// Print duration_seconds, the size in source pixels, source_fps and
        /// has_audio, and draw nothing.
        #[arg(long, conflicts_with_all = ["request", "start", "end", "fps", "output"])]
        metadata: bool,
        /// A request as JSON, as a video_read_call carries it: start_seconds,
        /// end_seconds, frames {fps, size, crop}, audio, video_id.
        #[arg(long, value_name = "FILE", conflicts_with_all = ["start", "end", "fps", "size", "crop", "no_audio", "video_id"])]
        request: Option<PathBuf>,
        /// First second of the interval.
        #[arg(long)]
        start: Option<f64>,
        /// End of the interval, in seconds; not drawn.
        #[arg(long)]
        end: Option<f64>,
        /// Frames per second. Without it, no frames (sound only).
        #[arg(long)]
        fps: Option<f64>,
        /// Frame size, WIDTHxHEIGHT or WIDTH. A shape other than the crop's
        /// is filled by fitting the crop inside, never by stretching it.
        #[arg(long, value_name = "WxH")]
        size: Option<String>,
        /// A rectangle of source pixels from the top left: X,Y,WIDTH,HEIGHT.
        #[arg(
            long,
            value_name = "X,Y,W,H",
            value_delimiter = ',',
            allow_hyphen_values = true
        )]
        crop: Vec<f64>,
        /// Leave the sound out.
        #[arg(long)]
        no_audio: bool,
        /// Refuse the read unless this is the source's video_id.
        #[arg(long)]
        video_id: Option<String>,
        /// A new or empty folder for the frames, audio.wav and read.json.
        #[arg(short, long, value_name = "DIR")]
        output: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Save a model's timed findings about a read video as annotations
    /// (TimeRangeSelector, origin ai, needs review) citing the frames and
    /// sound it was shown. Findings of another revision are not applied
    /// (exit status 1); findings in which no returned frame or sound falls
    /// are dropped with the reason.
    Findings {
        asset: PathBuf,
        motion: Option<PathBuf>,
        #[arg(long)]
        state: Option<String>,
        /// The findings (document-svg/motion-video-findings 1.0).
        #[arg(long, value_name = "FILE")]
        findings: PathBuf,
        /// A read.json, or a folder holding one, of a read the model saw.
        /// Repeatable.
        #[arg(long = "read", value_name = "FILE|DIR")]
        reads: Vec<PathBuf>,
        /// Write the annotations to this new file.
        #[arg(short, long, value_name = "FILE", conflicts_with = "into")]
        output: Option<PathBuf>,
        /// Add the annotations to this sidecar of the same revision.
        #[arg(long, value_name = "SIDECAR")]
        into: Option<PathBuf>,
    },
    /// Bring the motion closer to a reference video with a model's keyframes,
    /// round by round: draw the asset at the seconds of the video's frames,
    /// measure how far the two are apart and give the worst seconds back.
    Fit {
        #[command(subcommand)]
        command: fit::FitCommand,
    },
    /// Write one state as an animated SVG (SMIL) or as Lottie JSON.
    Export {
        asset: PathBuf,
        motion: PathBuf,
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        /// svg or lottie. Default: from the output's extension (.json is Lottie).
        #[arg(long, value_parser = ["svg", "lottie"])]
        format: Option<String>,
        #[arg(long)]
        state: Option<String>,
        #[command(flatten)]
        edits: EditArgs,
        #[arg(long)]
        json: bool,
    },
    /// Draft a motion with an adapter and check it against the asset. Only
    /// the offline `fake` adapter is built in; it moves parts by keywords.
    Draft {
        asset: PathBuf,
        #[arg(long)]
        prompt: String,
        #[arg(long, default_value = "fake", value_parser = ["fake"])]
        adapter: String,
        #[arg(long, default_value = "idle")]
        state: String,
        #[arg(long, default_value_t = 1.0)]
        duration: f64,
        #[arg(long = "loop")]
        looping: bool,
        /// Element ids to move. Default: the adapter chooses.
        #[arg(long = "id")]
        ids: Vec<String>,
        /// Write the motion here instead of printing it.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Print the JSON Schema of the motion format.
    Schema {
        /// Print the schema of frames.index.json (`frames --index`) instead.
        #[arg(long)]
        frame_index: bool,
    },
}

#[derive(Debug, Args)]
struct EditArgs {
    /// Play this many times as fast.
    #[arg(long)]
    speed: Option<f64>,
    /// Move this many times as far (translate, rotate, and scale away from 1).
    #[arg(long)]
    amplitude: Option<f64>,
    /// Recolour the asset: FROM=TO, such as "#3454d1=#e63946". Repeatable.
    #[arg(long, value_name = "FROM=TO")]
    recolor: Vec<String>,
    /// Replace the words of a text element: ID=TEXT. Repeatable.
    #[arg(long, value_name = "ID=TEXT")]
    text: Vec<String>,
}

impl EditArgs {
    fn edits(&self) -> anyhow::Result<Edits> {
        let pair = |value: &String, what: &str| {
            value
                .split_once('=')
                .map(|(a, b)| (a.trim().to_string(), b.to_string()))
                .with_context(|| format!("{what} is written as {}", what.to_uppercase()))
        };
        Ok(Edits {
            speed: self.speed,
            amplitude: self.amplitude,
            recolor: self
                .recolor
                .iter()
                .map(|v| pair(v, "from=to"))
                .collect::<anyhow::Result<_>>()?,
            text: self
                .text
                .iter()
                .map(|v| pair(v, "id=text"))
                .collect::<anyhow::Result<_>>()?,
        })
    }
}

fn read_motion(path: &Path) -> anyhow::Result<Motion> {
    read_motion_source(path).map(|(motion, _)| motion)
}

fn read_motion_source(path: &Path) -> anyhow::Result<(Motion, String)> {
    let limit = Limits::default().max_motion_bytes as u64;
    let size = std::fs::metadata(path)
        .with_context(|| format!("failed to read {}", path.display()))?
        .len();
    if size > limit {
        anyhow::bail!(
            "{} is {size} bytes; a motion is at most {limit}",
            path.display()
        );
    }
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let motion = Motion::from_json(&text).with_context(|| format!("{}", path.display()))?;
    Ok((motion, text))
}

const FRAME_INDEX: &str = "frames.index.json";

fn prepare_frames(output: &Path, index: bool) -> anyhow::Result<()> {
    std::fs::create_dir_all(output)
        .with_context(|| format!("failed to create {}", output.display()))?;
    // Never invalidate a previously published index, even on a plain rerun.
    if output.join(FRAME_INDEX).try_exists()? {
        anyhow::bail!(
            "{} already contains {FRAME_INDEX}; use a fresh output folder",
            output.display()
        );
    }
    if index && std::fs::read_dir(output)?.next().transpose()?.is_some() {
        anyhow::bail!("--index needs an empty output folder: {}", output.display());
    }
    Ok(())
}

fn publish_index(output: &Path, index: &serde_json::Value) -> anyhow::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(output)?;
    serde_json::to_writer_pretty(temp.as_file_mut(), index)?;
    temp.write_all(b"\n")?;
    temp.flush()?;
    temp.persist_noclobber(output.join(FRAME_INDEX))
        .with_context(|| format!("failed to publish {FRAME_INDEX} in {}", output.display()))?;
    Ok(())
}

fn print_report(name: &str, dropped: &[String], notes: &[String]) {
    for line in dropped {
        println!("{name}: dropped: {line}");
    }
    for line in notes {
        println!("{name}: note: {line}");
    }
}

pub fn run(cli: MotionCli) -> anyhow::Result<()> {
    let limits = Limits::default();
    match cli.command {
        Command::Review {
            asset,
            motion,
            index,
            sidecar,
            ..
        } => review::review(&asset, &motion, &index, sidecar.as_deref()),
        Command::Read {
            asset,
            motion,
            state,
            metadata,
            request,
            start,
            end,
            fps,
            size,
            crop,
            no_audio,
            video_id,
            output,
            json,
        } => read::read(
            &asset,
            motion.as_deref(),
            state.as_deref(),
            read::ReadArgs {
                metadata,
                request,
                start,
                end,
                fps,
                size,
                crop,
                no_audio,
                video_id,
                output,
                json,
            },
        ),
        Command::Findings {
            asset,
            motion,
            state,
            findings,
            reads,
            output,
            into,
        } => read::findings(
            &asset,
            motion.as_deref(),
            state.as_deref(),
            &findings,
            &reads,
            output.as_deref(),
            into.as_deref(),
        ),
        Command::Fit { command } => fit::run(command),
        Command::Schema { frame_index } => {
            print!(
                "{}",
                if frame_index {
                    motion::FRAME_INDEX_SCHEMA
                } else {
                    motion::SCHEMA
                }
            );
            Ok(())
        }
        Command::Validate {
            asset,
            motion: path,
            json,
        } => {
            let svg = crate::read_svg_text(&asset)?;
            let document = read_motion(&path)?;
            let report = motion::validate(&document, &svg, &limits);
            if json {
                crate::write_json_report(&report)?;
            } else {
                let name = path.display();
                for issue in &report.issues {
                    let level = match issue.severity {
                        Severity::Error => "error",
                        Severity::Warning => "warning",
                    };
                    println!(
                        "{name}: {level}: {} {}: {}",
                        issue.code,
                        if issue.path.is_empty() {
                            "/"
                        } else {
                            &issue.path
                        },
                        issue.message
                    );
                }
                println!(
                    "{name}: {} of {} binding(s) resolve in {}{}",
                    report.resolved.len(),
                    document.bindings.len(),
                    asset.display(),
                    if report.ok() { "" } else { "; not valid" }
                );
            }
            if !report.ok() {
                std::process::exit(1);
            }
            Ok(())
        }
        Command::Sample {
            motion: path,
            at,
            state,
        } => {
            let document = read_motion(&path)?;
            let mut out = Vec::new();
            for t in at {
                out.push(serde_json::json!({
                    "seconds": t,
                    "elements": motion::sample(&document, state.as_deref(), t)?,
                }));
            }
            crate::write_json_report(&out)
        }
        Command::Frames {
            asset,
            motion: path,
            output,
            state,
            at,
            fps,
            index,
            width,
            edits,
            json,
        } => {
            // Hash the exact bytes we parsed, not a reserialization or a second read.
            let bytes = std::fs::read(&asset)
                .with_context(|| format!("failed to read {}", asset.display()))?;
            let asset_hash = index.then(|| motion::sha256_hex(&bytes));
            let svg = crate::decode_svg_text(bytes)?;
            let (document, source) = read_motion_source(&path)?;
            let motion_hash = index.then(|| motion::sha256_hex(source.as_bytes()));
            drop(source);
            let edits = edits.edits()?;
            let (mut document, svg, mut applied) = edits.apply(&document, &svg)?;
            if let Some(rate) = fps {
                // An override cannot rescue an invalid recipe or bypass its limits.
                for value in [document.fps, rate] {
                    if !(value.is_finite() && value > 0.0 && value <= limits.max_fps) {
                        anyhow::bail!("fps is above 0 and at most {}", limits.max_fps);
                    }
                }
                document.fps = rate;
            }
            prepare_frames(&output, index)?;
            let options = FrameOptions {
                state,
                times: at,
                width,
            };
            let mut written = Vec::new();
            let mut entries = Vec::new();
            let report = motion::render_frames(
                &document,
                &svg,
                &options,
                &limits,
                &Cancel::new(),
                |frame| {
                    let name = format!("frame-{:04}-{:.3}s.png", frame.index + 1, frame.seconds);
                    let file = output.join(&name);
                    let saved = if index {
                        std::fs::File::create_new(&file).and_then(|mut f| f.write_all(&frame.png))
                    } else {
                        std::fs::write(&file, &frame.png)
                    };
                    saved.map_err(|e| {
                        motion::MotionError::Render(format!("{}: {e}", file.display()))
                    })?;
                    if index {
                        entries.push(serde_json::json!({
                            "sequence": frame.index + 1,
                            "seconds": frame.seconds,
                            "png": name,
                            "sha256": motion::sha256_hex(&frame.png),
                        }));
                    }
                    written.push(serde_json::json!({"seconds": frame.seconds, "png": file}));
                    Ok(())
                },
            )?;
            if index {
                let (_, clip) = document.state(Some(&report.state))?;
                let sampling = if options.times.is_empty() {
                    serde_json::json!({"mode": "fps", "fps": document.fps,
                        "source": if fps.is_some() { "override" } else { "motion" }})
                } else {
                    serde_json::json!({"mode": "explicit"})
                };
                publish_index(
                    &output,
                    &serde_json::json!({
                        "schema": motion::FRAME_INDEX_SCHEMA_NAME,
                        "schema_version": motion::FRAME_INDEX_VERSION,
                        "generator": {"name": "docsvg", "version": env!("CARGO_PKG_VERSION")},
                        "source": {"asset_sha256": asset_hash, "motion_sha256": motion_hash},
                        "state": report.state,
                        "state_duration_seconds": clip.duration,
                        "loop": clip.looping,
                        "sampling": sampling,
                        "canvas": {"width": report.width, "height": report.height, "background": "transparent"},
                        "render": {"width": width, "speed": edits.speed, "amplitude": edits.amplitude,
                                   "recolor": edits.recolor, "text": edits.text},
                        "notes": report.notes,
                        "edit_notes": applied,
                        "frames": entries,
                    }),
                )?;
            }
            applied.extend(report.notes.iter().cloned());
            if json {
                return crate::write_json_report(&serde_json::json!({
                    "state": report.state,
                    "width": report.width,
                    "height": report.height,
                    "frames": written,
                    "notes": applied,
                }));
            }
            println!(
                "{}: drew {} frame(s) of state {:?} at {} × {} into {}",
                path.display(),
                report.frames,
                report.state,
                report.width,
                report.height,
                output.display()
            );
            print_report(&path.display().to_string(), &[], &applied);
            Ok(())
        }
        Command::Export {
            asset,
            motion: path,
            output,
            format,
            state,
            edits,
            json,
        } => {
            let svg = crate::read_svg_text(&asset)?;
            let document = read_motion(&path)?;
            let (document, svg, applied) = edits.edits()?.apply(&document, &svg)?;
            let lottie = match format.as_deref() {
                Some(f) => f == "lottie",
                None => output
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("json")),
            };
            let export = if lottie {
                motion::export_lottie(&document, &svg, state.as_deref(), &limits)?
            } else {
                motion::export_svg(&document, &svg, state.as_deref(), &limits)?
            };
            std::fs::write(&output, &export.text)
                .with_context(|| format!("failed to write {}", output.display()))?;
            let mut notes = applied;
            notes.extend(export.report.notes.iter().cloned());
            if json {
                return crate::write_json_report(&serde_json::json!({
                    "output": output,
                    "format": export.report.format,
                    "state": export.report.state,
                    "moved": export.report.moved,
                    "dropped": export.report.dropped,
                    "notes": notes,
                }));
            }
            println!(
                "wrote {} ({} of state {:?}; moves {})",
                output.display(),
                if lottie { "Lottie" } else { "animated SVG" },
                export.report.state,
                export.report.moved.join(", ")
            );
            print_report(
                &output.display().to_string(),
                &export.report.dropped,
                &notes,
            );
            Ok(())
        }
        Command::Draft {
            asset,
            prompt,
            adapter,
            state,
            duration,
            looping,
            ids,
            output,
        } => {
            let svg = crate::read_svg_text(&asset)?;
            let request = MotionRequest {
                prompt,
                state,
                duration,
                looping,
                ids,
            };
            debug_assert_eq!(adapter, "fake");
            let proposal = propose(&FakeAdapter, &svg, &request, &limits);
            if let Some(error) = &proposal.error {
                anyhow::bail!("{error}");
            }
            for issue in &proposal.validation.issues {
                eprintln!("{}: {}: {}", asset.display(), issue.code, issue.message);
            }
            let Some(document) = proposal.accepted() else {
                anyhow::bail!("the {adapter} adapter's motion is not valid for this asset");
            };
            match output {
                Some(path) => {
                    std::fs::write(&path, document.to_json())
                        .with_context(|| format!("failed to write {}", path.display()))?;
                    println!("wrote {}", path.display());
                }
                None => println!("{}", document.to_json()),
            }
            Ok(())
        }
    }
}
