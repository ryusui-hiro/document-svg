//! ROS 2 recordings read without ROS: a robot's camera as a video for a
//! model that asks for intervals, with where the robot was in every frame.
//!
//! [`RobotLog::open`] reads an MCAP file, as rosbag2 writes it, once from
//! the front: the camera's messages are listed, poses are kept, and nothing
//! else is. [`RobotLog::read`] answers the request [`crate::motion::video`]
//! answers for an SVG (an interval, a rate, a size, a crop) with the frames
//! that were recorded. [`annotate_findings`] puts a model's timed findings
//! on the floor plan [`crate::spatial`] calibrated.
//!
//! Decisions, in one place:
//!
//! - **No frame is made up.** Each second asked for gets the camera message
//!   nearest to it, with the difference; one further away than
//!   [`Options::max_frame_offset`] is reported missing.
//! - **Time.** Seconds from the first camera message. A message's own stamp
//!   is used when every topic read has one that keeps within
//!   [`CLOCK_TOLERANCE`] of the recorder's clock, else the recorder's clock
//!   for all of them. The choice is part of the revision.
//! - **Position.** Interpolated between two samples at most
//!   [`Options::max_pose_gap`] apart, taken from one sample at most half of
//!   that away, or missing. Never carried further.
//! - **Places.** From the log and the calibration only. A model says when,
//!   and at most how far across the picture; it is never asked where.
//! - **Safety.** Sizes are capped, nothing is sent anywhere, no command goes
//!   to a robot.

mod cdr;
mod deviations;
mod findings;
mod mcap;

use std::collections::BTreeMap;
use std::fs::File;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::motion::video::{
    Crop, ReadFrame, ReadRequest, RenderSettings, VideoLimits, frame_layout, sample_times,
};
use crate::motion::{Limits, MotionError};
use crate::sdk::manifest::sha256_hex;
use cdr::Transform;

pub use deviations::{
    DEVIATIONS_JSON_SCHEMA, DEVIATIONS_SCHEMA, Deviations, DeviationsReport, SeenDeviation,
    Unlocated, locate_deviations,
};
pub use findings::{
    FINDINGS_JSON_SCHEMA, FINDINGS_SCHEMA, Finding, Findings, FindingsReport, UnplacedFinding,
    annotate_findings,
};

/// The schema name of a [`ReadRecord`].
pub const RECORD_SCHEMA: &str = "document-svg/robotlog-read";
/// Its version, and that of findings.
pub const SCHEMA_VERSION: &str = "1.0";
/// The message types read, by what they are used for.
pub const CAMERA_TYPES: [&str; 2] = [cdr::COMPRESSED_IMAGE, cdr::IMAGE];
pub const POSE_TYPES: [&str; 2] = [cdr::POSE, cdr::TF];
pub const LASER_TYPE: &str = cdr::LASER;
/// The topic fixed transforms are always read from.
pub const TF_STATIC: &str = "/tf_static";
/// How far, in seconds, stamps may be from the recorder's clock in the
/// middle of a topic and still be taken as the same clock. Localisation
/// post-dates its transforms by about a second.
pub const CLOCK_TOLERANCE: f64 = 2.0;
/// Most messages of one topic kept or listed.
const MAX_MESSAGES: usize = 5_000_000;

/// Why a log, a request or a finding is refused.
#[derive(Debug)]
pub enum LogError {
    Io(std::io::Error),
    /// Damaged, or the request does not fit the log.
    Invalid(String),
    /// Something in the log, or of the request, that is not read.
    Unsupported(String),
    /// Over a size limit.
    Limit(String),
}

impl std::fmt::Display for LogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(problem) => write!(f, "{problem}"),
            Self::Invalid(why) | Self::Limit(why) => f.write_str(why),
            Self::Unsupported(why) => write!(f, "not read: {why}"),
        }
    }
}

impl std::error::Error for LogError {}

impl From<std::io::Error> for LogError {
    fn from(problem: std::io::Error) -> Self {
        Self::Io(problem)
    }
}

impl From<MotionError> for LogError {
    fn from(problem: MotionError) -> Self {
        match problem {
            MotionError::Limit(why) => Self::Limit(why),
            other => Self::Invalid(other.to_string()),
        }
    }
}

/// Which clock orders the messages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimeSource {
    /// The messages' stamps when they agree with the recorder's clock.
    #[default]
    Auto,
    Stamp,
    Log,
}

