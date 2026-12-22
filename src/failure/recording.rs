//! The frames of the recording a model watched, from the folders they were
//! returned in.

use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use super::{FRAMES_SCHEMA, Refusal, SCHEMA_VERSION, refusal};
use crate::robotlog::{PoseRecord, ReadRecord};
use crate::sdk::manifest::sha256_hex;

/// Largest frame and record read, in bytes.
const MAX_FRAME_BYTES: u64 = 64 * 1024 * 1024;
const MAX_RECORD_BYTES: u64 = 16 * 1024 * 1024;
/// Most frames of one recording.
const MAX_FRAMES: usize = 512;
/// Most bytes of all of them.
const MAX_TOTAL_BYTES: usize = 512 * 1024 * 1024;

/// A returned frame.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordedFrame {
    pub seconds: f64,
    pub png: Vec<u8>,
    pub sha256: String,
    pub size: [u32; 2],
    pub pose: Option<PoseRecord>,
    pub pose_missing: Option<String>,
}

/// What was returned of one recording, by time.
#[derive(Clone, Debug, PartialEq)]
pub struct Recording {
    pub video_id: String,
    pub revision: String,
    /// `robotlog` or `frames`.
    pub kind: &'static str,
    pub frames: Vec<RecordedFrame>,
    /// Folders of another recording, left out.
    pub ignored: usize,
}

/// `frames.json`: frames a person took out of an ordinary video.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FrameList {
    schema: String,
    schema_version: String,
    /// SHA-256 of the video file.
    recording_sha256: String,
    frames: Vec<ListedFrame>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListedFrame {
    timestamp_seconds: f64,
    /// A PNG file name in the same folder.
    file: String,
}

fn bad(folder: &Path, why: impl std::fmt::Display) -> Refusal {
    refusal(
        "invalid_recording",
        Some(&folder.display().to_string()),
        why.to_string(),
    )
}

fn read(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let why = |problem: std::io::Error| format!("{}: {problem}", path.display());
    let size = std::fs::metadata(path).map_err(why)?.len();
    if size > limit {
        return Err(format!(
            "{} is {size} bytes; at most {limit} are read",
            path.display()
        ));
    }
    std::fs::read(path).map_err(why)
}

fn frame(folder: &Path, name: &str, seconds: f64) -> Result<RecordedFrame, String> {
    let mut parts = Path::new(name).components();
    if !(matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none()) {
        return Err(format!("{name:?} is not a file name in the folder"));
    }
    if !(seconds.is_finite() && seconds >= 0.0) {
        return Err(format!("{name}: {seconds} is not a second of a recording"));
    }
    let png = read(&folder.join(name), MAX_FRAME_BYTES)?;
    let size = image::ImageReader::with_format(
        std::io::Cursor::new(png.as_slice()),
        image::ImageFormat::Png,
    )
    .into_dimensions()
    .map_err(|problem| format!("{name} is not a PNG: {problem}"))?;
    Ok(RecordedFrame {
        seconds,
        sha256: sha256_hex(&png),
        png,
        size: [size.0, size.1],
        pose: None,
        pose_missing: None,
    })
}

struct Folder {
    video_id: String,
    revision: String,
    kind: &'static str,
    frames: Vec<RecordedFrame>,
}

