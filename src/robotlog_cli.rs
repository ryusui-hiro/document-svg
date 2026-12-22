//! `docsvg robotlog`: a ROS 2 recording (MCAP) read as a video, and a
//! model's findings about it put on the floor plan.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::{Parser, Subcommand, ValueEnum};
use document_svg::motion::video::{FrameRequest, ReadRequest, VideoLimits, parse_crop, parse_size};
use document_svg::robotlog::{
    self, DEVIATIONS_JSON_SCHEMA, Deviations, FINDINGS_JSON_SCHEMA, Findings, Options,
    RECORD_SCHEMA, ReadRecord, RobotLog, TimeSource,
};
use document_svg::sdk::{self, IndexOptions};
use serde_json::{Value, json};

const RECORD: &str = "read.json";

#[derive(Debug, Parser)]
#[command(
    name = "docsvg robotlog",
    about = "Read a ROS 2 recording (MCAP, as rosbag2 writes it) without ROS: the robot's camera as a video for a model that asks for intervals, with where the robot was in every frame, and the model's findings put on the calibrated floor plan",
    after_help = "Examples:\n  docsvg robotlog topics run.mcap\n  docsvg robotlog read run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose --metadata\n  docsvg robotlog read run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose --start 12 --end 16 --fps 2 --output reads/1\n  docsvg robotlog findings run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \\\n      --findings findings.json --read reads/1 --map maps/floor1 --drawing floor.svg --output notes.json\n  docsvg robotlog deviations run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose --laser /scan --camera-fov 70 \\\n      --deviations deviations.json --read reads/1 --map maps/floor1 --drawing floor.svg --output changes.json\n  docsvg robotlog schema > robotlog-findings-1.0.schema.json\n\nRead are sensor_msgs CompressedImage (JPEG, PNG), Image (rgb8, bgr8, mono8) and\nLaserScan, geometry_msgs PoseWithCovarianceStamped and tf2_msgs TFMessage.\nEach second asked for gets the recorded frame nearest to it, with the difference;\nno frame is made up. The recording is only read: docsvg sends nothing anywhere,\ncalls no model and commands no robot.\n\nExit status 0 when everything asked for was returned or placed, 1 when a frame is\nmissing, a finding or deviation has no place, or the log or request was refused."
)]
pub struct RobotLogCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Clock {
    Auto,
    Stamp,
    Log,
}

#[derive(Debug, clap::Args)]
struct LogArgs {
    /// The recording (.mcap).
    log: PathBuf,

    /// The camera's topic (docsvg robotlog topics lists them).
    #[arg(long, value_name = "TOPIC")]
    camera: String,

    /// The topic positions come from: a PoseWithCovarianceStamped such as /amcl_pose, or /tf.
    #[arg(long, value_name = "TOPIC")]
    pose: Option<String>,

    /// With --pose /tf: the map's frame.
    #[arg(long, value_name = "FRAME", default_value = "map")]
    map_frame: String,

    /// The robot's own frame.
    #[arg(long, value_name = "FRAME", default_value = "base_link")]
    base_frame: String,

    /// Which clock orders the messages. auto takes their stamps when they agree with the recorder's clock.
    #[arg(long, value_enum, default_value = "auto")]
    time: Clock,

    /// Furthest a recorded frame may be from the second asked for.
    #[arg(long, value_name = "SECONDS", default_value_t = 0.5)]
    max_frame_offset: f64,

    /// Longest gap between two positions that is interpolated.
    #[arg(long, value_name = "SECONDS", default_value_t = 1.0)]
    max_pose_gap: f64,
}

impl LogArgs {
    fn options(&self) -> Options {
        Options {
            pose: self.pose.clone(),
            map_frame: self.map_frame.clone(),
            base_frame: self.base_frame.clone(),
            time: match self.time {
                Clock::Auto => TimeSource::Auto,
                Clock::Stamp => TimeSource::Stamp,
                Clock::Log => TimeSource::Log,
            },
            max_frame_offset: self.max_frame_offset,
            max_pose_gap: self.max_pose_gap,
            ..Options::new(self.camera.clone())
        }
    }

    fn open(&self, options: &Options) -> anyhow::Result<RobotLog> {
        RobotLog::open(&self.log, options)
            .with_context(|| format!("failed to read {}", self.log.display()))
    }
}

