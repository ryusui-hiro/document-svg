//! A machine-readable table of what this build can do, for the runtime that
//! asks.
//!
//! The same converter is reached from Rust, Node.js, Python, the browser
//! (WebAssembly), the `docsvg` command and the `docsvg mcp` server, and each
//! of them exposes a different part of it: the browser has no file system and
//! none of the native-only modules, the Node.js and Python packages call some
//! features directly and leave others to the command, and the MCP server
//! offers tools rather than functions. [`capabilities`] says, for one
//! [`Runtime`], which operations it offers and how they are called, which
//! input formats it reads by path and from memory, which outputs it writes as
//! a picture and which as editable shapes, the limits it applies, and the
//! error codes it reports, with a reason for everything it does not do.
//!
//! The table only claims what is implemented and tested: a capability that
//! has not been checked for a format is reported as
//! [`Support::Unverified`], never as supported, and a build whose source
//! revision is not known says `"unknown"` instead of guessing one.
//!
//! The serialized form is described by
//! `schemas/sdk-capabilities.schema.json` in the repository. Keys are
//! `snake_case`; the Node.js and WebAssembly bindings return the same table
//! with `camelCase` keys, while identifiers inside it (operation ids, format
//! ids, error codes) are the same in every runtime.

use serde::Serialize;

mod formats;
mod operations;

pub use formats::{BYTES_FORMATS, BytesFormat, bytes_extension};
use formats::{input_formats, output_formats};
#[cfg(test)]
use formats::{label_extensions, output_specs};
use operations::{NATIVE_ONLY, NO_FILESYSTEM, NOT_A_TOOL, operations};

pub use crate::convert::TEXT_LAYER_LIMIT_WARNING;

/// Name of the table's format, so a reader can tell it from other JSON.
pub const SCHEMA: &str = "document-svg/capabilities";
/// Version of the table's format. A new key is a minor change; a removed or
/// renamed key is a major one.
pub const SCHEMA_VERSION: &str = "1.0";

/// The source revision this library was built from, when the build said so
/// through the `DOCSVG_BUILD_REVISION` environment variable, else `"unknown"`.
///
/// The crate does not read Git itself: a build from a crates.io download has
/// no repository, and a revision read from whatever repository surrounds the
/// build would name someone else's project.
pub fn build_revision() -> &'static str {
    match option_env!("DOCSVG_BUILD_REVISION") {
        Some(revision) if !revision.trim().is_empty() => revision,
        _ => "unknown",
    }
}

fn revision_source() -> &'static str {
    if build_revision() == "unknown" {
        "unknown"
    } else {
        "env:DOCSVG_BUILD_REVISION"
    }
}

/// Where the library is being called from.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Runtime {
    /// The Rust crate, called directly.
    Native,
    /// The `document-svg` npm package (a native Node.js addon).
    Node,
    /// The `document-svg` Python package.
    Python,
    /// The browser WebAssembly build.
    Wasm,
    /// The `docsvg` command.
    Cli,
    /// The `docsvg mcp` server.
    Mcp,
}

impl Runtime {
    pub const NAMES: [&'static str; 6] = ["native", "node", "python", "wasm", "cli", "mcp"];
    pub const ALL: [Runtime; 6] = [
        Runtime::Native,
        Runtime::Node,
        Runtime::Python,
        Runtime::Wasm,
        Runtime::Cli,
        Runtime::Mcp,
    ];

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "native" | "rust" => Some(Self::Native),
            "node" | "nodejs" => Some(Self::Node),
            "python" => Some(Self::Python),
            "wasm" | "browser" => Some(Self::Wasm),
            "cli" => Some(Self::Cli),
            "mcp" => Some(Self::Mcp),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Node => "node",
            Self::Python => "python",
            Self::Wasm => "wasm",
            Self::Cli => "cli",
            Self::Mcp => "mcp",
        }
    }
}

