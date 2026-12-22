//! The MCAP container: records, chunks and their compression.
//!
//! The whole file is read once from the front, which also gives its
//! SHA-256; the summary at its end is not needed, so a log cut short by a
//! power loss is read up to its last whole record. Message bytes are handed
//! to the caller and not kept: [`Reader::again`] reads one back.

use std::collections::BTreeMap;
use std::io::{BufReader, Read, Seek, SeekFrom};

use sha2::{Digest, Sha256};

use super::LogError;

const MAGIC: [u8; 8] = [0x89, b'M', b'C', b'A', b'P', b'0', b'\r', b'\n'];
/// Largest message or uncompressed chunk read.
pub const MAX_BLOCK_BYTES: u64 = 256 * 1024 * 1024;
/// Most channels or schemas a log declares.
const MAX_CHANNELS: usize = 65_536;

const SCHEMA: u8 = 0x03;
const CHANNEL: u8 = 0x04;
const MESSAGE: u8 = 0x05;
const CHUNK: u8 = 0x06;
const DATA_END: u8 = 0x0F;
const FOOTER: u8 = 0x02;

/// One topic of the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Channel {
    pub id: u16,
    pub topic: String,
    /// The message type; `None` when the log holds no schema for it.
    pub schema: Option<String>,
    pub encoding: String,
}

/// Where a message lies: the file offset of its record, or of its chunk
/// and its place in the uncompressed chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    file: u64,
    inside: Option<u64>,
}

/// One message as it is met.
pub struct Message<'a> {
    pub channel: &'a Channel,
    /// Nanoseconds, by the recorder's clock.
    pub log_time: u64,
    pub data: &'a [u8],
    pub place: Place,
}

/// What the scan found besides messages.
#[derive(Clone, Debug, Default)]
pub struct Scan {
    pub sha256: String,
    pub channels: BTreeMap<u16, Channel>,
    /// Why the log was not read to its end, when it was not.
    pub cut_short: Option<String>,
}

fn broken(why: impl Into<String>) -> LogError {
    LogError::Invalid(format!("the log is damaged: {}", why.into()))
}

/// Reads fields from a record's bytes.
pub(super) struct Fields<'a>(pub &'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], LogError> {
        if count > self.0.len() {
            return Err(broken("a record ends before its fields do"));
        }
        let (head, rest) = self.0.split_at(count);
        self.0 = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], LogError> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    fn u16(&mut self) -> Result<u16, LogError> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> Result<u32, LogError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> Result<u64, LogError> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn string(&mut self) -> Result<String, LogError> {
        let length = self.u32()? as usize;
        String::from_utf8(self.take(length)?.to_vec()).map_err(|_| broken("a name is not UTF-8"))
    }
}

struct Chunk {
    uncompressed: u64,
    crc: u32,
    compression: String,
}

impl Chunk {
    /// Reads the chunk's own fields and leaves its records.
    fn read(fields: &mut Fields) -> Result<Self, LogError> {
        fields.take(16)?; // first and last log time
        let uncompressed = fields.u64()?;
        let crc = fields.u32()?;
        let compression = fields.string()?;
        let length = fields.u64()?;
        if length != fields.0.len() as u64 {
            return Err(broken("a chunk's length is not its records' length"));
        }
        if uncompressed > MAX_BLOCK_BYTES {
            return Err(LogError::Limit(format!(
                "a chunk holds {uncompressed} bytes; at most {MAX_BLOCK_BYTES} are read"
            )));
        }
        Ok(Self {
            uncompressed,
            crc,
            compression,
        })
    }

    fn unpack(&self, bytes: &[u8]) -> Result<Vec<u8>, LogError> {
        // One byte more than declared, so that a chunk that unpacks to more
        // is noticed without unpacking all of it.
        let limit = self.uncompressed + 1;
        let mut out = Vec::new();
        let result = match self.compression.as_str() {
            "" => bytes.take(limit).read_to_end(&mut out),
            "lz4" => lz4_flex::frame::FrameDecoder::new(bytes)
                .take(limit)
                .read_to_end(&mut out),
            "zstd" => ruzstd::decoding::StreamingDecoder::new(bytes)
                .map_err(|problem| broken(format!("a zstd chunk: {problem}")))?
                .take(limit)
                .read_to_end(&mut out),
            other => {
                return Err(LogError::Unsupported(format!(
                    "chunks compressed with {other:?}; none, lz4 and zstd are read"
                )));
            }
        };
        result.map_err(|problem| broken(format!("a chunk does not unpack: {problem}")))?;
        if out.len() as u64 != self.uncompressed {
            return Err(broken("a chunk does not unpack to the size it gives"));
        }
        if self.crc != 0 {
            let mut crc = flate2::Crc::new();
            crc.update(&out);
            if crc.sum() != self.crc {
                return Err(broken("a chunk's checksum does not match"));
            }
        }
        Ok(out)
    }
}

