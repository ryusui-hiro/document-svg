//! `docsvg sketch`: action sketches (RFC #325) — points, boxes and arrows
//! on an observation, checked, drawn, edited and replayed without a model.

use std::path::{Path, PathBuf};

use anyhow::Context;
use base64::Engine;
use clap::{Parser, Subcommand};
use document_svg::action_sketch::{
    self, ActionSketcherLiberoAdapter, DisplayProfile, DrawingFrameAdapter, FrameResolutionAdapter,
    OFFICIAL_MAPPING, PagePlacement, PinholeCalibration, PinholeDepthAdapter, PlanarCalibration,
    PlanarFrameAdapter, PolicyAdapter, PolicyProfile, PolicyRequest, PolicyResponse,
    ResolutionStatus, RobotSketch, Target, ValidateOptions, metrics,
};
use serde_json::json;

#[derive(Debug, Parser)]
#[command(
    name = "docsvg sketch",
    about = "Action sketches (points, boxes, arrows, paths, rotation cues) on an observation or a document: validate, draw the editing overlay and the policy picture, read a hand-edited SVG back as a patch, apply patches on their revision, show coordinates in view, device or page space, resolve them through a calibration, encode and decode the Action-Sketcher answer format, and replay recordings",
    after_help = "Examples:\n  docsvg sketch validate sketch.json --profile\n  docsvg sketch render sketch.json --background frame.png --output out\n  docsvg sketch import out/overlay.svg --output edited.json\n  docsvg sketch patch sketch.json edit.json --output next.json\n  docsvg sketch project sketch.json --to page --page-id p1 --page-rect 72,72,320,240\n  docsvg sketch resolve sketch.json --planar plane.json\n  docsvg sketch encode sketch.json\n  docsvg sketch decode sketch.json response.json\n  docsvg sketch replay recording.json\n  docsvg sketch metrics sketch.json --recording recording.json\n\nExit status: 0 when valid, applied, resolved or replayed as expected; 1\nwhen invalid, rejected, not resolved or a replay step did not match; 2 when\na file could not be read. No model, camera or robot is used."
)]
pub struct SketchCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, clap::Args)]
struct ProfileArgs {
    /// Check against a policy profile: a file, or the built-in demo profile
    /// when given without a value.
    #[arg(long, value_name = "FILE", num_args = 0..=1, default_missing_value = "demo")]
    profile: Option<String>,
}

impl ProfileArgs {
    fn load(&self) -> anyhow::Result<Option<PolicyProfile>> {
        match self.profile.as_deref() {
            None => Ok(None),
            Some("demo") => Ok(Some(ActionSketcherLiberoAdapter::demo_profile())),
            Some(path) => Ok(Some(
                serde_json::from_str(&read(Path::new(path))?)
                    .with_context(|| format!("{path} is not a policy profile"))?,
            )),
        }
    }

