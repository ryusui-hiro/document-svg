use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek};
use std::path::{Component, Path, PathBuf};

use quick_xml::Reader;
use quick_xml::events::Event;
use zip::ZipArchive;

use crate::error::{Error, Result};
use crate::ooxml::{attribute, local_name};

/// ZIP central directories are metadata that is allocated before any part is
/// read. Keep a package-wide cap so an archive containing millions of tiny
/// entries cannot exhaust memory even when each individual entry is small.
pub(crate) const MAX_ZIP_PACKAGE_ENTRIES: usize = 100_000;

/// Deepest element nesting accepted in an XML part of a package. Readers keep
/// a stack of open elements and look through it on every event, so a part
/// nested 300,000 levels deep (a few megabytes) would take hours to read.
/// Real documents stay well under a hundred levels.
pub(crate) const MAX_PACKAGE_XML_DEPTH: usize = 256;

/// The four bytes a ZIP file starts with: the local header of its first
/// entry. Every package format read here is written that way.
const ZIP_LOCAL_HEADER_SIGNATURE: [u8; 4] = *b"PK\x03\x04";

/// The size limits of one ZIP package.
///
/// Every format that keeps its parts in a ZIP states its limits with this
/// one type, so that the checks and the messages for a package that is too
/// large are the same whichever format is being read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ZipLimits {
    /// Most entries the archive may list.
    pub(crate) entries: usize,
    /// Most bytes one entry may expand to.
    pub(crate) entry_bytes: u64,
    /// Most bytes all the entries read from the package may expand to
    /// together. An entry read twice is counted twice.
    pub(crate) total_bytes: u64,
}

impl ZipLimits {
    /// Limits for a caller that only bounds single entries: the package-wide
    /// entry count applies and the expanded total is not limited.
    pub(crate) const fn per_entry(entry_bytes: u64) -> Self {
        Self {
            entries: MAX_ZIP_PACKAGE_ENTRIES,
            entry_bytes,
            total_bytes: u64::MAX,
        }
    }
}

/// One entry of a package as its central directory lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ZipEntryInfo {
    pub(crate) name: String,
    /// The expanded size the entry declares.
    pub(crate) size: u64,
    pub(crate) is_dir: bool,
    pub(crate) is_symlink: bool,
}

/// Report a file that is not a ZIP archive as invalid input that names the
/// format being read; limit errors and the rest pass through unchanged.
pub(crate) fn invalid_archive(format: &str, error: Error) -> Error {
    match error {
        Error::Zip(error) => Error::InvalidInput(format!("invalid {format} ZIP package: {error}")),
        error => error,
    }
}

pub(crate) struct ZipPackage<R: Read + Seek> {
    archive: ZipArchive<R>,
    limits: ZipLimits,
    /// Bytes the entries read so far expanded to.
    expanded_bytes: u64,
    /// Parts that stand in place of those in the archive.
    replaced: HashMap<String, Vec<u8>>,
}

/// Compound File Binary signature. Office wraps a password-protected document
/// in one of these instead of leaving it a ZIP, so the archive reader would
/// otherwise report it as a corrupt ZIP.
const COMPOUND_FILE_SIGNATURE: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

impl ZipPackage<File> {
    pub fn open(path: &Path, max_entry_bytes: u64) -> Result<Self> {
        Self::open_with_limits(path, ZipLimits::per_entry(max_entry_bytes))
    }

    /// Open a package file with its entry count, entry size and expanded
    /// total all limited.
    pub fn open_with_limits(path: &Path, limits: ZipLimits) -> Result<Self> {
        let mut file = File::open(path)?;
        let mut signature = [0u8; 8];
        if let Ok(()) = file.read_exact(&mut signature)
            && signature == COMPOUND_FILE_SIGNATURE
        {
            return Err(Error::Unsupported(
                "encrypted or legacy binary Office documents are unsupported; access controls are not bypassed".into(),
            ));
        }
        file.rewind()?;
        Self::from_reader_with_limits(file, limits)
    }
}

