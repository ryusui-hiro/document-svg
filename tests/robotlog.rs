//! Robot recordings (issue #509) on synthetic logs, without ROS.
//!
//! The logs and their messages are written by an MCAP and a CDR writer that
//! are part of this test. One drive is also stored in
//! `tests/fixtures/robotlog` as the MCAP project's own library wrote it. The robot drives on the floor of `tests/spatial.rs`: 12 m x 8 m,
//! turned 30 degrees and moved by (2, -3) on the map, drawn at 1:50 in mm
//! from (10, 170). Where a finding belongs is worked out from the floor.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use document_svg::motion::video::{Crop, FrameRequest, ReadRequest, Size, VideoLimits};
use document_svg::robotlog::{
    Finding, Findings, FindingsReport, LogError, Options, ReadRecord, RobotLog, TimeSource,
    annotate_findings, topics,
};
use document_svg::sdk::selector::Selector;
use document_svg::sdk::{DocumentManifest, IndexOptions, index_path};
use document_svg::spatial;
use serde_json::{Value, json};

const CAMERA: &str = "/camera/image_raw/compressed";
/// When the synthetic runs start, in nanoseconds.
const T0: u64 = 1_766_000_000_000_000_000;
/// How much later than its stamp a message is recorded.
const DELAY: u64 = 40_000_000;

// ------------------------------------------------------------------ writing

#[derive(Default)]
struct Cdr(Vec<u8>);

impl Cdr {
    fn align(&mut self, size: usize) {
        while !self.0.len().is_multiple_of(size) {
            self.0.push(0);
        }
    }
    fn u32(&mut self, value: u32) -> &mut Self {
        self.align(4);
        self.0.extend(value.to_le_bytes());
        self
    }
    fn f32(&mut self, value: f64) -> &mut Self {
        self.align(4);
        self.0.extend((value as f32).to_le_bytes());
        self
    }
    fn f64(&mut self, value: f64) -> &mut Self {
        self.align(8);
        self.0.extend(value.to_le_bytes());
        self
    }
    fn string(&mut self, text: &str) -> &mut Self {
        self.u32(text.len() as u32 + 1);
        self.0.extend(text.as_bytes());
        self.0.push(0);
        self
    }
    fn header(&mut self, stamp: u64, frame: &str) -> &mut Self {
        self.u32((stamp / 1_000_000_000) as u32)
            .u32((stamp % 1_000_000_000) as u32)
            .string(frame)
    }
    fn bytes(&mut self, bytes: &[u8]) -> &mut Self {
        self.u32(bytes.len() as u32);
        self.0.extend(bytes);
        self
    }
    /// x, y, z and the rotation about z.
    fn pose(&mut self, [x, y, yaw]: [f64; 3]) -> &mut Self {
        let (s, c) = (yaw / 2.0).sin_cos();
        for value in [x, y, 0.0, 0.0, 0.0, s, c] {
            self.f64(value);
        }
        self
    }
    fn done(&self) -> Vec<u8> {
        [&[0, 1, 0, 0], self.0.as_slice()].concat()
    }
}

fn at(seconds: f64) -> u64 {
    T0 + (seconds * 1e9).round() as u64
}