/// How far a capability goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    /// Implemented and tested.
    Supported,
    /// Implemented, but the result is an estimate or a reconstruction; the
    /// reasons say where it differs.
    Approximate,
    /// Implemented behind an option that is off by default.
    Optional,
    /// Not available here; the reason says why and `alternatives` where.
    Unsupported,
    /// Not checked for this case. Treat it as unsupported until tested.
    Unverified,
}

/// A package or library and its version.
#[derive(Clone, Debug, Serialize)]
pub struct Component {
    pub name: String,
    pub version: String,
}

/// The Rust core every runtime is built from.
#[derive(Clone, Debug, Serialize)]
pub struct CoreComponent {
    pub name: &'static str,
    pub version: &'static str,
    /// Source revision of the build, or `"unknown"`.
    pub build_revision: &'static str,
    /// Where `build_revision` came from: `env:DOCSVG_BUILD_REVISION` or
    /// `unknown`.
    pub revision_source: &'static str,
}

/// How an operation is reached from a runtime.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    /// A function of the runtime's own API.
    Direct,
    /// A `docsvg` command line.
    Command,
    /// An MCP tool.
    Tool,
    /// Not reachable from this runtime.
    None,
}

/// One thing a runtime can be asked to do.
#[derive(Clone, Debug, Serialize)]
pub struct Operation {
    /// Stable identifier, the same in every runtime, such as `convert_bytes`.
    pub id: &'static str,
    pub status: Support,
    pub access: Access,
    /// The function, command or tool to call, in this runtime's naming.
    pub entry_point: Option<String>,
    /// What it reads: `path`, `bytes` or `svg`.
    pub inputs: Vec<&'static str>,
    /// What it returns or writes.
    pub outputs: Vec<&'static str>,
    /// Whether it writes temporary files, even though its result is in
    /// memory.
    pub temporary_files: bool,
    /// Why it is unavailable or approximate.
    pub reason: Option<&'static str>,
    /// Runtimes that offer it directly, for a host that wants to switch.
    pub alternatives: Vec<Runtime>,
}

/// Whether an input format is read from a path and from memory.
#[derive(Clone, Debug, Serialize)]
pub struct Routes {
    pub path: Support,
    pub bytes: Support,
}

/// One input format and what a conversion of it yields here.
#[derive(Clone, Debug, Serialize)]
pub struct InputFormat {
    /// Stable identifier: `<category>:<first extension>`.
    pub id: String,
    /// The extensions as the format list writes them.
    pub label: String,
    pub extensions: Vec<String>,
    pub category: String,
    /// Fidelity tier from the format list: A faithful, B traced, C rebuilt.
    pub tier: Option<String>,
    pub routes: Routes,
    /// Whether this runtime turns it into SVG pages at all.
    pub convertible: Support,
    /// Whether text comes back with its position on the page.
    pub text_positions: Support,
    /// Whether the source's own structure (paragraphs, cells, layers,
    /// diagram objects) comes back, rather than its appearance and text.
    pub semantic_info: Support,
    pub reasons: Vec<String>,
}

/// One output format and how it carries the drawing.
#[derive(Clone, Debug, Serialize)]
pub struct OutputFormat {
    pub id: &'static str,
    pub extensions: Vec<&'static str>,
    /// The operation that writes it: `convert`, `reverse` or `render_svg`.
    pub operation: &'static str,
    /// What the file holds: `vector_drawing`, `office_document`, `diagram`,
    /// `cad_geometry`, `mesh`, `data`, `code` or `raster_image`.
    pub kind: &'static str,
    /// Whether this runtime writes it.
    pub status: Support,
    /// Whether a page is placed as a picture.
    pub output_as_image: Support,
    /// Whether a page is rebuilt as shapes, text and cells the target
    /// application edits.
    pub output_as_editable_shapes: Support,
    pub reasons: Vec<&'static str>,
}