impl ZipPackage<BufReader<File>> {
    /// Open a file only to decide what format it is.
    ///
    /// `None` unless the file starts with the ZIP signature `PK\x03\x04` and
    /// its central directory opens within `limits`. Only those four bytes and
    /// the central directory are read, so a large file that is not a ZIP, or
    /// is one of another format, costs next to nothing; the entries a sniffer
    /// then reads are bounded by `limits` (or by [`Self::read_prefix`]).
    pub fn sniff(path: &Path, limits: ZipLimits) -> Option<Self> {
        let mut file = File::open(path).ok()?;
        let mut signature = [0u8; 4];
        file.read_exact(&mut signature).ok()?;
        if signature != ZIP_LOCAL_HEADER_SIGNATURE {
            return None;
        }
        file.rewind().ok()?;
        Self::from_reader_with_limits(BufReader::new(file), limits).ok()
    }
}

impl<R: Read + Seek> ZipPackage<R> {
    /// Open a ZIP package from any bounded, seekable reader.
    ///
    /// This is also the in-memory entry point used by browser/WASM callers;
    /// those callers pass a `Cursor<&[u8]>` and never need a filesystem path.
    pub fn from_reader(reader: R, max_entry_bytes: u64) -> Result<Self> {
        Self::from_reader_with_limits(reader, ZipLimits::per_entry(max_entry_bytes))
    }

    /// Open a package from a reader with its entry count, entry size and
    /// expanded total all limited.
    pub fn from_reader_with_limits(reader: R, limits: ZipLimits) -> Result<Self> {
        let archive = ZipArchive::new(reader)?;
        validate_zip_entry_count(archive.len(), limits.entries)?;
        Ok(Self {
            archive,
            limits,
            expanded_bytes: 0,
            replaced: HashMap::new(),
        })
    }

    /// Bytes the entries read so far expanded to; this is what
    /// [`ZipLimits::total_bytes`] bounds.
    #[cfg(test)]
    pub fn expanded_bytes(&self) -> u64 {
        self.expanded_bytes
    }

    pub fn entry_count(&self) -> usize {
        self.archive.len()
    }

    /// Every entry in the order of the central directory. Only the
    /// directory is consulted: no entry is opened or expanded, so listing
    /// costs nothing against the limits.
    pub fn entries(&self) -> Result<Vec<ZipEntryInfo>> {
        (0..self.archive.len())
            .map(|index| {
                let entry = self.archive.by_index_data(index)?;
                Ok(ZipEntryInfo {
                    name: entry.name()?.into_owned(),
                    size: entry.size(),
                    is_dir: entry.is_dir(),
                    is_symlink: entry.is_symlink(),
                })
            })
            .collect()
    }

    /// Refuse the package if its central directory declares an entry larger
    /// than the entry limit, or entries that together pass the expanded
    /// total, whether or not those entries will be read.
    ///
    /// For formats that bound the whole package up front (KMZ, XLSB,
    /// IfcZIP) rather than only the parts they read. Nothing is expanded;
    /// the reads that follow are still checked and counted as usual.
    pub fn check_declared_sizes(&self) -> Result<()> {
        let mut declared = 0u64;
        for index in 0..self.archive.len() {
            let entry = self.archive.by_index_data(index)?;
            let size = entry.size();
            if size > self.limits.entry_bytes {
                return Err(Error::LimitExceeded(format!(
                    "ZIP entry {} is {size} bytes; maximum is {} bytes",
                    entry.name()?,
                    self.limits.entry_bytes,
                )));
            }
            declared = declared.saturating_add(size);
            if declared > self.limits.total_bytes {
                return Err(total_exceeded(&entry.name()?, self.limits.total_bytes));
            }
        }
        Ok(())
    }

    /// Read an entry without counting it towards the expanded total, for a
    /// caller that bounds a class of parts (pictures, say) with a budget of
    /// its own. The entry limit still applies.
    pub fn read_outside_total(&mut self, name: &str) -> Result<Vec<u8>> {
        let counted = self.expanded_bytes;
        self.expanded_bytes = 0;
        let total = std::mem::replace(&mut self.limits.total_bytes, u64::MAX);
        let result = self.read(name);
        self.limits.total_bytes = total;
        self.expanded_bytes = counted;
        result
    }

