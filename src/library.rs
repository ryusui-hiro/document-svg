//! A local library of converted documents.
//!
//! [`Library::add`] converts a file into a folder of its own under the
//! library root and records what it came from in `entry.json`: the source's
//! name, path and SHA-256, the options, the docsvg version, a title and tags.
//! Converting the same bytes again with the same options and docsvg version
//! finds that folder instead of converting a second time, and
//! [`Library::find_source`] answers "has this file been converted already?".
//!
//! ```text
//! <root>/
//!   entries/
//!     3f9a0c1d2e4b5a69/       one converted file, named by its id
//!       entry.json             what it is and where it came from
//!       conversion.json        the conversion report, as `docsvg` writes it
//!       page-0001.svg ...      the pages
//!       source/report.pdf      the original, only with `keep_source`
//! ```
//!
//! Every entry folder is an ordinary docsvg output folder, so a page can be
//! linked by its path and the folder passed to `docsvg reverse`. Entries are
//! written to a hidden folder first and renamed into place, so a list never
//! sees half an entry. The library keeps no index file: listing reads each
//! `entry.json`, which stays correct when entries are copied or removed by
//! hand.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::convert::convert_path_into;
use crate::{ConversionReport, ConvertOptions, Error, Result};

/// The `entry.json` format this build writes and reads.
pub const ENTRY_SCHEMA: u32 = 1;

/// Characters of the SHA-256 kept in an id: 64 bits, enough that two
/// conversions in one library do not collide.
const ID_LENGTH: usize = 16;

/// Shortest id prefix accepted on the command line.
pub const MIN_ID_PREFIX: usize = 4;

/// Longest title and tag kept, in characters.
const MAX_LABEL_CHARS: usize = 200;

/// Most tags on one entry.
const MAX_TAGS: usize = 64;

/// One converted file in the library, as stored in its `entry.json`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct LibraryEntry {
    pub schema: u32,
    /// 16 lowercase hex characters, derived from the source bytes, the
    /// options and the docsvg version.
    pub id: String,
    /// The source file name unless one was given.
    pub title: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub source: SourceRecord,
    /// The lowercase format name the conversion report gives, such as `pdf`.
    pub source_format: String,
    /// When the conversion finished, in UTC (RFC 3339).
    pub converted_at: String,
    pub docsvg_version: String,
    pub options: OptionsRecord,
    pub page_count: usize,
    /// Distinct warnings in the conversion report. Anything above zero means
    /// the pages are not a guaranteed visual reproduction.
    pub warning_count: usize,
    /// Page files, relative to the entry folder, in page order.
    pub pages: Vec<String>,
    /// The copy of the source, relative to the entry folder, when one was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_source: Option<String>,
}

/// Where an entry came from.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct SourceRecord {
    /// File name only.
    pub name: String,
    /// Absolute path at the time it was added. The file may since have moved
    /// or changed; `sha256` says which bytes were converted.
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

/// The options that change what a conversion draws. Limits and the job count
/// are left out: they decide whether a conversion succeeds, not what it draws.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct OptionsRecord {
    pub include_metadata: bool,
    pub precision: usize,
    pub outline_embedded_pdf_text: bool,
    pub embed_drawio_source: bool,
    pub raster_tones: u8,
    pub raster_fidelity: String,
    pub svgz: bool,
    /// Stencil files or folders, as absolute paths.
    #[serde(default)]
    pub stencils: Vec<String>,
}

/// What [`Library::add`] did.
#[derive(Clone, Debug, Serialize)]
pub struct AddOutcome {
    pub entry: LibraryEntry,
    /// The entry folder: the pages are in it.
    pub directory: PathBuf,
    /// True when an entry for the same bytes, options and docsvg version was
    /// already there and nothing was converted.
    pub reused: bool,
    /// The conversion report, when a conversion ran.
    pub report: Option<ConversionReport>,
}

/// Title and tags for a new entry, or changes to an existing one.
#[derive(Clone, Debug, Default)]
pub struct EntryLabels {
    pub title: Option<String>,
    pub add_tags: Vec<String>,
    pub remove_tags: Vec<String>,
}