/// A bound applied before memory or time runs out.
#[derive(Clone, Debug, Serialize)]
pub struct Limit {
    /// The option that sets it, in `snake_case`.
    pub name: &'static str,
    pub default: u64,
    /// The largest value a caller may set, when the runtime caps it.
    pub hard_maximum: Option<u64>,
    /// `bytes`, `pages`, `events` or `spans`.
    pub unit: &'static str,
    /// Operation ids it applies to.
    pub applies_to: Vec<&'static str>,
}

/// One error code every runtime reports the same way.
#[derive(Clone, Debug, Serialize)]
pub struct ErrorCode {
    pub code: &'static str,
    /// The start of the error message that marks it, when it comes from the
    /// Rust core.
    pub message_prefix: Option<&'static str>,
    pub description: &'static str,
}

/// What a runtime can do. See the [module documentation](self).
#[derive(Clone, Debug, Serialize)]
pub struct Capabilities {
    pub schema: &'static str,
    pub schema_version: &'static str,
    pub runtime: Runtime,
    /// The package the caller installed. A binding sets its own name and
    /// version; for the Rust crate, the command and the MCP server it is the
    /// crate.
    pub package: Component,
    pub core: CoreComponent,
    pub operations: Vec<Operation>,
    pub input_formats: Vec<InputFormat>,
    /// Whether an input format missing from `input_formats` can be read.
    /// Always `unsupported`: the list is complete for the runtime.
    pub unlisted_input_formats: Support,
    pub output_formats: Vec<OutputFormat>,
    pub limits: Vec<Limit>,
    pub error_codes: Vec<ErrorCode>,
    pub notes: Vec<&'static str>,
}

impl Capabilities {
    /// The operation with this id.
    pub fn operation(&self, id: &str) -> Option<&Operation> {
        self.operations.iter().find(|operation| operation.id == id)
    }

    /// Whether the operation with this id can be called here, directly or
    /// as a command or tool.
    pub fn supports(&self, id: &str) -> bool {
        self.operation(id).is_some_and(|operation| {
            matches!(
                operation.status,
                Support::Supported | Support::Approximate | Support::Optional
            )
        })
    }
}

/// The capability table of this build for `runtime`.
pub fn capabilities(runtime: Runtime) -> Capabilities {
    Capabilities {
        schema: SCHEMA,
        schema_version: SCHEMA_VERSION,
        runtime,
        package: Component {
            name: "document-svg".into(),
            version: env!("CARGO_PKG_VERSION").into(),
        },
        core: CoreComponent {
            name: "document-svg",
            version: env!("CARGO_PKG_VERSION"),
            build_revision: build_revision(),
            revision_source: revision_source(),
        },
        operations: operations(runtime),
        input_formats: input_formats(runtime),
        unlisted_input_formats: Support::Unsupported,
        output_formats: output_formats(runtime),
        limits: limits(runtime),
        error_codes: error_codes(),
        notes: notes(runtime),
    }
}

/// The same table with the binding's own package name and version, for a
/// binding that ships under another name or version than the crate.
pub fn capabilities_for_package(runtime: Runtime, name: &str, version: &str) -> Capabilities {
    let mut table = capabilities(runtime);
    table.package = Component {
        name: name.into(),
        version: version.into(),
    };
    table
}

fn notes(runtime: Runtime) -> Vec<&'static str> {
    let mut notes = vec![
        "Conversion keeps appearance and text, not the source application's structure; warnings in each report say where a page is approximate.",
        "Checks of generated SVG are heuristic: text widths are estimated, and a clean check is not proof that a drawing is right.",
    ];
    match runtime {
        Runtime::Wasm => notes.push(
            "The browser build reads PDF, OOXML and Flat OPC from memory only; every other format, and the check, render, similarity, prompt, reverse, media, motion, layered asset, template, web page, library, simulation test, firmware trace and kernel evaluation operations, need a native runtime.",
        ),
        Runtime::Node | Runtime::Python => notes.push(
            "preview converts by path into a private temporary folder and reads the pages back; convert_bytes keeps PDF, OOXML and Flat OPC in memory and refuses other formats instead of writing them to disk.",
        ),
        _ => {}
    }
    notes
}

