//! What the robot recording tests share: an MCAP and a CDR writer of their
//! own, and the floor of `tests/spatial.rs`.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use document_svg::sdk::{DocumentManifest, IndexOptions, index_path};
use document_svg::spatial;

pub const CAMERA: &str = "/camera/image_raw/compressed";
/// When the synthetic runs start, in nanoseconds.
pub const T0: u64 = 1_766_000_000_000_000_000;

#[derive(Default)]
pub struct Cdr(pub Vec<u8>);

impl Cdr {
    pub fn align(&mut self, size: usize) {
        while !self.0.len().is_multiple_of(size) {
            self.0.push(0);
        }
    }
    pub fn u32(&mut self, value: u32) -> &mut Self {
        self.align(4);
        self.0.extend(value.to_le_bytes());
        self
    }
    pub fn f32(&mut self, value: f64) -> &mut Self {
        self.align(4);
        self.0.extend((value as f32).to_le_bytes());
        self
    }
    pub fn f64(&mut self, value: f64) -> &mut Self {
        self.align(8);
        self.0.extend(value.to_le_bytes());
        self
    }
    pub fn string(&mut self, text: &str) -> &mut Self {
        self.u32(text.len() as u32 + 1);
        self.0.extend(text.as_bytes());
        self.0.push(0);
        self
    }
    pub fn header(&mut self, stamp: u64, frame: &str) -> &mut Self {
        self.u32((stamp / 1_000_000_000) as u32)
            .u32((stamp % 1_000_000_000) as u32)
            .string(frame)
    }
    pub fn bytes(&mut self, bytes: &[u8]) -> &mut Self {
        self.u32(bytes.len() as u32);
        self.0.extend(bytes);
        self
    }
    /// x, y, z and the rotation about z.
    pub fn pose(&mut self, [x, y, yaw]: [f64; 3]) -> &mut Self {
        let (s, c) = (yaw / 2.0).sin_cos();
        for value in [x, y, 0.0, 0.0, 0.0, s, c] {
            self.f64(value);
        }
        self
    }
    pub fn done(&self) -> Vec<u8> {
        [&[0, 1, 0, 0], self.0.as_slice()].concat()
    }
}

pub fn at(seconds: f64) -> u64 {
    T0 + (seconds * 1e9).round() as u64
}

/// A 64 x 48 picture of one grey, white in its right half.
pub fn jpeg(grey: u8) -> Vec<u8> {
    let picture = image::RgbImage::from_fn(64, 48, |x, _| {
        image::Rgb([if x < 32 { grey } else { 255 }; 3])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut out, image::ImageFormat::Jpeg)
        .unwrap();
    out.into_inner()
}

pub fn compressed(stamp: u64, frame: &str, format: &str, bytes: &[u8]) -> Vec<u8> {
    Cdr::default()
        .header(stamp, frame)
        .string(format)
        .bytes(bytes)
        .done()
}

pub fn amcl(stamp: u64, frame: &str, pose: [f64; 3], variance: f64) -> Vec<u8> {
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

pub fn tf(edges: &[(u64, &str, &str, [f64; 3])]) -> Vec<u8> {
    let mut cdr = Cdr::default();
    cdr.u32(edges.len() as u32);
    for (stamp, parent, child, pose) in edges {
        cdr.header(*stamp, parent).string(child).pose(*pose);
    }
    cdr.done()
}

/// One written message: topic, type, recorder's time, data.
pub type Row = (&'static str, &'static str, u64, Vec<u8>);

pub const COMPRESSED: &str = "sensor_msgs/msg/CompressedImage";
pub const POSE: &str = "geometry_msgs/msg/PoseWithCovarianceStamped";
pub const TF: &str = "tf2_msgs/msg/TFMessage";
pub const LASER: &str = "sensor_msgs/msg/LaserScan";

/// How the test's own writer stores messages.
#[derive(Clone, Copy)]
pub enum Store {
    Flat,
    /// Uncompressed chunks of about this many bytes.
    Chunks(usize),
    Lz4,
}

/// One MCAP record: an opcode, a length and the bytes.
pub fn record(out: &mut Vec<u8>, opcode: u8, parts: &[&[u8]]) {
    let bytes = parts.concat();
    out.push(opcode);
    out.extend((bytes.len() as u64).to_le_bytes());
    out.extend(bytes);
}

/// A string or a map of MCAP: a 32-bit length and the bytes.
pub fn sized(bytes: &[u8]) -> Vec<u8> {
    [&(bytes.len() as u32).to_le_bytes(), bytes].concat()
}

pub fn chunk(out: &mut Vec<u8>, records: &[u8], store: Store) {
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

pub fn write(path: &Path, mut rows: Vec<Row>, store: Store) {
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
pub fn to_map([x, y]: [f64; 2], yaw: f64) -> [f64; 3] {
    let turn = 30f64.to_radians();
    let (s, c) = turn.sin_cos();
    [c * x - s * y + 2.0, s * x + c * y - 3.0, yaw + turn]
}

/// The drawing's page point, in its `viewBox` units, of a point of the floor.
pub fn on_page([x, y]: [f64; 2]) -> [f64; 2] {
    [10.0 + 20.0 * x, 170.0 - 20.0 * y]
}

pub struct Files {
    pub dir: tempfile::TempDir,
}

impl Files {
    pub fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }
    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    pub fn log(&self, rows: Vec<Row>) -> PathBuf {
        let path = self.path("run.mcap");
        write(&path, rows, Store::Lz4);
        path
    }
    /// The floor's map and its drawing.
    pub fn map(&self) -> (PathBuf, PathBuf, DocumentManifest) {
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

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/spatial")
        .join(name)
}

pub fn near(a: f64, b: f64, tolerance: f64) {
    assert!((a - b).abs() <= tolerance, "{a} is not {b}");
}
