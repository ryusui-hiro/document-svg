//! Formats that live outside this repository (feature `format-plugins`).
//!
//! **Unstable.** This module is behind the cargo feature `format-plugins`,
//! which is not in the default set, and it is outside the crate's semver
//! promise until it is stabilised: a minor release may change it.
//!
//! A [`Converter`] is [`convert_path`](crate::convert_path) with a list of
//! [`ExternalFormat`]s the caller registered. Nothing is global: a format is
//! known only to the converter it was registered with, and a converter with
//! no external format detects and converts exactly as `convert_path` does.
//!
//! ```
//! use document_svg::ir::Page;
//! use document_svg::plugin::{Converter, ExternalFormat};
//!
//! let format = ExternalFormat::new("acme-plan", "ACME PLAN", ["aplan"], |input, _, pages| {
//!     let bytes = input.read_all()?;
//!     let mut page = Page::new(1, 320.0, 180.0, "ACME PLAN");
//!     page.title = format!("{} bytes", bytes.len());
//!     pages.push_page(page)?;
//!     Ok(Vec::new())
//! })?;
//! let converter = Converter::builder().format(format)?.build();
//! assert_eq!(converter.formats().len(), 1);
//! # Ok::<(), document_svg::Error>(())
//! ```
//!
//! # Plugins with a manifest
//!
//! A [`Plugin`] is a folder with a manifest, `.docsvg-plugin/plugin.json`,
//! that declares formats and the command that reads each of them.
//! [`ConverterBuilder::plugin`] registers them. The command gets the path
//! of the input, writes its pages as SVG inside one JSON object on standard
//! output, and runs under a timeout and an output limit ([`CommandLimits`]).
//! **A plugin's command runs with the rights of the caller; there is no
//! sandbox.** Nothing in the crate loads a plugin by itself:
//! [`load_plugins`] returns the ones the user named with `--plugin-dir` or
//! enabled by name in a settings file, and the `docsvg` command is its only
//! caller.
//!
//! # The managed policy
//!
//! [`load_plugins`] applies a [`ManagedPolicy`] last: the policy of the
//! machine's administrator, read from a managed settings file
//! ([`managed_settings_path`]) that ordinary users cannot write. It can
//! turn plugins off, allow or block them by name, pin an allowed plugin to
//! a version or to the SHA-256 of its manifest, refuse `--plugin-dir` and
//! project settings, cap the timeout and the output of every command, and
//! name an [`AuditLog`] that gets one line per run. Nothing the user or a
//! project writes can loosen it, and a managed settings file that cannot be
//! read in full loads no plugin. [`survey_plugins`] lists every plugin with
//! the decision on it, which is what `docsvg plugins` prints.
//!
//! # Detection
//!
//! The built-in checks on the file name, its endings and its extension come
//! first. An external format is looked up by extension only when none of
//! them decided, and the built-in content sniffing runs after that. An
//! external format can therefore never take a file away from a built-in
//! one, and registering an extension a built-in format uses is an error.
//! [`Converter::convert_as`] names an external format outright, for a file
//! without an extension or with one a built-in format owns.
//!
//! # Limits
//!
//! A reader gets a [`BoundedInput`], never a path: reading more than
//! `ConvertOptions::max_input_bytes` is [`Error::LimitExceeded`]. Pages go
//! through a [`PageOutput`], which refuses the page after
//! `ConvertOptions::max_pages` with the same error. A panic in a reader is
//! caught and returned as an error (not in a `panic = "abort"` build).
//! What a reader does between those two points — its loops, its
//! allocations — is the responsibility of its author.

mod audit;
mod command;
mod folder;
mod manifest;
mod policy;
mod settings;

pub use audit::AuditLog;
pub use manifest::{CommandLimits, MANIFEST_PATH, Plugin, PluginFormat, plugins_in};
pub use policy::{
    MANAGED_SETTINGS_FILE, MANAGED_SETTINGS_VARIABLE, ManagedPolicy, PolicyDenial,
    managed_settings_path,
};
pub use settings::{
    LoadedPlugins, PluginSources, PluginStatus, PluginSurvey, default_config_dir, load_plugins,
    survey_plugins,
};

use std::fmt::{Debug, Display, Formatter};
use std::fs;
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use serde::{Serialize, Serializer};

use crate::convert::{
    PageConsumer, PageSink, built_in_format_named, built_in_use_of_extension, checked_input_bytes,
    convert_built_in, publish_conversion, read_limited_file, write_conversion_manifest,
};
use crate::error::{Error, Result};
use crate::ir::Page;
use crate::{ConvertOptions, PageReport, SourceFormat};