/// A 64 x 48 picture of one grey, white in its right half.
fn jpeg(grey: u8) -> Vec<u8> {
    let picture = image::RgbImage::from_fn(64, 48, |x, _| {
        image::Rgb([if x < 32 { grey } else { 255 }; 3])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut out, image::ImageFormat::Jpeg)
        .unwrap();
    out.into_inner()
}

fn compressed(stamp: u64, frame: &str, format: &str, bytes: &[u8]) -> Vec<u8> {
    Cdr::default()
        .header(stamp, frame)
        .string(format)
        .bytes(bytes)
        .done()
}

fn amcl(stamp: u64, frame: &str, pose: [f64; 3], variance: f64) -> Vec<u8> {
    let mut cdr = Cdr::default();
    cdr.header(stamp, frame).pose(pose);
    for index in 0..36 {
        cdr.f64(match index {
            0 | 7 => variance,
            35 => variance / 10.0,
            _ => 0.0,
        });
    }
    cdr.done()
}

fn tf(edges: &[(u64, &str, &str, [f64; 3])]) -> Vec<u8> {
    let mut cdr = Cdr::default();
    cdr.u32(edges.len() as u32);
    for (stamp, parent, child, pose) in edges {
        cdr.header(*stamp, parent).string(child).pose(*pose);
    }
    cdr.done()
}

/// One written message: topic, type, recorder's time, data.
type Row = (&'static str, &'static str, u64, Vec<u8>);

const COMPRESSED: &str = "sensor_msgs/msg/CompressedImage";
const POSE: &str = "geometry_msgs/msg/PoseWithCovarianceStamped";
const TF: &str = "tf2_msgs/msg/TFMessage";
const LASER: &str = "sensor_msgs/msg/LaserScan";

/// How the test's own writer stores messages.
#[derive(Clone, Copy)]
enum Store {
    Flat,
    /// Uncompressed chunks of about this many bytes.
    Chunks(usize),
    Lz4,
}

/// One MCAP record: an opcode, a length and the bytes.
fn record(out: &mut Vec<u8>, opcode: u8, parts: &[&[u8]]) {
    let bytes = parts.concat();
    out.push(opcode);
    out.extend((bytes.len() as u64).to_le_bytes());
    out.extend(bytes);
}

/// A string or a map of MCAP: a 32-bit length and the bytes.
fn sized(bytes: &[u8]) -> Vec<u8> {
    [&(bytes.len() as u32).to_le_bytes(), bytes].concat()
}

fn chunk(out: &mut Vec<u8>, records: &[u8], store: Store) {
    use std::io::Write;
    let mut crc = flate2::Crc::new();
    crc.update(records);
    let (name, packed) = if let Store::Lz4 = store {
        let mut packer = lz4_flex::frame::FrameEncoder::new(Vec::new());
        packer.write_all(records).unwrap();
        ("lz4", packer.finish().unwrap())
    } else {
        ("", records.to_vec())
    };
    let sizes = [
        (records.len() as u64).to_le_bytes(),
        (packed.len() as u64).to_le_bytes(),
    ];
    record(
        out,
        0x06,
        &[
            &[0; 16],
            &sizes[0],
            &crc.sum().to_le_bytes(),
            &sized(name.as_bytes()),
            &sizes[1],
            &packed,
        ],
    );
}

fn write(path: &Path, mut rows: Vec<Row>, store: Store) {
    const MAGIC: [u8; 8] = [0x89, b'M', b'C', b'A', b'P', b'0', b'\r', b'\n'];
    rows.sort_by_key(|row| row.2);
    let mut out = MAGIC.to_vec();
    record(&mut out, 0x01, &[&sized(b"ros2"), &sized(b"docsvg test")]);
    let mut records = Vec::new();
    let mut channels: Vec<&str> = Vec::new();
    for (sequence, (topic, kind, log_time, data)) in rows.iter().enumerate() {
        if !channels.contains(topic) {
            channels.push(topic);
            let id = (channels.len() as u16).to_le_bytes();
            let schema = if kind.is_empty() { [0, 0] } else { id };
            if !kind.is_empty() {
                let parts = [
                    &sized(kind.as_bytes())[..],
                    &sized(b"ros2msg"),
                    &sized(b"#"),
                ];
                record(&mut records, 0x03, &[&id, &parts.concat()]);
            }
            let parts = [&sized(topic.as_bytes())[..], &sized(b"cdr"), &sized(b"")];
            record(&mut records, 0x04, &[&id, &schema, &parts.concat()]);
        }
        let id = channels.iter().position(|name| name == topic).unwrap() as u16 + 1;
        let time = log_time.to_le_bytes();
        let number = (sequence as u32).to_le_bytes();
        record(
            &mut records,
            0x05,
            &[&id.to_le_bytes(), &number, &time, &time, data],
        );
        if let Store::Chunks(size) = store
            && records.len() >= size
        {
            chunk(&mut out, &records, store);
            records.clear();
        }
    }
    match store {
        Store::Flat => out.extend(&records),
        _ if records.is_empty() => {}
        _ => chunk(&mut out, &records, store),
    }
    record(&mut out, 0x0F, &[&[0; 4]]);
    record(&mut out, 0x02, &[&[0; 20]]);
    out.extend(MAGIC);
    std::fs::write(path, out).unwrap();
}

/// A point of the floor, and a direction on it, on the map.
fn to_map([x, y]: [f64; 2], yaw: f64) -> [f64; 3] {
    let turn = 30f64.to_radians();
    let (s, c) = turn.sin_cos();
    [c * x - s * y + 2.0, s * x + c * y - 3.0, yaw + turn]
}

/// The drawing's page point, in its `viewBox` units, of a point of the floor.
fn on_page([x, y]: [f64; 2]) -> [f64; 2] {
    [10.0 + 20.0 * x, 170.0 - 20.0 * y]
}

/// Where the robot is on the floor: from (1, 2) along +x at 0.5 m/s.
fn robot(seconds: f64) -> [f64; 2] {
    [1.0 + 0.5 * seconds, 2.0]
}

/// 5 pictures a second for 6 s but for 3 to 4.5 s, and a pose every 0.5 s.
fn drive() -> Vec<Row> {
    let mut rows = Vec::new();
    for index in 0..30u8 {
        let second = f64::from(index) * 0.2;
        if (3.0..4.5).contains(&second) {
            continue;
        }
        let stamp = at(second);
        let data = compressed(stamp, "camera", "jpeg", &jpeg(index * 8));
        rows.push((CAMERA, COMPRESSED, stamp + DELAY, data));
    }
    for index in 0..13u32 {
        let second = f64::from(index) * 0.5 - 0.1;
        let stamp = at(second);
        let pose = to_map(robot(second), 0.0);
        let data = amcl(stamp, "map", pose, 0.01 * f64::from(index + 1));
        rows.push(("/amcl_pose", POSE, stamp + 3 * DELAY, data));
    }
    rows
}

struct Files {
    dir: tempfile::TempDir,
}

impl Files {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn log(&self, rows: Vec<Row>) -> PathBuf {
        let path = self.path("run.mcap");
        write(&path, rows, Store::Lz4);
        path
    }
    /// The floor's map and its drawing.
    fn map(&self) -> (PathBuf, PathBuf, DocumentManifest) {
        let drawing = fixture("floor-mm.svg");
        let map = self.path("map");
        let spec = spatial::load_spec(&fixture("floor-mm.spec.json")).unwrap();
        spatial::build(&drawing, &spec, &map).unwrap();
        let manifest = index_path(&drawing, &Default::default(), IndexOptions::default())
            .unwrap()
            .manifest;
        (map, drawing, manifest)
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/spatial")
        .join(name)
}

fn options() -> Options {
    Options {
        pose: Some("/amcl_pose".into()),
        ..Options::new(CAMERA)
    }
}

fn request(start: f64, end: f64, fps: f64) -> ReadRequest {
    ReadRequest {
        video_id: None,
        start_seconds: start,
        end_seconds: end,
        frames: Some(FrameRequest {
            fps,
            size: None,
            crop: None,
        }),
        audio: false,
    }
}

fn read(log: &mut RobotLog, request: &ReadRequest) -> document_svg::robotlog::Read {
    log.read(request, &VideoLimits::default()).unwrap()
}

fn refused<T>(result: Result<T, LogError>) -> String {
    match result {
        Ok(_) => panic!("was not refused"),
        Err(problem) => problem.to_string(),
    }
}

fn near(a: f64, b: f64, tolerance: f64) {
    assert!((a - b).abs() <= tolerance, "{a} is not {b}");
}

fn grey(png: &[u8]) -> u8 {
    image::load_from_memory(png)
        .unwrap()
        .into_rgb8()
        .get_pixel(4, 4)
        .0[0]
}

// ------------------------------------------------------------------- reading

#[test]
fn frames_are_the_recorded_ones_with_their_time_difference_and_pose() {
    let files = Files::new();
    let path = files.log(drive());
    let mut log = RobotLog::open(&path, &options()).unwrap();
    let metadata = log.metadata(&VideoLimits::default());
    assert_eq!((metadata.width, metadata.height), (64, 48));
    near(metadata.duration_seconds, 6.0, 1e-6);
    near(metadata.source_fps, 5.0, 1e-6);
    assert_eq!(metadata.source.time, TimeSource::Stamp);
    near(metadata.clock_offsets[CAMERA], -0.04, 1e-6);
    near(metadata.clock_offsets["/amcl_pose"], -0.12, 1e-6);
    assert_eq!(metadata.pose_frame.as_deref(), Some("map"));
    near(metadata.frames_with_pose, 1.0, 0.0);
    use sha2::Digest;
    let bytes = std::fs::read(&path).unwrap();
    let hash: String = sha2::Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(metadata.source.log_sha256, hash);

    // 0.5, 1.0 and 1.5 s: recorded at 0.4 (a tie takes the earlier), 1.0, 1.4.
    let answer = read(&mut log, &request(0.5, 2.0, 2.0));
    let record = &answer.record;
    let times: Vec<_> = record
        .frames
        .iter()
        .map(|f| (f.requested_seconds, f.timestamp_seconds, f.offset_seconds))
        .collect();
    assert_eq!(times, [(0.5, 0.4, -0.1), (1.0, 1.0, 0.0), (1.5, 1.4, -0.1)]);
    assert!(record.missing.is_empty());
    for (frame, index) in answer.frames.iter().zip([2u8, 5, 7]) {
        assert!(grey(&frame.png).abs_diff(index * 8) <= 2);
    }
    assert_eq!(record.frames[0].stamp, "1766000000.400000000");
    assert_eq!(record.frames[0].log_time, "1766000000.440000000");
    for frame in &record.frames {
        let pose = frame.pose.as_ref().unwrap();
        let [x, y, yaw] = to_map(robot(frame.timestamp_seconds), 0.0);
        near(pose.x, x, 1e-5);
        near(pose.y, y, 1e-5);
        near(pose.yaw, yaw, 1e-5);
    }
    // At 0.4 s there is a sample, at 1.0 s one lies 0.1 s before.
    let first = record.frames[0].pose.as_ref().unwrap();
    assert!(!first.interpolated);
    assert_eq!(first.covariance, Some([0.02, 0.0, 0.02, 0.002]));
    let second = record.frames[1].pose.as_ref().unwrap();
    assert!(second.interpolated);
    near(second.sample_offset_seconds, -0.1, 1e-6);
}

#[test]
fn seconds_without_a_recording_are_missing_and_never_filled() {
    let files = Files::new();
    let mut log = RobotLog::open(&files.log(drive()), &options()).unwrap();
    let answer = read(&mut log, &request(2.0, 5.0, 1.0));
    assert_eq!((answer.frames.len(), answer.record.missing.len()), (2, 1));
    // 4.0 s is 0.6 s from the frame at 4.6 s and 1.2 s from the one at 2.8 s.
    let close = Options {
        max_frame_offset: 0.15,
        ..options()
    };
    let mut log = RobotLog::open(&files.path("run.mcap"), &close).unwrap();
    let answer = read(&mut log, &request(2.0, 5.0, 1.0));
    let got: Vec<_> = answer
        .record
        .frames
        .iter()
        .map(|f| f.timestamp_seconds)
        .collect();
    assert_eq!(got, [2.0]);
    let missing: Vec<_> = answer
        .record
        .missing
        .iter()
        .map(|m| m.requested_seconds)
        .collect();
    assert_eq!(missing, [3.0, 4.0]);
    assert!(
        answer.record.missing[1]
            .reason
            .contains("nearest is at 4.6 s")
    );

    let limits = VideoLimits::default();
    let why = refused(log.read(&request(3.2, 4.2, 2.0), &limits));
    assert!(why.contains("no frame was recorded within 0.15 s"), "{why}");
    let why = refused(log.read(&request(5.0, 9.0, 1.0), &limits));
    assert!(why.contains("past its end"), "{why}");
    let mut other = request(0.0, 1.0, 1.0);
    other.video_id = Some("docsvg-robot-0".into());
    assert!(refused(log.read(&other, &limits)).contains("nothing was read"));
}

#[test]
fn a_frame_nearest_to_several_seconds_is_returned_once() {
    let files = Files::new();
    let mut log = RobotLog::open(&files.log(drive()), &options()).unwrap();
    let answer = read(&mut log, &request(0.0, 1.0, 10.0));
    let got: Vec<_> = answer
        .record
        .frames
        .iter()
        .map(|f| f.timestamp_seconds)
        .collect();
    assert_eq!(got, [0.0, 0.2, 0.4, 0.6, 0.8]);
    assert!(
        answer
            .record
            .notes
            .iter()
            .any(|note| note.contains("about 5 frames"))
    );
}

#[test]
fn size_and_crop_keep_the_shape() {
    let files = Files::new();
    let mut log = RobotLog::open(&files.log(drive()), &options()).unwrap();
    let mut asked = request(0.0, 1.0, 1.0);
    asked.frames = Some(FrameRequest {
        fps: 1.0,
        size: Some(Size {
            width: Some(100),
            height: Some(100),
        }),
        crop: Some(Crop {
            x: 32.0,
            y: 0.0,
            width: 32.0,
            height: 16.0,
        }),
    });
    let answer = read(&mut log, &asked);
    let picture = image::load_from_memory(&answer.frames[0].png)
        .unwrap()
        .into_rgba8();
    assert_eq!(picture.dimensions(), (100, 100));
    // 32 x 16 fits as 100 x 50 in the middle; the rest is empty.
    assert_eq!(picture.get_pixel(50, 10).0[3], 0);
    assert!(picture.get_pixel(60, 50).0[0] > 240);
    let render = answer.record.render.unwrap();
    assert_eq!(render.content_box, [0.0, 25.0, 100.0, 50.0]);
    let back: ReadRecord = serde_json::from_value(
        serde_json::to_value(&answer.record.frames)
            .map(|_| {
                json!({
                    "schema": answer.record.schema, "schema_version": answer.record.schema_version,
                    "video_id": answer.record.video_id, "revision": answer.record.revision,
                    "source": answer.record.source, "request": answer.record.request,
                    "render": null, "frames": answer.record.frames, "missing": [], "notes": []
                })
            })
            .unwrap(),
    )
    .unwrap();
    assert_eq!(back.frames, answer.record.frames);
}

#[test]
fn every_way_of_storing_chunks_reads_the_same() {
    let files = Files::new();
    let answer = |path: &Path| {
        let mut log = RobotLog::open(path, &options()).unwrap();
        assert!(log.metadata(&VideoLimits::default()).notes.is_empty());
        let answer = read(&mut log, &request(0.0, 6.0, 1.0));
        let greys: Vec<u8> = answer.frames.iter().map(|f| grey(&f.png)).collect();
        (answer.record.frames, answer.record.missing, greys)
    };
    let mut own = Vec::new();
    for store in [Store::Flat, Store::Chunks(2_000), Store::Lz4] {
        let path = files.path("own");
        write(&path, drive(), store);
        own.push(answer(&path));
    }
    assert_eq!((own[0].0.len(), own[0].1.len()), (5, 1));
    assert!(own.windows(2).all(|pair| pair[0] == pair[1]));

    // The same drive as the MCAP project's own library stores it.
    let theirs: Vec<_> = ["zstd", "lz4", "none", "flat", "bare"]
        .iter()
        .map(|name| {
            answer(
                &Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join(format!("tests/fixtures/robotlog/drive-{name}.mcap")),
            )
        })
        .collect();
    assert!(theirs.windows(2).all(|pair| pair[0] == pair[1]));
    // All but the JPEG bytes, which follow the encoder's version.
    let shown = |frames: &[document_svg::robotlog::FrameRecord]| -> Vec<_> {
        frames
            .iter()
            .map(|f| {
                (
                    f.offset_seconds,
                    f.stamp.clone(),
                    f.log_time.clone(),
                    f.pose.clone(),
                )
            })
            .collect()
    };
    assert_eq!(shown(&theirs[0].0), shown(&own[0].0));
    assert_eq!(theirs[0].1, own[0].1);
    assert!(
        theirs[0]
            .2
            .iter()
            .zip(&own[0].2)
            .all(|(a, b)| a.abs_diff(*b) <= 2)
    );
}

#[test]
fn raw_pictures_and_png_are_read() {
    let raw = |encoding: &str, pixels: &[u8], channels: u32| {
        // Two rows of two pixels, each row padded to a step of 8 bytes.
        let mut bytes = Vec::new();
        for row in pixels.chunks(2 * channels as usize) {
            bytes.extend(row);
            bytes.resize(bytes.len().next_multiple_of(8), 0);
        }
        let mut cdr = Cdr::default();
        cdr.header(at(0.0), "camera").u32(2).u32(2).string(encoding);
        cdr.0.push(0);
        cdr.u32(8).bytes(&bytes);
        cdr.done()
    };
    let files = Files::new();
    let first = |rows: Vec<Row>| {
        let mut log = RobotLog::open(&files.log(rows), &Options::new("/image")).unwrap();
        let answer = read(&mut log, &request(0.0, 1.0, 1.0));
        image::load_from_memory(&answer.frames[0].png)
            .unwrap()
            .into_rgb8()
    };
    const IMAGE: &str = "sensor_msgs/msg/Image";
    let colours = [255, 0, 0, 0, 255, 0, 0, 0, 255, 9, 9, 9];
    let rgb = first(vec![("/image", IMAGE, T0, raw("rgb8", &colours, 3))]);
    assert_eq!(rgb.get_pixel(0, 0).0, [255, 0, 0]);
    assert_eq!(rgb.get_pixel(0, 1).0, [0, 0, 255]);
    let bgr = first(vec![("/image", IMAGE, T0, raw("bgr8", &colours, 3))]);
    assert_eq!(bgr.get_pixel(0, 0).0, [0, 0, 255]);
    let mono = first(vec![("/image", IMAGE, T0, raw("mono8", &[1, 2, 3, 4], 1))]);
    assert_eq!(mono.get_pixel(1, 1).0, [4; 3]);
    let mut png = std::io::Cursor::new(Vec::new());
    rgb.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let data = compressed(T0, "camera", "png", &png.into_inner());
    assert_eq!(first(vec![("/image", COMPRESSED, T0, data)]), rgb);

    for (encoding, says) in [
        ("16UC1", "rgb8, bgr8 and mono8"),
        ("rgb8", "bytes it needs"),
    ] {
        let data = raw(encoding, &[0; 2], 1);
        let path = files.log(vec![("/image", IMAGE, T0, data)]);
        let why = refused(RobotLog::open(&path, &Options::new("/image")));
        assert!(why.contains(says), "{why}");
    }
}

#[test]
fn poses_are_not_carried_over_a_gap() {
    let files = Files::new();
    let rows = drive()
        .into_iter()
        .filter(|(topic, _, time, _)| *topic == CAMERA || *time < at(1.2) || *time > at(4.9))
        .collect();
    let mut log = RobotLog::open(&files.log(rows), &options()).unwrap();
    assert!(log.metadata(&VideoLimits::default()).frames_with_pose < 1.0);
    let answer = read(&mut log, &request(0.0, 3.0, 5.0));
    let of = |second: f64| {
        answer
            .record
            .frames
            .iter()
            .find(|frame| (frame.timestamp_seconds - second).abs() < 1e-6)
            .unwrap()
    };
    // The last sample before the gap is at 0.9 s.
    let held = of(1.2).pose.as_ref().unwrap();
    assert!(!held.interpolated);
    near(held.sample_offset_seconds, -0.3, 1e-6);
    near(held.x, to_map(robot(0.9), 0.0)[0], 1e-5);
    assert!(of(2.0).pose.is_none());
    assert!(
        of(2.0)
            .pose_missing
            .as_ref()
            .unwrap()
            .contains("1.100 s away")
    );
}

#[test]
fn transforms_give_the_pose_too() {
    let mut rows: Vec<Row> = drive().into_iter().filter(|row| row.0 == CAMERA).collect();
    // map -> odom is off by a metre; odom -> base_footprint makes up for it.
    for index in 0..60u32 {
        let second = f64::from(index) * 0.1;
        let stamp = at(second);
        let [x, y, yaw] = to_map(robot(second), 0.0);
        rows.push((
            "/tf",
            TF,
            stamp + DELAY,
            tf(&[
                (stamp, "map", "odom", [1.0, 0.0, 0.0]),
                (stamp, "/odom", "base_footprint", [x - 1.0, y, yaw]),
            ]),
        ));
    }
    rows.push((
        "/tf_static",
        TF,
        at(0.0),
        tf(&[(T0, "base_footprint", "base_link", [0.0; 3])]),
    ));
    let files = Files::new();
    let path = files.log(rows);
    let from_tf = Options {
        pose: Some("/tf".into()),
        ..Options::new(CAMERA)
    };
    let mut log = RobotLog::open(&path, &from_tf).unwrap();
    let answer = read(&mut log, &request(1.0, 2.0, 1.0));
    let pose = answer.record.frames[0].pose.as_ref().unwrap();
    let [x, y, yaw] = to_map(robot(1.0), 0.0);
    near(pose.x, x, 1e-5);
    near(pose.y, y, 1e-5);
    near(pose.yaw, yaw, 1e-5);
    assert_eq!(pose.covariance, None);

    let lost = Options {
        base_frame: "gripper".into(),
        ..from_tf
    };
    let mut log = RobotLog::open(&path, &lost).unwrap();
    let answer = read(&mut log, &request(1.0, 2.0, 1.0));
    let why = answer.record.frames[0].pose_missing.as_ref().unwrap();
    assert!(why.contains("no transforms from map to gripper"), "{why}");
}

#[test]
fn one_clock_is_used_for_every_topic() {
    let files = Files::new();
    // The camera's clock runs an hour ahead.
    let ahead: Vec<Row> = drive()
        .into_iter()
        .map(|row| {
            if row.0 != CAMERA {
                return row;
            }
            let data = compressed(row.2 + 3_600_000_000_000, "camera", "jpeg", &jpeg(8));
            (row.0, row.1, row.2, data)
        })
        .collect();
    let path = files.log(ahead);
    let mut log = RobotLog::open(&path, &options()).unwrap();
    let metadata = log.metadata(&VideoLimits::default());
    assert_eq!(metadata.source.time, TimeSource::Log);
    near(metadata.clock_offsets[CAMERA], 3600.0, 1e-6);
    assert!(metadata.notes[0].contains("recorder's clock is used"));
    assert!(
        read(&mut log, &request(1.0, 2.0, 1.0)).record.frames[0]
            .pose
            .is_some()
    );
    // Reading it another way is another video.
    let stamped = Options {
        time: TimeSource::Stamp,
        ..options()
    };
    let other = RobotLog::open(&path, &stamped).unwrap();
    assert_ne!(other.source().revision(), log.source().revision());
}

#[test]
fn what_is_not_read_is_refused_with_the_reason() {
    let files = Files::new();
    let mut rows = drive();
    rows.push((
        "/points",
        "sensor_msgs/msg/PointCloud2",
        T0,
        vec![0, 1, 0, 0],
    ));
    rows.push(("/untyped", "", T0, vec![0, 1, 0, 0]));
    let depth = compressed(T0, "camera", "16UC1; compressedDepth png", &[0; 20]);
    rows.push(("/depth", COMPRESSED, T0, depth));
    let path = files.log(rows);
    let listed = topics(&path).unwrap();
    let of = |topic: &str| listed.iter().find(|t| t.topic == topic).unwrap();
    assert_eq!(of("/points").usable_as, None);
    assert_eq!(of("/untyped").kind, None);
    assert_eq!(
        (of("/amcl_pose").usable_as, of("/amcl_pose").messages),
        (Some("pose"), 13)
    );
    for (camera, says) in [
        ("/points", "PointCloud2"),
        ("/untyped", "no definition"),
        ("/depth", "compressedDepth"),
        ("/amcl_pose", "PoseWithCovarianceStamped"),
        ("/none", "those that can be read are"),
    ] {
        let why = refused(RobotLog::open(&path, &Options::new(camera)));
        assert!(why.contains(says), "{camera}: {why}");
    }
    let camera_as_pose = Options {
        pose: Some(CAMERA.into()),
        ..Options::new("/depth")
    };
    assert!(refused(RobotLog::open(&path, &camera_as_pose)).contains("is read here"));

    for (bytes, says) in [
        (b"SQLite format 3\0".to_vec(), "ros2 bag convert"),
        (vec![0x28, 0xB5, 0x2F, 0xFD, 0, 0, 0, 0], "unpack it first"),
        (b"hello".to_vec(), "not an MCAP file"),
    ] {
        let path = files.path("other");
        std::fs::write(&path, bytes).unwrap();
        assert!(refused(topics(&path)).contains(says));
    }
}

#[test]
fn a_log_cut_short_is_read_as_far_as_it_goes_and_a_damaged_one_is_not() {
    let files = Files::new();
    let path = files.path("run.mcap");
    write(&path, drive(), Store::Chunks(2_000));
    let whole = std::fs::read(&path).unwrap();
    std::fs::write(&path, &whole[..whole.len() / 2]).unwrap();
    let mut log = RobotLog::open(&path, &options()).unwrap();
    let metadata = log.metadata(&VideoLimits::default());
    assert!(metadata.duration_seconds > 0.5 && metadata.duration_seconds < 5.0);
    assert!(metadata.notes[0].contains("cut short"));
    assert!(!read(&mut log, &request(0.0, 0.4, 5.0)).frames.is_empty());

    // Any single damaged byte is refused or does no harm, and never panics.
    write(&path, drive(), Store::Chunks(1 << 20));
    let whole = std::fs::read(&path).unwrap();
    let mut damaged = whole.clone();
    damaged[whole.len() / 4] ^= 0x55;
    std::fs::write(&path, &damaged).unwrap();
    assert!(refused(RobotLog::open(&path, &options())).contains("checksum"));
    for index in (8..whole.len()).step_by(whole.len() / 60) {
        let mut damaged = whole.clone();
        damaged[index] ^= 0xFF;
        std::fs::write(&path, &damaged).unwrap();
        let _ = RobotLog::open(&path, &options());
    }
}

// ------------------------------------------------------------------ findings

fn finding(id: &str, at: f64) -> Finding {
    Finding {
        id: id.into(),
        start_seconds: (at - 0.3).max(0.0),
        end_seconds: at + 0.3,
        frame_seconds: at,
        text: format!("{id}: a pallet stands in the way"),
        label: Some("obstacle".into()),
        image_x: None,
        confidence: Some(0.7),
    }
}

fn findings(log: &RobotLog, findings: Vec<Finding>) -> Findings {
    Findings {
        schema: "document-svg/robotlog-findings".into(),
        schema_version: "1.0".into(),
        video_id: log.source().video_id(),
        revision: log.source().revision(),
        origin: Default::default(),
        findings,
    }
}

fn point(report: &FindingsReport, id: &str) -> [f64; 2] {
    let annotation = report
        .annotations
        .annotations
        .iter()
        .find(|a| a.id == id)
        .unwrap();
    match &annotation.target.selectors[..] {
        [Selector::Point(point)] => [point.x, point.y],
        other => panic!("{other:?}"),
    }
}

fn near_point(got: [f64; 2], floor: [f64; 2], tolerance: f64) {
    let want = on_page(floor);
    near(got[0], want[0], tolerance);
    near(got[1], want[1], tolerance);
}

#[test]
fn findings_land_where_the_robot_was() {
    let files = Files::new();
    let mut log = RobotLog::open(&files.log(drive()), &options()).unwrap();
    let (map, _, drawing) = files.map();
    let reads = [read(&mut log, &request(0.0, 6.0, 1.0)).record];
    let mut late = finding("late", 5.0);
    late.end_seconds = 9.0;
    let mut given = findings(
        &log,
        vec![
            finding("a", 1.0),
            finding("b", 5.0),
            finding("a", 2.0),
            finding("unseen", 1.6),
            late,
        ],
    );
    let report = annotate_findings(&mut log, &map, &drawing, &given, &reads).unwrap();
    assert_eq!(report.placed, ["a", "b"]);
    near_point(point(&report, "a"), robot(1.0), 0.02);
    near_point(point(&report, "b"), robot(5.0), 0.02);
    let why: Vec<_> = report
        .unplaced
        .iter()
        .map(|u| (u.finding.id.as_str(), u.reason))
        .collect();
    assert_eq!(
        why,
        [
            ("a", "duplicate_id"),
            ("unseen", "not_shown"),
            ("late", "outside_recording")
        ]
    );
    let note = serde_json::to_value(&report.annotations.annotations[0]).unwrap();
    assert_eq!(note["origin"]["type"], "ai");
    assert_eq!(note["review"]["status"], "needs_review");
    assert_eq!(note["body"]["value"]["place_from"], "robot");
    assert_eq!(
        note["origin"]["evidence"][0]["mediaSha256"],
        json!(log.source().log_sha256)
    );
    assert!(
        note["origin"]["evidence"][1]["note"]
            .as_str()
            .unwrap()
            .contains(&reads[0].frames[1].message_sha256)
    );

    // About another log, on another drawing or in another frame: nothing.
    given.revision = "0".repeat(64);
    let why = refused(annotate_findings(&mut log, &map, &drawing, &given, &reads));
    assert!(why.contains("this log is"), "{why}");
    let given = findings(&log, vec![finding("a", 1.0)]);
    let other = index_path(
        &fixture("floor-px.svg"),
        &Default::default(),
        IndexOptions::default(),
    )
    .unwrap()
    .manifest;
    let why = refused(annotate_findings(&mut log, &map, &other, &given, &reads));
    assert!(why.contains("another drawing"), "{why}");
    // A read of another log is no evidence.
    let mut foreign = reads[0].clone();
    foreign.revision = "0".repeat(64);
    let report = annotate_findings(&mut log, &map, &drawing, &given, &[foreign]).unwrap();
    assert_eq!(
        (report.reads_ignored, report.unplaced[0].reason),
        (1, "not_shown")
    );
}

/// On a DXF, whose y goes up, and on an SVG in px, the page point is checked
/// against the bounds the element index gives what is drawn there.
#[test]
fn findings_land_on_other_kinds_of_drawing() {
    // The dock's middle on the DXF; the middle of the px drawing's keepout.
    let turn = -15f64.to_radians();
    let (s, c) = turn.sin_cos();
    let dock = [c * 1.5 - s * 1.5 - 4.0, s * 1.5 + c * 1.5 + 1.5, 0.0];
    for (drawing, spec, at_map) in [
        ("floor-m.dxf", "floor-m.spec.json", dock),
        ("floor-px.svg", "floor-px.spec.json", [9.5, 1.75, 0.0]),
    ] {
        let files = Files::new();
        let rows = drive()
            .into_iter()
            .map(|row| match row.0 {
                CAMERA => row,
                _ => (row.0, row.1, row.2, amcl(row.2, "map", at_map, 0.0)),
            })
            .collect();
        let mut log = RobotLog::open(&files.log(rows), &options()).unwrap();
        let map = files.path("map");
        let spec = spatial::load_spec(&fixture(spec)).unwrap();
        spatial::build(&fixture(drawing), &spec, &map).unwrap();
        let document = index_path(
            &fixture(drawing),
            &Default::default(),
            IndexOptions::default(),
        )
        .unwrap();
        let reads = [read(&mut log, &request(1.0, 2.0, 1.0)).record];
        let given = findings(&log, vec![finding("a", 1.0)]);
        let report = annotate_findings(&mut log, &map, &document.manifest, &given, &reads).unwrap();
        let [x, y] = point(&report, "a");
        let middles: Vec<_> = document.indexes()[0]
            .elements
            .iter()
            .filter_map(|element| element.bbox)
            .map(|b| [b.x + b.width / 2.0, b.y + b.height / 2.0])
            .collect();
        assert!(
            middles
                .iter()
                .any(|[a, b]| (a - x).hypot(b - y) < document.manifest.pages[0].width / 1000.0),
            "{drawing}: ({x}, {y}) is none of {middles:?}"
        );
    }
}

#[test]
fn findings_without_a_place_keep_their_words() {
    let files = Files::new();
    let (map, _, drawing) = files.map();
    let place = |rows: Vec<Row>| {
        let mut log = RobotLog::open(&files.log(rows), &options()).unwrap();
        let reads = [read(&mut log, &request(0.0, 3.0, 1.0)).record];
        let given = findings(&log, vec![finding("a", 2.0)]);
        annotate_findings(&mut log, &map, &drawing, &given, &reads)
    };
    let away = |frame: &'static str, pose: [f64; 3]| -> Vec<Row> {
        drive()
            .into_iter()
            .map(|row| match row.0 {
                CAMERA => row,
                _ => (row.0, row.1, row.2, amcl(row.2, frame, pose, 0.0)),
            })
            .collect()
    };
    let report = place(away("map", [500.0, 500.0, 0.0])).unwrap();
    assert_eq!(report.unplaced[0].reason, "outside_drawing");
    assert!(report.unplaced[0].finding.text.contains("pallet"));
    let early = drive()
        .into_iter()
        .filter(|row| row.0 == CAMERA || row.2 < at(0.5))
        .collect();
    let report = place(early).unwrap();
    assert_eq!(report.unplaced[0].reason, "no_pose");
    let why = refused(place(away("odom", [0.0; 3])));
    assert!(why.contains("\"odom\""), "{why}");
}

/// The robot stands at (3, 2) facing +x. Its scanner is 0.1 m ahead of it
/// and turned by half a turn; the inner wall's face is at x = 5.95.
fn standing() -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let pose = to_map([3.0, 2.0], 0.0);
    let half_turn = std::f64::consts::PI;
    for index in 0..10u32 {
        let stamp = at(f64::from(index) * 0.2);
        let picture = compressed(stamp, "camera_link", "jpeg", &jpeg(0));
        rows.push((CAMERA, COMPRESSED, stamp, picture));
        rows.push(("/amcl_pose", POSE, stamp, amcl(stamp, "map", pose, 0.0)));
        let mut scan = Cdr::default();
        scan.header(stamp, "laser");
        let step = 0.5f64.to_radians();
        for value in [-half_turn, half_turn, step, 0.0, 0.1, 0.05, 12.0] {
            scan.f32(value);
        }
        scan.u32(721);
        for ray in 0..721 {
            // The ray's direction as the robot sees it.
            let along = (-half_turn + f64::from(ray) * step + half_turn).cos();
            let range = if along > 0.05 {
                (5.95 - 3.1) / along
            } else {
                f64::INFINITY
            };
            scan.f32(range);
        }
        rows.push(("/scan", LASER, stamp, scan.done()));
    }
    let fixed = tf(&[
        (T0, "base_link", "laser", [0.1, 0.0, half_turn]),
        (T0, "base_link", "camera_link", [0.2, 0.0, 0.0]),
    ]);
    rows.push(("/tf_static", TF, T0, fixed));
    rows
}

