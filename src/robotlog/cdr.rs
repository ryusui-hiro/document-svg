//! The five ROS 2 message types read, from their CDR bytes.
//!
//! The field order is that of the `common_interfaces` and `geometry2`
//! packages, which has not changed between ROS 2 releases. A message with
//! bytes missing is refused, never filled in.

use super::LogError;

pub const COMPRESSED_IMAGE: &str = "sensor_msgs/msg/CompressedImage";
pub const IMAGE: &str = "sensor_msgs/msg/Image";
pub const POSE: &str = "geometry_msgs/msg/PoseWithCovarianceStamped";
pub const TF: &str = "tf2_msgs/msg/TFMessage";
pub const LASER: &str = "sensor_msgs/msg/LaserScan";

/// Largest message read.
const MAX_LIST: usize = 256 * 1024 * 1024;

/// A CDR reader. Numbers are aligned to their size from the first byte
/// after the four-byte header.
struct Cdr<'a> {
    bytes: &'a [u8],
    at: usize,
    little: bool,
}

fn short() -> LogError {
    LogError::Invalid("a message ends before its fields do".into())
}

macro_rules! number {
    ($name:ident, $type:ty, $size:literal) => {
        fn $name(&mut self) -> Result<$type, LogError> {
            self.at = self.at.next_multiple_of($size);
            let mut bytes = [0; $size];
            bytes.copy_from_slice(self.take($size)?);
            Ok(if self.little {
                <$type>::from_le_bytes(bytes)
            } else {
                <$type>::from_be_bytes(bytes)
            })
        }
    };
}

impl<'a> Cdr<'a> {
    fn new(data: &'a [u8]) -> Result<Self, LogError> {
        let (head, bytes) = data.split_at_checked(4).ok_or_else(short)?;
        let little = match head[..2] {
            [0, 0] => false,
            [0, 1] => true,
            _ => {
                return Err(LogError::Unsupported(format!(
                    "a message in CDR representation {:02x}{:02x}; plain CDR is read",
                    head[0], head[1]
                )));
            }
        };
        Ok(Self {
            bytes,
            at: 0,
            little,
        })
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], LogError> {
        let end = self.at.checked_add(count).ok_or_else(short)?;
        let bytes = self.bytes.get(self.at..end).ok_or_else(short)?;
        self.at = end;
        Ok(bytes)
    }

    number!(u32, u32, 4);
    number!(i32, i32, 4);
    number!(f32, f32, 4);
    number!(f64, f64, 8);

    fn length(&mut self) -> Result<usize, LogError> {
        let length = self.u32()? as usize;
        if length > MAX_LIST {
            return Err(short());
        }
        Ok(length)
    }

    fn string(&mut self) -> Result<String, LogError> {
        let length = self.length()?;
        let bytes = self.take(length)?;
        // The length counts the closing NUL.
        let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
        String::from_utf8(bytes.to_vec())
            .map_err(|_| LogError::Invalid("a name in a message is not UTF-8".into()))
    }

    fn floats(&mut self) -> Result<Vec<f32>, LogError> {
        let length = self.length()?;
        if length.saturating_mul(4) > self.bytes.len() {
            return Err(short());
        }
        (0..length).map(|_| self.f32()).collect()
    }
}

/// `std_msgs/Header`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Header {
    /// Nanoseconds; 0 when the message has no time of its own.
    pub stamp: u64,
    pub frame_id: String,
}

fn header(cdr: &mut Cdr) -> Result<Header, LogError> {
    let seconds = cdr.i32()?;
    let nanoseconds = cdr.u32()?;
    let stamp = u64::try_from(seconds)
        .ok()
        .filter(|_| nanoseconds < 1_000_000_000)
        .map(|seconds| seconds * 1_000_000_000 + u64::from(nanoseconds))
        .ok_or_else(|| LogError::Invalid("a message's stamp is not a time".into()))?;
    Ok(Header {
        stamp,
        frame_id: cdr.string()?.trim_start_matches('/').to_owned(),
    })
}

/// The header alone, for the scan.
pub fn header_of(data: &[u8]) -> Result<Header, LogError> {
    header(&mut Cdr::new(data)?)
}

/// A position and a rotation (x, y, z, w), taking child coordinates to the
/// parent's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub position: [f64; 3],
    pub rotation: [f64; 4],
}

impl Transform {
    pub const IDENTITY: Self = Self {
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
    };