/// What to read from a log.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// The camera's topic.
    pub camera: String,
    /// The topic positions come from: a `PoseWithCovarianceStamped`, or
    /// transforms (`TFMessage`) that lead from `map_frame` to `base_frame`.
    pub pose: Option<String>,
    /// A `LaserScan` topic, to place what a finding points at in a picture.
    pub laser: Option<String>,
    pub map_frame: String,
    pub base_frame: String,
    pub time: TimeSource,
    /// Seconds.
    pub max_frame_offset: f64,
    /// Seconds.
    pub max_pose_gap: f64,
    /// Where the camera is on the robot: x and y in metres and the yaw in
    /// degrees, in `base_frame`. Else the log's transforms say.
    pub camera_mount: Option<[f64; 3]>,
    /// How wide the camera sees, in degrees.
    pub camera_fov: Option<f64>,
}

impl Options {
    /// The defaults for the camera topic `camera`.
    #[must_use]
    pub fn new(camera: impl Into<String>) -> Self {
        Self {
            camera: camera.into(),
            pose: None,
            laser: None,
            map_frame: "map".into(),
            base_frame: "base_link".into(),
            time: TimeSource::Auto,
            max_frame_offset: 0.5,
            max_pose_gap: 1.0,
            camera_mount: None,
            camera_fov: None,
        }
    }

    fn check(&self) -> Result<(), LogError> {
        let positive = |value: f64| value.is_finite() && value > 0.0 && value <= 3_600.0;
        if !positive(self.max_frame_offset) || !positive(self.max_pose_gap) {
            return Err(LogError::Invalid(
                "the frame offset and the pose gap are seconds above 0".into(),
            ));
        }
        if self
            .camera_fov
            .is_some_and(|fov| !(fov > 0.0 && fov < 180.0))
        {
            return Err(LogError::Invalid(
                "the camera's field of view is between 0 and 180 degrees".into(),
            ));
        }
        if self
            .camera_mount
            .is_some_and(|mount| mount.iter().any(|value| !value.is_finite()))
        {
            return Err(LogError::Invalid(
                "the camera's mount is x and y in metres and a yaw in degrees".into(),
            ));
        }
        Ok(())
    }
}

/// A topic of a log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Topic {
    pub topic: String,
    /// `None` when the log holds no definition of its messages.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub messages: u64,
    /// `camera`, `pose`, `laser`, or `None` when it is not read.
    pub usable_as: Option<&'static str>,
}

fn usable_as(schema: Option<&str>, encoding: &str) -> Option<&'static str> {
    let schema = schema.filter(|_| encoding == "cdr")?;
    if CAMERA_TYPES.contains(&schema) {
        Some("camera")
    } else if POSE_TYPES.contains(&schema) {
        Some("pose")
    } else if schema == LASER_TYPE {
        Some("laser")
    } else {
        None
    }
}

/// The topics of the log at `path`, by name.
pub fn topics(path: &Path) -> Result<Vec<Topic>, LogError> {
    let mut counts: BTreeMap<u16, u64> = BTreeMap::new();
    let (_, scan) = mcap::Reader::scan(File::open(path)?, &mut |message| {
        *counts.entry(message.channel.id).or_default() += 1;
        Ok(())
    })?;
    let mut found: Vec<Topic> = scan
        .channels
        .values()
        .map(|channel| Topic {
            topic: channel.topic.clone(),
            kind: channel.schema.clone(),
            messages: counts.get(&channel.id).copied().unwrap_or(0),
            usable_as: usable_as(channel.schema.as_deref(), &channel.encoding),
        })
        .collect();
    found.sort_by(|a, b| a.topic.cmp(&b.topic));
    Ok(found)
}

/// A message's two times, in nanoseconds, and once the clock is chosen the
/// one used.
#[derive(Clone, Copy, Debug)]
struct Times {
    stamp: u64,
    log: u64,
    used: u64,
}

impl Times {
    fn new(stamp: u64, log: u64) -> Self {
        Self {
            stamp,
            log,
            used: log,
        }
    }

    fn offset(&self) -> i128 {
        i128::from(self.stamp) - i128::from(self.log)
    }
}

/// A message read again when it is needed.
#[derive(Clone, Copy)]
struct Listed {
    times: Times,
    channel: u16,
    place: mcap::Place,
}

/// Samples of one transform over time.
struct Track {
    parent: String,
    samples: Vec<(Times, Transform)>,
}

/// A position found for a time.
#[derive(Clone, Copy, Debug)]
struct Sampled {
    transform: Transform,
    interpolated: bool,
    /// From the time asked for to the nearest sample.
    offset: f64,
    nearest: usize,
}