/// Longest accepted format id.
const MAX_ID_BYTES: usize = 128;
/// Longest accepted extension.
const MAX_EXTENSION_BYTES: usize = 32;
/// Longest part of a panic message or other foreign text kept in an error.
pub(crate) const MAX_FOREIGN_MESSAGE_CHARS: usize = 2_000;

type ReadFn = dyn Fn(&mut BoundedInput<'_>, &ConvertOptions, &mut dyn PageOutput) -> Result<Vec<String>>
    + Send
    + Sync;

/// A format registered from outside the crate: its id, the name reports
/// show, the extensions that select it and the reader.
#[derive(Clone)]
pub struct ExternalFormat {
    id: String,
    name: String,
    extensions: Vec<String>,
    read: Arc<ReadFn>,
    origin: Option<String>,
}

impl ExternalFormat {
    /// Describes a format.
    ///
    /// `id` is what reports carry as `source_format`: lower-case ASCII
    /// letters, digits and hyphens, optionally as two such names joined by
    /// one colon (`plugin:format`). `extensions` are given without the dot;
    /// they are compared in lower case. A format without extensions can
    /// only be named through [`Converter::convert_as`].
    ///
    /// `read` draws the pages of one input into the [`PageOutput`] and
    /// returns the warnings about the document as a whole.
    pub fn new<E, S>(
        id: impl Into<String>,
        name: impl Into<String>,
        extensions: E,
        read: impl Fn(
            &mut BoundedInput<'_>,
            &ConvertOptions,
            &mut dyn PageOutput,
        ) -> Result<Vec<String>>
        + Send
        + Sync
        + 'static,
    ) -> Result<Self>
    where
        E: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let id = id.into();
        if !is_valid_id(&id) {
            return Err(Error::InvalidInput(format!(
                "external format id {id:?} must be lower-case letters, digits and hyphens, optionally as plugin:format"
            )));
        }
        let name = name.into();
        if name.trim().is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control)
        {
            return Err(Error::InvalidInput(format!(
                "external format `{id}` needs a display name of 1 to 80 printable characters"
            )));
        }
        let mut normalized: Vec<String> = Vec::new();
        for extension in extensions {
            let extension = extension.as_ref().to_ascii_lowercase();
            if !is_valid_extension(&extension) {
                return Err(Error::InvalidInput(format!(
                    "external format `{id}`: extension {extension:?} must be 1 to {MAX_EXTENSION_BYTES} letters, digits, `_`, `+` or `-`, without a dot"
                )));
            }
            if normalized.contains(&extension) {
                return Err(Error::InvalidInput(format!(
                    "external format `{id}` lists extension `.{extension}` twice"
                )));
            }
            normalized.push(extension);
        }
        Ok(Self {
            id,
            name,
            extensions: normalized,
            read: Arc::new(read),
            origin: None,
        })
    }

    /// What reports carry as `source_format`.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The name shown to people.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The lower-case extensions, without the dot, that select the format.
    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }

    /// Where the format came from, when it was not registered in code: the
    /// name and version of the plugin whose manifest declares it.
    pub fn origin(&self) -> Option<&str> {
        self.origin.as_deref()
    }

    pub(crate) fn with_origin(mut self, origin: impl Into<String>) -> Self {
        self.origin = Some(origin.into());
        self
    }
}

impl Debug for ExternalFormat {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ExternalFormat")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("extensions", &self.extensions)
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

fn is_valid_id_part(part: &str) -> bool {
    !part.is_empty()
        && !part.starts_with('-')
        && !part.ends_with('-')
        && part
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

pub(crate) fn is_valid_id(id: &str) -> bool {
    id.len() <= MAX_ID_BYTES && id.split(':').count() <= 2 && id.split(':').all(is_valid_id_part)
}

fn is_valid_extension(extension: &str) -> bool {
    !extension.is_empty()
        && extension.len() <= MAX_EXTENSION_BYTES
        && extension.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'+' | b'-')
        })
}

/// The format of a converted file: one of the crate's own, or an external
/// one by its id.
///
/// It serialises as one string, the same field `conversion.json` has always
/// had: `"pdf"` for a built-in format, the id for an external one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FormatId {
    BuiltIn(SourceFormat),
    External(String),
}

impl Serialize for FormatId {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::BuiltIn(format) => format.serialize(serializer),
            Self::External(id) => serializer.serialize_str(id),
        }
    }
}

/// The display name of a built-in format, the id of an external one.
/// [`Converter::format_name`] gives the display name of both.
impl Display for FormatId {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BuiltIn(format) => Display::fmt(format, formatter),
            Self::External(id) => formatter.write_str(id),
        }
    }
}

impl From<SourceFormat> for FormatId {
    fn from(format: SourceFormat) -> Self {
        Self::BuiltIn(format)
    }
}