// ---------------------------------------------------------------------------
// Limits.

/// Defaults and hard maxima of the browser build. The WebAssembly binding
/// enforces these values; [`capabilities`] reports them for
/// [`Runtime::Wasm`].
pub mod browser {
    pub const DEFAULT_MAX_INPUT_BYTES: u64 = 64 * 1024 * 1024;
    pub const DEFAULT_MAX_ZIP_ENTRY_BYTES: u64 = 32 * 1024 * 1024;
    pub const DEFAULT_MAX_PAGES: u64 = 1_000;
    pub const DEFAULT_MAX_XML_EVENTS: u64 = 2_000_000;
    pub const DEFAULT_MAX_PAGE_SVG_BYTES: u64 = 16 * 1024 * 1024;
    pub const DEFAULT_MAX_TOTAL_SVG_BYTES: u64 = 128 * 1024 * 1024;
    pub const DEFAULT_MAX_PAGE_TEXT_SPANS: u64 = 5_000;
    pub const DEFAULT_MAX_TOTAL_TEXT_SPANS: u64 = 50_000;
    pub const DEFAULT_MAX_TOTAL_TEXT_BYTES: u64 = 8 * 1024 * 1024;

    pub const HARD_MAX_INPUT_BYTES: u64 = 256 * 1024 * 1024;
    pub const HARD_MAX_ZIP_ENTRY_BYTES: u64 = 128 * 1024 * 1024;
    pub const HARD_MAX_PAGES: u64 = 10_000;
    pub const HARD_MAX_XML_EVENTS: u64 = 5_000_000;
    pub const HARD_MAX_PAGE_SVG_BYTES: u64 = 64 * 1024 * 1024;
    pub const HARD_MAX_TOTAL_SVG_BYTES: u64 = 256 * 1024 * 1024;
    pub const HARD_MAX_PAGE_TEXT_SPANS: u64 = 50_000;
    pub const HARD_MAX_TOTAL_TEXT_SPANS: u64 = 500_000;
    pub const HARD_MAX_TOTAL_TEXT_BYTES: u64 = 64 * 1024 * 1024;
}

/// Defaults of the in-memory preview of the Node.js and Python bindings.
pub const PREVIEW_MAX_SVG_BYTES: u64 = 64 * 1024 * 1024;
pub const PREVIEW_MAX_TOTAL_SVG_BYTES: u64 = 256 * 1024 * 1024;