fn seconds_between(from: u64, to: u64) -> f64 {
    (i128::from(to) - i128::from(from)) as f64 / 1e9
}

fn micro(seconds: f64) -> f64 {
    (seconds * 1e6).round() / 1e6
}

/// The nearest item to `time` in a list ordered by time.
fn nearest<T>(items: &[T], time: u64, of: impl Fn(&T) -> u64) -> Option<usize> {
    let after = items.partition_point(|item| of(item) < time);
    let before = after.checked_sub(1);
    match (before, items.get(after)) {
        (Some(before), Some(next)) => Some(if time - of(&items[before]) <= of(next) - time {
            before
        } else {
            after
        }),
        (Some(before), None) => Some(before),
        (None, Some(_)) => Some(after),
        (None, None) => None,
    }
}

fn sample(samples: &[(Times, Transform)], time: u64, gap: f64) -> Result<Sampled, String> {
    let near = nearest(samples, time, |(times, _)| times.used).ok_or("there is none")?;
    let offset = seconds_between(time, samples[near].0.used);
    let after = samples.partition_point(|(times, _)| times.used <= time);
    if let (Some(before), Some((next, b))) = (after.checked_sub(1), samples.get(after)) {
        let (last, a) = &samples[before];
        let span = seconds_between(last.used, next.used);
        if span <= gap {
            let part = seconds_between(last.used, time) / span;
            return Ok(Sampled {
                transform: a.between(b, part),
                interpolated: part > 0.0,
                offset,
                nearest: near,
            });
        }
    }
    if offset.abs() <= gap / 2.0 {
        return Ok(Sampled {
            transform: samples[near].1,
            interpolated: false,
            offset,
            nearest: near,
        });
    }
    Err(format!("the nearest is {:.3} s away", offset.abs()))
}

/// Where the robot was, in the map frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PoseRecord {
    pub frame_id: String,
    /// Metres.
    pub x: f64,
    pub y: f64,
    /// Radians, counter-clockwise from the frame's +x.
    pub yaw: f64,
    /// The topic it comes from.
    pub source: String,
    /// Between two samples, rather than one of them.
    pub interpolated: bool,
    /// From the frame to the nearest sample, in seconds; the largest one
    /// when several transforms make up the pose.
    pub sample_offset_seconds: f64,
    /// Of the nearest sample: xx, xy, yy in m² and yaw in rad². `None` when
    /// the log gives none.
    pub covariance: Option<[f64; 4]>,
}

/// A returned frame, without its pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameRecord {
    pub sequence: usize,
    /// What the request's interval and rate ask for.
    pub requested_seconds: f64,
    /// When the frame was recorded.
    pub timestamp_seconds: f64,
    /// Recorded less requested.
    pub offset_seconds: f64,
    /// The message's times, in seconds since 1970 as text: a JSON number
    /// does not hold nanoseconds.
    pub stamp: String,
    pub log_time: String,
    /// Of the PNG returned.
    pub sha256: String,
    /// Of the message in the log.
    pub message_sha256: String,
    pub pose: Option<PoseRecord>,
    /// Why there is no pose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose_missing: Option<String>,
}

/// A second asked for that no frame is returned for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MissingFrame {
    pub requested_seconds: f64,
    pub reason: String,
}

/// What a log is read as.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub log_sha256: String,
    pub camera: String,
    /// `stamp` or `log`.
    pub time: TimeSource,
}

impl Source {
    /// One value for this log read as this video.
    #[must_use]
    pub fn revision(&self) -> String {
        sha256_hex(
            format!(
                "{RECORD_SCHEMA}\n{}\n{}\n{:?}",
                self.log_sha256, self.camera, self.time
            )
            .as_bytes(),
        )
    }

    /// The `video_id` an app can give the reader.
    #[must_use]
    pub fn video_id(&self) -> String {
        format!("docsvg-robot-{}", &self.revision()[..24])
    }
}

/// How long, how large and how fast, for a reader's first question.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Metadata {
    pub schema: &'static str,
    pub schema_version: &'static str,
    pub video_id: String,
    pub revision: String,
    pub source: Source,
    pub duration_seconds: f64,
    pub width: u32,
    pub height: u32,
    /// The camera's usual rate.
    pub source_fps: f64,
    pub frames: usize,
    pub has_audio: bool,
    /// Second 0, in seconds since 1970.
    pub start_time: String,
    /// Stamp less recorder's clock in the middle of each topic, in seconds.
    pub clock_offsets: BTreeMap<String, f64>,
    /// The part of the frames that have a pose, 0 to 1.
    pub frames_with_pose: f64,
    pub pose_frame: Option<String>,
    pub limits: VideoLimits,
    pub notes: Vec<String>,
}