/// The input of an external reader. It hands out the bytes of the file, at
/// most `ConvertOptions::max_input_bytes` of them, and not its path.
pub struct BoundedInput<'a> {
    path: &'a Path,
    max_bytes: u64,
    len: u64,
}

impl<'a> BoundedInput<'a> {
    pub(crate) fn new(path: &'a Path, max_bytes: u64, len: u64) -> Self {
        Self {
            path,
            max_bytes,
            len,
        }
    }

    /// The file name of the input, when it is valid UTF-8.
    pub fn file_name(&self) -> Option<&str> {
        self.path.file_name().and_then(|name| name.to_str())
    }

    /// The size of the input when the conversion started.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the input had no bytes when the conversion started.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The most bytes [`read_all`](Self::read_all) and
    /// [`reader`](Self::reader) give.
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// The whole input. A file larger than the limit is
    /// [`Error::LimitExceeded`].
    pub fn read_all(&mut self) -> Result<Vec<u8>> {
        read_limited_file(self.path, self.max_bytes, "external format input")
    }

    /// A reader over the input, for a format that is read as a stream. A
    /// file larger than the limit is [`Error::LimitExceeded`] here, and the
    /// reader ends at the limit should the file grow afterwards.
    pub fn reader(&mut self) -> Result<impl Read + use<>> {
        let file = fs::File::open(self.path)?;
        let len = file.metadata()?.len();
        if len > self.max_bytes {
            return Err(Error::LimitExceeded(format!(
                "external format input exceeds maximum bytes ({})",
                self.max_bytes
            )));
        }
        Ok(file.take(self.max_bytes))
    }

    /// The file itself, for a reader inside the crate that starts a command
    /// on it.
    pub(crate) fn path(&self) -> &Path {
        self.path
    }
}

/// Where an external reader puts its pages.
pub trait PageOutput {
    /// Hands over one finished page. Pages are numbered in the order they
    /// arrive, whatever `page.number` says. The page after
    /// `ConvertOptions::max_pages` is [`Error::LimitExceeded`]; return that
    /// error from the reader.
    fn push_page(&mut self, page: Page) -> Result<()>;

    /// How many more pages [`push_page`](Self::push_page) accepts.
    fn remaining_pages(&self) -> usize;
}

/// The [`PageOutput`] over a sink of the crate.
struct CountedOutput<'a> {
    sink: &'a mut dyn PageConsumer,
    pushed: usize,
    max_pages: usize,
}

impl PageOutput for CountedOutput<'_> {
    fn push_page(&mut self, mut page: Page) -> Result<()> {
        if self.pushed >= self.max_pages {
            return Err(Error::LimitExceeded(format!(
                "page count exceeds {}",
                self.max_pages
            )));
        }
        self.pushed += 1;
        page.number = self.pushed;
        self.sink.consume(page)
    }

    fn remaining_pages(&self) -> usize {
        self.max_pages.saturating_sub(self.pushed)
    }
}

/// What [`Converter::convert_path`] returns and writes as
/// `conversion.json`: the fields of [`ConversionReport`](crate::ConversionReport),
/// with a `source_format` that can also name an external format.
#[derive(Clone, Debug, Serialize)]
pub struct ConverterReport {
    pub converter: &'static str,
    pub version: &'static str,
    pub source: String,
    pub source_format: FormatId,
    pub output_directory: String,
    pub elapsed_ms: u128,
    pub input_bytes: u64,
    pub page_count: usize,
    pub largest_page_ir_bytes: usize,
    pub pages: Vec<PageReport>,
    pub warnings: Vec<String>,
}

/// Collects the external formats of a [`Converter`].
#[derive(Clone, Debug, Default)]
pub struct ConverterBuilder {
    formats: Vec<ExternalFormat>,
}

impl ConverterBuilder {
    /// Registers `format`.
    ///
    /// It is an error when its id is the name of a built-in format or of a
    /// format registered before, and when one of its extensions is used by
    /// a built-in format — in a descriptor, in a file-name ending, in a
    /// content rule or in a hand-written check — or by a format registered
    /// before. Nothing can be overridden.
    pub fn format(mut self, format: ExternalFormat) -> Result<Self> {
        if let Some(built_in) = built_in_format_named(&format.id) {
            return Err(Error::InvalidInput(format!(
                "external format id `{}` is the name of the built-in format {built_in}",
                format.id
            )));
        }
        if self.formats.iter().any(|known| known.id == format.id) {
            return Err(Error::InvalidInput(format!(
                "external format `{}` is registered twice",
                format.id
            )));
        }
        for extension in &format.extensions {
            if let Some(reason) = built_in_use_of_extension(extension) {
                return Err(Error::InvalidInput(format!(
                    "external format `{}` cannot register extension `.{extension}`: {reason}; a built-in extension cannot be overridden, name the format with convert_as instead",
                    format.id
                )));
            }
            if let Some(other) = self
                .formats
                .iter()
                .find(|known| known.extensions.contains(extension))
            {
                return Err(Error::InvalidInput(format!(
                    "external formats `{}` and `{}` both register extension `.{extension}`",
                    other.id, format.id
                )));
            }
        }
        self.formats.push(format);
        Ok(self)
    }