fn limits(runtime: Runtime) -> Vec<Limit> {
    let convert_ops: &[&str] = match runtime {
        Runtime::Wasm => &["convert_bytes"],
        Runtime::Cli | Runtime::Mcp => &["convert_path", "prompt"],
        _ => &["convert_path", "convert_bytes", "preview", "prompt"],
    };
    let bytes_ops: &[&str] = match runtime {
        Runtime::Node | Runtime::Python => &["convert_bytes", "preview"],
        _ => &["convert_bytes"],
    };
    let limit = |name, default, hard_maximum, unit, applies_to: &[&'static str]| Limit {
        name,
        default,
        hard_maximum,
        unit,
        applies_to: applies_to.to_vec(),
    };
    if runtime == Runtime::Wasm {
        use browser::*;
        return vec![
            limit(
                "max_input_bytes",
                DEFAULT_MAX_INPUT_BYTES,
                Some(HARD_MAX_INPUT_BYTES),
                "bytes",
                convert_ops,
            ),
            limit(
                "max_zip_entry_bytes",
                DEFAULT_MAX_ZIP_ENTRY_BYTES,
                Some(HARD_MAX_ZIP_ENTRY_BYTES),
                "bytes",
                convert_ops,
            ),
            limit(
                "max_pages",
                DEFAULT_MAX_PAGES,
                Some(HARD_MAX_PAGES),
                "pages",
                convert_ops,
            ),
            limit(
                "max_xml_events",
                DEFAULT_MAX_XML_EVENTS,
                Some(HARD_MAX_XML_EVENTS),
                "events",
                convert_ops,
            ),
            limit(
                "max_page_svg_bytes",
                DEFAULT_MAX_PAGE_SVG_BYTES,
                Some(HARD_MAX_PAGE_SVG_BYTES),
                "bytes",
                bytes_ops,
            ),
            limit(
                "max_total_svg_bytes",
                DEFAULT_MAX_TOTAL_SVG_BYTES,
                Some(HARD_MAX_TOTAL_SVG_BYTES),
                "bytes",
                bytes_ops,
            ),
            limit(
                "max_page_text_spans",
                DEFAULT_MAX_PAGE_TEXT_SPANS,
                Some(HARD_MAX_PAGE_TEXT_SPANS),
                "spans",
                bytes_ops,
            ),
            limit(
                "max_total_text_spans",
                DEFAULT_MAX_TOTAL_TEXT_SPANS,
                Some(HARD_MAX_TOTAL_TEXT_SPANS),
                "spans",
                bytes_ops,
            ),
            limit(
                "max_total_text_bytes",
                DEFAULT_MAX_TOTAL_TEXT_BYTES,
                Some(HARD_MAX_TOTAL_TEXT_BYTES),
                "bytes",
                bytes_ops,
            ),
        ];
    }
    let options = crate::ConvertOptions::default();
    let bytes = crate::ByteConvertLimits::default();
    let mut limits = vec![
        limit(
            "max_input_bytes",
            options.max_input_bytes,
            None,
            "bytes",
            convert_ops,
        ),
        limit(
            "max_zip_entry_bytes",
            options.max_zip_entry_bytes,
            None,
            "bytes",
            convert_ops,
        ),
        limit(
            "max_pages",
            options.max_pages as u64,
            None,
            "pages",
            convert_ops,
        ),
        limit(
            "max_xml_events",
            options.max_xml_events as u64,
            None,
            "events",
            convert_ops,
        ),
    ];
    if matches!(runtime, Runtime::Native | Runtime::Node | Runtime::Python) {
        limits.extend([
            limit(
                "max_page_svg_bytes",
                bytes.max_page_svg_bytes as u64,
                None,
                "bytes",
                bytes_ops,
            ),
            limit(
                "max_total_svg_bytes",
                bytes.max_total_svg_bytes as u64,
                None,
                "bytes",
                bytes_ops,
            ),
            limit(
                "max_page_text_spans",
                bytes.max_page_text_spans as u64,
                None,
                "spans",
                bytes_ops,
            ),
            limit(
                "max_total_text_spans",
                bytes.max_total_text_spans as u64,
                None,
                "spans",
                bytes_ops,
            ),
            limit(
                "max_total_text_bytes",
                bytes.max_total_text_bytes as u64,
                None,
                "bytes",
                bytes_ops,
            ),
        ]);
    }
    if matches!(runtime, Runtime::Node | Runtime::Python) {
        limits.extend([
            limit(
                "max_svg_bytes",
                PREVIEW_MAX_SVG_BYTES,
                None,
                "bytes",
                &["preview"],
            ),
            limit(
                "max_total_svg_bytes",
                PREVIEW_MAX_TOTAL_SVG_BYTES,
                None,
                "bytes",
                &["preview"],
            ),
        ]);
    }
    limits
}

// ---------------------------------------------------------------------------
// Error codes.