    /// Whether the archive has an entry of that name, whether or not it can
    /// be read: an encrypted or oddly compressed part is present, and reading
    /// it then says why it cannot be used rather than calling it missing.
    pub fn contains(&mut self, name: &str) -> bool {
        self.replaced.contains_key(name) || self.archive.index_for_name(name).is_some()
    }

    /// Puts a part in the place of the archive's own, or beside its parts.
    /// It is read from then on, without counting towards the limits.
    pub fn put(&mut self, name: String, bytes: Vec<u8>) {
        self.replaced.insert(name, bytes);
    }

    pub fn read(&mut self, name: &str) -> Result<Vec<u8>> {
        self.read_limited(name, self.limits.entry_bytes)
    }

    pub fn read_limited(&mut self, name: &str, max_bytes: u64) -> Result<Vec<u8>> {
        match self.read_optional_limited(name, max_bytes)? {
            Some(bytes) => Ok(bytes),
            None => Err(entry_error(name, zip::result::ZipError::FileNotFound)),
        }
    }

    pub fn read_optional(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        self.read_optional_limited(name, self.limits.entry_bytes)
    }

    pub fn read_optional_limited(&mut self, name: &str, max_bytes: u64) -> Result<Option<Vec<u8>>> {
        if let Some(bytes) = self.replaced.get(name) {
            return Ok(Some(bytes.clone()));
        }
        let limit = self.limits.entry_bytes.min(max_bytes);
        let total_left = self.limits.total_bytes.saturating_sub(self.expanded_bytes);
        let entry = match self.archive.by_name(name) {
            Ok(entry) => entry,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(error) => return Err(entry_error(name, error)),
        };
        if entry.size() > limit {
            return Err(Error::LimitExceeded(format!(
                "ZIP entry {name} is {} bytes; maximum is {limit} bytes",
                entry.size(),
            )));
        }
        // The declared size is checked first so that nothing is expanded for
        // an entry that cannot fit; the bytes really read are checked below,
        // because a crafted entry can declare less than it holds.
        if entry.size() > total_left {
            return Err(total_exceeded(name, self.limits.total_bytes));
        }
        let capacity = usize::try_from(entry.size()).map_err(|_| {
            Error::LimitExceeded(format!("ZIP entry {name} does not fit in memory"))
        })?;
        let mut bytes = Vec::with_capacity(capacity.min(8 * 1024 * 1024));
        entry
            .take(limit.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|error| unreadable_entry(name, error))?;
        if bytes.len() as u64 > limit {
            return Err(Error::LimitExceeded(format!(
                "ZIP entry {name} expanded beyond {limit} bytes"
            )));
        }
        if bytes.len() as u64 > total_left {
            return Err(total_exceeded(name, self.limits.total_bytes));
        }
        self.expanded_bytes = self.expanded_bytes.saturating_add(bytes.len() as u64);
        // A byte order mark would shift the places that the readers of the
        // XML parts are told of.
        if bytes.starts_with(b"\xef\xbb\xbf") {
            bytes.drain(..3);
        }
        check_xml_depth(name, &bytes)?;
        Ok(Some(bytes))
    }

    /// At most `max_bytes` from the start of an entry, for a sniffer that
    /// decides from the first bytes of a part. Nothing past `max_bytes` is
    /// expanded, so the entry limit does not apply; what is read counts
    /// towards the expanded total. `None` when the entry is missing.
    pub fn read_prefix(&mut self, name: &str, max_bytes: u64) -> Result<Option<Vec<u8>>> {
        let limit = max_bytes.min(self.limits.total_bytes.saturating_sub(self.expanded_bytes));
        let entry = match self.archive.by_name(name) {
            Ok(entry) => entry,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(error) => return Err(entry_error(name, error)),
        };
        let capacity = usize::try_from(entry.size().min(limit)).unwrap_or(0);
        let mut bytes = Vec::with_capacity(capacity.min(8 * 1024 * 1024));
        entry
            .take(limit)
            .read_to_end(&mut bytes)
            .map_err(|error| unreadable_entry(name, error))?;
        self.expanded_bytes = self.expanded_bytes.saturating_add(bytes.len() as u64);
        Ok(Some(bytes))
    }