    /// Registers every format the manifest of `plugin` declares, each as
    /// `plugin-name:format-id`, with the default [`CommandLimits`].
    pub fn plugin(self, plugin: &Plugin) -> Result<Self> {
        self.plugin_with_limits(plugin, CommandLimits::default())
    }

    /// [`plugin`](Self::plugin) with other limits on the plugin's commands.
    pub fn plugin_with_limits(self, plugin: &Plugin, limits: CommandLimits) -> Result<Self> {
        self.plugin_with(plugin, limits, &AuditLog::default())
    }

    /// [`plugin_with_limits`](Self::plugin_with_limits), with one line
    /// written to `audit` for every run of one of the plugin's commands.
    /// Under a managed policy, pass [`ManagedPolicy::limits`] and the log
    /// the policy names.
    pub fn plugin_with(
        mut self,
        plugin: &Plugin,
        limits: CommandLimits,
        audit: &AuditLog,
    ) -> Result<Self> {
        for format in plugin.external_formats_with(limits, audit)? {
            self = self.format(format)?;
        }
        Ok(self)
    }

    pub fn build(self) -> Converter {
        Converter {
            formats: self.formats,
        }
    }
}

/// [`convert_path`](crate::convert_path) with the external formats of one
/// caller. See the [module documentation](self).
#[derive(Clone, Debug, Default)]
pub struct Converter {
    formats: Vec<ExternalFormat>,
}

impl Converter {
    pub fn builder() -> ConverterBuilder {
        ConverterBuilder::default()
    }

    /// The registered external formats, in the order they were registered.
    pub fn formats(&self) -> &[ExternalFormat] {
        &self.formats
    }

    /// The name shown to people for `format`.
    pub fn format_name(&self, format: &FormatId) -> String {
        match format {
            FormatId::BuiltIn(format) => format.to_string(),
            FormatId::External(id) => self
                .external(id)
                .map_or_else(|| id.clone(), |format| format.name.clone()),
        }
    }

    fn external(&self, id: &str) -> Option<&ExternalFormat> {
        self.formats.iter().find(|format| format.id == id)
    }

    /// The format of `path`: the built-in file-name checks, then the
    /// registered extensions, then the built-in content sniffing.
    pub fn detect(&self, path: impl AsRef<Path>) -> Result<FormatId> {
        let path = path.as_ref();
        if let Some(format) = SourceFormat::detect_by_name(path)? {
            return Ok(FormatId::BuiltIn(format));
        }
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase);
        if let Some(extension) = extension
            && let Some(format) = self
                .formats
                .iter()
                .find(|format| format.extensions.contains(&extension))
        {
            return Ok(FormatId::External(format.id.clone()));
        }
        SourceFormat::detect_by_content(path).map(FormatId::BuiltIn)
    }

    /// Converts `input` into `output_directory` as
    /// [`convert_path`](crate::convert_path) does: one SVG per page and
    /// `conversion.json`, published only when the whole conversion
    /// succeeded.
    pub fn convert_path(
        &self,
        input: impl AsRef<Path>,
        output_directory: impl AsRef<Path>,
        options: &ConvertOptions,
    ) -> Result<ConverterReport> {
        self.convert(input.as_ref(), output_directory.as_ref(), options, None)
    }

    /// Converts `input` as the external format `id` without detecting
    /// anything: for a file without an extension, or one whose extension a
    /// built-in format owns.
    pub fn convert_as(
        &self,
        id: &str,
        input: impl AsRef<Path>,
        output_directory: impl AsRef<Path>,
        options: &ConvertOptions,
    ) -> Result<ConverterReport> {
        let format = self.external(id).ok_or_else(|| {
            Error::InvalidInput(format!("no external format `{id}` is registered"))
        })?;
        self.convert(
            input.as_ref(),
            output_directory.as_ref(),
            options,
            Some(format),
        )
    }

    fn convert(
        &self,
        input: &Path,
        output_directory: &Path,
        options: &ConvertOptions,
        named: Option<&ExternalFormat>,
    ) -> Result<ConverterReport> {
        publish_conversion(output_directory, |staging| {
            let started = Instant::now();
            let input_bytes = checked_input_bytes(input, options)?;
            let mut sink = PageSink::new(staging, options);
            let format = match named {
                Some(format) => FormatId::External(format.id.clone()),
                None => self.detect(input)?,
            };
            let warnings = match &format {
                FormatId::BuiltIn(format) => convert_built_in(*format, input, options, &mut sink)?,
                FormatId::External(id) => {
                    let external = self
                        .external(id)
                        .expect("detect returns registered formats");
                    read_external(external, input, input_bytes, options, &mut sink)?
                }
            };
            let pages = sink.finish()?;
            let report = ConverterReport {
                converter: "document-svg",
                version: env!("CARGO_PKG_VERSION"),
                source: input.to_string_lossy().into_owned(),
                source_format: format,
                output_directory: output_directory.to_string_lossy().into_owned(),
                elapsed_ms: started.elapsed().as_millis(),
                input_bytes,
                page_count: pages.len(),
                largest_page_ir_bytes: pages
                    .iter()
                    .map(|page| page.estimated_ir_bytes)
                    .max()
                    .unwrap_or(0),
                pages,
                warnings,
            };
            write_conversion_manifest(staging, &report)?;
            Ok(report)
        })
    }
}

