//! `docsvg spatial`: calibrated floor plans to Nav2 maps, read back, and
//! planner paths drawn back onto the drawing.

use std::path::PathBuf;

use anyhow::Context;
use clap::{Parser, Subcommand};
use document_svg::sdk::{self, AnnotationSet, IndexOptions};
use document_svg::spatial::update::{self, Persistence, UpdateOptions};
use document_svg::spatial::{self, OverlayStatus, Status};

#[derive(Debug, Parser)]
#[command(
    name = "docsvg spatial",
    about = "Turn a calibrated SVG or DXF floor plan into a Nav2 occupancy map (PGM + map_server YAML), a keepout filter mask and zones.json, keeping every cell traceable to its drawing element; read the files back; draw a planner's path back onto the drawing",
    after_help = "Examples:\n  docsvg spatial map floor.svg --spec floor.spec.json --output maps/floor1\n  docsvg spatial verify maps/floor1\n  docsvg spatial locate maps/floor1 --point 3.2,1.5\n  docsvg spatial overlay maps/floor1 --path plan.json --drawing floor.svg --output plan.svg\n  docsvg spatial update maps/floor1 --drawing floor.svg --spec floor.spec.json --annotations s-1.json --expires 2026-12-24T18:00:00+09:00 --output maps/floor1-proposal\n  docsvg spatial schema > spatial-1.0.schema.json\n\nThe size in metres comes only from the specification's calibration: control points\n(fitted, with residuals) or the unit the drawing declares times a stated drawing\nscale. px and pt are never taken as metres. Which element is a wall, floor, opening,\nobstacle, keepout or unknown area, work cell, dock or waypoint comes from rules on\nelement ids, SVG groups and DXF layers, never from colours. No ROS or Nav2 is run.\n\nExit status 0 when the map was written and read back (verify: every comparison\npassed; overlay: the path was drawn;\nupdate: every accepted deviation is in the new map), 1 otherwise."
)]
pub struct SpatialCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Build the map, mask, zones.json and spatial.json from a drawing and a
    /// specification. Refusals are written to spatial.json with reasons.
    Map {
        /// SVG or DXF floor plan.
        drawing: PathBuf,
        /// Specification JSON (schema document-svg/spatial-spec).
        #[arg(long)]
        spec: PathBuf,
        /// Folder for the files.
        #[arg(short, long)]
        output: PathBuf,
        /// Leave out temporary keepouts that have expired by this time
        /// (RFC 3339, such as 2026-12-24T18:00:00+09:00).
        #[arg(long, value_name = "TIME")]
        as_of: Option<String>,
        /// Write spatial.json to standard output.
        #[arg(long)]
        json: bool,
    },
    /// Read a build folder back and compare it with its spatial.json.
    Verify {
        /// The build folder or its spatial.json.
        folder: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Say which cell holds a map point, its state in the written map and
    /// the drawing elements that mark it.
    Locate {
        folder: PathBuf,
        /// X,Y in metres in the map frame.
        #[arg(long, value_name = "X,Y", allow_hyphen_values = true)]
        point: String,
        #[arg(long)]
        json: bool,
    },
    /// Draw a planner's path (JSON: frame_id, calibration_revision, status,
    /// poses) onto the drawing, if its frame and revisions match the map.
    Overlay {
        folder: PathBuf,
        /// The path JSON.
        #[arg(long)]
        path: PathBuf,
        /// The SVG the map was built from, to draw into (it must be
        /// unchanged). Without it the regions are drawn from the manifest.
        #[arg(long)]
        drawing: Option<PathBuf>,
        /// SVG to write.
        #[arg(short, long)]
        output: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Propose a new map from the deviations people accepted (docsvg
    /// robotlog deviations), with every changed cell and why. The present
    /// map is not touched and nothing is sent to a robot.
    Update {
        /// The present map's folder.
        folder: PathBuf,
        /// The drawing it was built from.
        #[arg(long)]
        drawing: PathBuf,
        /// The specification it was built with.
        #[arg(long)]
        spec: PathBuf,
        /// The session they were reviewed in, or the reviewed annotation
        /// sidecar.
        #[arg(long)]
        annotations: PathBuf,
        /// When temporary keepouts end (RFC 3339, such as
        /// 2026-12-24T18:00:00+09:00).
        #[arg(long, value_name = "TIME")]
        expires: Option<String>,
        /// Treat these annotations as temporary. Repeatable.
        #[arg(long, value_name = "ID")]
        temporary: Vec<String>,
        /// Treat these annotations as permanent. Repeatable.
        #[arg(long, value_name = "ID")]
        permanent: Vec<String>,
        /// New folder for update.json, spec.json, the revised drawing and
        /// the new map.
        #[arg(short, long)]
        output: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Print the JSON Schema of the specification, manifest, zones and path.
    Schema,
}

fn parse_time(text: &str) -> anyhow::Result<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_rfc3339(text).with_context(|| {
        format!("{text:?} is not a time with an offset such as 2026-12-24T18:00:00+09:00")
    })
}

fn print_json<T: serde::Serialize>(value: &T) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string(value)?);
    Ok(())
}