/// What one read returned, the evidence a finding rests on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReadRecord {
    pub schema: String,
    pub schema_version: String,
    pub video_id: String,
    pub revision: String,
    pub source: Source,
    pub request: ReadRequest,
    pub render: Option<RenderSettings>,
    pub frames: Vec<FrameRecord>,
    pub missing: Vec<MissingFrame>,
    pub notes: Vec<String>,
}

/// The frames of one read and their record.
#[derive(Clone, Debug, PartialEq)]
pub struct Read {
    pub frames: Vec<ReadFrame>,
    pub record: ReadRecord,
}

/// A log open as one camera's video.
pub struct RobotLog {
    reader: mcap::Reader<File>,
    options: Options,
    source: Source,
    camera_schema: String,
    camera_frame: String,
    camera: Vec<Listed>,
    period: f64,
    size: [u32; 2],
    poses: Vec<(Times, Transform)>,
    covariances: Vec<[f64; 4]>,
    pose_frame: Option<String>,
    tracks: BTreeMap<String, Track>,
    fixed: BTreeMap<String, (String, Transform)>,
    laser: Vec<Listed>,
    offsets: BTreeMap<String, f64>,
    notes: Vec<String>,
}

fn clock(nanoseconds: u64) -> String {
    format!(
        "{}.{:09}",
        nanoseconds / 1_000_000_000,
        nanoseconds % 1_000_000_000
    )
}

fn full<T>(list: &[T], topic: &str) -> Result<(), LogError> {
    if list.len() >= MAX_MESSAGES {
        return Err(LogError::Limit(format!(
            "{topic} holds more than {MAX_MESSAGES} messages"
        )));
    }
    Ok(())
}

/// The channel's type when it is one of `types`.
fn expect<'c>(channel: &'c mcap::Channel, types: &[&str]) -> Result<&'c str, LogError> {
    let Some(schema) = &channel.schema else {
        return Err(LogError::Unsupported(format!(
            "{}: the log holds no definition of its messages",
            channel.topic
        )));
    };
    if !types.contains(&schema.as_str()) || channel.encoding != "cdr" {
        return Err(LogError::Unsupported(format!(
            "{} holds {schema} ({}); {} in CDR is read here",
            channel.topic,
            channel.encoding,
            types.join(" or ")
        )));
    }
    Ok(schema)
}