/// A log open for reading.
pub struct Reader<R> {
    input: R,
    /// The chunk read back last: frames of one read are often in one.
    last: Option<(u64, Vec<u8>)>,
}

/// Hashes what is read.
struct Hashed<R> {
    input: R,
    hash: Sha256,
}

impl<R: Read> Read for Hashed<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let count = self.input.read(buffer)?;
        self.hash.update(&buffer[..count]);
        Ok(count)
    }
}

/// Reads until `buffer` is full or the input ends.
fn fill(input: &mut impl Read, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut done = 0;
    while done < buffer.len() {
        match input.read(&mut buffer[done..])? {
            0 => break,
            count => done += count,
        }
    }
    Ok(done)
}

/// The channels and schemas met so far, and who is told of messages.
struct Records<'f> {
    schemas: BTreeMap<u16, String>,
    channels: BTreeMap<u16, Channel>,
    each: &'f mut dyn FnMut(Message) -> Result<(), LogError>,
}

impl Records<'_> {
    fn take(&mut self, opcode: u8, bytes: &[u8], place: Place) -> Result<(), LogError> {
        let mut fields = Fields(bytes);
        match opcode {
            SCHEMA => {
                let id = fields.u16()?;
                let name = fields.string()?;
                self.schemas.insert(id, name);
            }
            CHANNEL => {
                let id = fields.u16()?;
                let schema = fields.u16()?;
                let channel = Channel {
                    id,
                    topic: fields.string()?,
                    encoding: fields.string()?,
                    schema: self.schemas.get(&schema).filter(|_| schema != 0).cloned(),
                };
                // The same record is repeated in later chunks.
                if self
                    .channels
                    .get(&id)
                    .is_some_and(|known| *known != channel)
                {
                    return Err(broken(format!("channel {id} is declared twice")));
                }
                self.channels.insert(id, channel);
            }
            MESSAGE => {
                let id = fields.u16()?;
                fields.u32()?; // sequence
                let log_time = fields.u64()?;
                fields.u64()?; // publish time
                let channel = self
                    .channels
                    .get(&id)
                    .ok_or_else(|| broken(format!("a message of undeclared channel {id}")))?;
                (self.each)(Message {
                    channel,
                    log_time,
                    data: fields.0,
                    place,
                })?;
            }
            _ => {}
        }
        if self.schemas.len() > MAX_CHANNELS || self.channels.len() > MAX_CHANNELS {
            return Err(LogError::Limit("the log declares too many topics".into()));
        }
        Ok(())
    }
}

/// The record at `at` of an unpacked chunk: opcode, bytes and where the
/// next one starts.
fn inner_record(chunk: &[u8], at: usize) -> Result<(u8, &[u8], usize), LogError> {
    let mut fields = Fields(chunk.get(at..).unwrap_or_default());
    let opcode = fields.take(1)?[0];
    let length =
        usize::try_from(fields.u64()?).map_err(|_| broken("a record's length is too large"))?;
    let bytes = fields.take(length)?;
    Ok((opcode, bytes, at + 9 + length))
}