pub fn run(cli: SpatialCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Map {
            drawing,
            spec,
            output,
            as_of,
            json,
        } => {
            let mut spec = spatial::load_spec(&spec)
                .with_context(|| format!("failed to read the specification {}", spec.display()))?;
            if let Some(time) = &as_of {
                for id in spec.drop_expired(parse_time(time)?.to_utc()) {
                    eprintln!("left out {id}: its temporary keepout has expired");
                }
            }
            let manifest = spatial::build(&drawing, &spec, &output)
                .with_context(|| format!("failed to read {}", drawing.display()))?;
            if json {
                print_json(&manifest)?;
            } else {
                println!("{}", spatial::describe(&manifest));
            }
            if manifest.status != Status::Ok {
                std::process::exit(1);
            }
        }
        Command::Verify { folder, json } => {
            let readback = spatial::verify(&folder)
                .with_context(|| format!("failed to read {}", folder.display()))?;
            if json {
                print_json(&readback)?;
            } else {
                for comparison in &readback.comparisons {
                    println!(
                        "{} {}: expected {}, read {}",
                        if comparison.passed { "ok  " } else { "FAIL" },
                        comparison.name,
                        comparison.expected,
                        comparison.actual
                    );
                }
                println!(
                    "{}",
                    if readback.passed {
                        "Read back: every comparison passed"
                    } else {
                        "Read back: FAILED"
                    }
                );
            }
            if !readback.passed {
                std::process::exit(1);
            }
        }
        Command::Locate {
            folder,
            point,
            json,
        } => {
            let values: Vec<f64> = point
                .split(',')
                .map(|v| v.trim().parse::<f64>())
                .collect::<Result<_, _>>()
                .map_err(|_| anyhow::anyhow!("--point takes X,Y in metres, not {point:?}"))?;
            let [x, y] = values[..] else {
                anyhow::bail!("--point takes X,Y in metres, not {point:?}");
            };
            let location = spatial::locate(&folder, [x, y])
                .with_context(|| format!("failed to read {}", folder.display()))?;
            if json {
                print_json(&location)?;
            } else {
                match location.cell {
                    Some([col, row]) => println!(
                        "Cell column {col}, row {row} from the top of map.pgm: {}{}",
                        location.occupancy.as_deref().unwrap_or("?"),
                        if location.in_keepout == Some(true) {
                            ", in a keepout zone"
                        } else {
                            ""
                        }
                    ),
                    None => println!("Outside the map"),
                }
                if let Some([dx, dy]) = location.drawing_point {
                    println!("Drawing point: ({dx}, {dy})");
                }
                for region in &location.regions {
                    println!(
                        "From {} ({}): {}{}",
                        region.id,
                        region.class.name(),
                        region.source.kind,
                        region
                            .source
                            .layer
                            .as_ref()
                            .map(|l| format!(" on layer {l}"))
                            .unwrap_or_default()
                    );
                }
            }
        }
        Command::Overlay {
            folder,
            path,
            drawing,
            output,
            json,
        } => {
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            let value: serde_json::Value = serde_json::from_str(&text)
                .with_context(|| format!("{} is not JSON", path.display()))?;
            let report = spatial::overlay(&folder, &value, drawing.as_deref(), &output)
                .with_context(|| format!("failed to read {}", folder.display()))?;
            if json {
                print_json(&report)?;
            } else {
                for check in &report.checks {
                    println!("{:?}: {}: {}", check.severity, check.code, check.message);
                }
                match report.status {
                    OverlayStatus::Drawn => println!(
                        "Drew the path ({} poses, {:.3} m) into {}",
                        report.poses,
                        report.length_m.unwrap_or(0.0),
                        output.display()
                    ),
                    OverlayStatus::PlanningFailed => {
                        println!("Planning failed: nothing drawn as a path")
                    }
                    OverlayStatus::Refused => println!("Not drawn"),
                }
            }
            if report.status != OverlayStatus::Drawn {
                std::process::exit(1);
            }
        }
        Command::Update {
            folder,
            drawing,
            spec,
            annotations,
            expires,
            temporary,
            permanent,
            output,
            json,
        } => {
            if let Some(expires) = &expires {
                let now = chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now());
                anyhow::ensure!(parse_time(expires)? > now, "--expires {expires} has passed");
            }
            let mut persistence = std::collections::BTreeMap::new();
            for (ids, choice) in [
                (temporary, Persistence::Temporary),
                (permanent, Persistence::Permanent),
            ] {
                for id in ids {
                    anyhow::ensure!(
                        persistence.insert(id.clone(), choice).is_none(),
                        "{id} is given twice"
                    );
                }
            }
            let spec = spatial::load_spec(&spec)
                .with_context(|| format!("failed to read the specification {}", spec.display()))?;
            let size = std::fs::metadata(&annotations)
                .with_context(|| format!("failed to read {}", annotations.display()))?
                .len();
            anyhow::ensure!(
                size <= 64 * 1024 * 1024,
                "{} is {size} bytes; at most 64 MiB are read",
                annotations.display()
            );
            let mut notes: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&annotations)?)
                    .with_context(|| format!("{} is not JSON", annotations.display()))?;
            if notes.get("sessionId").is_some() {
                notes = notes["annotations"].take();
            }
            let notes: AnnotationSet = serde_json::from_value(notes).with_context(|| {
                format!(
                    "{} is neither an annotation sidecar nor a session",
                    annotations.display()
                )
            })?;
            let document = sdk::index_path(&drawing, &Default::default(), IndexOptions::default())
                .with_context(|| format!("failed to read {}", drawing.display()))?;
            let report = update::propose(
                &folder,
                &drawing,
                &spec,
                &document.manifest,
                &notes,
                &UpdateOptions {
                    expires,
                    persistence,
                },
                &output,
            )?;
            if json {
                print_json(&report)?;
            } else {
                for change in &report.changes {
                    let cells: Vec<String> = change
                        .changed
                        .iter()
                        .map(|c| format!("{} cell(s) {} -> {}", c.cells, c.from, c.to))
                        .collect();
                    let action = match change.action {
                        update::Action::TemporaryKeepout => "temporary keepout",
                        update::Action::AddElement => "added to the drawing",
                        update::Action::RemoveElement => "taken off the drawing",
                    };
                    match &change.by_hand {
                        Some(why) => println!(
                            "{}: {} is to be {action} by hand: {why}",
                            change.annotation, change.element
                        ),
                        None => println!(
                            "{}: {} {action}: {}",
                            change.annotation,
                            change.element,
                            if cells.is_empty() {
                                "no cell changes".into()
                            } else {
                                cells.join(", ")
                            }
                        ),
                    }
                }
                for left in &report.not_used {
                    println!(
                        "not used {} ({}): {}",
                        left.annotation, left.reason, left.message
                    );
                }
                for note in &report.notes {
                    println!("note: {note}");
                }
                println!(
                    "{}: {} cell(s) differ, {} region(s) as before, in {}",
                    report.status,
                    report.changed_cells,
                    report.unchanged_regions,
                    output.display()
                );
            }
            if report.proposed.is_none()
                || report.changes.iter().any(|change| !change.applied)
                || report.not_used.iter().any(update::NotUsed::accepted)
            {
                std::process::exit(1);
            }
        }
        Command::Schema => print!("{}", spatial::JSON_SCHEMA),
    }
    Ok(())
}