impl RobotLog {
    /// Reads the log at `path` once.
    ///
    /// # Errors
    ///
    /// When it is not MCAP or is damaged, a topic is missing or holds a type
    /// that is not read, or a limit is passed.
    pub fn open(path: &Path, options: &Options) -> Result<Self, LogError> {
        options.check()?;
        let mut camera: Vec<Listed> = Vec::new();
        let mut camera_schema = String::new();
        let mut camera_frame = String::new();
        let mut laser: Vec<Listed> = Vec::new();
        let mut poses: Vec<(Times, Transform)> = Vec::new();
        let mut covariances: Vec<([f64; 4], u64)> = Vec::new();
        let mut pose_frame: Option<String> = None;
        let mut tracks: BTreeMap<String, Track> = BTreeMap::new();
        let mut fixed: BTreeMap<String, (String, Transform)> = BTreeMap::new();
        let (reader, scan) = mcap::Reader::scan(File::open(path)?, &mut |message| {
            let channel = message.channel;
            let topic = channel.topic.as_str();
            let listed = |stamp| Listed {
                times: Times::new(stamp, message.log_time),
                channel: channel.id,
                place: message.place,
            };
            if topic == options.camera {
                full(&camera, topic)?;
                camera_schema = expect(channel, &CAMERA_TYPES)?.to_owned();
                let header = cdr::header_of(message.data)?;
                if camera.is_empty() {
                    camera_frame = header.frame_id;
                }
                camera.push(listed(header.stamp));
            } else if options.laser.as_deref() == Some(topic) {
                full(&laser, topic)?;
                expect(channel, &[LASER_TYPE])?;
                laser.push(listed(cdr::header_of(message.data)?.stamp));
            } else if options.pose.as_deref() == Some(topic)
                && expect(channel, &POSE_TYPES)? == cdr::POSE
            {
                full(&poses, topic)?;
                let read = cdr::pose(message.data)?;
                match &pose_frame {
                    Some(frame) if *frame != read.header.frame_id => {
                        return Err(LogError::Invalid(format!(
                            "{topic} changes its frame from {frame:?} to {:?}",
                            read.header.frame_id
                        )));
                    }
                    Some(_) => {}
                    None => pose_frame = Some(read.header.frame_id),
                }
                let c = read.covariance;
                covariances.push(([c[0], c[1], c[7], c[35]], message.log_time));
                poses.push((Times::new(read.header.stamp, message.log_time), read.pose));
            } else if options.pose.as_deref() == Some(topic) || topic == TF_STATIC {
                expect(channel, &[cdr::TF])?;
                for edge in cdr::tf(message.data)? {
                    if topic == TF_STATIC {
                        fixed.insert(edge.child, (edge.header.frame_id, edge.transform));
                        continue;
                    }
                    let track = tracks.entry(edge.child).or_insert_with_key(|_| Track {
                        parent: edge.header.frame_id.clone(),
                        samples: Vec::new(),
                    });
                    if track.parent != edge.header.frame_id {
                        return Err(LogError::Invalid(format!(
                            "{topic} gives one frame two parents, {:?} and {:?}",
                            track.parent, edge.header.frame_id
                        )));
                    }
                    full(&track.samples, topic)?;
                    track.samples.push((
                        Times::new(edge.header.stamp, message.log_time),
                        edge.transform,
                    ));
                }
            }
            Ok(())
        })?;
        for topic in [
            Some(&options.camera),
            options.pose.as_ref(),
            options.laser.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if !scan
                .channels
                .values()
                .any(|channel| channel.topic == *topic)
            {
                let known: Vec<&str> = scan
                    .channels
                    .values()
                    .filter(|c| usable_as(c.schema.as_deref(), &c.encoding).is_some())
                    .map(|channel| channel.topic.as_str())
                    .collect();
                return Err(LogError::Invalid(format!(
                    "the log has no topic {topic:?}; those that can be read are {}",
                    if known.is_empty() {
                        "none".into()
                    } else {
                        known.join(", ")
                    }
                )));
            }
        }
        if camera.is_empty() {
            return Err(LogError::Invalid(format!(
                "{} holds no picture",
                options.camera
            )));
        }
        let mut notes: Vec<String> = scan
            .cut_short
            .iter()
            .map(|why| format!("the log was cut short: {why}. What comes before is read"))
            .collect();

        let mut clocks: BTreeMap<String, Vec<Times>> = BTreeMap::new();
        clocks.insert(
            options.camera.clone(),
            camera.iter().map(|m| m.times).collect(),
        );
        if let Some(topic) = &options.laser {
            clocks.insert(topic.clone(), laser.iter().map(|m| m.times).collect());
        }
        if let Some(topic) = &options.pose {
            let samples = tracks
                .values()
                .flat_map(|track| &track.samples)
                .chain(&poses)
                .map(|(times, _)| *times)
                .collect();
            clocks.insert(topic.clone(), samples);
        }
        let stamped = clocks.values().flatten().all(|times| times.stamp != 0);
        let mut offsets = BTreeMap::new();
        for (topic, times) in &clocks {
            let mut all: Vec<i128> = times.iter().map(Times::offset).collect();
            all.sort_unstable();
            if let Some(middle) = all.get(all.len() / 2) {
                offsets.insert(topic.clone(), micro(*middle as f64 / 1e9));
            }
        }
        let time = match options.time {
            TimeSource::Stamp if !stamped => {
                return Err(LogError::Invalid(
                    "some messages have no stamp of their own; use the recorder's clock".into(),
                ));
            }
            TimeSource::Auto => {
                let agree = offsets
                    .values()
                    .all(|offset| offset.abs() <= CLOCK_TOLERANCE);
                if stamped && agree {
                    TimeSource::Stamp
                } else {
                    notes.push(
                        if stamped {
                            "the stamps of a topic are not on the recorder's clock, so the recorder's clock is used: positions are off by the difference in delay between topics"
                        } else {
                            "some messages have no stamp, so the recorder's clock is used: positions are off by the difference in delay between topics"
                        }
                        .into(),
                    );
                    TimeSource::Log
                }
            }
            given => given,
        };
        let choose = |times: &mut Times| {
            times.used = if time == TimeSource::Stamp {
                times.stamp
            } else {
                times.log
            };
        };
        for message in camera.iter_mut().chain(&mut laser) {
            choose(&mut message.times);
        }
        camera.sort_by_key(|message| message.times.used);
        laser.sort_by_key(|message| message.times.used);
        for track in tracks.values_mut() {
            track
                .samples
                .iter_mut()
                .for_each(|(times, _)| choose(times));
            track.samples.sort_by_key(|(times, _)| times.used);
        }
        let mut together: Vec<_> = poses.into_iter().zip(covariances).collect();
        together
            .iter_mut()
            .for_each(|((times, _), _)| choose(times));
        together.sort_by_key(|((times, _), _)| times.used);
        let (poses, covariances): (Vec<_>, Vec<_>) = together
            .into_iter()
            .map(|(pose, (covariance, _))| (pose, covariance))
            .unzip();
        if !tracks.is_empty() {
            pose_frame = Some(options.map_frame.trim_start_matches('/').to_owned());
        }

        let mut gaps: Vec<u64> = camera
            .windows(2)
            .map(|pair| pair[1].times.used - pair[0].times.used)
            .filter(|gap| *gap > 0)
            .collect();
        gaps.sort_unstable();
        let period = gaps
            .get(gaps.len() / 2)
            .map_or(1.0, |gap| *gap as f64 / 1e9);
        let mut log = Self {
            reader,
            source: Source {
                log_sha256: scan.sha256,
                camera: options.camera.clone(),
                time,
            },
            options: options.clone(),
            camera_schema,
            camera_frame,
            camera,
            period,
            size: [0, 0],
            poses,
            covariances,
            pose_frame,
            tracks,
            fixed,
            laser,
            offsets,
            notes,
        };
        let (width, height) = log.picture(0)?.0.dimensions();
        log.size = [width, height];
        Ok(log)
    }