    pub fn relationships(&mut self, part_name: &str, max_events: usize) -> Result<Relationships> {
        self.relationships_with_size(part_name, max_events, self.limits.entry_bytes)
            .map(|(relationships, _)| relationships)
    }

    pub fn relationships_with_size(
        &mut self,
        part_name: &str,
        max_events: usize,
        max_bytes: u64,
    ) -> Result<(Relationships, usize)> {
        let relationship_path = relationship_part_name(part_name)?;
        let Some(xml) = self.read_optional_limited(&relationship_path, max_bytes)? else {
            return Ok((Relationships::default(), 0));
        };
        let byte_count = xml.len();
        let relationships = Relationships::parse(&xml, part_name, max_events)?;
        Ok((relationships, byte_count))
    }

    pub fn package_relationships(&mut self, max_events: usize) -> Result<(Relationships, usize)> {
        const MAX_PACKAGE_RELATIONSHIPS_BYTES: u64 = 1024 * 1024;
        let xml = self.read_limited("_rels/.rels", MAX_PACKAGE_RELATIONSHIPS_BYTES)?;
        let byte_count = xml.len();
        let relationships = Relationships::parse(&xml, "", max_events)?;
        Ok((relationships, byte_count))
    }
}

/// Names the entry, because the bare error ("specified file not found in
/// archive", "Password required to decrypt file") does not say which part
/// of the package it is about. A caller that can do without a part reads it
/// with `read_optional`, which returns `None` when it is missing.
fn entry_error(name: &str, error: zip::result::ZipError) -> Error {
    match error {
        zip::result::ZipError::FileNotFound => {
            Error::InvalidInput(format!("ZIP package has no entry {name}"))
        }
        zip::result::ZipError::UnsupportedArchive(message) => {
            Error::Unsupported(format!("ZIP entry {name} cannot be read: {message}"))
        }
        error => Error::InvalidInput(format!("ZIP entry {name} cannot be read: {error}")),
    }
}

fn total_exceeded(name: &str, total: u64) -> Error {
    Error::LimitExceeded(format!(
        "ZIP package expands beyond {total} bytes in total at entry {name}"
    ))
}

fn unreadable_entry(name: &str, error: std::io::Error) -> Error {
    if error.kind() == std::io::ErrorKind::Unsupported {
        Error::Unsupported(format!("ZIP entry {name} cannot be read: {error}"))
    } else {
        Error::InvalidInput(format!("ZIP entry {name} is damaged: {error}"))
    }
}

/// Refuse an XML part nested deeper than [`MAX_PACKAGE_XML_DEPTH`].
///
/// Only parts named as XML are scanned. A part that is not well formed is left
/// to the reader, which reports the error in its own terms.
fn check_xml_depth(name: &str, bytes: &[u8]) -> Result<()> {
    let lower = name.to_ascii_lowercase();
    if !(lower.ends_with(".xml") || lower.ends_with(".rels") || lower.ends_with(".vml")) {
        return Ok(());
    }
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().check_end_names = false;
    let mut buffer = Vec::new();
    let mut depth = 0usize;
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(_)) => {
                depth += 1;
                if depth > MAX_PACKAGE_XML_DEPTH {
                    return Err(Error::LimitExceeded(format!(
                        "ZIP entry {name} nests XML elements deeper than {MAX_PACKAGE_XML_DEPTH} levels"
                    )));
                }
            }
            Ok(Event::End(_)) => depth = depth.saturating_sub(1),
            Ok(Event::Eof) | Err(_) => return Ok(()),
            Ok(_) => {}
        }
        buffer.clear();
    }
}