#[derive(Debug, Subcommand)]
enum Command {
    /// List the recording's topics, their types and what each can be read as.
    Topics {
        /// The recording (.mcap).
        log: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Return the recorded frames of an interval as PNG, with read.json: the difference to each second asked for and where the robot was.
    Read {
        #[command(flatten)]
        log: LogArgs,
        /// Say how long, how large and how fast the video is, and how good its times and positions are.
        #[arg(long, conflicts_with_all = ["request", "start", "end", "output"])]
        metadata: bool,
        /// A read request as JSON, such as a model's video_read_call.
        #[arg(long, value_name = "FILE", conflicts_with_all = ["start", "end", "fps", "size", "crop"])]
        request: Option<PathBuf>,
        /// Seconds from the camera's first message.
        #[arg(long, requires = "end")]
        start: Option<f64>,
        /// Not included.
        #[arg(long, requires = "start")]
        end: Option<f64>,
        #[arg(long, requires = "start", default_value_t = 1.0)]
        fps: f64,
        /// WIDTHxHEIGHT or WIDTH of the returned frames.
        #[arg(long, requires = "start")]
        size: Option<String>,
        /// The part of the camera's picture to return, in its pixels.
        #[arg(
            long,
            value_name = "X,Y,WIDTH,HEIGHT",
            value_delimiter = ',',
            requires = "start"
        )]
        crop: Vec<f64>,
        /// New folder for the frames and read.json.
        #[arg(short, long, value_name = "DIR")]
        output: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Put a model's timed findings on the floor plan as annotations for a person to review.
    Findings {
        #[command(flatten)]
        log: LogArgs,
        /// The findings (docsvg robotlog schema).
        #[arg(long, value_name = "FILE")]
        findings: PathBuf,
        /// A folder of docsvg robotlog read, or its read.json. Repeatable.
        #[arg(long, value_name = "DIR", required = true)]
        read: Vec<PathBuf>,
        /// The folder docsvg spatial map wrote.
        #[arg(long, value_name = "DIR")]
        map: PathBuf,
        /// The drawing that map was made from.
        #[arg(long, value_name = "FILE")]
        drawing: PathBuf,
        /// A LaserScan topic: with --camera-fov, a finding that says where in the frame it is goes to what the laser met there.
        #[arg(long, value_name = "TOPIC")]
        laser: Option<String>,
        /// How wide the camera sees.
        #[arg(long, value_name = "DEGREES")]
        camera_fov: Option<f64>,
        /// Where the camera is on the robot, in metres and degrees from its own frame. Default: from the log's transforms.
        #[arg(
            long,
            value_name = "X,Y,YAW",
            value_delimiter = ',',
            allow_hyphen_values = true
        )]
        camera_mount: Vec<f64>,
        /// New annotation sidecar.
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Find where the differences a model saw between the surroundings and the drawing are. The laser has to confirm each; what it does not is reported unlocated.
    Deviations {
        #[command(flatten)]
        log: LogArgs,
        /// The differences (docsvg robotlog schema --deviations).
        #[arg(long, value_name = "FILE")]
        deviations: PathBuf,
        /// A folder of docsvg robotlog read, or its read.json. Repeatable.
        #[arg(long, value_name = "DIR", required = true)]
        read: Vec<PathBuf>,
        /// The folder docsvg spatial map wrote.
        #[arg(long, value_name = "DIR")]
        map: PathBuf,
        /// The drawing that map was made from.
        #[arg(long, value_name = "FILE")]
        drawing: PathBuf,
        /// The LaserScan topic.
        #[arg(long, value_name = "TOPIC")]
        laser: String,
        /// How wide the camera sees.
        #[arg(long, value_name = "DEGREES")]
        camera_fov: f64,
        /// Where the camera is on the robot, in metres and degrees from its own frame. Default: from the log's transforms.
        #[arg(
            long,
            value_name = "X,Y,YAW",
            value_delimiter = ',',
            allow_hyphen_values = true
        )]
        camera_mount: Vec<f64>,
        /// New annotation sidecar.
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Print the JSON Schema of findings, for Structured Outputs.
    Schema {
        /// Of deviations instead.
        #[arg(long)]
        deviations: bool,
    },
}

fn parse_mount(values: &[f64]) -> anyhow::Result<Option<[f64; 3]>> {
    match values {
        [] => Ok(None),
        [x, y, yaw] => Ok(Some([*x, *y, *yaw])),
        _ => bail!("--camera-mount is X,Y in metres and YAW in degrees"),
    }
}

fn read_limited(path: &Path, limit: u64) -> anyhow::Result<Vec<u8>> {
    let size = std::fs::metadata(path)
        .with_context(|| format!("failed to read {}", path.display()))?
        .len();
    if size > limit {
        bail!(
            "{} is {size} bytes; at most {limit} are read",
            path.display()
        );
    }
    std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))
}

fn write_new(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    std::fs::File::create_new(path)
        .and_then(|mut file| file.write_all(bytes))
        .with_context(|| format!("failed to write {}", path.display()))
}

fn pretty(value: &impl serde::Serialize) -> anyhow::Result<Vec<u8>> {
    let mut text = serde_json::to_vec_pretty(value)?;
    text.push(b'\n');
    Ok(text)
}