    fn load_or_demo(&self) -> anyhow::Result<PolicyProfile> {
        Ok(self
            .load()?
            .unwrap_or_else(ActionSketcherLiberoAdapter::demo_profile))
    }
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Check a sketch: types, ids, references, bounds, units, times,
    /// limits and (with --profile) what the policy accepts.
    Validate {
        sketch: PathBuf,
        #[command(flatten)]
        profile: ProfileArgs,
    },
    /// Draw the editing overlay (overlay.svg, with the sketch in its
    /// metadata), the policy picture (policy-raster.svg) and a manifest of
    /// how they correspond.
    Render {
        sketch: PathBuf,
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        /// A PNG or JPEG of the observation, embedded as the background.
        #[arg(long, value_name = "FILE")]
        background: Option<PathBuf>,
        #[command(flatten)]
        profile: ProfileArgs,
        /// Also draw the policy picture as policy-raster.png.
        #[arg(long)]
        png: bool,
    },
    /// Read an overlay SVG (possibly edited by hand) back: the edits as a
    /// typed patch and the sketch after them.
    Import {
        svg: PathBuf,
        /// The sketch it was drawn from, when the SVG lost its metadata.
        #[arg(long, value_name = "FILE")]
        base: Option<PathBuf>,
        #[arg(long)]
        actor: Option<String>,
        /// Write the resulting sketch here.
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
        /// Write the patch here.
        #[arg(long, value_name = "FILE")]
        patch_output: Option<PathBuf>,
    },
    /// Apply a patch made on the sketch's current revision.
    Patch {
        sketch: PathBuf,
        patch: PathBuf,
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Show the sketch's coordinates in another space, beside the canonical
    /// ones.
    Project {
        sketch: PathBuf,
        #[arg(long, value_parser = ["canonical", "view", "device", "page"])]
        to: String,
        #[arg(long)]
        page_id: Option<String>,
        /// x,y,width,height in page points of the rectangle the image fills.
        #[arg(long, value_name = "X,Y,W,H")]
        page_rect: Option<String>,
    },
    /// Resolve the sketch in a physical frame through a calibration.
    Resolve {
        sketch: PathBuf,
        /// A plane calibration (homography to metres).
        #[arg(long, value_name = "FILE", group = "adapter")]
        planar: Option<PathBuf>,
        /// A pinhole calibration with depth samples.
        #[arg(long, value_name = "FILE", group = "adapter")]
        pinhole: Option<PathBuf>,
        /// A spatial.json from `docsvg spatial map`, for drawing sketches.
        #[arg(long, value_name = "FILE", group = "adapter")]
        spatial: Option<PathBuf>,
    },
    /// What would be sent to the policy: the answer JSON in its keys, the
    /// pictures' sizes and what is not encoded.
    Encode {
        sketch: PathBuf,
        #[command(flatten)]
        profile: ProfileArgs,
        #[arg(long, default_value = "request-1")]
        request_id: String,
    },
    /// What a recorded policy response means for the sketch.
    Decode {
        sketch: PathBuf,
        response: PathBuf,
        #[command(flatten)]
        profile: ProfileArgs,
        /// Write a proposed sketch here.
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Replay a recording and check each event's expected outcome.
    Replay {
        recording: PathBuf,
        /// Print the whole report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Offline measures: round trips, overlay and policy picture agreement,
    /// reproducibility, timings by size, and conflicts a recording caught.
    Metrics {
        sketch: PathBuf,
        #[command(flatten)]
        profile: ProfileArgs,
        #[arg(long, value_name = "FILE")]
        recording: Option<PathBuf>,
        #[arg(long, value_delimiter = ',', default_value = "10,100,500")]
        sizes: Vec<usize>,
        #[arg(long, default_value_t = 20)]
        runs: usize,
    },
    /// Print the demo policy profile and the mapping to the Action-Sketcher
    /// answer keys.
    Profile,
    /// Print the JSON Schema.
    Schema,
}

fn read(path: &Path) -> anyhow::Result<String> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("failed to read {}", path.display()))?;
    if metadata.len() > action_sketch::limits::MAX_DOCUMENT_BYTES as u64 {
        anyhow::bail!(
            "{} is larger than {} bytes",
            path.display(),
            action_sketch::limits::MAX_DOCUMENT_BYTES
        );
    }
    std::fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))
}

fn load(path: &Path) -> anyhow::Result<RobotSketch> {
    action_sketch::parse_sketch(&read(path)?).map_err(|report| {
        anyhow::anyhow!(
            "{} is not a valid sketch ({}); docsvg sketch validate says why",
            path.display(),
            report.codes().join(", ")
        )
    })
}

fn write(path: &Path, text: &str) -> anyhow::Result<()> {
    std::fs::write(path, text).with_context(|| format!("failed to write {}", path.display()))
}

fn pretty(value: &impl serde::Serialize) -> anyhow::Result<String> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    Ok(text)
}

fn fail() -> ! {
    std::process::exit(1)
}