impl<'a> ZipPackage<Cursor<&'a [u8]>> {
    pub fn from_bytes(bytes: &'a [u8], max_entry_bytes: u64) -> Result<Self> {
        if bytes.starts_with(&COMPOUND_FILE_SIGNATURE) {
            return Err(Error::Unsupported(
                "encrypted or legacy binary Office documents are unsupported; access controls are not bypassed".into(),
            ));
        }
        Self::from_reader(Cursor::new(bytes), max_entry_bytes)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Relationships {
    by_id: HashMap<String, Relationship>,
}

#[derive(Clone, Debug)]
struct Relationship {
    target: String,
    relationship_type: String,
    external: bool,
}

impl Relationships {
    fn parse(xml: &[u8], owner_part: &str, max_events: usize) -> Result<Self> {
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(true);
        let mut buffer = Vec::new();
        let mut by_id = HashMap::new();
        let mut events = 0usize;
        loop {
            events += 1;
            if events > max_events {
                return Err(Error::LimitExceeded(format!(
                    "relationship XML for {owner_part} exceeds {max_events} events"
                )));
            }
            match reader.read_event_into(&mut buffer)? {
                Event::Empty(start) | Event::Start(start)
                    if local_name(start.name().as_ref()) == b"Relationship" =>
                {
                    let id = attribute(&start, b"Id").unwrap_or_default();
                    let target = attribute(&start, b"Target").unwrap_or_default();
                    let relationship_type = attribute(&start, b"Type").unwrap_or_default();
                    let external = attribute(&start, b"TargetMode")
                        .is_some_and(|mode| mode.eq_ignore_ascii_case("External"));
                    if !id.is_empty() && !target.is_empty() {
                        by_id.insert(
                            id,
                            Relationship {
                                target,
                                relationship_type,
                                external,
                            },
                        );
                    }
                }
                Event::DocType(_) => {
                    return Err(Error::InvalidInput(
                        "relationship XML document type declarations are not supported".into(),
                    ));
                }
                Event::Eof => break,
                _ => {}
            }
            buffer.clear();
        }
        Ok(Self { by_id })
    }

    pub fn target(&self, id: &str, owner_part: &str) -> Option<String> {
        let relationship = self.by_id.get(id)?;
        if relationship.external {
            return None;
        }
        resolve_part_target(owner_part, &relationship.target).ok()
    }

    /// The id, the type and the target of each, and whether it lies outside
    /// the package, in the order of their ids.
    pub fn all(&self) -> Vec<(&str, &str, &str, bool)> {
        let mut all: Vec<_> = self
            .by_id
            .iter()
            .map(|(id, own)| {
                (
                    id.as_str(),
                    own.relationship_type.as_str(),
                    own.target.as_str(),
                    own.external,
                )
            })
            .collect();
        all.sort_unstable();
        all
    }

    pub fn external_target(&self, id: &str) -> Option<&str> {
        let relationship = self.by_id.get(id)?;
        relationship
            .external
            .then_some(relationship.target.as_str())
    }

    pub fn relationship_type(&self, id: &str) -> Option<&str> {
        self.by_id
            .get(id)
            .map(|relationship| relationship.relationship_type.as_str())
    }

    pub fn ids_of_type(&self, suffix: &str) -> impl Iterator<Item = (&str, &str)> {
        self.by_id.iter().filter_map(move |(id, relationship)| {
            relationship
                .relationship_type
                .ends_with(suffix)
                .then_some((id.as_str(), relationship.target.as_str()))
        })
    }
}

fn relationship_part_name(part_name: &str) -> Result<String> {
    let path = Path::new(part_name);
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| Error::InvalidInput(format!("invalid OOXML part name {part_name}")))?;
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let result = parent.join("_rels").join(format!("{file_name}.rels"));
    Ok(to_zip_path(&result))
}

pub(crate) fn resolve_part_target(owner_part: &str, target: &str) -> Result<String> {
    if target.starts_with('/') {
        return Ok(target.trim_start_matches('/').to_owned());
    }
    let owner = Path::new(owner_part);
    let parent = owner.parent().unwrap_or_else(|| Path::new(""));
    let joined = parent.join(target.replace('\\', "/"));
    let mut normalized = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::Normal(value) => normalized.push(value),
            Component::ParentDir => {
                if !normalized.pop() {
                    return Err(Error::InvalidInput(format!(
                        "OOXML relationship escapes package root: {target}"
                    )));
                }
            }
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => {
                return Err(Error::InvalidInput(format!(
                    "invalid OOXML relationship target: {target}"
                )));
            }
        }
    }
    Ok(to_zip_path(&normalized))
}