/// Error codes, in the order of `tests/fixtures/sdk-capabilities/contract.json`.
pub const ERROR_CODES: [(&str, Option<&str>, &str); 14] = [
    (
        "invalid_input",
        Some("invalid input: "),
        "The input is malformed or empty, or an option has a value the core refuses.",
    ),
    (
        "unsupported_input",
        Some("unsupported input: "),
        "The format, or a feature inside it, is not read by this operation.",
    ),
    (
        "limit_exceeded",
        Some("safety limit exceeded: "),
        "A size, page, event or text-layer limit stopped the work; raise the limit or split the input.",
    ),
    (
        "io",
        Some("I/O error: "),
        "Reading or writing a file failed.",
    ),
    (
        "pdf",
        Some("PDF error: "),
        "The PDF structure could not be read.",
    ),
    (
        "xml",
        Some("XML error: "),
        "XML in the input could not be parsed.",
    ),
    (
        "zip",
        Some("ZIP error: "),
        "A ZIP package could not be read.",
    ),
    (
        "json",
        Some("JSON error: "),
        "JSON could not be read or written.",
    ),
    (
        "invalid_argument",
        None,
        "A binding refused an argument before calling the core (a wrong type or a negative limit).",
    ),
    (
        "unsupported_operation",
        None,
        "The runtime does not offer the operation; capabilities() says why and where it is offered.",
    ),
    (
        "callback_failed",
        None,
        "A page callback supplied by the caller threw; conversion stopped after the pages already delivered.",
    ),
    (
        "cancelled",
        None,
        "The host closed or replaced the document before conversion finished.",
    ),
    (
        "version_mismatch",
        None,
        "The JavaScript glue, the WebAssembly module and the core report different versions.",
    ),
    (
        "internal",
        None,
        "Anything else, such as a failed worker; the message has the detail.",
    ),
];

fn error_codes() -> Vec<ErrorCode> {
    ERROR_CODES
        .iter()
        .map(|(code, message_prefix, description)| ErrorCode {
            code,
            message_prefix: *message_prefix,
            description,
        })
        .collect()
}

/// The error code of an error message, by the prefix the core writes, for a
/// caller that only has the message.
pub fn error_code_of_message(message: &str) -> &'static str {
    ERROR_CODES
        .iter()
        .find(|(_, prefix, _)| prefix.is_some_and(|prefix| message.starts_with(prefix)))
        .map_or("internal", |(code, _, _)| code)
}

impl crate::Error {
    /// The stable code of this error, the same in every runtime; see
    /// [`ERROR_CODES`].
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidInput(_) => "invalid_input",
            Self::Unsupported(_) => "unsupported_input",
            Self::LimitExceeded(_) => "limit_exceeded",
            Self::Io(_) => "io",
            Self::Pdf(_) => "pdf",
            Self::Xml(_) => "xml",
            Self::Zip(_) => "zip",
            Self::Json(_) => "json",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_runtime_has_the_same_operation_ids() {
        let reference: Vec<_> = capabilities(Runtime::Native)
            .operations
            .iter()
            .map(|operation| operation.id)
            .collect();
        for runtime in Runtime::ALL {
            let table = capabilities(runtime);
            let ids: Vec<_> = table.operations.iter().map(|op| op.id).collect();
            assert_eq!(ids, reference, "{runtime:?}");
            for operation in &table.operations {
                if operation.status == Support::Unsupported {
                    assert!(operation.reason.is_some(), "{runtime:?} {}", operation.id);
                    assert_eq!(operation.access, Access::None);
                }
            }
        }
    }

    #[test]
    fn the_browser_build_reports_native_only_features_as_unsupported() {
        let table = capabilities(Runtime::Wasm);
        for id in [
            "check_svg",
            "render_svg",
            "svg_similarity",
            "prompt",
            "reverse",
            "media",
            "video_read",
            "library",
            "fabricate",
            "observation_binding",
            "simtest",
            "spatial_map",
            "work_cards",
            "work_plan",
            "counterexample",
            "firmware_trace",
            "kernel_eval",
            "action_sketch",
            "grounded_answer",
            "annotation_compare",
            "meeting_remarks",
            "compose_deck",
            "convert_path",
        ] {
            let operation = table.operation(id).unwrap();
            assert_eq!(operation.status, Support::Unsupported, "{id}");
            assert!(!operation.alternatives.is_empty(), "{id}");
        }
        assert!(table.supports("convert_bytes"));
        assert_eq!(table.input_formats.len(), BYTES_FORMATS.len());
        assert!(table.input_formats.iter().all(|format| {
            format.routes.path == Support::Unsupported && format.routes.bytes == Support::Supported
        }));
        assert!(
            table
                .output_formats
                .iter()
                .filter(|format| format.operation == "reverse")
                .all(|format| format.status == Support::Unsupported)
        );
        assert!(
            table
                .limits
                .iter()
                .all(|limit| limit.hard_maximum.is_some())
        );
    }