pub fn run(cli: SketchCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Validate { sketch, profile } => {
            let profile = profile.load()?;
            let (_, report) = action_sketch::validate_text(
                &read(&sketch)?,
                &ValidateOptions {
                    profile: profile.as_ref(),
                },
            );
            print!("{}", pretty(&report)?);
            if !report.is_valid() {
                fail();
            }
            Ok(())
        }
        Command::Render {
            sketch,
            output,
            background,
            profile,
            png,
        } => {
            let sketch = load(&sketch)?;
            let profile = profile.load_or_demo()?;
            let href = match &background {
                None => None,
                Some(path) => {
                    let bytes = std::fs::read(path)
                        .with_context(|| format!("failed to read {}", path.display()))?;
                    let digest = action_sketch::source_hash(&bytes);
                    if digest != sketch.source.content_hash {
                        anyhow::bail!(
                            "{} is {digest}, but the sketch was drawn on {}; it is not drawn under it",
                            path.display(),
                            sketch.source.content_hash
                        );
                    }
                    let mime = if bytes.starts_with(b"\x89PNG") {
                        "image/png"
                    } else {
                        "image/jpeg"
                    };
                    Some(format!(
                        "data:{mime};base64,{}",
                        base64::engine::general_purpose::STANDARD.encode(&bytes)
                    ))
                }
            };
            let bundle = action_sketch::render(
                &sketch,
                &DisplayProfile {
                    background: href.clone(),
                    ..DisplayProfile::default()
                },
            )
            .map_err(anyhow::Error::msg)?;
            let raster = action_sketch::policy_raster(&sketch, &profile, href.as_deref())
                .map_err(anyhow::Error::msg)?;
            std::fs::create_dir_all(&output)
                .with_context(|| format!("failed to create {}", output.display()))?;
            write(&output.join("overlay.svg"), &bundle.svg)?;
            write(&output.join("policy-raster.svg"), &raster.svg)?;
            write(&output.join("sketch.json"), &sketch.to_json()?)?;
            let sha = |text: &str| action_sketch::source_hash(text.as_bytes());
            let mut files = vec![
                json!({"role": "sketch", "path": "sketch.json", "sha256": sha(&sketch.to_json()?)}),
                json!({"role": "overlay", "path": "overlay.svg", "sha256": sha(&bundle.svg)}),
                json!({"role": "policy-raster", "path": "policy-raster.svg", "sha256": sha(&raster.svg)}),
            ];
            if png {
                let drawn =
                    document_svg::review::render_png(raster.svg.as_bytes(), &Default::default())?;
                std::fs::write(output.join("policy-raster.png"), &drawn.png)?;
                files.push(json!({"role": "policy-raster-png", "path": "policy-raster.png", "sha256": action_sketch::source_hash(&drawn.png)}));
            }
            let manifest = json!({
                "format": "document-svg/robot-sketch-render",
                "source": {
                    "kind": sketch.source.kind.name(),
                    "contentHash": sketch.source.content_hash,
                    "observationId": sketch.observation.id,
                    "backgroundEmbedded": href.is_some(),
                },
                "sketch": {
                    "sketchId": sketch.sketch_id,
                    "planRevision": sketch.plan_revision,
                    "contentHash": bundle.content_hash,
                    "canonicalHash": bundle.canonical_hash,
                    "space": sketch.space.kind.name(),
                },
                "overlay": {
                    "imageToView": bundle.image_to_view,
                    "viewBox": bundle.view_box,
                    "displayAssetRevision": bundle.display_asset_revision,
                    "viewportRevision": bundle.viewport_revision,
                    "elements": bundle.elements,
                    "warnings": bundle.warnings,
                },
                "policyRaster": {
                    "profileId": raster.profile_id,
                    "adapterId": profile.adapter_id,
                    "capabilityVersion": profile.capability_version,
                    "width": raster.width,
                    "height": raster.height,
                    "imageToPolicy": raster.image_to_policy,
                    "drawn": raster.drawn,
                    "notDrawn": raster.not_drawn,
                    "verifiedAgainstTraining": raster.verified_against_training,
                },
                "files": files,
            });
            write(&output.join("manifest.json"), &pretty(&manifest)?)?;
            println!(
                "{} revision {}: overlay.svg ({} elements), policy-raster.svg ({} drawn, {} not), manifest.json in {}",
                sketch.sketch_id,
                sketch.plan_revision,
                bundle.elements.len(),
                raster.drawn.len(),
                raster.not_drawn.len(),
                output.display()
            );
            Ok(())
        }
        Command::Import {
            svg,
            base,
            actor,
            output,
            patch_output,
        } => {
            let bytes =
                std::fs::read(&svg).with_context(|| format!("failed to read {}", svg.display()))?;
            let base = base.as_deref().map(load).transpose()?;
            let read = match action_sketch::import_svg(&bytes, base.as_ref(), actor.as_deref()) {
                Ok(read) => read,
                Err(problem) => {
                    eprintln!("{problem}");
                    fail();
                }
            };
            if let Some(path) = &output {
                write(path, &read.sketch.to_json()?)?;
            }
            if let (Some(path), Some(patch)) = (&patch_output, &read.patch) {
                write(path, &pretty(patch)?)?;
            }
            print!(
                "{}",
                pretty(&json!({
                    "sketchFrom": read.sketch_from,
                    "baseRevision": read.base.plan_revision,
                    "planRevision": read.sketch.plan_revision,
                    "contentHash": action_sketch::content_hash(&read.sketch),
                    "changes": read.changes,
                    "patch": read.patch,
                    "warnings": read.warnings,
                }))?
            );
            Ok(())
        }
        Command::Patch {
            sketch,
            patch,
            output,
        } => {
            let sketch = load(&sketch)?;
            let patch = action_sketch::parse_patch(&read(&patch)?)
                .map_err(|issue| anyhow::anyhow!("{}: {}", issue.code, issue.message))?;
            match action_sketch::apply_patch(&sketch, &patch) {
                Ok(applied) => {
                    if let Some(path) = &output {
                        write(path, &applied.sketch.to_json()?)?;
                    }
                    println!(
                        "{} revision {} -> {}: changed {} ({})",
                        applied.sketch.sketch_id,
                        applied.previous_revision,
                        applied.sketch.plan_revision,
                        applied.changed.join(", "),
                        applied.applied_hash
                    );
                    Ok(())
                }
                Err(rejection) => {
                    print!("{}", pretty(&rejection)?);
                    fail();
                }
            }
        }
        Command::Project {
            sketch,
            to,
            page_id,
            page_rect,
        } => {
            let sketch = load(&sketch)?;
            let target = match to.as_str() {
                "view" => Target::View,
                "device" => Target::Device,
                "page" => Target::Page,
                _ => Target::Canonical,
            };
            let placement = match (page_id, page_rect) {
                (Some(page_id), Some(rect)) => {
                    let numbers: Vec<f64> = rect
                        .split(',')
                        .map(|part| part.trim().parse::<f64>())
                        .collect::<Result<_, _>>()
                        .context("--page-rect is x,y,width,height")?;
                    let [x, y, w, h] = numbers[..] else {
                        anyhow::bail!("--page-rect is x,y,width,height");
                    };
                    Some(PagePlacement {
                        page_id,
                        rect: [x, y, w, h],
                    })
                }
                (None, None) => None,
                _ => anyhow::bail!("--page-id and --page-rect go together"),
            };
            let projection = action_sketch::project(&sketch, target, placement.as_ref())
                .map_err(anyhow::Error::msg)?;
            print!("{}", pretty(&projection)?);
            Ok(())
        }
        Command::Resolve {
            sketch,
            planar,
            pinhole,
            spatial,
        } => {
            let sketch = load(&sketch)?;
            let adapter: Box<dyn FrameResolutionAdapter> = if let Some(path) = planar {
                let calibration: PlanarCalibration = serde_json::from_str(&read(&path)?)
                    .with_context(|| format!("{} is not a plane calibration", path.display()))?;
                Box::new(PlanarFrameAdapter { calibration })
            } else if let Some(path) = pinhole {
                let calibration: PinholeCalibration = serde_json::from_str(&read(&path)?)
                    .with_context(|| format!("{} is not a pinhole calibration", path.display()))?;
                Box::new(PinholeDepthAdapter { calibration })
            } else if let Some(path) = spatial {
                let manifest = serde_json::from_str(&read(&path)?)
                    .with_context(|| format!("{} is not a spatial.json", path.display()))?;
                Box::new(DrawingFrameAdapter { manifest })
            } else {
                anyhow::bail!("give --planar, --pinhole or --spatial");
            };
            let resolution = action_sketch::resolve_physical(&sketch, adapter.as_ref());
            print!("{}", pretty(&resolution)?);
            if resolution.status != ResolutionStatus::Resolved {
                fail();
            }
            Ok(())
        }
        Command::Encode {
            sketch,
            profile,
            request_id,
        } => {
            let sketch = load(&sketch)?;
            let adapter = ActionSketcherLiberoAdapter::new(profile.load_or_demo()?);
            match adapter.encode(&sketch, &PolicyRequest::for_sketch(&sketch, request_id)) {
                Ok(bundle) => {
                    print!("{}", pretty(&bundle)?);
                    Ok(())
                }
                Err(issues) => {
                    print!(
                        "{}",
                        pretty(&json!({"status": "refused", "issues": issues}))?
                    );
                    fail();
                }
            }
        }
        Command::Decode {
            sketch,
            response,
            profile,
            output,
        } => {
            let sketch = load(&sketch)?;
            let response: PolicyResponse = serde_json::from_str(&read(&response)?)
                .with_context(|| format!("{} is not a policy response", response.display()))?;
            let adapter = ActionSketcherLiberoAdapter::new(profile.load_or_demo()?);
            let request = PolicyRequest::for_sketch(&sketch, response.request_id.clone());
            let decision = adapter.decode(&sketch, &request, &response);
            if let (Some(path), Some(proposed)) = (&output, &decision.proposed_sketch) {
                write(path, &proposed.to_json()?)?;
            }
            print!("{}", pretty(&decision)?);
            if decision.issues.iter().any(|issue| issue.is_error()) {
                fail();
            }
            Ok(())
        }
        Command::Replay { recording, json } => {
            let recording =
                action_sketch::parse_recording(&read(&recording)?).map_err(anyhow::Error::msg)?;
            let report = action_sketch::replay(&recording);
            if json {
                print!("{}", pretty(&report)?);
            } else {
                for step in &report.steps {
                    println!(
                        "{:>3} {:<16} {}{}",
                        step.seq,
                        step.kind,
                        step.outcome.join(" "),
                        if step.matched {
                            String::new()
                        } else {
                            format!("   MISMATCH: expected {}", step.expected.join(" "))
                        }
                    );
                }
                println!(
                    "{}: {} events, {} mismatches (profile {}, clock {})",
                    report.recording_id,
                    report.steps.len(),
                    report.mismatches,
                    report.profile,
                    report.clock_domain
                );
            }
            if !report.passed {
                fail();
            }
            Ok(())
        }
        Command::Metrics {
            sketch,
            profile,
            recording,
            sizes,
            runs,
        } => {
            let sketch = load(&sketch)?;
            let profile = profile.load_or_demo()?;
            let conflicts = match recording {
                Some(path) => {
                    let recording = action_sketch::parse_recording(&read(&path)?)
                        .map_err(anyhow::Error::msg)?;
                    Some(metrics::conflict_detection(&action_sketch::replay(
                        &recording,
                    )))
                }
                None => None,
            };
            print!(
                "{}",
                pretty(&json!({
                    "roundTrip": metrics::round_trip(&sketch),
                    "displayPolicyAgreement": match metrics::display_policy_agreement(&sketch, &profile) {
                        Ok(px) => json!({"maxErrorPx": px}),
                        Err(why) => json!({"notEncoded": why}),
                    },
                    "reproducible": metrics::reproducible(&sketch, &profile),
                    "conflictDetection": conflicts,
                    "timings": metrics::timings(&sketch, &sizes, runs),
                    "notes": [
                        "timings are measured on this machine: a baseline, not a target",
                        "none of these is a robot success rate"
                    ],
                }))?
            );
            Ok(())
        }
        Command::Profile => {
            print!(
                "{}",
                pretty(&json!({
                    "profile": ActionSketcherLiberoAdapter::demo_profile(),
                    "officialMapping": OFFICIAL_MAPPING,
                }))?
            );
            Ok(())
        }
        Command::Schema => {
            print!("{}", action_sketch::SCHEMA);
            Ok(())
        }
    }
}