    fn read(cdr: &mut Cdr) -> Result<Self, LogError> {
        let mut n = [0.0; 7];
        for value in &mut n {
            *value = cdr.f64()?;
        }
        let length = n[3..].iter().map(|v| v * v).sum::<f64>().sqrt();
        if n.iter().any(|v| !v.is_finite()) || (length - 1.0).abs() > 0.01 {
            return Err(LogError::Invalid(
                "a pose in the log is not a position and a unit rotation".into(),
            ));
        }
        Ok(Self {
            position: [n[0], n[1], n[2]],
            rotation: [n[3], n[4], n[5], n[6]].map(|v| v / length),
        })
    }

    pub fn rotate(&self, v: [f64; 3]) -> [f64; 3] {
        let [x, y, z, w] = self.rotation;
        let cross = |a: [f64; 3], b: [f64; 3]| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let u = [x, y, z];
        let t = cross(u, v).map(|n| 2.0 * n);
        let c = cross(u, t);
        [
            v[0] + w * t[0] + c[0],
            v[1] + w * t[1] + c[1],
            v[2] + w * t[2] + c[2],
        ]
    }

    pub fn apply(&self, p: [f64; 3]) -> [f64; 3] {
        let r = self.rotate(p);
        [
            r[0] + self.position[0],
            r[1] + self.position[1],
            r[2] + self.position[2],
        ]
    }

    /// `self` after `inner`: takes `inner`'s child to `self`'s parent.
    pub fn then(&self, inner: &Self) -> Self {
        let [ax, ay, az, aw] = self.rotation;
        let [bx, by, bz, bw] = inner.rotation;
        Self {
            position: self.apply(inner.position),
            rotation: [
                aw * bx + ax * bw + ay * bz - az * by,
                aw * by - ax * bz + ay * bw + az * bx,
                aw * bz + ax * by - ay * bx + az * bw,
                aw * bw - ax * bx - ay * by - az * bz,
            ],
        }
    }

    /// Between `self` (0) and `other` (1): the position in a line, the
    /// rotation the short way at a constant rate.
    pub fn between(&self, other: &Self, part: f64) -> Self {
        let mut dot: f64 = self
            .rotation
            .iter()
            .zip(&other.rotation)
            .map(|(a, b)| a * b)
            .sum();
        let sign = if dot < 0.0 { -1.0 } else { 1.0 };
        dot = (dot * sign).min(1.0);
        let angle = dot.acos();
        let (a, b) = if angle < 1e-9 {
            (1.0 - part, part)
        } else {
            (
                ((1.0 - part) * angle).sin() / angle.sin(),
                (part * angle).sin() / angle.sin(),
            )
        };
        let mut rotation = [0.0; 4];
        let mut position = [0.0; 3];
        for (out, (p, q)) in rotation
            .iter_mut()
            .zip(self.rotation.iter().zip(&other.rotation))
        {
            *out = a * p + b * sign * q;
        }
        for (out, (p, q)) in position
            .iter_mut()
            .zip(self.position.iter().zip(&other.position))
        {
            *out = p + (q - p) * part;
        }
        Self { position, rotation }
    }

    /// Radians from the parent's x towards its y.
    pub fn yaw(&self) -> f64 {
        let ahead = self.rotate([1.0, 0.0, 0.0]);
        ahead[1].atan2(ahead[0])
    }
}

/// `PoseWithCovarianceStamped`.
pub struct PoseMessage {
    pub header: Header,
    pub pose: Transform,
    /// Row-major 6 × 6 over x, y, z and the rotations about them.
    pub covariance: [f64; 36],
}

pub fn pose(data: &[u8]) -> Result<PoseMessage, LogError> {
    let mut cdr = Cdr::new(data)?;
    let header = header(&mut cdr)?;
    let pose = Transform::read(&mut cdr)?;
    let mut covariance = [0.0; 36];
    for value in &mut covariance {
        *value = cdr.f64()?;
    }
    Ok(PoseMessage {
        header,
        pose,
        covariance,
    })
}

/// One `TransformStamped`; the header's frame is the parent.
pub struct TfEdge {
    pub header: Header,
    pub child: String,
    pub transform: Transform,
}

pub fn tf(data: &[u8]) -> Result<Vec<TfEdge>, LogError> {
    let mut cdr = Cdr::new(data)?;
    let count = cdr.length()?;
    let mut edges = Vec::new();
    for _ in 0..count {
        edges.push(TfEdge {
            header: header(&mut cdr)?,
            child: cdr.string()?.trim_start_matches('/').to_owned(),
            transform: Transform::read(&mut cdr)?,
        });
    }
    Ok(edges)
}