/// A folder `docsvg robotlog read` wrote, or one with `frames.json`.
fn folder(path: &Path) -> Result<Folder, String> {
    let record = path.join("read.json");
    if record.is_file() {
        let record: ReadRecord = serde_json::from_slice(&read(&record, MAX_RECORD_BYTES)?)
            .map_err(|problem| format!("read.json: {problem}"))?;
        if record.schema != crate::robotlog::RECORD_SCHEMA {
            return Err(format!(
                "read.json is {}, not {}",
                record.schema,
                crate::robotlog::RECORD_SCHEMA
            ));
        }
        let mut frames = Vec::new();
        for returned in &record.frames {
            let name = format!(
                "frame-{:04}-{:.3}s.png",
                returned.sequence, returned.timestamp_seconds
            );
            let mut one = frame(path, &name, returned.timestamp_seconds)?;
            if one.sha256 != returned.sha256 {
                return Err(format!("{name} is not the frame read.json records"));
            }
            one.pose = returned.pose.clone();
            one.pose_missing = returned.pose_missing.clone();
            frames.push(one);
        }
        return Ok(Folder {
            video_id: record.video_id,
            revision: record.revision,
            kind: "robotlog",
            frames,
        });
    }
    let list = path.join("frames.json");
    if !list.is_file() {
        return Err("it has neither read.json (docsvg robotlog read) nor frames.json".into());
    }
    let list: FrameList = serde_json::from_slice(&read(&list, MAX_RECORD_BYTES)?)
        .map_err(|problem| format!("frames.json: {problem}"))?;
    if list.schema != FRAMES_SCHEMA || list.schema_version != SCHEMA_VERSION {
        return Err(format!(
            "frames.json is not {FRAMES_SCHEMA} {SCHEMA_VERSION}"
        ));
    }
    let sha = &list.recording_sha256;
    if sha.len() != 64 || !sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err("recording_sha256 is 64 lower-case hex digits".into());
    }
    Ok(Folder {
        video_id: format!("recording-{}", &sha[..24]),
        revision: sha.clone(),
        kind: "frames",
        frames: list
            .frames
            .iter()
            .map(|listed| frame(path, &listed.file, listed.timestamp_seconds))
            .collect::<Result<_, _>>()?,
    })
}

impl Recording {
    /// Reads the frames of `folders`. The first names the recording, or
    /// `revision` does; folders of another one are left out and counted.
    ///
    /// # Errors
    ///
    /// When a folder is neither kind, a frame is missing or was changed, or
    /// nothing is left.
    pub fn open(folders: &[impl AsRef<Path>], revision: Option<&str>) -> Result<Self, Refusal> {
        let mut whole: Option<Self> = None;
        let mut ignored = 0;
        let mut bytes = 0;
        for path in folders {
            let path = path.as_ref();
            let read = folder(path).map_err(|why| bad(path, why))?;
            let wanted = whole
                .as_ref()
                .map(|w| w.revision.as_str())
                .or(revision)
                .unwrap_or(&read.revision);
            if read.revision != wanted {
                ignored += 1;
                continue;
            }
            let whole = whole.get_or_insert(Self {
                video_id: read.video_id,
                revision: read.revision,
                kind: read.kind,
                frames: Vec::new(),
                ignored: 0,
            });
            bytes += read.frames.iter().map(|f| f.png.len()).sum::<usize>();
            whole.frames.extend(read.frames);
            if whole.frames.len() > MAX_FRAMES || bytes > MAX_TOTAL_BYTES {
                return Err(bad(
                    path,
                    format!(
                        "at most {MAX_FRAMES} frames and {MAX_TOTAL_BYTES} bytes are taken together"
                    ),
                ));
            }
        }
        let mut whole = whole.filter(|w| !w.frames.is_empty()).ok_or_else(|| {
            refusal(
                "stale_hypotheses",
                Some("revision"),
                "no folder holds a frame of the recording the hypotheses are about",
            )
        })?;
        whole.frames.sort_by(|a, b| {
            a.seconds
                .total_cmp(&b.seconds)
                .then(a.sha256.cmp(&b.sha256))
        });
        whole
            .frames
            .dedup_by(|a, b| a.seconds == b.seconds && a.sha256 == b.sha256);
        whole.ignored = ignored;
        Ok(whole)
    }

    /// The returned frame a model names by its second.
    #[must_use]
    pub fn at(&self, seconds: f64) -> Option<usize> {
        self.frames
            .iter()
            .position(|frame| (frame.seconds - seconds).abs() < 0.000_5)
    }
}