/// Choices for [`Library::add`] beyond the conversion options.
#[derive(Clone, Debug, Default)]
pub struct AddOptions {
    pub labels: EntryLabels,
    /// Copy the source file into the entry, under `source/`.
    pub keep_source: bool,
    /// Convert again even when a matching entry exists, and replace it.
    pub refresh: bool,
}

/// A library rooted at one folder.
#[derive(Clone, Debug)]
pub struct Library {
    root: PathBuf,
}

impl Library {
    /// The library at `root`. Nothing is created until something is added.
    pub fn open(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The default root: `DOCSVG_LIBRARY` when set, otherwise
    /// `%LOCALAPPDATA%\document-svg\library` on Windows and
    /// `$XDG_DATA_HOME/document-svg/library` (by default
    /// `~/.local/share/document-svg/library`) elsewhere, macOS included.
    pub fn default_root() -> Result<PathBuf> {
        let non_empty = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        if let Some(root) = non_empty("DOCSVG_LIBRARY") {
            return Ok(PathBuf::from(root));
        }
        let base = if cfg!(windows) {
            non_empty("LOCALAPPDATA").map(PathBuf::from)
        } else {
            non_empty("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| non_empty("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        };
        base.map(|base| base.join("document-svg").join("library"))
            .ok_or_else(|| {
                Error::InvalidInput(
                    "cannot tell where the library is: set DOCSVG_LIBRARY or pass --library".into(),
                )
            })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn entries_dir(&self) -> PathBuf {
        self.root.join("entries")
    }

    /// The folder of the entry with this full id.
    pub fn entry_dir(&self, id: &str) -> PathBuf {
        self.entries_dir().join(id)
    }

    /// Convert `input` into the library, or find the entry that already holds
    /// it.
    pub fn add(
        &self,
        input: &Path,
        convert: &ConvertOptions,
        options: &AddOptions,
    ) -> Result<AddOutcome> {
        let metadata = fs::metadata(input)?;
        if !metadata.is_file() {
            return Err(Error::InvalidInput(format!(
                "{} is not a file",
                input.display()
            )));
        }
        if metadata.len() > convert.max_input_bytes {
            return Err(Error::LimitExceeded(format!(
                "input is {} bytes, more than the {} allowed",
                metadata.len(),
                convert.max_input_bytes
            )));
        }
        let (sha256, bytes) = hash_file(input)?;
        let record = options_record(convert)?;
        let id = entry_id(&sha256, &record, &stencil_signature(convert)?)?;
        let directory = self.entry_dir(&id);

        if !options.refresh
            && let Ok(Some(existing)) = self.read_entry_at(&directory)
        {
            let labels = &options.labels;
            let entry = if labels.title.is_some()
                || !labels.add_tags.is_empty()
                || !labels.remove_tags.is_empty()
            {
                self.edit(&id, labels)?
            } else {
                existing
            };
            return Ok(AddOutcome {
                entry,
                directory,
                reused: true,
                report: None,
            });
        }

        let entries = self.entries_dir();
        create_private_dir(&self.root)?;
        create_private_dir(&entries)?;
        let staging = tempfile::Builder::new()
            .prefix(".add-")
            .tempdir_in(&entries)?;
        let output = staging.path().join("entry");
        fs::create_dir(&output)?;
        // The report names the folder the entry ends up in, not the staging one.
        let report = convert_path_into(input, &output, &directory, convert)?;

        let name = input
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "source".into());
        let kept_source = if options.keep_source {
            let relative = format!("source/{}", safe_file_name(&name));
            fs::create_dir_all(output.join("source"))?;
            fs::copy(input, output.join(&relative))?;
            Some(relative)
        } else {
            None
        };
        // A refresh keeps the title and tags it can read; an entry.json that
        // cannot be read is replaced like any other, rather than failing
        // after the whole conversion.
        let previous = if options.refresh {
            self.read_entry_at(&directory).ok().flatten()
        } else {
            None
        };
        let mut tags = previous
            .as_ref()
            .map(|entry| entry.tags.clone())
            .unwrap_or_default();
        apply_tags(&mut tags, &options.labels)?;
        let title = match &options.labels.title {
            Some(title) => clean_label(title, "title")?,
            None => previous
                .as_ref()
                .map(|entry| entry.title.clone())
                .unwrap_or_else(|| name.clone()),
        };
        let pages = report.pages.iter().map(|page| page.svg.clone()).collect();
        let entry = LibraryEntry {
            schema: ENTRY_SCHEMA,
            id: id.clone(),
            title,
            tags,
            source: SourceRecord {
                name,
                path: fs::canonicalize(input)?.to_string_lossy().into_owned(),
                sha256,
                bytes,
            },
            source_format: serde_json::to_value(report.source_format)?
                .as_str()
                .unwrap_or_default()
                .to_string(),
            converted_at: utc_now(),
            docsvg_version: env!("CARGO_PKG_VERSION").to_string(),
            options: record,
            page_count: report.page_count,
            warning_count: report.warnings.len(),
            pages,
            kept_source,
        };
        write_entry(&output, &entry)?;

        if directory.exists() {
            // Another process may have added the same file meanwhile: keep
            // its entry. A refresh, or a folder without a readable
            // entry.json, is replaced.
            if !options.refresh
                && let Ok(Some(entry)) = self.read_entry_at(&directory)
            {
                return Ok(AddOutcome {
                    entry,
                    directory,
                    reused: true,
                    report: None,
                });
            }
            fs::rename(&directory, staging.path().join("retired"))?;
        }
        fs::rename(&output, &directory)?;
        drop(staging);
        Ok(AddOutcome {
            entry,
            directory,
            reused: false,
            report: Some(report),
        })
    }

    /// Every entry, newest first. Folders without a readable `entry.json`
    /// are skipped and counted in the second value.
    pub fn list(&self) -> Result<(Vec<LibraryEntry>, usize)> {
        let entries = self.entries_dir();
        let reader = match fs::read_dir(&entries) {
            Ok(reader) => reader,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok((Vec::new(), 0));
            }
            Err(error) => return Err(error.into()),
        };
        let mut found = Vec::new();
        let mut unreadable = 0;
        for item in reader {
            let item = item?;
            let name = item.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name.starts_with('.') || !item.file_type()?.is_dir() {
                continue;
            }
            match self.read_entry_at(&item.path()) {
                Ok(Some(entry)) if entry.id == name => found.push(entry),
                _ => unreadable += 1,
            }
        }
        found.sort_by(|a, b| {
            b.converted_at
                .cmp(&a.converted_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok((found, unreadable))
    }

    /// Entries whose title, source name, format or a tag contains `query`,
    /// ignoring case.
    pub fn search(&self, query: &str) -> Result<Vec<LibraryEntry>> {
        let query = query.to_lowercase();
        Ok(self
            .list()?
            .0
            .into_iter()
            .filter(|entry| {
                entry.title.to_lowercase().contains(&query)
                    || entry.source.name.to_lowercase().contains(&query)
                    || entry.source_format.to_lowercase().contains(&query)
                    || entry
                        .tags
                        .iter()
                        .any(|tag| tag.to_lowercase().contains(&query))
            })
            .collect())
    }

    /// The entry whose id is or starts with `id`.
    pub fn get(&self, id: &str) -> Result<LibraryEntry> {
        let id = id.trim().to_ascii_lowercase();
        if id.len() < MIN_ID_PREFIX
            || id.len() > ID_LENGTH
            || !id.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(Error::InvalidInput(format!(
                "an entry id is {MIN_ID_PREFIX} to {ID_LENGTH} hex characters: {id:?}"
            )));
        }
        if id.len() == ID_LENGTH
            && let Some(entry) = self.read_entry_at(&self.entry_dir(&id))?
        {
            // `edit` and `remove` find the folder again from the id inside
            // entry.json, so an entry copied in by hand with another id, such
            // as `../../somewhere`, would have them write to or delete a
            // folder outside the library. `list` skips such an entry too.
            if entry.id != id {
                return Err(Error::InvalidInput(format!(
                    "library entry {id} holds an entry.json for {:?}, so it was not used",
                    entry.id
                )));
            }
            return Ok(entry);
        }
        let mut matches: Vec<_> = self
            .list()?
            .0
            .into_iter()
            .filter(|entry| entry.id.starts_with(&id))
            .collect();
        match matches.len() {
            0 => Err(Error::InvalidInput(format!("no library entry {id}"))),
            1 => Ok(matches.remove(0)),
            count => Err(Error::InvalidInput(format!(
                "{count} library entries start with {id}; give more of the id"
            ))),
        }
    }

    /// Entries converted from a file with the same bytes as `path`.
    pub fn find_source(&self, path: &Path) -> Result<Vec<LibraryEntry>> {
        let (sha256, _) = hash_file(path)?;
        Ok(self
            .list()?
            .0
            .into_iter()
            .filter(|entry| entry.source.sha256 == sha256)
            .collect())
    }

    /// Change an entry's title or tags.
    pub fn edit(&self, id: &str, labels: &EntryLabels) -> Result<LibraryEntry> {
        let mut entry = self.get(id)?;
        if let Some(title) = &labels.title {
            entry.title = clean_label(title, "title")?;
        }
        apply_tags(&mut entry.tags, labels)?;
        write_entry(&self.entry_dir(&entry.id), &entry)?;
        Ok(entry)
    }

    /// Delete an entry and its pages.
    pub fn remove(&self, id: &str) -> Result<LibraryEntry> {
        let entry = self.get(id)?;
        let directory = self.entry_dir(&entry.id);
        // Move it out of sight first, so a list never sees it half deleted.
        let trash = tempfile::Builder::new()
            .prefix(".remove-")
            .tempdir_in(self.entries_dir())?;
        fs::rename(&directory, trash.path().join("entry"))?;
        drop(trash);
        Ok(entry)
    }

    /// Copy an entry's pages and `conversion.json` into `output`, which must
    /// not exist or be empty. Returns the copied file names.
    pub fn export(&self, id: &str, output: &Path) -> Result<Vec<String>> {
        let entry = self.get(id)?;
        if let Ok(mut existing) = fs::read_dir(output)
            && existing.next().is_some()
        {
            return Err(Error::InvalidInput("output directory must be empty".into()));
        }
        fs::create_dir_all(output)?;
        let source = self.entry_dir(&entry.id);
        let mut copied = Vec::new();
        for name in entry
            .pages
            .iter()
            .map(String::as_str)
            .chain(["conversion.json"])
        {
            if !is_plain_file_name(name) {
                return Err(Error::InvalidInput(format!(
                    "entry {} names a page outside its folder: {name:?}",
                    entry.id
                )));
            }
            fs::copy(source.join(name), output.join(name))?;
            copied.push(name.to_string());
        }
        Ok(copied)
    }

    fn read_entry_at(&self, directory: &Path) -> Result<Option<LibraryEntry>> {
        let text = match fs::read_to_string(directory.join("entry.json")) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let entry: LibraryEntry = serde_json::from_str(&text)?;
        if entry.schema > ENTRY_SCHEMA {
            return Err(Error::Unsupported(format!(
                "library entry {} was written by a newer docsvg (entry schema {})",
                entry.id, entry.schema
            )));
        }
        Ok(Some(entry))
    }
}

fn hash_file(path: &Path) -> Result<(String, u64)> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        total += read as u64;
    }
    Ok((hex(&hasher.finalize()), total))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn options_record(options: &ConvertOptions) -> Result<OptionsRecord> {
    let stencils = options
        .stencil_paths
        .iter()
        .map(|path| fs::canonicalize(path).map(|path| path.to_string_lossy().into_owned()))
        .collect::<std::io::Result<_>>()?;
    Ok(OptionsRecord {
        include_metadata: options.include_metadata,
        precision: options.precision,
        outline_embedded_pdf_text: options.outline_embedded_pdf_text,
        embed_drawio_source: options.embed_drawio_source,
        raster_tones: options.raster_tones.clamp(1, 16),
        raster_fidelity: match options.raster_fidelity {
            crate::RasterFidelity::Standard => "standard",
            crate::RasterFidelity::High => "high",
        }
        .to_string(),
        svgz: options.svgz,
        stencils,
    })
}

/// Size and modification time of each stencil file, so that editing a
/// stencil library gives the next conversion a new id instead of reusing
/// pages drawn with the old shapes.
fn stencil_signature(options: &ConvertOptions) -> Result<String> {
    let mut signature = String::new();
    let mut describe = |path: &Path| -> Result<()> {
        let metadata = fs::metadata(path)?;
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map_or(0, |duration| duration.as_nanos());
        signature.push_str(&format!(
            "{}\t{}\t{modified}\n",
            path.display(),
            metadata.len()
        ));
        Ok(())
    };
    for path in &options.stencil_paths {
        if path.is_dir() {
            let mut files: Vec<_> = fs::read_dir(path)?
                .filter_map(|item| item.ok().map(|item| item.path()))
                .filter(|path| path.is_file())
                .collect();
            files.sort();
            for file in files {
                describe(&file)?;
            }
        } else {
            describe(path)?;
        }
    }
    Ok(signature)
}

fn entry_id(sha256: &str, options: &OptionsRecord, stencils: &str) -> Result<String> {
    let mut hasher = Sha256::new();
    hasher.update(b"docsvg-library-entry\n");
    hasher.update(sha256.as_bytes());
    hasher.update(b"\n");
    hasher.update(env!("CARGO_PKG_VERSION").as_bytes());
    hasher.update(b"\n");
    hasher.update(serde_json::to_string(options)?.as_bytes());
    hasher.update(b"\n");
    hasher.update(stencils.as_bytes());
    let mut id = hex(&hasher.finalize());
    id.truncate(ID_LENGTH);
    Ok(id)
}

fn write_entry(directory: &Path, entry: &LibraryEntry) -> Result<()> {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer_pretty(&mut file, entry)?;
    file.write_all(b"\n")?;
    file.persist(directory.join("entry.json"))
        .map_err(|error| Error::Io(error.error))?;
    Ok(())
}

fn utc_now() -> String {
    let seconds = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() as i64);
    chrono::DateTime::from_timestamp(seconds, 0)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Converted documents can be private, so the library is readable by its
/// owner only where the platform allows it.
fn create_private_dir(path: &Path) -> Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)?;
    }
    #[cfg(not(unix))]
    fs::create_dir_all(path)?;
    Ok(())
}