impl<R: Read + Seek> Reader<R> {
    /// Reads the log from the front, giving every message to `each`.
    pub fn scan(
        mut input: R,
        each: &mut dyn FnMut(Message) -> Result<(), LogError>,
    ) -> Result<(Self, Scan), LogError> {
        input.seek(SeekFrom::Start(0))?;
        let mut hashed = BufReader::with_capacity(
            1 << 20,
            Hashed {
                input,
                hash: Sha256::new(),
            },
        );
        let mut magic = [0; 8];
        let read = fill(&mut hashed, &mut magic)?;
        if read < 8 || magic != MAGIC {
            return Err(LogError::Unsupported(
                if magic.starts_with(b"SQLite ") {
                    "a rosbag2 SQLite file (.db3); convert it with ros2 bag convert to MCAP"
                } else if magic.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) {
                    "a log compressed as a whole (.mcap.zstd); unpack it first"
                } else {
                    "not an MCAP file"
                }
                .into(),
            ));
        }
        let mut records = Records {
            schemas: BTreeMap::new(),
            channels: BTreeMap::new(),
            each,
        };
        let mut offset = 8u64;
        let mut cut_short = None;
        let mut buffer = Vec::new();
        loop {
            let mut head = [0; 9];
            let read = fill(&mut hashed, &mut head)?;
            if read < head.len() {
                cut_short = Some(format!(
                    "it ends at byte {} without its end record",
                    offset + read as u64
                ));
                break;
            }
            let opcode = head[0];
            let mut length = [0; 8];
            length.copy_from_slice(&head[1..]);
            let length = u64::from_le_bytes(length);
            if opcode == DATA_END || opcode == FOOTER {
                break;
            }
            if matches!(opcode, SCHEMA | CHANNEL | MESSAGE | CHUNK) {
                if length > MAX_BLOCK_BYTES {
                    return Err(LogError::Limit(format!(
                        "a record of {length} bytes; at most {MAX_BLOCK_BYTES} are read"
                    )));
                }
                buffer.clear();
                (&mut hashed).take(length).read_to_end(&mut buffer)?;
                if (buffer.len() as u64) < length {
                    cut_short = Some(format!("it ends inside the record at byte {offset}"));
                    break;
                }
                if opcode == CHUNK {
                    let mut fields = Fields(&buffer);
                    let chunk = Chunk::read(&mut fields)?.unpack(fields.0)?;
                    let mut at = 0;
                    while at < chunk.len() {
                        let (opcode, bytes, next) = inner_record(&chunk, at)?;
                        let place = Place {
                            file: offset,
                            inside: Some(at as u64),
                        };
                        records.take(opcode, bytes, place)?;
                        at = next;
                    }
                } else {
                    let place = Place {
                        file: offset,
                        inside: None,
                    };
                    records.take(opcode, &buffer, place)?;
                }
            } else {
                // Indexes, attachments and metadata are not needed.
                let skipped = std::io::copy(&mut (&mut hashed).take(length), &mut std::io::sink())?;
                if skipped < length {
                    cut_short = Some(format!("it ends inside the record at byte {offset}"));
                    break;
                }
            }
            offset = offset
                .checked_add(9 + length)
                .ok_or_else(|| broken("a record's length is too large"))?;
        }
        std::io::copy(&mut hashed, &mut std::io::sink())?;
        let channels = records.channels;
        let Hashed { input, hash } = hashed.into_inner();
        Ok((
            Self { input, last: None },
            Scan {
                sha256: format!("{:x}", HexDigest(&hash.finalize())),
                channels,
                cut_short,
            },
        ))
    }

    fn record_at(&mut self, offset: u64) -> Result<(u8, Vec<u8>), LogError> {
        let changed = || LogError::Invalid("the log changed while it was read".into());
        self.input.seek(SeekFrom::Start(offset))?;
        let mut head = [0; 9];
        if fill(&mut self.input, &mut head)? < head.len() {
            return Err(changed());
        }
        let mut length = [0; 8];
        length.copy_from_slice(&head[1..]);
        let length = u64::from_le_bytes(length);
        if length > MAX_BLOCK_BYTES {
            return Err(changed());
        }
        let mut bytes = Vec::new();
        (&mut self.input).take(length).read_to_end(&mut bytes)?;
        if (bytes.len() as u64) < length {
            return Err(changed());
        }
        Ok((head[0], bytes))
    }

    /// The data of a message met in the scan.
    pub fn again(
        &mut self,
        place: Place,
        channel: u16,
        log_time: u64,
    ) -> Result<Vec<u8>, LogError> {
        let changed = || LogError::Invalid("the log changed while it was read".into());
        let check = |opcode: u8, bytes: &[u8]| -> Result<Vec<u8>, LogError> {
            let mut fields = Fields(bytes);
            if opcode != MESSAGE || fields.u16()? != channel {
                return Err(changed());
            }
            fields.u32()?;
            if fields.u64()? != log_time {
                return Err(changed());
            }
            fields.u64()?;
            Ok(fields.0.to_vec())
        };
        let Some(inside) = place.inside else {
            let (opcode, bytes) = self.record_at(place.file)?;
            return check(opcode, &bytes);
        };
        if self.last.as_ref().is_none_or(|(at, _)| *at != place.file) {
            let (opcode, bytes) = self.record_at(place.file)?;
            if opcode != CHUNK {
                return Err(changed());
            }
            let mut fields = Fields(&bytes);
            let chunk = Chunk::read(&mut fields)?.unpack(fields.0)?;
            self.last = Some((place.file, chunk));
        }
        let Some((_, chunk)) = &self.last else {
            return Err(changed());
        };
        let (opcode, bytes, _) = inner_record(chunk, inside as usize)?;
        check(opcode, bytes)
    }
}

struct HexDigest<'a>(&'a [u8]);

impl std::fmt::LowerHex for HexDigest<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}