fn read_record(path: &Path) -> anyhow::Result<ReadRecord> {
    let path = if path.is_dir() {
        path.join(RECORD)
    } else {
        path.to_path_buf()
    };
    let record: ReadRecord = serde_json::from_slice(&read_limited(&path, 16 * 1024 * 1024)?)
        .with_context(|| format!("{} is not a read record", path.display()))?;
    if record.schema != RECORD_SCHEMA {
        bail!("{} is not a {RECORD_SCHEMA} record", path.display());
    }
    Ok(record)
}

pub fn run(cli: RobotLogCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Schema { deviations: false } => print!("{FINDINGS_JSON_SCHEMA}"),
        Command::Schema { deviations: true } => print!("{DEVIATIONS_JSON_SCHEMA}"),
        Command::Deviations {
            log,
            deviations,
            read,
            map,
            drawing,
            laser,
            camera_fov,
            camera_mount,
            output,
            json,
        } => {
            let options = Options {
                laser: Some(laser),
                camera_fov: Some(camera_fov),
                camera_mount: parse_mount(&camera_mount)?,
                ..log.options()
            };
            let given: Deviations =
                serde_json::from_slice(&read_limited(&deviations, 4 * 1024 * 1024)?).with_context(
                    || {
                        format!(
                            "{} is not {} (docsvg robotlog schema --deviations prints the schema)",
                            deviations.display(),
                            robotlog::DEVIATIONS_SCHEMA
                        )
                    },
                )?;
            let reads = read
                .iter()
                .map(|path| read_record(path))
                .collect::<anyhow::Result<Vec<_>>>()?;
            let document = sdk::index_path(&drawing, &Default::default(), IndexOptions::default())
                .with_context(|| format!("failed to read {}", drawing.display()))?;
            let mut opened = log.open(&options)?;
            let report =
                robotlog::locate_deviations(&mut opened, &map, &document.manifest, &given, &reads)?;
            write_new(&output, &pretty(&report.annotations)?)?;
            if json {
                crate::write_json_report(&report)?;
            } else {
                for annotation in &report.annotations.annotations {
                    let value = annotation.body.value.clone().unwrap_or_default();
                    println!(
                        "located {} ({}): {} laser return(s) {} m from the camera{}",
                        annotation.id,
                        annotation.body.label.as_deref().unwrap_or_default(),
                        value["laser"]["returns"],
                        value["laser"]["distance_m"],
                        value["deviation"]["region"]
                            .as_str()
                            .map(|region| format!(", {region}"))
                            .unwrap_or_default()
                    );
                }
                for left in &report.unlocated {
                    println!(
                        "unlocated {} ({}): {}",
                        left.deviation.id, left.reason, left.message
                    );
                }
                println!(
                    "{} located, {} not. A person accepts or rejects each; docsvg spatial update makes a map proposal from the accepted ones.",
                    report.located.len(),
                    report.unlocated.len()
                );
            }
            if !report.unlocated.is_empty() {
                std::process::exit(1);
            }
        }
        Command::Topics { log, json } => {
            let topics = robotlog::topics(&log)
                .with_context(|| format!("failed to read {}", log.display()))?;
            if json {
                return crate::write_json_report(&topics);
            }
            for topic in topics {
                println!(
                    "{} {} ({} message(s)): {}",
                    topic.topic,
                    topic.kind.as_deref().unwrap_or("of an unknown type"),
                    topic.messages,
                    topic.usable_as.unwrap_or("not read")
                );
            }
        }
        Command::Read {
            log,
            metadata,
            request,
            start,
            end,
            fps,
            size,
            crop,
            output,
            json,
        } => {
            let limits = VideoLimits::default();
            if metadata {
                let metadata = log.open(&log.options())?.metadata(&limits);
                if json {
                    return crate::write_json_report(&metadata);
                }
                println!(
                    "{}: video {} of {} s, {} × {} pixels, about {} fps, {} frame(s), {:.0} % with a position{}",
                    log.log.display(),
                    metadata.video_id,
                    metadata.duration_seconds,
                    metadata.width,
                    metadata.height,
                    metadata.source_fps,
                    metadata.frames,
                    metadata.frames_with_pose * 100.0,
                    metadata
                        .pose_frame
                        .map(|frame| format!(" in frame {frame}"))
                        .unwrap_or_default()
                );
                for (topic, offset) in &metadata.clock_offsets {
                    println!("{topic}: stamps {offset} s from the recorder's clock");
                }
                for note in &metadata.notes {
                    println!("note: {note}");
                }
                return Ok(());
            }
            let Some(output) = output else {
                bail!("give --output DIR for the frames and {RECORD}, or --metadata");
            };
            let (request, ignored) = match (&request, start, end) {
                (Some(path), _, _) => {
                    let value: Value = serde_json::from_slice(&read_limited(path, 1024 * 1024)?)
                        .with_context(|| format!("{} is not JSON", path.display()))?;
                    ReadRequest::from_value(&value)?
                }
                (None, Some(start_seconds), Some(end_seconds)) => {
                    let size = match &size {
                        None => None,
                        Some(text) if text.contains(['x', 'X']) => parse_size(&json!(text))?,
                        Some(text) => parse_size(&json!({"width": text.trim().parse::<u64>()
                            .context("--size is WIDTHxHEIGHT or WIDTH")?}))?,
                    };
                    let crop = match crop.as_slice() {
                        [] => None,
                        [x, y, w, h] => parse_crop(&json!([x, y, w, h]))?,
                        _ => bail!("--crop is X,Y,WIDTH,HEIGHT in the camera's pixels"),
                    };
                    let request = ReadRequest {
                        video_id: None,
                        start_seconds,
                        end_seconds,
                        frames: Some(FrameRequest { fps, size, crop }),
                        audio: false,
                    };
                    (request, Vec::new())
                }
                _ => bail!("give --start and --end, --request FILE or --metadata"),
            };
            if output.try_exists()? && std::fs::read_dir(&output)?.next().transpose()?.is_some() {
                bail!(
                    "{} is not empty; use a fresh output folder",
                    output.display()
                );
            }
            let read = log.open(&log.options())?.read(&request, &limits)?;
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
            write_new(&output.join(RECORD), &pretty(&read.record)?)?;
            if json {
                crate::write_json_report(&json!({
                    "output": output,
                    "frames": files,
                    "ignored_fields": ignored,
                    "record": read.record,
                }))?;
            } else {
                for frame in &read.record.frames {
                    let place = match (&frame.pose, &frame.pose_missing) {
                        (Some(pose), _) => format!(
                            "at ({:.3}, {:.3}) m, {:.1}° in {}{}",
                            pose.x,
                            pose.y,
                            pose.yaw.to_degrees(),
                            pose.frame_id,
                            if pose.interpolated {
                                ", interpolated"
                            } else {
                                ""
                            }
                        ),
                        (None, why) => {
                            format!("no position: {}", why.as_deref().unwrap_or("unknown"))
                        }
                    };
                    println!(
                        "frame {} at {:.3} s ({:+.3} s from {:.3} s): {place}",
                        frame.sequence,
                        frame.timestamp_seconds,
                        frame.offset_seconds,
                        frame.requested_seconds
                    );
                }
                for frame in &read.record.missing {
                    println!(
                        "no frame for {:.3} s: {}",
                        frame.requested_seconds, frame.reason
                    );
                }
                for field in &ignored {
                    println!("note: {field} is not read");
                }
                for note in &read.record.notes {
                    println!("note: {note}");
                }
                println!("{} frame(s) into {}", read.frames.len(), output.display());
            }
            if !read.record.missing.is_empty() {
                std::process::exit(1);
            }
        }
        Command::Findings {
            log,
            findings,
            read,
            map,
            drawing,
            laser,
            camera_fov,
            camera_mount,
            output,
            json,
        } => {
            let options = Options {
                laser,
                camera_fov,
                camera_mount: parse_mount(&camera_mount)?,
                ..log.options()
            };
            let given: Findings =
                serde_json::from_slice(&read_limited(&findings, 4 * 1024 * 1024)?).with_context(
                    || {
                        format!(
                            "{} is not {} (docsvg robotlog schema prints the schema)",
                            findings.display(),
                            robotlog::FINDINGS_SCHEMA
                        )
                    },
                )?;
            let reads = read
                .iter()
                .map(|path| read_record(path))
                .collect::<anyhow::Result<Vec<_>>>()?;
            let document = sdk::index_path(&drawing, &Default::default(), IndexOptions::default())
                .with_context(|| format!("failed to read {}", drawing.display()))?;
            let mut opened = log.open(&options)?;
            let report =
                robotlog::annotate_findings(&mut opened, &map, &document.manifest, &given, &reads)?;
            write_new(&output, &pretty(&report.annotations)?)?;
            if json {
                crate::write_json_report(&report)?;
            } else {
                for annotation in &report.annotations.annotations {
                    let value = annotation.body.value.clone().unwrap_or_default();
                    println!(
                        "placed {} at map point {} (from the {})",
                        annotation.id,
                        value["map_point"],
                        value["place_from"].as_str().unwrap_or_default()
                    );
                }
                for left in &report.unplaced {
                    println!(
                        "unplaced {} ({}): {}",
                        left.finding.id, left.reason, left.message
                    );
                }
                println!(
                    "{} placed, {} not. Every annotation needs a person's review.",
                    report.placed.len(),
                    report.unplaced.len()
                );
            }
            if !report.unplaced.is_empty() {
                std::process::exit(1);
            }
        }
    }
    Ok(())
}