fn clean_label(value: &str, what: &str) -> Result<String> {
    let cleaned: String = value
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect::<String>()
        .trim()
        .to_string();
    if cleaned.is_empty() {
        return Err(Error::InvalidInput(format!("the {what} is empty")));
    }
    if cleaned.chars().count() > MAX_LABEL_CHARS {
        return Err(Error::InvalidInput(format!(
            "the {what} is longer than {MAX_LABEL_CHARS} characters"
        )));
    }
    Ok(cleaned)
}

fn apply_tags(tags: &mut Vec<String>, labels: &EntryLabels) -> Result<()> {
    for tag in &labels.remove_tags {
        let tag = clean_label(tag, "tag")?;
        tags.retain(|existing| existing != &tag);
    }
    for tag in &labels.add_tags {
        let tag = clean_label(tag, "tag")?;
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    if tags.len() > MAX_TAGS {
        return Err(Error::InvalidInput(format!(
            "an entry has at most {MAX_TAGS} tags"
        )));
    }
    Ok(())
}

fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\'])
        && !name.contains(':')
}

/// The source's own file name, without anything that could leave the
/// `source/` folder.
fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|character| {
            if character.is_control() || matches!(character, '/' | '\\' | ':') {
                '_'
            } else {
                character
            }
        })
        .collect();
    let cleaned = cleaned.trim_start_matches('.').trim();
    if cleaned.is_empty() {
        "source".into()
    } else {
        cleaned.to_string()
    }
}