/// Runs the reader of `format`, turning a panic into an error.
fn read_external(
    format: &ExternalFormat,
    input: &Path,
    input_bytes: u64,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let mut bounded = BoundedInput::new(input, options.max_input_bytes, input_bytes);
    let mut output = CountedOutput {
        sink,
        pushed: 0,
        max_pages: options.max_pages,
    };
    let read = &format.read;
    // A reader that panicked is not called again for this input, and the
    // staging directory it wrote to is discarded with the error.
    match catch_unwind(AssertUnwindSafe(|| {
        read(&mut bounded, options, &mut output)
    })) {
        Ok(result) => result,
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .map(|message| (*message).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "no message".into());
            Err(Error::Io(std::io::Error::other(format!(
                "the reader of external format `{}` panicked: {}",
                format.id,
                cut_foreign_message(&message)
            ))))
        }
    }
}

/// `message` without control characters, cut to a length that is safe to
/// put into an error.
pub(crate) fn cut_foreign_message(message: &str) -> String {
    let mut cut: String = message
        .chars()
        .map(|character| {
            if character.is_control() && character != '\n' {
                ' '
            } else {
                character
            }
        })
        .take(MAX_FOREIGN_MESSAGE_CHARS)
        .collect();
    if message.chars().count() > MAX_FOREIGN_MESSAGE_CHARS {
        cut.push('…');
    }
    cut.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::convert_path;

    fn one_page_format(id: &str, extensions: &[&str]) -> ExternalFormat {
        ExternalFormat::new(id, "ACME PLAN", extensions, |input, _, pages| {
            let bytes = input.read_all()?;
            let mut page = Page::new(7, 320.0, 180.0, "ACME PLAN");
            page.title = format!("{} bytes", bytes.len());
            pages.push_page(page)?;
            Ok(vec!["a document warning".into()])
        })
        .unwrap()
    }

    fn repository() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    /// Every regular file below `directory`, sorted.
    fn files_below(directory: &Path, files: &mut Vec<PathBuf>) {
        let mut entries: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for entry in entries {
            if entry.is_dir() {
                files_below(&entry, files);
            } else {
                files.push(entry);
            }
        }
    }

    #[test]
    fn registering_an_extension_a_built_in_format_uses_is_an_error() {
        // A descriptor's extension, a descriptor's file-name ending, a
        // content rule, hand-written arms and a plain-text extension.
        for extension in [
            "pdf", "docx", "svg", "csl-json", "geojson", "rss", "xml", "json", "yaml", "yml",
            "dcm", "step", "dot", "txt", "rs",
        ] {
            let error = Converter::builder()
                .format(one_page_format("acme-plan", &[extension]))
                .unwrap_err();
            assert!(
                matches!(&error, Error::InvalidInput(message)
                    if message.contains(&format!("`.{extension}`")) && message.contains("acme-plan")),
                "{extension}: {error}"
            );
        }
        // Upper case is the same extension.
        assert!(
            Converter::builder()
                .format(one_page_format("acme-plan", &["PDF"]))
                .is_err()
        );
    }

    #[test]
    fn every_extension_of_a_descriptor_is_refused() {
        let source = include_str!("convert.rs");
        let mut checked = 0;
        for line in source.lines() {
            let Some(list) = line.trim().strip_prefix("extensions: &[") else {
                continue;
            };
            let Some(list) = list.strip_suffix("],") else {
                continue;
            };
            for extension in list.split(',') {
                let extension = extension.trim().trim_matches('"');
                if extension.is_empty() {
                    continue;
                }
                assert!(
                    built_in_use_of_extension(extension).is_some(),
                    "{extension} is not refused"
                );
                checked += 1;
            }
        }
        assert!(checked > 200, "only {checked} extensions were found");
    }

    #[test]
    fn duplicate_extensions_and_ids_are_errors() {
        let builder = Converter::builder()
            .format(one_page_format("acme-plan", &["aplan"]))
            .unwrap();
        let same_extension = builder
            .clone()
            .format(one_page_format("other-plan", &["aplan"]))
            .unwrap_err();
        assert!(same_extension.to_string().contains("both register"));
        let same_id = builder
            .format(one_page_format("acme-plan", &["aplan2"]))
            .unwrap_err();
        assert!(same_id.to_string().contains("registered twice"));

        let built_in_name = Converter::builder()
            .format(one_page_format("pdf", &["aplan"]))
            .unwrap_err();
        assert!(built_in_name.to_string().contains("built-in format"));
        let built_in_name = Converter::builder()
            .format(one_page_format("json-api", &["aplan"]))
            .unwrap_err();
        assert!(built_in_name.to_string().contains("built-in format"));
    }

    #[test]
    fn ids_and_extensions_are_validated() {
        let read =
            |_: &mut BoundedInput<'_>, _: &ConvertOptions, _: &mut dyn PageOutput| Ok(Vec::new());
        for id in ["", "Acme", "acme plan", "-acme", "a:b:c", "acme:", "acme/x"] {
            assert!(
                ExternalFormat::new(id, "ACME", ["aplan"], read).is_err(),
                "{id}"
            );
        }
        for id in ["acme", "acme-plan", "acme-formats:aplan", "a1"] {
            assert!(
                ExternalFormat::new(id, "ACME", ["aplan"], read).is_ok(),
                "{id}"
            );
        }
        for extension in ["", ".aplan", "a.b", "a b", "a/b"] {
            assert!(
                ExternalFormat::new("acme", "ACME", [extension], read).is_err(),
                "{extension}"
            );
        }
        assert!(ExternalFormat::new("acme", "ACME", ["aplan", "APLAN"], read).is_err());
        assert!(ExternalFormat::new("acme", " ", ["aplan"], read).is_err());
        let format = ExternalFormat::new("acme", "ACME", ["APlan"], read).unwrap();
        assert_eq!(format.extensions(), ["aplan"]);
    }

    /// The files of the repository's fixtures and samples are detected the
    /// same way by `SourceFormat::detect`, by a converter without external
    /// formats and by one with an external format they do not use.
    #[test]
    fn detection_of_built_in_formats_is_unchanged() {
        let mut files = Vec::new();
        files_below(&repository().join("tests/fixtures"), &mut files);
        files_below(&repository().join("samples/source"), &mut files);
        assert!(files.len() > 100, "only {} files", files.len());
        let empty = Converter::builder().build();
        let with_external = Converter::builder()
            .format(one_page_format("acme-plan", &["aplan"]))
            .unwrap()
            .build();
        for file in files {
            let expected = SourceFormat::detect(&file)
                .map(FormatId::BuiltIn)
                .map_err(|error| error.to_string());
            for converter in [&empty, &with_external] {
                let detected = converter.detect(&file).map_err(|error| error.to_string());
                assert_eq!(detected, expected, "{}", file.display());
            }
        }
    }

    #[test]
    fn an_external_extension_is_tried_before_content_sniffing_and_after_file_names() {
        let directory = tempfile::tempdir().unwrap();
        let converter = Converter::builder()
            .format(one_page_format("acme-plan", &["aplan"]))
            .unwrap()
            .build();

        // The content alone says PDF; the registered extension wins.
        let looks_like_pdf = directory.path().join("drawing.aplan");
        fs::write(&looks_like_pdf, b"%PDF-1.4\n").unwrap();
        assert_eq!(
            SourceFormat::detect(&looks_like_pdf).unwrap(),
            SourceFormat::Pdf
        );
        assert_eq!(
            converter.detect(&looks_like_pdf).unwrap(),
            FormatId::External("acme-plan".into())
        );
        // In any case of the extension.
        let upper = directory.path().join("DRAWING.APLAN");
        fs::write(&upper, b"plan").unwrap();
        assert_eq!(
            converter.detect(&upper).unwrap(),
            FormatId::External("acme-plan".into())
        );

        // A built-in file name still comes first.
        let pdf = directory.path().join("drawing.pdf");
        fs::write(&pdf, b"not a pdf").unwrap();
        assert_eq!(
            converter.detect(&pdf).unwrap(),
            FormatId::BuiltIn(SourceFormat::Pdf)
        );
        // And content sniffing still follows for other names.
        let unnamed = directory.path().join("drawing");
        fs::write(&unnamed, b"%PDF-1.4\n").unwrap();
        assert_eq!(
            converter.detect(&unnamed).unwrap(),
            FormatId::BuiltIn(SourceFormat::Pdf)
        );
    }

    /// Without external formats the converter writes what `convert_path`
    /// writes: the same pages byte for byte and the same report.
    #[test]
    fn a_converter_without_formats_writes_what_convert_path_writes() {
        let directory = tempfile::tempdir().unwrap();
        let options = ConvertOptions::default();
        for (index, sample) in [
            "samples/source/sample.drawio",
            "samples/source/sample.puml",
            "tests/fixtures/sample.k8s.json",
        ]
        .iter()
        .enumerate()
        {
            let input = repository().join(sample);
            let plain = directory.path().join(format!("plain-{index}"));
            let through_converter = directory.path().join(format!("converter-{index}"));
            let expected = convert_path(&input, &plain, &options).unwrap();
            let report = Converter::builder()
                .build()
                .convert_path(&input, &through_converter, &options)
                .unwrap();
            assert_eq!(
                report.source_format,
                FormatId::BuiltIn(expected.source_format)
            );

            let mut names: Vec<_> = fs::read_dir(&plain)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            let mut converter_names: Vec<_> = fs::read_dir(&through_converter)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            converter_names.sort();
            assert_eq!(names, converter_names, "{sample}");
            for name in names {
                let expected = fs::read(plain.join(&name)).unwrap();
                let written = fs::read(through_converter.join(&name)).unwrap();
                if name == "conversion.json" {
                    let normalize = |bytes: &[u8]| {
                        let mut value: serde_json::Value = serde_json::from_slice(bytes).unwrap();
                        value["elapsed_ms"] = 0.into();
                        value["output_directory"] = "".into();
                        value
                    };
                    assert_eq!(normalize(&written), normalize(&expected), "{sample}");
                    // The fields come in the same order.
                    let keys = |bytes: &[u8]| -> Vec<String> {
                        String::from_utf8_lossy(bytes)
                            .lines()
                            .filter(|line| line.starts_with("  \""))
                            .map(|line| line.split('"').nth(1).unwrap().to_owned())
                            .collect()
                    };
                    assert_eq!(keys(&written), keys(&expected), "{sample}");
                } else {
                    assert_eq!(written, expected, "{sample} {name:?}");
                }
            }
        }
    }

    #[test]
    fn an_external_format_is_converted_and_reported_by_its_id() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("site.aplan");
        fs::write(&input, b"plan data").unwrap();
        let output = directory.path().join("out");
        let converter = Converter::builder()
            .format(one_page_format("acme-plan", &["aplan"]))
            .unwrap()
            .build();
        let report = converter
            .convert_path(&input, &output, &ConvertOptions::default())
            .unwrap();
        assert_eq!(report.source_format, FormatId::External("acme-plan".into()));
        assert_eq!(converter.format_name(&report.source_format), "ACME PLAN");
        assert_eq!(report.input_bytes, 9);
        assert_eq!(report.page_count, 1);
        assert_eq!(report.warnings, ["a document warning"]);
        // Pages are numbered in the order they were pushed.
        assert_eq!(report.pages[0].number, 1);
        assert_eq!(report.pages[0].svg, "page-0001.svg");
        let svg = fs::read_to_string(output.join("page-0001.svg")).unwrap();
        assert!(svg.contains("9 bytes"), "{svg}");
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(output.join("conversion.json")).unwrap()).unwrap();
        assert_eq!(manifest["source_format"], "acme-plan");
        assert_eq!(manifest["page_count"], 1);
    }

    #[test]
    fn convert_as_names_a_format_without_detecting() {
        let directory = tempfile::tempdir().unwrap();
        // An extension a built-in format owns, which cannot be registered.
        let input = directory.path().join("site.xml");
        fs::write(&input, b"<plan/>").unwrap();
        let converter = Converter::builder()
            .format(one_page_format("acme-plan", &[]))
            .unwrap()
            .build();
        let report = converter
            .convert_as(
                "acme-plan",
                &input,
                directory.path().join("out"),
                &ConvertOptions::default(),
            )
            .unwrap();
        assert_eq!(report.source_format, FormatId::External("acme-plan".into()));

        let unknown = converter
            .convert_as(
                "other",
                &input,
                directory.path().join("other"),
                &ConvertOptions::default(),
            )
            .unwrap_err();
        assert!(matches!(unknown, Error::InvalidInput(message) if message.contains("`other`")));
    }

    #[test]
    fn input_larger_than_the_limit_is_limit_exceeded() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("site.aplan");
        fs::write(&input, vec![b'x'; 2048]).unwrap();
        let converter = Converter::builder()
            .format(one_page_format("acme-plan", &["aplan"]))
            .unwrap()
            .build();
        let options = ConvertOptions {
            max_input_bytes: 1024,
            ..ConvertOptions::default()
        };
        let output = directory.path().join("out");
        let error = converter
            .convert_path(&input, &output, &options)
            .unwrap_err();
        assert!(matches!(error, Error::LimitExceeded(_)), "{error}");
        assert!(!output.exists());

        // The input a reader holds enforces the limit by itself, also when
        // the file grew after the conversion started.
        let mut bounded = BoundedInput::new(&input, 1024, 512);
        assert!(matches!(bounded.read_all(), Err(Error::LimitExceeded(_))));
        assert!(matches!(
            bounded.reader().map(|_| ()),
            Err(Error::LimitExceeded(_))
        ));
        let mut bounded = BoundedInput::new(&input, 4096, 2048);
        assert_eq!(bounded.read_all().unwrap().len(), 2048);
        let mut streamed = Vec::new();
        bounded
            .reader()
            .unwrap()
            .read_to_end(&mut streamed)
            .unwrap();
        assert_eq!(streamed.len(), 2048);
        assert_eq!(bounded.file_name(), Some("site.aplan"));
        assert_eq!(bounded.len(), 2048);
    }

    #[test]
    fn more_pages_than_the_limit_is_limit_exceeded() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("site.aplan");
        fs::write(&input, b"plan").unwrap();
        let format = ExternalFormat::new("acme-plan", "ACME PLAN", ["aplan"], |_, _, pages| {
            assert_eq!(pages.remaining_pages(), 2);
            for _ in 0..3 {
                pages.push_page(Page::new(1, 100.0, 100.0, "ACME PLAN"))?;
            }
            Ok(Vec::new())
        })
        .unwrap();
        let converter = Converter::builder().format(format).unwrap().build();
        let options = ConvertOptions {
            max_pages: 2,
            ..ConvertOptions::default()
        };
        let output = directory.path().join("out");
        let error = converter
            .convert_path(&input, &output, &options)
            .unwrap_err();
        assert!(
            matches!(&error, Error::LimitExceeded(message) if message.contains("page count exceeds 2")),
            "{error}"
        );
        // Nothing of the failed conversion is published.
        assert!(!output.exists());
    }

    #[test]
    fn a_reader_without_pages_is_an_error() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("site.aplan");
        fs::write(&input, b"plan").unwrap();
        let format =
            ExternalFormat::new(
                "acme-plan",
                "ACME PLAN",
                ["aplan"],
                |_, _, _| Ok(Vec::new()),
            )
            .unwrap();
        let error = Converter::builder()
            .format(format)
            .unwrap()
            .build()
            .convert_path(
                &input,
                directory.path().join("out"),
                &ConvertOptions::default(),
            )
            .unwrap_err();
        assert!(matches!(error, Error::InvalidInput(message) if message.contains("no renderable")));
    }

    #[test]
    fn a_panicking_reader_becomes_an_error() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("site.aplan");
        fs::write(&input, b"plan").unwrap();
        let format = ExternalFormat::new("acme-plan", "ACME PLAN", ["aplan"], |_, _, pages| {
            pages.push_page(Page::new(1, 100.0, 100.0, "ACME PLAN"))?;
            panic!("index 3 is out of range");
        })
        .unwrap();
        let converter = Converter::builder().format(format).unwrap().build();
        let output = directory.path().join("out");
        let error = converter
            .convert_path(&input, &output, &ConvertOptions::default())
            .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("`acme-plan`"), "{message}");
        assert!(message.contains("panicked"), "{message}");
        assert!(message.contains("index 3 is out of range"), "{message}");
        assert!(!output.exists());
        // The converter is usable afterwards.
        assert!(converter.detect(&input).is_ok());
    }

    #[test]
    fn format_id_serialises_as_one_string() {
        assert_eq!(
            serde_json::to_string(&FormatId::BuiltIn(SourceFormat::Pdf)).unwrap(),
            serde_json::to_string(&SourceFormat::Pdf).unwrap()
        );
        assert_eq!(
            serde_json::to_string(&FormatId::BuiltIn(SourceFormat::JsonApi)).unwrap(),
            "\"json-api\""
        );
        assert_eq!(
            serde_json::to_string(&FormatId::External("acme-formats:aplan".into())).unwrap(),
            "\"acme-formats:aplan\""
        );
        assert_eq!(FormatId::External("acme".into()).to_string(), "acme");
        assert_eq!(FormatId::from(SourceFormat::Pdf).to_string(), "PDF");
    }

    #[test]
    fn foreign_messages_are_cut() {
        let long = "x".repeat(MAX_FOREIGN_MESSAGE_CHARS + 10);
        let cut = cut_foreign_message(&long);
        assert_eq!(cut.chars().count(), MAX_FOREIGN_MESSAGE_CHARS + 1);
        assert!(cut.ends_with('…'));
        assert_eq!(cut_foreign_message("a\u{1b}[31mb\n"), "a [31mb");
    }
}
