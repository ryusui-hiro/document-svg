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

mod errors;
mod formats;
mod limits;
mod operations;

use errors::error_codes;
pub use errors::{ERROR_CODES, error_code_of_message};
pub use formats::{BYTES_FORMATS, BytesFormat, bytes_extension};
use formats::{input_formats, output_formats};
#[cfg(test)]
use formats::{label_extensions, output_specs};
use limits::limits;
pub use limits::{PREVIEW_MAX_SVG_BYTES, PREVIEW_MAX_TOTAL_SVG_BYTES, browser};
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
    /// Fidelity tier from the format list: A drawn, B traced, C rebuilt, D summary only.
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

/// The catalog describes the default build. Keep stable identifiers and
/// fidelity tiers even when the reader is absent, but do not suggest trying
/// a path for a format this binary can only detect.
fn build_input_formats(runtime: Runtime) -> Vec<InputFormat> {
    let mut formats = input_formats(runtime);
    for format in &mut formats {
        let missing = match format.id.as_str() {
            "office:eml" | "office:emlx" | "office:mbox" | "office:mht"
                if !cfg!(feature = "mail") =>
            {
                "mail"
            }
            "raster:dcm" | "raster:sr.dcm" | "raster:dicomdir" if !cfg!(feature = "dicom") => {
                "dicom"
            }
            "cad:las" | "cad:e57" if !cfg!(feature = "pointcloud") => "pointcloud",
            "data:sqlite" | "data:gpkg" if !cfg!(feature = "sqlite") => "sqlite",
            _ => continue,
        };
        format.routes.path = Support::Unsupported;
        format.convertible = Support::Unsupported;
        format.text_positions = Support::Unsupported;
        format.reasons = vec![format!(
            "this build detects the format but cannot convert it; rebuild document-svg with the `{missing}` feature (--features {missing})"
        )];
    }
    formats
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
        input_formats: build_input_formats(runtime),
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
            "The browser build reads PDF, OOXML and Flat OPC from memory only; every other format, and the check, render, similarity, prompt, reverse, media, motion, layered asset, template, web page, library, simulation test, firmware trace, kernel evaluation and robot log operations, need a native runtime.",
        ),
        Runtime::Node | Runtime::Python => notes.push(
            "preview converts by path into a private temporary folder and reads the pages back; convert_bytes keeps PDF, OOXML and Flat OPC in memory and refuses other formats instead of writing them to disk.",
        ),
        _ => {}
    }
    notes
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
            "robotlog",
            "failure_hypotheses",
            "demonstration_drafts",
            "defect_scouting",
            "motion_fit",
            "labelled_images",
            "redraw_missing_lines",
            "map_update",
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
    fn path_formats_with_and_without_the_optional_readers() {
        for runtime in Runtime::ALL {
            let table = capabilities(runtime);
            for (feature, enabled, ids) in [
                (
                    "mail",
                    cfg!(feature = "mail"),
                    &["office:eml", "office:emlx", "office:mbox", "office:mht"][..],
                ),
                (
                    "dicom",
                    cfg!(feature = "dicom"),
                    &["raster:dcm", "raster:sr.dcm", "raster:dicomdir"][..],
                ),
                (
                    "pointcloud",
                    cfg!(feature = "pointcloud"),
                    &["cad:las", "cad:e57"][..],
                ),
                (
                    "sqlite",
                    cfg!(feature = "sqlite"),
                    &["data:sqlite", "data:gpkg"][..],
                ),
            ] {
                for &id in ids {
                    let row = table.input_formats.iter().find(|f| f.id == id);
                    if runtime == Runtime::Wasm {
                        assert!(row.is_none(), "{id}");
                        continue;
                    }
                    let row = row.unwrap_or_else(|| panic!("{runtime:?} {id}"));
                    let expected = if enabled {
                        Support::Supported
                    } else {
                        Support::Unsupported
                    };
                    assert_eq!(row.routes.path, expected, "{runtime:?} {id}");
                    assert_eq!(row.routes.bytes, Support::Unsupported, "{id}");
                    assert_eq!(row.convertible, expected, "{id}");
                    if !enabled {
                        assert_eq!(row.text_positions, Support::Unsupported, "{id}");
                        assert_eq!(row.semantic_info, Support::Unsupported, "{id}");
                        assert!(
                            row.reasons
                                .iter()
                                .any(|s| s.contains(&format!("--features {feature}"))),
                            "{id}: {:?}",
                            row.reasons
                        );
                    }
                }
            }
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