/// `LaserScan`, with only the returns inside its range limits.
pub struct Scan {
    pub header: Header,
    /// Angle about the scanner's z from its x, and range in metres.
    pub returns: Vec<(f64, f64)>,
}

pub fn laser(data: &[u8]) -> Result<Scan, LogError> {
    let mut cdr = Cdr::new(data)?;
    let header = header(&mut cdr)?;
    let first = f64::from(cdr.f32()?);
    cdr.f32()?; // last angle
    let step = f64::from(cdr.f32()?);
    cdr.f32()?; // time between rays
    cdr.f32()?; // time between scans
    let (near, far) = (f64::from(cdr.f32()?), f64::from(cdr.f32()?));
    let returns = cdr
        .floats()?
        .into_iter()
        .enumerate()
        .map(|(index, range)| (first + index as f64 * step, f64::from(range)))
        .filter(|(angle, range)| {
            angle.is_finite() && range.is_finite() && *range >= near && *range <= far
        })
        .collect();
    Ok(Scan { header, returns })
}

/// The most pixels of a camera picture decoded.
const MAX_PIXELS: u64 = 64 * 1024 * 1024;

fn decoded(bytes: &[u8]) -> Result<image::RgbImage, LogError> {
    let format = match bytes {
        [0xFF, 0xD8, ..] => image::ImageFormat::Jpeg,
        [0x89, b'P', b'N', b'G', ..] => image::ImageFormat::Png,
        _ => {
            return Err(LogError::Unsupported(
                "a compressed picture that is neither JPEG nor PNG".into(),
            ));
        }
    };
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(MAX_PIXELS * 4);
    reader.limits(limits);
    let picture = reader
        .decode()
        .map_err(|problem| LogError::Invalid(format!("a camera picture: {problem}")))?;
    if picture.color().bytes_per_pixel() / picture.color().channel_count() > 1 {
        return Err(LogError::Unsupported(
            "a camera picture with 16 bits a channel, such as a depth picture".into(),
        ));
    }
    Ok(picture.into_rgb8())
}

/// The picture of an `Image` or `CompressedImage` message.
pub fn picture(schema: &str, data: &[u8]) -> Result<image::RgbImage, LogError> {
    let mut cdr = Cdr::new(data)?;
    header(&mut cdr)?;
    if schema == COMPRESSED_IMAGE {
        let format = cdr.string()?;
        if format.contains("compressedDepth") {
            return Err(LogError::Unsupported(
                "a compressedDepth picture; JPEG and PNG camera pictures are read".into(),
            ));
        }
        let length = cdr.length()?;
        return decoded(cdr.take(length)?);
    }
    let height = cdr.u32()?;
    let width = cdr.u32()?;
    let encoding = cdr.string()?;
    cdr.take(1)?; // byte order, which 8-bit channels do not have
    let step = cdr.u32()? as usize;
    let length = cdr.length()?;
    let bytes = cdr.take(length)?;
    let channels = match encoding.as_str() {
        "rgb8" | "bgr8" => 3,
        "mono8" => 1,
        other => {
            return Err(LogError::Unsupported(format!(
                "a picture encoded {other:?}; rgb8, bgr8 and mono8 are read"
            )));
        }
    };
    let row = width as usize * channels;
    if width == 0
        || height == 0
        || u64::from(width) * u64::from(height) > MAX_PIXELS
        || step < row
        || bytes.len() < step.saturating_mul(height as usize)
    {
        return Err(LogError::Invalid(format!(
            "a {width} × {height} {encoding} picture does not have the bytes it needs"
        )));
    }
    let mut out = image::RgbImage::new(width, height);
    for (y, line) in bytes.chunks_exact(step).take(height as usize).enumerate() {
        for (x, pixel) in line[..row].chunks_exact(channels).enumerate() {
            let rgb = match (encoding.as_str(), pixel) {
                ("bgr8", [b, g, r]) => [*r, *g, *b],
                (_, [r, g, b]) => [*r, *g, *b],
                (_, [grey, ..]) => [*grey; 3],
                _ => [0; 3],
            };
            out.put_pixel(x as u32, y as u32, image::Rgb(rgb));
        }
    }
    Ok(out)
}