fn to_zip_path(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(value) => value.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn validate_zip_entry_count(count: usize, limit: usize) -> Result<()> {
    if count > limit {
        return Err(Error::LimitExceeded(format!(
            "ZIP package contains {count} entries; maximum is {limit}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use super::{
        MAX_ZIP_PACKAGE_ENTRIES, Relationships, ZipEntryInfo, ZipLimits, ZipPackage,
        invalid_archive, validate_zip_entry_count,
    };
    use crate::error::Error;

    fn package(entries: &[(&str, &[u8])], limits: ZipLimits) -> ZipPackage<Cursor<Vec<u8>>> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(data).unwrap();
        }
        let bytes = writer.finish().unwrap().into_inner();
        ZipPackage::from_reader_with_limits(Cursor::new(bytes), limits).unwrap()
    }

    fn limits(entries: usize, entry_bytes: u64, total_bytes: u64) -> ZipLimits {
        ZipLimits {
            entries,
            entry_bytes,
            total_bytes,
        }
    }

    #[test]
    fn counts_what_was_read_and_stops_at_the_expanded_total() {
        let mut package = package(
            &[
                ("a.bin", &[b'a'; 10]),
                ("b.bin", &[b'b'; 10]),
                ("c.bin", &[b'c'; 11]),
            ],
            limits(8, 16, 30),
        );
        assert_eq!(package.read("a.bin").unwrap(), [b'a'; 10]);
        assert_eq!(package.expanded_bytes(), 10);
        // A part that is absent costs nothing.
        assert_eq!(package.read_optional("missing.bin").unwrap(), None);
        assert_eq!(package.read_optional("b.bin").unwrap().unwrap().len(), 10);
        assert_eq!(package.expanded_bytes(), 20);
        // 20 + 11 passes the total of 30, though the entry alone is allowed.
        let error = package.read("c.bin").unwrap_err();
        assert!(
            matches!(&error, Error::LimitExceeded(message)
                if message == "ZIP package expands beyond 30 bytes in total at entry c.bin"),
            "{error}"
        );
        // The refused entry is not counted, and one that still fits is read.
        assert_eq!(package.expanded_bytes(), 20);
        assert_eq!(package.read("a.bin").unwrap().len(), 10);
        assert_eq!(package.expanded_bytes(), 30);
        // An entry read again is counted again.
        assert!(matches!(
            package.read_optional("a.bin"),
            Err(Error::LimitExceeded(_))
        ));
    }

    #[test]
    fn lists_entries_without_reading_them() {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.add_directory("Contents/", options).unwrap();
        writer.start_file("Contents/a.xml", options).unwrap();
        writer.write_all(b"<a/>").unwrap();
        writer.start_file("big.bin", options).unwrap();
        writer.write_all(&[0; 64]).unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        // The listing works even though `big.bin` is over both limits.
        let package =
            ZipPackage::from_reader_with_limits(Cursor::new(bytes), limits(8, 16, 16)).unwrap();
        let entry = |name: &str, size, is_dir| ZipEntryInfo {
            name: name.into(),
            size,
            is_dir,
            is_symlink: false,
        };
        assert_eq!(
            package.entries().unwrap(),
            [
                entry("Contents/", 0, true),
                entry("Contents/a.xml", 4, false),
                entry("big.bin", 64, false),
            ]
        );
        assert_eq!(package.expanded_bytes(), 0);
    }

    #[test]
    fn declared_sizes_are_checked_for_every_entry_without_reading() {
        let package_of = |sizes: &[usize]| {
            let names: Vec<String> = (0..sizes.len())
                .map(|index| format!("{index}.bin"))
                .collect();
            let entries: Vec<(&str, Vec<u8>)> = names
                .iter()
                .zip(sizes)
                .map(|(name, size)| (name.as_str(), vec![0; *size]))
                .collect();
            let borrowed: Vec<(&str, &[u8])> = entries
                .iter()
                .map(|(name, data)| (*name, data.as_slice()))
                .collect();
            package(&borrowed, limits(8, 16, 30))
        };
        let fits = package_of(&[16, 14]);
        assert!(fits.check_declared_sizes().is_ok());
        assert_eq!(fits.expanded_bytes(), 0);
        assert!(matches!(
            package_of(&[17]).check_declared_sizes(),
            Err(Error::LimitExceeded(message))
                if message == "ZIP entry 0.bin is 17 bytes; maximum is 16 bytes"
        ));
        assert!(matches!(
            package_of(&[16, 10, 5]).check_declared_sizes(),
            Err(Error::LimitExceeded(message))
                if message == "ZIP package expands beyond 30 bytes in total at entry 2.bin"
        ));
    }

    #[test]
    fn a_read_outside_the_total_keeps_the_entry_limit_only() {
        let mut package = package(
            &[
                ("a.xml", b"<a/>"),
                ("image.png", &[1; 12]),
                ("big.png", &[1; 17]),
            ],
            limits(8, 16, 8),
        );
        assert_eq!(package.read("a.xml").unwrap(), b"<a/>");
        // 4 + 12 is past the total of 8, but this read is not counted.
        assert_eq!(package.read_outside_total("image.png").unwrap().len(), 12);
        assert_eq!(package.expanded_bytes(), 4);
        assert!(matches!(
            package.read_outside_total("big.png"),
            Err(Error::LimitExceeded(message)) if message.contains("maximum is 16 bytes")
        ));
        // The total still applies to counted reads afterwards.
        assert_eq!(package.read("a.xml").unwrap(), b"<a/>");
        assert!(matches!(
            package.read("a.xml"),
            Err(Error::LimitExceeded(message)) if message.contains("in total")
        ));
    }

    #[test]
    fn a_file_that_is_not_a_zip_is_invalid_input_naming_the_format() {
        let error = ZipPackage::from_reader_with_limits(
            Cursor::new(b"not a zip archive at all".to_vec()),
            limits(8, 16, 16),
        )
        .map_err(|error| invalid_archive("TEST", error))
        .err()
        .unwrap();
        assert!(
            matches!(&error, Error::InvalidInput(message)
                if message.starts_with("invalid TEST ZIP package: ")),
            "{error}"
        );
        // A limit error keeps its own kind and text.
        let limit = invalid_archive("TEST", Error::LimitExceeded("too many".into()));
        assert!(matches!(limit, Error::LimitExceeded(message) if message == "too many"));
    }

    #[test]
    fn the_entry_limit_is_reported_before_the_total() {
        let mut package = package(&[("big.bin", &[b'x'; 32])], limits(8, 16, 8));
        let error = package.read("big.bin").unwrap_err();
        assert!(
            matches!(&error, Error::LimitExceeded(message)
                if message == "ZIP entry big.bin is 32 bytes; maximum is 16 bytes"),
            "{error}"
        );
        assert_eq!(package.expanded_bytes(), 0);
    }

    #[test]
    fn a_package_with_more_entries_than_its_limit_is_refused() {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for index in 0..3 {
            writer
                .start_file(
                    format!("{index}.txt"),
                    zip::write::SimpleFileOptions::default(),
                )
                .unwrap();
        }
        let bytes = writer.finish().unwrap().into_inner();
        assert!(
            ZipPackage::from_reader_with_limits(Cursor::new(&bytes), limits(3, 16, 16)).is_ok()
        );
        let error = ZipPackage::from_reader_with_limits(Cursor::new(&bytes), limits(2, 16, 16))
            .err()
            .unwrap();
        assert!(
            matches!(&error, Error::LimitExceeded(message)
                if message == "ZIP package contains 3 entries; maximum is 2"),
            "{error}"
        );
    }

    #[test]
    fn limiting_only_entries_leaves_the_total_open() {
        assert_eq!(
            ZipLimits::per_entry(16),
            limits(MAX_ZIP_PACKAGE_ENTRIES, 16, u64::MAX)
        );
        let mut package = package(&[("a.bin", &[b'a'; 16])], ZipLimits::per_entry(16));
        for _ in 0..4 {
            assert_eq!(package.read("a.bin").unwrap().len(), 16);
        }
        assert_eq!(package.expanded_bytes(), 64);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("package.zip");
        let mut writer = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        writer
            .start_file("a.bin", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&[b'a'; 16]).unwrap();
        writer.finish().unwrap();
        let mut opened = ZipPackage::open_with_limits(&path, limits(1, 16, 20)).unwrap();
        assert_eq!(opened.read("a.bin").unwrap().len(), 16);
        assert!(matches!(opened.read("a.bin"), Err(Error::LimitExceeded(_))));
        assert!(matches!(
            ZipPackage::open(&path, 8).unwrap().read("a.bin"),
            Err(Error::LimitExceeded(_))
        ));
    }

    #[test]
    fn sniffing_reads_nothing_of_a_file_that_does_not_start_like_a_zip() {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file("a.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"hello").unwrap();
        let archive = writer.finish().unwrap().into_inner();
        let dir = tempfile::tempdir().unwrap();
        let open = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            ZipPackage::sniff(&path, limits(8, 16, 16))
        };
        let mut package = open("archive", &archive).unwrap();
        assert!(package.contains("a.txt"));
        assert_eq!(package.expanded_bytes(), 0);

        // A ZIP behind other bytes, and text that only mentions the
        // signature, are not sniffed as ZIP packages.
        let mut padded = b"#!/bin/sh\n".to_vec();
        padded.extend_from_slice(&archive);
        assert!(open("self-extracting", &padded).is_none());
        assert!(open("notes", b"see PK\x03\x04 and PK\x05\x06").is_none());
        // The signature alone is not enough: the directory must open.
        assert!(open("broken", b"PK\x03\x04 and then nothing").is_none());
        assert!(open("tiny", b"PK").is_none());
        assert!(ZipPackage::sniff(&dir.path().join("missing"), limits(8, 16, 16)).is_none());
        // More entries than the limit is not this format.
        assert!(ZipPackage::sniff(&dir.path().join("archive"), limits(0, 16, 16)).is_none());
    }

    #[test]
    fn a_prefix_read_expands_no_more_than_it_asks_for() {
        let mut package = package(&[("big.xml", &[b'x'; 64])], limits(8, 16, 40));
        // The entry is over its limit, but only the prefix is expanded.
        assert_eq!(
            package.read_prefix("big.xml", 10).unwrap().unwrap(),
            [b'x'; 10]
        );
        assert_eq!(package.expanded_bytes(), 10);
        assert_eq!(package.read_prefix("missing.xml", 10).unwrap(), None);
        // The total still bounds what a prefix read may expand.
        assert_eq!(
            package.read_prefix("big.xml", 64).unwrap().unwrap().len(),
            30
        );
        assert_eq!(package.expanded_bytes(), 40);
        assert_eq!(package.read_prefix("big.xml", 64).unwrap().unwrap(), b"");
    }

    #[test]
    fn rejects_relationship_xml_document_type_declarations() {
        let xml = br#"<!DOCTYPE Relationships [<!ENTITY target "../../outside.xml">]><Relationships><Relationship Id="r1" Target="&target;" Type="urn:test"/></Relationships>"#;
        assert!(matches!(
            Relationships::parse(xml, "", 100),
            Err(Error::InvalidInput(_))
        ));
    }

    #[test]
    fn rejects_zip_packages_with_excessive_entry_counts() {
        let limit = MAX_ZIP_PACKAGE_ENTRIES;
        assert!(validate_zip_entry_count(limit, limit).is_ok());
        assert!(matches!(
            validate_zip_entry_count(limit + 1, limit),
            Err(Error::LimitExceeded(message)) if message.contains("ZIP package contains")
        ));
    }
}