    /// What identifies this log as a video.
    #[must_use]
    pub fn source(&self) -> &Source {
        &self.source
    }

    fn start(&self) -> u64 {
        self.camera[0].times.used
    }

    /// Seconds from the first frame to one frame period after the last.
    #[must_use]
    pub fn duration(&self) -> f64 {
        let last = self.camera[self.camera.len() - 1].times.used;
        micro(seconds_between(self.start(), last) + self.period)
    }

    fn at(&self, seconds: f64) -> u64 {
        self.start()
            .saturating_add((seconds * 1e9).round().max(0.0) as u64)
    }

    fn picture(&mut self, index: usize) -> Result<(image::RgbImage, String), LogError> {
        let message = self.camera[index];
        let data = self
            .reader
            .again(message.place, message.channel, message.times.log)?;
        Ok((cdr::picture(&self.camera_schema, &data)?, sha256_hex(&data)))
    }

    /// The transform taking `child` coordinates to `ancestor`'s at `time`.
    fn between_frames(
        &self,
        ancestor: &str,
        child: &str,
        time: u64,
    ) -> Result<(Transform, bool, f64), String> {
        let ancestor = ancestor.trim_start_matches('/');
        let mut at = child.trim_start_matches('/');
        let mut whole = Transform::IDENTITY;
        let mut interpolated = false;
        let mut offset: f64 = 0.0;
        // A log's transforms can be wrong and lead in a circle.
        for _ in 0..=self.tracks.len() + self.fixed.len() {
            if at == ancestor {
                return Ok((whole, interpolated, offset));
            }
            if let Some(track) = self.tracks.get(at) {
                let found = sample(&track.samples, time, self.options.max_pose_gap)
                    .map_err(|why| format!("transform {} to {at}: {why}", track.parent))?;
                whole = found.transform.then(&whole);
                interpolated |= found.interpolated;
                if found.offset.abs() > offset.abs() {
                    offset = found.offset;
                }
                at = &track.parent;
            } else if let Some((parent, transform)) = self.fixed.get(at) {
                whole = transform.then(&whole);
                at = parent;
            } else {
                break;
            }
        }
        Err(format!(
            "the log has no transforms from {ancestor} to {child}"
        ))
    }

    /// Where the robot was at `time`.
    fn pose_at(&self, time: u64) -> Result<(Transform, PoseRecord), String> {
        let (Some(topic), Some(frame)) = (&self.options.pose, &self.pose_frame) else {
            return Err("no topic with positions was given or it is empty".into());
        };
        let (transform, interpolated, offset, covariance) = if self.poses.is_empty() {
            let (transform, interpolated, offset) =
                self.between_frames(frame, &self.options.base_frame, time)?;
            (transform, interpolated, offset, None)
        } else {
            let found = sample(&self.poses, time, self.options.max_pose_gap)
                .map_err(|why| format!("{topic}: {why}"))?;
            // All zeros stands for "not known", not for "exact".
            let covariance = Some(self.covariances[found.nearest])
                .filter(|c| c.iter().any(|v| *v != 0.0) && c.iter().all(|v| v.is_finite()));
            (
                found.transform,
                found.interpolated,
                found.offset,
                covariance,
            )
        };
        Ok((
            transform,
            PoseRecord {
                frame_id: frame.clone(),
                x: micro(transform.position[0]),
                y: micro(transform.position[1]),
                yaw: micro(transform.yaw()),
                source: topic.clone(),
                interpolated,
                sample_offset_seconds: micro(offset),
                covariance,
            },
        ))
    }