#[test]
fn the_laser_places_what_the_picture_shows() {
    let files = Files::new();
    let (map, _, drawing) = files.map();
    let path = files.log(standing());
    let with_laser = Options {
        laser: Some("/scan".into()),
        camera_fov: Some(60.0),
        ..options()
    };
    let mut log = RobotLog::open(&path, &with_laser).unwrap();
    // Only the right half of the picture was returned.
    let mut asked = request(0.0, 1.0, 1.0);
    asked.frames.as_mut().unwrap().crop = Some(Crop {
        x: 32.0,
        y: 0.0,
        width: 32.0,
        height: 48.0,
    });
    let reads = [read(&mut log, &asked).record];
    let shown = |id: &str, image_x| Finding {
        image_x,
        ..finding(id, 0.0)
    };
    let given = findings(
        &log,
        vec![
            shown("middle", Some(0.0)),
            shown("right", Some(1.0)),
            shown("somewhere", None),
        ],
    );
    let report = annotate_findings(&mut log, &map, &drawing, &given, &reads).unwrap();
    // 3 degrees of the wall are taken for one direction: 1 unit is 5 cm.
    near_point(point(&report, "middle"), [5.95, 2.0], 0.1);
    let away = 2.75 * 30f64.to_radians().tan();
    near_point(point(&report, "right"), [5.95, 2.0 - away], 0.5);
    near_point(point(&report, "somewhere"), [3.0, 2.0], 0.02);
    let value = |index: usize| {
        report.annotations.annotations[index]
            .body
            .value
            .clone()
            .unwrap()
    };
    assert_eq!(value(0)["place_from"], "laser");
    near(
        value(0)["place"]["distance_m"].as_f64().unwrap(),
        2.75,
        0.01,
    );
    assert_eq!(value(2)["place_from"], "robot");

    // Without the field of view the place is the robot's, and says why.
    let blind = Options {
        camera_fov: None,
        ..with_laser
    };
    let mut log = RobotLog::open(&path, &blind).unwrap();
    let report = annotate_findings(&mut log, &map, &drawing, &given, &reads).unwrap();
    near_point(point(&report, "middle"), [3.0, 2.0], 0.02);
    let value = report.annotations.annotations[0]
        .body
        .value
        .clone()
        .unwrap();
    assert!(
        value["place"]["laser_not_used"]
            .as_str()
            .unwrap()
            .contains("field of view")
    );
}