    #[test]
    fn native_formats_read_from_memory_are_exactly_the_byte_formats() {
        let table = capabilities(Runtime::Node);
        let in_memory: Vec<_> = table
            .input_formats
            .iter()
            .filter(|format| format.routes.bytes == Support::Supported)
            .map(|format| format.id.as_str())
            .collect();
        let names: Vec<_> = BYTES_FORMATS.iter().map(|f| f.source_format).collect();
        assert_eq!(in_memory, names);
        // No other entry names an extension convert_bytes reads by name.
        for format in &table.input_formats[BYTES_FORMATS.len()..] {
            assert!(
                format.extensions.is_empty()
                    || !format
                        .extensions
                        .iter()
                        .all(|extension| bytes_extension(extension)),
                "{}",
                format.id
            );
        }
        // Ids are unique.
        let mut ids: Vec<_> = table.input_formats.iter().map(|f| f.id.clone()).collect();
        let count = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), count);
        // Traced rasters never claim a text layer, and nothing claims semantics.
        for format in &table.input_formats {
            if format
                .tier
                .as_deref()
                .is_some_and(|tier| tier.starts_with('B'))
            {
                assert_eq!(format.text_positions, Support::Unsupported, "{}", format.id);
            }
            assert_ne!(format.semantic_info, Support::Supported, "{}", format.id);
            assert_ne!(format.text_positions, Support::Supported, "{}", format.id);
        }
    }

    #[test]
    fn the_command_line_reads_files_only() {
        let table = capabilities(Runtime::Cli);
        assert!(!table.supports("convert_bytes"));
        assert!(
            table
                .input_formats
                .iter()
                .all(|format| format.routes.bytes == Support::Unsupported)
        );
        assert_eq!(
            table.operation("check_svg").unwrap().access,
            Access::Command
        );
    }

    #[test]
    fn output_extensions_are_the_ones_reverse_accepts() {
        for spec in output_specs() {
            for extension in spec.extensions {
                let path = std::path::PathBuf::from(format!("out.{extension}"));
                assert!(
                    crate::reverse::ReverseFormat::detect(&path).is_ok(),
                    "{extension}"
                );
            }
        }
    }

    #[test]
    fn errors_have_codes_matching_their_messages() {
        let errors = [
            crate::Error::InvalidInput("x".into()),
            crate::Error::Unsupported("x".into()),
            crate::Error::LimitExceeded("x".into()),
            crate::Error::Io(std::io::Error::other("x")),
        ];
        for error in errors {
            assert_eq!(error_code_of_message(&error.to_string()), error.code());
        }
        assert_eq!(error_code_of_message("something else"), "internal");
    }

    #[test]
    fn labels_are_split_into_extensions() {
        assert_eq!(
            label_extensions(".flatopc / .fopc / .flatopc.xml"),
            ["flatopc", "fopc", "flatopc.xml"]
        );
        assert_eq!(
            label_extensions(".doc / .dot (CFB Word binary)"),
            ["doc", "dot"]
        );
    }

    #[test]
    fn an_unknown_revision_is_not_guessed() {
        let table = capabilities(Runtime::Native);
        if option_env!("DOCSVG_BUILD_REVISION").is_none() {
            assert_eq!(table.core.build_revision, "unknown");
            assert_eq!(table.core.revision_source, "unknown");
        }
        assert_eq!(table.core.version, env!("CARGO_PKG_VERSION"));
    }
}