    /// How long the video is, its size and rate, and how good its times and
    /// positions are.
    #[must_use]
    pub fn metadata(&self, limits: &VideoLimits) -> Metadata {
        let placed = self
            .camera
            .iter()
            .filter(|message| self.pose_at(message.times.used).is_ok())
            .count();
        Metadata {
            schema: "document-svg/robotlog-video",
            schema_version: SCHEMA_VERSION,
            video_id: self.source.video_id(),
            revision: self.source.revision(),
            source: self.source.clone(),
            duration_seconds: self.duration(),
            width: self.size[0],
            height: self.size[1],
            source_fps: micro(1.0 / self.period),
            frames: self.camera.len(),
            has_audio: false,
            start_time: clock(self.start()),
            clock_offsets: self.offsets.clone(),
            frames_with_pose: micro(placed as f64 / self.camera.len() as f64),
            pose_frame: self.pose_frame.clone(),
            limits: limits.clone(),
            notes: self.notes.clone(),
        }
    }

    /// Answers one read with recorded frames. A frame nearest to two of the
    /// seconds asked for is returned once.
    ///
    /// # Errors
    ///
    /// When the request names another video, lies outside the recording, is
    /// over a limit, or no frame was recorded near any of its seconds.
    pub fn read(&mut self, request: &ReadRequest, limits: &VideoLimits) -> Result<Read, LogError> {
        let invalid = |why: String| Err(LogError::Invalid(why));
        let video_id = self.source.video_id();
        if let Some(asked) = &request.video_id
            && *asked != video_id
        {
            return invalid(format!(
                "video_id {asked} is not this log read this way: it is {video_id}; nothing was read"
            ));
        }
        let (start, end) = (request.start_seconds, request.end_seconds);
        if !(start.is_finite() && end.is_finite()) || start < 0.0 || end <= start {
            return invalid(format!(
                "an interval is 0 <= start_seconds < end_seconds; {start} to {end} was asked for"
            ));
        }
        if end > self.duration() + 1e-6 {
            return invalid(format!(
                "the recording is {} s long; {end} s is past its end",
                self.duration()
            ));
        }
        let mut notes = self.notes.clone();
        if request.audio {
            notes.push("a robot log is read without sound".into());
        }
        let mut frames = Vec::new();
        let mut records: Vec<FrameRecord> = Vec::new();
        let mut missing: Vec<MissingFrame> = Vec::new();
        let mut render = None;
        if let Some(wanted) = &request.frames {
            let times = sample_times(start, end, wanted.fps, limits)?;
            let mut wanted = *wanted;
            wanted.crop = wanted.crop.map(|crop| self.whole_pixels(crop));
            let layout = frame_layout(self.size, &wanted, limits, &Limits::default())?;
            let total = times.len() as u64 * u64::from(layout.width) * u64::from(layout.height);
            if total > limits.max_total_pixels {
                return Err(LogError::Limit(format!(
                    "{} frames of {} × {} is {total} pixels; at most {} are returned per read. Ask for fewer frames, a smaller size or a crop",
                    times.len(),
                    layout.width,
                    layout.height,
                    limits.max_total_pixels
                )));
            }
            let content = layout.content_box.map(f64::round);
            let mut last = None;
            let mut repeated = 0;
            for requested in times {
                let time = self.at(requested);
                let Some(index) = nearest(&self.camera, time, |message| message.times.used) else {
                    continue;
                };
                let message = self.camera[index];
                let offset = micro(seconds_between(time, message.times.used));
                let mut miss = |reason| {
                    missing.push(MissingFrame {
                        requested_seconds: requested,
                        reason,
                    });
                };
                if offset.abs() > self.options.max_frame_offset {
                    miss(format!(
                        "no frame was recorded within {} s; the nearest is at {} s",
                        self.options.max_frame_offset,
                        micro(seconds_between(self.start(), message.times.used))
                    ));
                    continue;
                }
                if last == Some(index) {
                    repeated += 1;
                    continue;
                }
                let (picture, message_sha256) = match self.picture(index) {
                    Ok(read) => read,
                    Err(LogError::Io(problem)) => return Err(problem.into()),
                    Err(problem) => {
                        miss(problem.to_string());
                        continue;
                    }
                };
                if picture.dimensions() != (self.size[0], self.size[1]) {
                    miss(format!(
                        "the frame is {} × {}, and the video {} × {}",
                        picture.width(),
                        picture.height(),
                        self.size[0],
                        self.size[1]
                    ));
                    continue;
                }
                last = Some(index);
                let png = framed(
                    &picture,
                    layout.region,
                    [layout.width, layout.height],
                    content,
                )?;
                let sequence = records.len() + 1;
                let sha256 = sha256_hex(&png);
                let timestamp_seconds = micro(seconds_between(self.start(), message.times.used));
                let (pose, pose_missing) = match self.pose_at(message.times.used) {
                    Ok((_, pose)) => (Some(pose), None),
                    Err(why) => (None, Some(why)),
                };
                records.push(FrameRecord {
                    sequence,
                    requested_seconds: requested,
                    timestamp_seconds,
                    offset_seconds: offset,
                    stamp: clock(message.times.stamp),
                    log_time: clock(message.times.log),
                    sha256: sha256.clone(),
                    message_sha256,
                    pose,
                    pose_missing,
                });
                frames.push(ReadFrame {
                    sequence,
                    timestamp_seconds,
                    png,
                    sha256,
                });
            }
            if records.is_empty() {
                return invalid(format!(
                    "no frame can be returned for {start} to {end} s: {}",
                    missing.first().map_or("", |frame| frame.reason.as_str())
                ));
            }
            if repeated > 0 {
                notes.push(format!(
                    "{repeated} of the seconds asked for have the frame before them as their nearest; the camera recorded about {} frames a second",
                    micro(1.0 / self.period)
                ));
            }
            render = Some(RenderSettings {
                reference: self.size,
                width: layout.width,
                height: layout.height,
                crop: wanted.crop,
                content_box: content,
                scale: layout.scale,
                background: "transparent".into(),
                renderer: format!("docsvg {}", env!("CARGO_PKG_VERSION")),
            });
        }
        Ok(Read {
            frames,
            record: ReadRecord {
                schema: RECORD_SCHEMA.into(),
                schema_version: SCHEMA_VERSION.into(),
                video_id,
                revision: self.source.revision(),
                source: self.source.clone(),
                request: request.clone(),
                render,
                frames: records,
                missing,
                notes,
            },
        })
    }