// ------------------------------------------------------------------- the CLI

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("robotlog")
        .args(arguments)
        .output()
        .unwrap()
}

#[test]
fn the_command_reads_and_places() {
    let files = Files::new();
    let path = files.log(drive());
    let log = path.to_str().unwrap();
    let text = |output: &Output| {
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    };
    let shown = docsvg(&["topics", log]);
    assert!(
        text(&shown).contains(
            "/amcl_pose geometry_msgs/msg/PoseWithCovarianceStamped (13 message(s)): pose"
        )
    );
    let shown = docsvg(&[
        "read",
        log,
        "--camera",
        CAMERA,
        "--pose",
        "/amcl_pose",
        "--metadata",
        "--json",
    ]);
    assert!(shown.status.success(), "{}", text(&shown));
    let metadata: Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(metadata["duration_seconds"], 6.0);

    // As a model asks for it.
    let call = files.path("call.json");
    let asked = json!({"video_id": metadata["video_id"], "start_seconds": 1, "end_seconds": 3,
        "frames": {"fps": 1, "size": {"width": 32, "height": 24}}});
    std::fs::write(&call, asked.to_string()).unwrap();
    let out = files.path("read");
    let (out, call) = (out.to_str().unwrap(), call.to_str().unwrap());
    let shown = docsvg(&[
        "read",
        log,
        "--camera",
        CAMERA,
        "--pose",
        "/amcl_pose",
        "--request",
        call,
        "--output",
        out,
    ]);
    assert!(shown.status.success(), "{}", text(&shown));
    let record: ReadRecord =
        serde_json::from_slice(&std::fs::read(files.path("read/read.json")).unwrap()).unwrap();
    assert_eq!(record.frames.len(), 2);
    let png = std::fs::read(files.path("read/frame-0001-1.000s.png")).unwrap();
    assert_eq!(
        image::load_from_memory(&png)
            .unwrap()
            .into_rgb8()
            .dimensions(),
        (32, 24)
    );
    // A folder with files in it is not written into.
    let again = docsvg(&[
        "read", log, "--camera", CAMERA, "--start", "0", "--end", "1", "--output", out,
    ]);
    assert_eq!(again.status.code(), Some(1));

    let (map, drawing, _) = files.map();
    let given = files.path("findings.json");
    std::fs::write(
        &given,
        json!({"schema": "document-svg/robotlog-findings", "schema_version": "1.0",
            "video_id": metadata["video_id"], "revision": metadata["revision"],
            "origin": {"provider": null, "model": null, "run_id": null, "prompt_version": null},
            "findings": [{"id": "f1", "start_seconds": 1, "end_seconds": 2, "frame_seconds": 1,
                "text": "Pallet", "label": null, "image_x": null, "confidence": null}]})
        .to_string(),
    )
    .unwrap();
    let notes = files.path("notes.json");
    let arguments = [
        "findings",
        log,
        "--camera",
        CAMERA,
        "--pose",
        "/amcl_pose",
        "--findings",
        given.to_str().unwrap(),
        "--read",
        out,
        "--map",
        map.to_str().unwrap(),
        "--drawing",
        drawing.to_str().unwrap(),
        "--output",
        notes.to_str().unwrap(),
    ];
    let shown = docsvg(&arguments);
    assert!(shown.status.success(), "{}", text(&shown));
    assert!(text(&shown).contains("1 placed, 0 not"));
    let set: Value = serde_json::from_slice(&std::fs::read(&notes).unwrap()).unwrap();
    let point = &set["annotations"][0]["target"]["selectors"][0];
    near_point(
        [point["x"].as_f64().unwrap(), point["y"].as_f64().unwrap()],
        robot(1.0),
        0.02,
    );
    // The other commands read that sidecar.
    let listed = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["annotate", "validate"])
        .arg(&notes)
        .output()
        .unwrap();
    assert!(listed.status.success(), "{}", text(&listed));
}

#[test]
fn the_schema_is_strict_and_matches_the_type() {
    let shown = docsvg(&["schema"]);
    let schema: Value = serde_json::from_slice(&shown.stdout).unwrap();
    let item = &schema["properties"]["findings"]["items"];
    let names: Vec<_> = item["properties"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let mut required: Vec<_> = item["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap().to_owned())
        .collect();
    required.sort();
    assert_eq!(names, required);
    assert_eq!(item["additionalProperties"], false);
    let mut one = serde_json::Map::new();
    for name in &names {
        one.insert(name.clone(), Value::Null);
    }
    for (name, value) in [
        ("id", json!("f")),
        ("text", json!("t")),
        ("start_seconds", json!(0)),
        ("end_seconds", json!(1)),
        ("frame_seconds", json!(0)),
    ] {
        one.insert(name.into(), value);
    }
    serde_json::from_value::<Finding>(Value::Object(one)).unwrap();
}