    /// The crop on the picture's own pixels; one that is outside is left for
    /// the layout to refuse.
    fn whole_pixels(&self, crop: Crop) -> Crop {
        let [w, h] = self.size.map(f64::from);
        let inside = crop.x >= 0.0
            && crop.y >= 0.0
            && crop.width > 0.0
            && crop.height > 0.0
            && crop.x + crop.width <= w + 1e-6
            && crop.y + crop.height <= h + 1e-6;
        if !inside {
            return crop;
        }
        let (x, y) = (crop.x.floor().min(w - 1.0), crop.y.floor().min(h - 1.0));
        Crop {
            x,
            y,
            width: ((crop.x + crop.width).ceil().min(w) - x).max(1.0),
            height: ((crop.y + crop.height).ceil().min(h) - y).max(1.0),
        }
    }
}

/// The region of `picture` in the box `content` of a frame of `size`.
fn framed(
    picture: &image::RgbImage,
    region: Crop,
    size: [u32; 2],
    content: [f64; 4],
) -> Result<Vec<u8>, LogError> {
    use image::imageops;
    let part = imageops::crop_imm(
        picture,
        region.x as u32,
        region.y as u32,
        region.width as u32,
        region.height as u32,
    )
    .to_image();
    let (width, height) = ((content[2] as u32).max(1), (content[3] as u32).max(1));
    let part = if part.dimensions() == (width, height) {
        part
    } else {
        imageops::resize(&part, width, height, imageops::FilterType::Triangle)
    };
    let whole = part.dimensions() == (size[0], size[1]);
    let drawn = if whole {
        image::DynamicImage::ImageRgb8(part)
    } else {
        let mut frame = image::RgbaImage::new(size[0], size[1]);
        let part = image::DynamicImage::ImageRgb8(part).into_rgba8();
        imageops::replace(&mut frame, &part, content[0] as i64, content[1] as i64);
        image::DynamicImage::ImageRgba8(frame)
    };
    let mut png = std::io::Cursor::new(Vec::new());
    drawn
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|problem| LogError::Invalid(format!("a frame could not be written: {problem}")))?;
    Ok(png.into_inner())
}
