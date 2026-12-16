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
// Formats read from memory.

/// One format [`crate::convert_bytes`] reads from memory, with the
/// `source_format` name its report gives.
#[derive(Clone, Copy, Debug)]
pub struct BytesFormat {
    pub source_format: &'static str,
    pub extensions: &'static [&'static str],
    /// How the format is recognized when the file name does not say.
    pub detection: &'static str,
}

/// Every format [`crate::convert_bytes`] reads. The browser `sourceFormat`
/// type and `tests/fixtures/sdk-capabilities/contract.json` list the same
/// names.
pub const BYTES_FORMATS: [BytesFormat; 5] = [
    BytesFormat {
        source_format: "pdf",
        extensions: &["pdf"],
        detection: "a %PDF- header, or the .pdf extension",
    },
    BytesFormat {
        source_format: "docx",
        extensions: &["docx", "docm", "dotx", "dotm"],
        detection: "the extension, or a ZIP package with word/document.xml",
    },
    BytesFormat {
        source_format: "xlsx",
        extensions: &["xlsx", "xlsm", "xltx", "xltm", "xlam"],
        detection: "the extension, or a ZIP package with xl/workbook.xml",
    },
    BytesFormat {
        source_format: "pptx",
        extensions: &[
            "pptx", "pptm", "potx", "potm", "ppsx", "ppam", "sldx", "sldm",
        ],
        detection: "the extension, or a ZIP package with ppt/presentation.xml",
    },
    BytesFormat {
        source_format: "flat-opc",
        extensions: &["flatopc", "fopc", "flatopc.xml"],
        detection: "the extension, or an XML prefix with a Flat OPC pkg:package root",
    },
];

/// Whether [`crate::convert_bytes`] reads files with this extension (without
/// the dot, any case).
pub fn bytes_extension(extension: &str) -> bool {
    let extension = extension.trim_start_matches('.').to_ascii_lowercase();
    BYTES_FORMATS
        .iter()
        .any(|format| format.extensions.contains(&extension.as_str()))
}

// ---------------------------------------------------------------------------
// Operations.

struct OperationSpec {
    id: &'static str,
    inputs: &'static [&'static str],
    outputs: &'static [&'static str],
    /// Entry points per runtime: native, node, python, wasm, cli, mcp.
    entry: [Option<&'static str>; 6],
    temporary_files: [bool; 6],
    approximate: Option<&'static str>,
    /// Why each runtime without an entry point lacks it.
    missing: [Option<&'static str>; 6],
}

/// Operations a runtime offers only in part, with what it leaves out. The
/// status there is approximate whatever the operation's own status is.
const PARTIAL: &[(&str, Runtime, &str)] = &[
    (
        "compose_visual",
        Runtime::Wasm,
        "the browser build draws SVG and the sidecar only, with pictures from data: URIs; PNG, PDF and PPTX need docsvg compose",
    ),
    (
        "session",
        Runtime::Mcp,
        "the MCP server reads and validates sessions (a dry run of commands applies nothing); a host applies commands with the Rust crate, Node.js, the browser build or docsvg session",
    ),
    (
        "recipes",
        Runtime::Mcp,
        "the tools validate and plan as a dry run only; applying, replaying and exporting are docsvg recipe",
    ),
    (
        "work_cards",
        Runtime::Mcp,
        "the MCP server validates a card against the current documents only; generating, reviewing, signing off, drawing and running are the Rust crate or docsvg workcard",
    ),
    (
        "counterexample",
        Runtime::Mcp,
        "the MCP tool checks a specification and generates its cases in memory only; writing the dataset and overlays and replaying it are the Rust crate or docsvg counterexample",
    ),
    (
        "action_sketch",
        Runtime::Mcp,
        "the MCP tool validates a sketch, reads an edited overlay back and previews the policy input only; rendering, applying patches, resolving frames, decoding responses and replaying are the Rust crate or docsvg sketch",
    ),
    (
        "work_plan",
        Runtime::Mcp,
        "the MCP tool plans and checks against the machine only; simulating, writing G-code, resuming and reconciling runs are the Rust crate or docsvg work",
    ),
    (
        "kernel_eval",
        Runtime::Mcp,
        "the MCP tool returns the report, the comparison or the report with imported measurements without writing; report.json and pareto.svg are written by the Rust crate or docsvg kernel-eval",
    ),
    (
        "workspace",
        Runtime::Wasm,
        "the browser build applies calls, answers queries, replays and draws SVG; PNG needs docsvg workspace render --png",
    ),
];

const NATIVE_ONLY: &str = "native-only: the module is not built for wasm32, so the browser build cannot offer it; use a native runtime";
const NO_FILESYSTEM: &str =
    "the browser has no file system; read the file into memory and use convert_bytes";
const CLI_ONLY_NODE: &str = "not exposed by the Node.js binding; run the docsvg command";
const CLI_ONLY_PYTHON: &str = "not exposed by the Python binding; run the docsvg command";
const NOT_A_TOOL: &str = "not offered as an MCP tool";
const CLI_READS_FILES: &str = "the command reads files; give it a path";

fn runtime_index(runtime: Runtime) -> usize {
    match runtime {
        Runtime::Native => 0,
        Runtime::Node => 1,
        Runtime::Python => 2,
        Runtime::Wasm => 3,
        Runtime::Cli => 4,
        Runtime::Mcp => 5,
    }
}

fn operation_specs() -> Vec<OperationSpec> {
    vec![
        OperationSpec {
            id: "capabilities",
            inputs: &[],
            outputs: &["capabilities"],
            entry: [
                Some("document_svg::capabilities::capabilities"),
                Some("capabilities"),
                Some("capabilities"),
                Some("capabilities"),
                Some("docsvg capabilities --json"),
                Some("capabilities"),
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [None; 6],
        },
        OperationSpec {
            id: "convert_path",
            inputs: &["path"],
            outputs: &["svg_files", "report"],
            entry: [
                Some("document_svg::convert_path"),
                Some("convert"),
                Some("convert"),
                None,
                Some("docsvg <input> --output <directory>"),
                Some("convert_document"),
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [None, None, None, Some(NO_FILESYSTEM), None, None],
        },
        OperationSpec {
            id: "convert_bytes",
            inputs: &["bytes"],
            outputs: &["svg_pages", "text_spans", "report"],
            entry: [
                Some("document_svg::convert_bytes"),
                Some("convertBytes"),
                Some("convert_bytes"),
                Some("convert_document"),
                None,
                None,
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [
                None,
                None,
                None,
                None,
                Some(CLI_READS_FILES),
                Some("the MCP server reads files inside its roots; use convert_document"),
            ],
        },
        OperationSpec {
            id: "preview",
            inputs: &["path"],
            outputs: &["svg_pages", "report"],
            entry: [None, Some("preview"), Some("preview"), None, None, None],
            temporary_files: [false, true, true, false, false, false],
            approximate: None,
            missing: [
                Some("use convert_bytes for memory, or convert_path"),
                None,
                None,
                Some(NO_FILESYSTEM),
                Some("the command writes pages to a folder; use convert_path"),
                Some("use read_pages"),
            ],
        },
        OperationSpec {
            id: "text_spans",
            inputs: &["path", "bytes"],
            outputs: &["text_spans"],
            entry: [
                Some("document_svg::SvgPage::text_spans"),
                Some("convertBytes({ textSpans: true }) / preview({ textSpans: true })"),
                Some("convert_bytes(text_spans=True) / preview(text_spans=True)"),
                Some("convert_document (BrowserSvgPage.textSpans)"),
                None,
                Some("read_pages"),
            ],
            temporary_files: [false, true, true, false, false, true],
            approximate: Some(
                "text boxes are estimated from font size; a path preview estimates them from the SVG text",
            ),
            missing: [
                None,
                None,
                None,
                None,
                Some("docsvg prompt --mode text lists text with positions"),
                None,
            ],
        },
        OperationSpec {
            id: "reverse",
            inputs: &["path"],
            outputs: &["document_file", "report"],
            entry: [
                Some("document_svg::svg_to_document"),
                Some("reverse"),
                Some("reverse"),
                None,
                Some("docsvg reverse <svg> --output <file>"),
                None,
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "Office output places pages as pictures; editable output is rebuilt from the drawing, not the source document",
            ),
            missing: [
                None,
                None,
                None,
                Some(NATIVE_ONLY),
                None,
                Some("not offered as an MCP tool; render_svg draws PNG"),
            ],
        },
        OperationSpec {
            id: "transform",
            inputs: &["svg"],
            outputs: &["svg"],
            entry: [
                Some("document_svg::transform_svg"),
                Some("transform"),
                Some("transform"),
                Some("transform_svg"),
                Some("docsvg transform <svg> --output <file>"),
                None,
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [None, None, None, None, None, Some(NOT_A_TOOL)],
        },
        OperationSpec {
            id: "check_svg",
            inputs: &["svg"],
            outputs: &["check_report"],
            entry: [
                Some("document_svg::review::check"),
                Some("checkSvg"),
                Some("check_svg"),
                None,
                Some("docsvg check <svg> --json"),
                Some("check_svg"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "heuristic: text widths are estimated, so findings are places to look, not proof",
            ),
            missing: [None, None, None, Some(NATIVE_ONLY), None, None],
        },
        OperationSpec {
            id: "render_svg",
            inputs: &["svg"],
            outputs: &["png"],
            entry: [
                Some("document_svg::review::render_png"),
                Some("renderSvg"),
                Some("render_svg"),
                None,
                Some("docsvg check <svg> --png <file>"),
                Some("render_svg"),
            ],
            temporary_files: [true, true, true, false, true, true],
            approximate: Some(
                "an SVG that moves or plays sound is drawn as one still frame, without scripts or audio",
            ),
            missing: [None, None, None, Some(NATIVE_ONLY), None, None],
        },
        OperationSpec {
            id: "svg_similarity",
            inputs: &["svg", "path", "bytes"],
            outputs: &["similarity_report", "png"],
            entry: [
                Some("document_svg::review::similarity"),
                Some("svgSimilarity"),
                Some("svg_similarity"),
                None,
                Some("docsvg check <svg> --reference <png> --json"),
                Some("render_svg (reference)"),
            ],
            temporary_files: [true, true, true, false, true, true],
            approximate: Some(
                "pixel, structure and edge scores without a learned model; notes say when they may mislead",
            ),
            missing: [None, None, None, Some(NATIVE_ONLY), None, None],
        },
        OperationSpec {
            id: "prompt",
            inputs: &["path"],
            outputs: &["prompt_bundle", "text"],
            entry: [
                Some("document_svg::review::prompt"),
                Some("prompt"),
                Some("prompt"),
                None,
                Some("docsvg prompt <input>"),
                Some("read_pages"),
            ],
            temporary_files: [true, true, true, false, true, true],
            approximate: Some("token counts are estimates (characters / 3)"),
            missing: [None, None, None, Some(NATIVE_ONLY), None, None],
        },
        OperationSpec {
            id: "media",
            inputs: &["svg"],
            outputs: &["media_report", "png", "wav"],
            entry: [
                Some("document_svg::layers / document_svg::timeline"),
                None,
                None,
                None,
                Some("docsvg media <svg> --json"),
                Some("play_media"),
            ],
            temporary_files: [false, false, false, false, true, true],
            approximate: Some("audio is decoded without running the file's script"),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "motion",
            inputs: &["svg", "motion"],
            outputs: &["svg", "png", "lottie", "motion_report"],
            entry: [
                Some("document_svg::motion::export_svg"),
                None,
                None,
                None,
                Some("docsvg motion"),
                Some("animate_svg"),
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg motion"),
                Some("not exposed by the Python binding; run docsvg motion"),
                Some("native-only: the motion module is not built for wasm32; run docsvg motion"),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "video_read",
            inputs: &["svg", "motion", "video_read_request", "video_findings"],
            outputs: &[
                "video_metadata",
                "png",
                "wav",
                "video_read_record",
                "annotations",
            ],
            entry: [
                Some(
                    "document_svg::motion::video::VideoSource::open / metadata / read, annotate_findings",
                ),
                None,
                None,
                None,
                Some("docsvg motion read|findings"),
                Some("read_motion_video"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "frames are drawn as docsvg motion frames draws them, which follows SMIL and CSS animation as listed for the timeline and not a browser; sound is decoded from <audio> code without running the file's script, with <band> noise that is not the file's own random sequence",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "layered",
            inputs: &["layer_asset", "png", "jpeg", "svg", "path"],
            outputs: &[
                "svg",
                "png",
                "pptx",
                "docx",
                "xlsx",
                "drawio",
                "pdf",
                "layer_asset",
                "layered_report",
            ],
            entry: [
                Some("document_svg::layered::LayeredAsset / document_svg::layered::export"),
                None,
                None,
                None,
                Some("docsvg layered validate|preview|edit|extract|export|import|review|evaluate"),
                Some("layered_asset"),
            ],
            temporary_files: [true, false, false, false, true, true],
            approximate: None,
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg layered"),
                Some("not exposed by the Python binding; run docsvg layered"),
                Some("native-only: the layered module is not built for wasm32; run docsvg layered"),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "compose_visual",
            inputs: &["visual_spec"],
            outputs: &[
                "svg",
                "png",
                "pdf",
                "pptx",
                "visual_spec_sidecar",
                "compose_report",
            ],
            entry: [
                Some("document_svg::visual_spec::compose_spec_files"),
                None,
                None,
                Some("compose_visual_spec"),
                Some("docsvg compose <spec.json> --output <directory>"),
                Some("compose_visual"),
            ],
            temporary_files: [true, false, false, false, true, true],
            approximate: None,
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg compose"),
                Some("not exposed by the Python binding; run docsvg compose"),
                None,
                None,
                None,
            ],
        },
        OperationSpec {
            id: "template",
            inputs: &["template", "csv", "json", "svg"],
            outputs: &[
                "svg",
                "png",
                "pdf",
                "pptx",
                "visual_spec",
                "compose_report",
                "template_manifest",
            ],
            entry: [
                Some(
                    "document_svg::templates::render_files / document_svg::templates::check_template / document_svg::templates::extract_asset",
                ),
                None,
                None,
                None,
                Some("docsvg template render|check|extract|schema"),
                Some("render_template"),
            ],
            temporary_files: [true, false, false, false, true, true],
            approximate: None,
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg template"),
                Some("not exposed by the Python binding; run docsvg template"),
                Some(
                    "native-only: template rendering is not built for wasm32; run docsvg template",
                ),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "condition",
            inputs: &["svg", "png", "jpeg", "condition_manifest"],
            outputs: &["png", "condition_manifest", "composite_report"],
            entry: [
                Some("document_svg::condition::export / document_svg::condition::composite"),
                None,
                None,
                None,
                Some("docsvg condition export|composite"),
                Some("condition_export / condition_composite"),
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg condition"),
                Some("not exposed by the Python binding; run docsvg condition"),
                Some(
                    "native-only: the condition module is not built for wasm32; run docsvg condition",
                ),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "web_page",
            inputs: &["path", "behavior_spec"],
            outputs: &["html", "css", "svg", "web_project"],
            entry: [
                Some("document_svg::web::generate"),
                None,
                None,
                None,
                Some("docsvg web <input> --output <directory>"),
                Some("web_page"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "headings, paragraphs, columns and text widths are estimated from positions and font sizes and marked so in web.json; the layout check is a model of the CSS, not a browser",
            ),
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg web"),
                Some("not exposed by the Python binding; run docsvg web"),
                Some("native-only: the web module is not built for wasm32; run docsvg web"),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "index_document",
            inputs: &["path", "bytes"],
            outputs: &["manifest", "element_index"],
            entry: [
                Some("document_svg::sdk::index_path / document_svg::sdk::index_bytes"),
                Some("indexDocument"),
                None,
                Some("index_document"),
                Some("docsvg manifest <input> --output <directory>"),
                Some("index_document"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "text boxes are estimated from font size and marked approximate; bytes are read for PDF, OOXML and Flat OPC only",
            ),
            missing: [
                None,
                None,
                Some("not exposed by the Python binding; run docsvg manifest"),
                None,
                None,
                None,
            ],
        },
        OperationSpec {
            id: "annotations",
            inputs: &["annotations", "manifest", "element_index"],
            outputs: &[
                "validation_report",
                "resolutions",
                "hits",
                "overlay_svg",
                "reanchor_results",
                "export",
            ],
            entry: [
                Some("document_svg::sdk::resolve_all"),
                Some(
                    "resolveAnnotations / validateAnnotations / hitTest / renderAnnotationOverlay / reanchorAnnotations / exportAnnotations",
                ),
                None,
                Some(
                    "resolve_annotations / validate_annotations / hit_test / render_annotation_overlay / reanchor_annotations / export_annotations",
                ),
                Some("docsvg annotate"),
                Some(
                    "resolve_annotations / validate_annotations / hit_test / draw_annotations / reanchor_annotations",
                ),
            ],
            temporary_files: [false, false, false, false, false, true],
            approximate: None,
            missing: [
                None,
                None,
                Some("not exposed by the Python binding; run docsvg annotate"),
                None,
                None,
                None,
            ],
        },
        OperationSpec {
            id: "session",
            inputs: &["session", "command", "manifest", "element_index"],
            outputs: &[
                "session",
                "events",
                "outcomes",
                "reopen_report",
                "session_validation",
            ],
            entry: [
                Some("document_svg::sdk::session::DocumentSession"),
                Some(
                    "openSession / applySessionCommand / replaySession / reopenSession / validateSession / sessionIdentity",
                ),
                None,
                Some(
                    "open_session / apply_session_command / replay_session / reopen_session / validate_session / session_identity",
                ),
                Some("docsvg session"),
                Some("read_session / validate_session"),
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [
                None,
                None,
                Some("not exposed by the Python binding; run docsvg session"),
                None,
                None,
                None,
            ],
        },
        OperationSpec {
            id: "recipes",
            inputs: &["recipe", "manifest", "element_index", "annotations"],
            outputs: &[
                "recipe_validation",
                "recipe_run",
                "dry_run_report",
                "apply_report",
                "replay_report",
                "recipe_metrics",
            ],
            entry: [
                Some("document_svg::sdk::recipe"),
                Some(
                    "validateRecipe / planRecipe / dryRunRecipe / applyRecipe / replayRecipe / exportRecipe / recipeMetrics",
                ),
                None,
                Some(
                    "validate_recipe / plan_recipe / dry_run_recipe / apply_recipe / replay_recipe / export_recipe / recipe_metrics",
                ),
                Some("docsvg recipe"),
                Some("validate_recipe / plan_recipe"),
            ],
            temporary_files: [false, false, false, false, true, true],
            approximate: None,
            missing: [
                None,
                None,
                Some("not exposed by the Python binding; run docsvg recipe"),
                None,
                None,
                None,
            ],
        },
        OperationSpec {
            id: "workspace",
            inputs: &["workspace", "workspace_call", "workspace_queries"],
            outputs: &[
                "workspace",
                "workspace_diff",
                "measurements",
                "task_report",
                "svg",
                "png",
                "replay_report",
            ],
            entry: [
                Some(
                    "document_svg::workspace::Workspace::apply / Workspace::query / document_svg::workspace::render / replay",
                ),
                None,
                None,
                Some("workspace_apply / workspace_query / workspace_render / workspace_replay"),
                Some("docsvg workspace init|apply|query|render|replay|fork|run"),
                Some("workspace_apply / workspace_query / workspace_render"),
            ],
            temporary_files: [false, false, false, false, true, true],
            approximate: None,
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg workspace"),
                Some("not exposed by the Python binding; run docsvg workspace"),
                None,
                None,
                None,
            ],
        },
        OperationSpec {
            id: "library",
            inputs: &["path"],
            outputs: &["library_entry"],
            entry: [
                Some("document_svg::library::Library"),
                None,
                None,
                None,
                Some("docsvg library"),
                Some("library_search / convert_document"),
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "fabricate",
            inputs: &["path"],
            outputs: &[
                "fabrication_document",
                "mesh_files",
                "dxf_profile",
                "svg_preview",
            ],
            entry: [
                Some("document_svg::fabrication::fabricate"),
                None,
                None,
                None,
                Some("docsvg fabricate <svg-or-dxf> --output <directory>"),
                Some("fabricate_profile"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "closed outlines extruded into a plate with round through holes; no B-rep (STEP) solid, and the size is refused rather than guessed when the drawing declares none",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "observation_binding",
            inputs: &["binding_document", "observations", "path"],
            outputs: &[
                "binding_state",
                "overlay_svg",
                "reobserve_requests",
                "annotations",
                "reanchor_report",
                "reobserve_ledger",
            ],
            entry: [
                Some(
                    "document_svg::binding::evaluate / reanchor_bindings / reconcile / video_question / import_readings / video_requests",
                ),
                None,
                None,
                None,
                Some(
                    "docsvg binding check|evaluate|reanchor|reconcile|video-question|import-video|video-requests|schema",
                ),
                Some("evaluate_bindings"),
            ],
            temporary_files: [false, false, false, false, false, true],
            approximate: Some(
                "recorded or fake observations only: no robot, camera or reading model is connected (a video-reading model's answers are imported as inferred estimates, never read here), and re-observation requests are data that never command equipment",
            ),
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg binding"),
                Some("not exposed by the Python binding; run docsvg binding"),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "simtest",
            inputs: &["simtest_contract", "svg", "simtest_trace"],
            outputs: &["simtest_contract", "simtest_trace", "simtest_result", "svg"],
            entry: [
                Some(
                    "document_svg::simtest::bind / preflight / run / evaluate / overlay (SimAdapter, KinematicAdapter)",
                ),
                None,
                None,
                None,
                Some("docsvg simtest bind|check|run|evaluate|adapters|schema"),
                Some("simtest"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "the built-in kinematic adapter is a fake (waypoint follower, point or differential-drive kinematics) in virtual time; no virtual MCU or physics engine adapter ships",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "spatial_map",
            inputs: &["path", "spatial_spec"],
            outputs: &["spatial_manifest", "nav2_map", "keepout_mask", "zones"],
            entry: [
                Some("document_svg::spatial::build"),
                None,
                None,
                None,
                Some("docsvg spatial map <svg-or-dxf> --spec <spec.json> --output <directory>"),
                Some("spatial_map"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "regions rasterised at the given resolution by stated touch and centre rules; files follow the Nav2 map_server format but are not loaded in ROS, and no planning or robot run is made",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "work_cards",
            inputs: &[
                "work_card_spec",
                "recipe",
                "manifest",
                "element_index",
                "annotations",
                "adapter_capabilities",
                "observation",
            ],
            outputs: &[
                "work_card",
                "work_card_validation",
                "evaluation",
                "work_run",
                "svg",
                "pdf",
                "work_card_bundle",
            ],
            entry: [
                Some(
                    "document_svg::workcard::generate / validate / review / sign_off / evaluate / run / export_bundle / load_bundle",
                ),
                None,
                None,
                None,
                Some("docsvg workcard generate|validate|review|sign-off|render|load|evaluate|run"),
                Some("validate_work_card"),
            ],
            temporary_files: [false, false, false, false, true, false],
            approximate: Some(
                "robot execution is only defined as an adapter boundary; the bundled adapter is a fake that reads fixed observations, so no motion, simulator or hardware is driven or verified",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "work_plan",
            inputs: &[
                "path",
                "work_job",
                "machine_profile",
                "work_run",
                "machine_journal",
            ],
            outputs: &[
                "motion_recipe",
                "work_run",
                "work_trace",
                "svg_overlay",
                "gcode",
            ],
            entry: [
                Some(
                    "document_svg::work_ir::plan / preflight / execute / reconcile / write_gcode / SimulationAdapter",
                ),
                None,
                None,
                None,
                Some("docsvg work validate|plan|check|simulate|reconcile|gcode"),
                Some("plan_work"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "planned for a calibrated two-axis machine with a pen and a camera; simulated, not verified on hardware, and the machine plans its own motion beyond straight segments",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "counterexample",
            inputs: &["counterexample_spec", "simtest_contract", "svg"],
            outputs: &[
                "counterexample_dataset",
                "simtest_contract",
                "simtest_trace",
                "simtest_result",
                "svg",
            ],
            entry: [
                Some(
                    "document_svg::counterexample::check / generate / replay (Spec, Inputs, Dataset, ReplayReport)",
                ),
                None,
                None,
                None,
                Some("docsvg counterexample check|generate|replay|schema"),
                Some("counterexample"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "cases run only on the built-in fake kinematic adapter of simtest, in virtual time; no physics engine, robot policy or robot is connected, and unmodelled physical properties are refused or listed as omitted",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "firmware_trace",
            inputs: &[
                "fwtrace_session",
                "fwtrace_actions",
                "fwtrace_instructions",
                "fwtrace_symbols",
                "svg",
                "fwtrace_index",
            ],
            outputs: &["fwtrace_index", "fwtrace_query", "svg"],
            entry: [
                Some(
                    "document_svg::fwtrace::build_index / correlate / query / overlay (InstructionAdapter, JsonlAdapter, RenodeTextAdapter)",
                ),
                None,
                None,
                None,
                Some("docsvg trace index|query|overlay|import|adapters|schema"),
                Some("firmware_trace"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "links by time are correlations within declared clock error bounds, not causes; the Renode text adapter is unverified and no ITM/SWO, ETM or QEMU adapter ships",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "kernel_eval",
            inputs: &[
                "kernel_eval_plan",
                "svg",
                "kernel_eval_report",
                "kernel_trace",
            ],
            outputs: &["kernel_eval_report", "kernel_eval_comparison", "svg"],
            entry: [
                Some(
                    "document_svg::kernel_eval::evaluate / evaluate_with / import_trace / compare / chart (Kernel, builtin_kernels)",
                ),
                None,
                None,
                None,
                Some("docsvg kernel-eval run|import|compare|table|kernels|schema"),
                Some("kernel_eval"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "costs are deterministic counts (abstract instructions from instrumented twins, points, bytes, pixels), not CPU cycles or time; cycle, instruction and time numbers come only from imported external traces, which docsvg does not measure or verify",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "action_sketch",
            inputs: &[
                "robot_sketch",
                "robot_sketch_patch",
                "robot_sketch_recording",
                "policy_profile",
                "svg",
            ],
            outputs: &["robot_sketch", "robot_sketch_patch", "svg", "png", "json"],
            entry: [
                Some(
                    "document_svg::action_sketch::validate / apply_patch / render / policy_raster / import_svg / project / resolve_physical / replay (RobotSketch, SketchPatch, PolicyAdapter, FrameResolutionAdapter)",
                ),
                None,
                None,
                None,
                Some(
                    "docsvg sketch validate|render|import|patch|project|resolve|encode|decode|replay|metrics|profile|schema",
                ),
                Some("validate_action_sketch"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "policies are recorded responses and a fake adapter only, and the official Action-Sketcher answer format is mapped as described in its paper and code, not verified against a run of the model; physical frames come only from a supplied plane, pinhole-and-depth or drawing calibration, and no grasp pose or robot command is produced",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "grounded_answer",
            inputs: &["grounded_answer", "manifest", "element_index"],
            outputs: &["grounding_report", "grounded_answer", "annotations"],
            entry: [
                Some(
                    "document_svg::sdk::grounding::verify / verify_value / kept_answer / evidence_annotations (GroundedAnswer, GroundingReport)",
                ),
                None,
                None,
                None,
                Some("docsvg annotate verify-answer|answer-schema"),
                Some("verify_answer"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "checks that each cited quote, element and box exists where cited in this revision and that the claim's numbers are in the cited text, by string and number comparison only; supported does not mean the claim is true, and cited boxes are compared with text boxes estimated from font sizes",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "annotation_compare",
            inputs: &[
                "annotations",
                "grounded_answer",
                "manifest",
                "element_index",
                "session",
            ],
            outputs: &[
                "comparison_report",
                "annotations",
                "commands",
                "overlay_svg",
            ],
            entry: [
                Some(
                    "document_svg::sdk::compare::compare / review_set / review_commands / overlay (ComparisonReport)",
                ),
                None,
                None,
                None,
                Some("docsvg annotate compare"),
                Some("compare_annotations"),
            ],
            temporary_files: [false, false, false, false, false, true],
            approximate: Some(
                "matches by text range overlap, the same elements or box overlap at given thresholds and compares labels, values and comments as strings and numbers; agree means the inputs say the same thing at the same place, not that it is right, and text boxes are estimated from font sizes",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "meeting_remarks",
            inputs: &[
                "meeting_remarks",
                "png",
                "jpeg",
                "video_read_record",
                "manifest",
                "element_index",
                "session",
            ],
            outputs: &[
                "meeting_remarks_report",
                "annotations",
                "commands",
                "overlay_svg",
            ],
            entry: [
                Some(
                    "document_svg::sdk::remarks::import_remarks / page_images / merge_into / review_commands (ImportReport)",
                ),
                None,
                None,
                None,
                Some("docsvg annotate import-remarks"),
                None,
            ],
            temporary_files: [true, false, false, false, true, false],
            approximate: Some(
                "the page is decided by comparing the frames given with each page's drawing (structure and edge similarity after cutting the frame to what differs from its corner colour) at given thresholds, and the place by finding the quote; neither tells whether the model heard the remark right, and no recording is decoded: the caller gives the frames",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                Some(NOT_A_TOOL),
            ],
        },
        OperationSpec {
            id: "compose_deck",
            inputs: &["deck", "json", "csv", "visual_spec", "svg"],
            outputs: &[
                "svg",
                "png",
                "pdf",
                "pptx",
                "visual_spec",
                "visual_spec_sidecar",
                "deck_report",
            ],
            entry: [
                Some(
                    "document_svg::deck::compose_deck / check_page / page_request / extract_style (DeckReport)",
                ),
                None,
                None,
                None,
                Some("docsvg compose deck"),
                None,
            ],
            temporary_files: [true, false, false, false, true, false],
            approximate: Some(
                "the checks measure the layout (overlaps, margins, alignment, text drawn with the installed fonts) and find numbers typed into text; they do not judge whether a statement is true, and numbers spelled out in words are not found",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                Some(
                    "not offered as an MCP tool: the deck asks a model through the app's SpecProvider; an agent checks one page with docsvg compose deck --page ID --check FILE",
                ),
            ],
        },
    ]
}

fn operations(runtime: Runtime) -> Vec<Operation> {
    let index = runtime_index(runtime);
    operation_specs()
        .into_iter()
        .map(|spec| {
            let entry = spec.entry[index];
            let alternatives = Runtime::ALL
                .into_iter()
                .filter(|other| *other != runtime && spec.entry[runtime_index(*other)].is_some())
                .collect();
            let access = match (entry, runtime) {
                (None, _) => Access::None,
                (Some(_), Runtime::Cli) => Access::Command,
                (Some(_), Runtime::Mcp) => Access::Tool,
                (Some(_), _) => Access::Direct,
            };
            let partial = PARTIAL
                .iter()
                .find(|(id, only, _)| *id == spec.id && *only == runtime)
                .map(|(_, _, reason)| *reason);
            let (status, reason) = match entry {
                None => (Support::Unsupported, spec.missing[index]),
                Some(_) if partial.is_some() => (Support::Approximate, partial),
                Some(_) => match spec.approximate {
                    Some(reason) => (Support::Approximate, Some(reason)),
                    None => (Support::Supported, None),
                },
            };
            Operation {
                id: spec.id,
                status,
                access,
                entry_point: entry.map(str::to_string),
                inputs: spec.inputs.to_vec(),
                outputs: spec.outputs.to_vec(),
                temporary_files: entry.is_some() && spec.temporary_files[index],
                reason,
                alternatives,
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Input formats.

#[cfg(not(target_arch = "wasm32"))]
mod catalog {
    use serde::Deserialize;

    #[derive(Deserialize)]
    pub struct Catalog {
        pub categories: Vec<Category>,
    }

    #[derive(Deserialize)]
    pub struct Category {
        pub id: String,
        pub items: Vec<Item>,
    }

    #[derive(Deserialize)]
    pub struct Item {
        pub ext: String,
        pub forward: Option<String>,
    }

    pub fn load() -> Catalog {
        serde_json::from_str(include_str!("../site/assets/data/formats.json"))
            .expect("the bundled format list is valid JSON")
    }
}

/// The extensions a format list label names, without the dots, in order.
fn label_extensions(label: &str) -> Vec<String> {
    let mut extensions = Vec::new();
    for word in label.split(|c: char| c.is_whitespace() || c == '/' || c == ',') {
        let word = word.trim_matches(|c: char| c == '(' || c == ')' || c == '*');
        if let Some(extension) = word.strip_prefix('.') {
            let extension = extension.trim_end_matches('.').to_ascii_lowercase();
            if !extension.is_empty()
                && extension
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
                && !extensions.contains(&extension)
            {
                extensions.push(extension);
            }
        }
    }
    extensions
}

const NO_SEMANTICS: &str = "SVG pages keep appearance and text, not the source application's structure such as paragraphs, cells, formulas or layers";
const BYTES_TEXT: &str =
    "text boxes come from the converter's text runs; widths are estimated from font size";
const PATH_TEXT: &str = "text positions of path conversions are read back from the SVG text and have not been checked for this format";
const TRACED: &str = "traced from pixels: there is no text layer and no OCR";
const OUTLINED_PDF: &str =
    "outline_embedded_pdf_text turns PDF text into outlines, which removes it from the text layer";

/// The entry of a format [`crate::convert_bytes`] reads, with the same id in
/// every runtime: its `source_format` name.
fn bytes_input(format: &BytesFormat, path: Support, bytes: Support) -> InputFormat {
    let mut reasons = vec![BYTES_TEXT.to_string(), NO_SEMANTICS.to_string()];
    if format.source_format == "pdf" {
        reasons.push(OUTLINED_PDF.to_string());
    }
    if path == Support::Unsupported {
        reasons.push(NO_FILESYSTEM.to_string());
    }
    if bytes == Support::Unsupported {
        reasons.push(
            "this runtime reads files by path only; the native, Node.js, Python and browser APIs also read it from memory"
                .to_string(),
        );
    }
    let text_positions = if bytes == Support::Supported {
        Support::Approximate
    } else {
        Support::Unverified
    };
    InputFormat {
        id: format.source_format.to_string(),
        label: format
            .extensions
            .iter()
            .map(|extension| format!(".{extension}"))
            .collect::<Vec<_>>()
            .join(" "),
        extensions: format
            .extensions
            .iter()
            .map(|extension| extension.to_string())
            .collect(),
        category: "office".into(),
        tier: Some("A".into()),
        routes: Routes { path, bytes },
        convertible: Support::Supported,
        text_positions,
        semantic_info: Support::Unsupported,
        reasons,
    }
}

fn bytes_inputs(runtime: Runtime) -> Vec<InputFormat> {
    let path = if runtime == Runtime::Wasm {
        Support::Unsupported
    } else {
        Support::Supported
    };
    let bytes = if matches!(runtime, Runtime::Cli | Runtime::Mcp) {
        Support::Unsupported
    } else {
        Support::Supported
    };
    BYTES_FORMATS
        .iter()
        .map(|format| bytes_input(format, path, bytes))
        .collect()
}

#[cfg(target_arch = "wasm32")]
fn input_formats(runtime: Runtime) -> Vec<InputFormat> {
    bytes_inputs(runtime)
}

#[cfg(not(target_arch = "wasm32"))]
fn input_formats(runtime: Runtime) -> Vec<InputFormat> {
    let mut formats = bytes_inputs(runtime);
    if runtime == Runtime::Wasm {
        // The browser reads nothing else.
        return formats;
    }
    let mut seen = std::collections::BTreeMap::<String, usize>::new();
    for category in catalog::load().categories {
        for item in category.items {
            let Some(tier) = item.forward.clone() else {
                continue;
            };
            let extensions = label_extensions(&item.ext);
            // Formats read from memory are listed once, above, by their
            // source_format name.
            if !extensions.is_empty()
                && extensions
                    .iter()
                    .all(|extension| bytes_extension(extension))
            {
                continue;
            }
            let first = extensions
                .first()
                .cloned()
                .unwrap_or_else(|| item.ext.to_ascii_lowercase());
            let mut id = format!("{}:{first}", category.id);
            let count = seen.entry(id.clone()).or_insert(0);
            *count += 1;
            if *count > 1 {
                id = format!("{id}-{count}");
            }
            let mut reasons: Vec<String> = Vec::new();
            let traced = tier.starts_with('B');
            let convertible = if tier.starts_with('A') && !tier.contains('(') {
                Support::Supported
            } else {
                reasons.push(
                    match tier.as_str() {
                        t if t.starts_with('B') => {
                            "traced from pixels: shapes are close, not exact"
                        }
                        t if t.starts_with('C') => {
                            "rebuilt from a simpler structure, so layout is approximate"
                        }
                        _ => "only part of the format is read; see docsvg formats --details",
                    }
                    .into(),
                );
                Support::Approximate
            };
            let text_positions = if traced {
                reasons.push(TRACED.into());
                Support::Unsupported
            } else {
                reasons.push(PATH_TEXT.into());
                Support::Unverified
            };
            let semantic_info = if category.id == "diagrams"
                && extensions.iter().any(|extension| extension == "drawio")
            {
                reasons.push(
                    "embed_drawio_source keeps the diagram source in each SVG, so reverse restores editable shapes"
                        .into(),
                );
                Support::Optional
            } else {
                reasons.push(NO_SEMANTICS.into());
                Support::Unsupported
            };
            reasons.push(
                "convert_bytes reads only PDF, OOXML and Flat OPC; this format needs a path".into(),
            );
            formats.push(InputFormat {
                id,
                label: item.ext,
                extensions,
                category: category.id.clone(),
                tier: Some(tier),
                routes: Routes {
                    path: Support::Supported,
                    bytes: Support::Unsupported,
                },
                convertible,
                text_positions,
                semantic_info,
                reasons,
            });
        }
    }
    formats
}

// ---------------------------------------------------------------------------
// Output formats.

struct OutputSpec {
    id: &'static str,
    extensions: &'static [&'static str],
    kind: &'static str,
    image: Support,
    editable: Support,
    reasons: &'static [&'static str],
}

const PICTURE_PAGES: &str =
    "by default each page is one vector picture; the source application's structure is not rebuilt";
const EDITABLE_OPTION: &str = "with the editable option, shapes, text, paragraphs and cells are rebuilt from the drawing where it allows; the rest stays a picture and the report lists it";

fn output_specs() -> Vec<OutputSpec> {
    use Support::{Approximate, Optional, Supported, Unsupported};
    vec![
        OutputSpec {
            id: "pptx",
            extensions: &[
                "pptx", "pptm", "potx", "potm", "ppsx", "ppam", "sldx", "sldm",
            ],
            kind: "office_document",
            image: Supported,
            editable: Optional,
            reasons: &[PICTURE_PAGES, EDITABLE_OPTION],
        },
        OutputSpec {
            id: "docx",
            extensions: &["docx", "docm", "dotx", "dotm"],
            kind: "office_document",
            image: Supported,
            editable: Optional,
            reasons: &[PICTURE_PAGES, EDITABLE_OPTION],
        },
        OutputSpec {
            id: "xlsx",
            extensions: &["xlsx", "xlsm", "xltx", "xltm", "xlam"],
            kind: "office_document",
            image: Supported,
            editable: Optional,
            reasons: &[PICTURE_PAGES, EDITABLE_OPTION],
        },
        OutputSpec {
            id: "drawio",
            extensions: &["drawio", "dio"],
            kind: "diagram",
            image: Supported,
            editable: Optional,
            reasons: &[
                "an SVG that carries its diagram source (embed_drawio_source) is restored as editable shapes; one that does not becomes a picture in a diagram",
                EDITABLE_OPTION,
            ],
        },
        OutputSpec {
            id: "pdf",
            extensions: &["pdf"],
            kind: "vector_drawing",
            image: Unsupported,
            editable: Unsupported,
            reasons: &[
                "pages are drawn as PDF vector content, not as pictures or editable objects",
            ],
        },
        OutputSpec {
            id: "png",
            extensions: &["png"],
            kind: "raster_image",
            image: Supported,
            editable: Unsupported,
            reasons: &[],
        },
        OutputSpec {
            id: "webp",
            extensions: &["webp"],
            kind: "raster_image",
            image: Supported,
            editable: Unsupported,
            reasons: &[],
        },
        OutputSpec {
            id: "dxf",
            extensions: &["dxf"],
            kind: "cad_geometry",
            image: Unsupported,
            editable: Approximate,
            reasons: &[
                "geometry is rebuilt from SVG paths; CAD layers, blocks and dimensions are not reconstructed",
            ],
        },
        OutputSpec {
            id: "step",
            extensions: &["step", "stp", "p21", "stpnc"],
            kind: "cad_geometry",
            image: Unsupported,
            editable: Approximate,
            reasons: &[
                "geometry is rebuilt from SVG paths; solids and features are not reconstructed",
            ],
        },
        OutputSpec {
            id: "iges",
            extensions: &["iges", "igs"],
            kind: "cad_geometry",
            image: Unsupported,
            editable: Approximate,
            reasons: &["geometry is rebuilt from SVG paths"],
        },
        OutputSpec {
            id: "gcode",
            extensions: &["gcode", "nc", "ngc", "tap", "gco", "cnc"],
            kind: "cad_geometry",
            image: Unsupported,
            editable: Approximate,
            reasons: &["tool paths follow SVG outlines; machine settings are defaults"],
        },
        OutputSpec {
            id: "gerber",
            extensions: &[
                "gbr", "gerber", "gtl", "gbl", "gts", "gbs", "gto", "gbo", "gko", "gm1", "gm2",
                "art", "pho",
            ],
            kind: "cad_geometry",
            image: Unsupported,
            editable: Approximate,
            reasons: &["one layer of outlines; board stack-up is not reconstructed"],
        },
        OutputSpec {
            id: "hpgl",
            extensions: &["plt", "hpgl", "hpg", "gl2", "prn"],
            kind: "cad_geometry",
            image: Unsupported,
            editable: Approximate,
            reasons: &["pen paths follow SVG outlines"],
        },
        OutputSpec {
            id: "excellon",
            extensions: &["drl", "drd", "xln", "exc"],
            kind: "cad_geometry",
            image: Unsupported,
            editable: Approximate,
            reasons: &["drill hits are read from circles"],
        },
        OutputSpec {
            id: "mesh",
            extensions: &["stl", "obj", "ply", "3mf"],
            kind: "mesh",
            image: Unsupported,
            editable: Approximate,
            reasons: &["2.5D: outlines are extruded, not modelled"],
        },
        OutputSpec {
            id: "simulation_mesh",
            extensions: &["msh", "vtk", "vtu"],
            kind: "mesh",
            image: Unsupported,
            editable: Approximate,
            reasons: &["a planar mesh is built from the outlines"],
        },
        OutputSpec {
            id: "diagram_text",
            extensions: &[
                "dot", "gv", "mmd", "mermaid", "puml", "plantuml", "pu", "wsd",
            ],
            kind: "diagram",
            image: Unsupported,
            editable: Approximate,
            reasons: &["nodes and edges are inferred from the drawing"],
        },
        OutputSpec {
            id: "data",
            extensions: &[
                "md",
                "markdown",
                "mdown",
                "mkd",
                "mdx",
                "txt",
                "csv",
                "tsv",
                "tab",
                "chart",
                "chart.json",
                "tex",
                "latex",
                "ltx",
                "html",
                "htm",
            ],
            kind: "data",
            image: Unsupported,
            editable: Unsupported,
            reasons: &["text, tables and charts are inferred from the drawing; check the result"],
        },
        OutputSpec {
            id: "code",
            extensions: &["jsx", "tsx", "vue", "svelte", "path", "icon", "datauri"],
            kind: "code",
            image: Unsupported,
            editable: Unsupported,
            reasons: &["the SVG is wrapped as a component, path data or a data URI"],
        },
    ]
}

fn output_formats(runtime: Runtime) -> Vec<OutputFormat> {
    let mut outputs = vec![OutputFormat {
        id: "svg",
        extensions: vec!["svg", "svgz"],
        operation: "convert",
        kind: "vector_drawing",
        status: Support::Supported,
        output_as_image: Support::Unsupported,
        output_as_editable_shapes: Support::Unsupported,
        reasons: vec![
            "one self-contained SVG per page; text stays text unless outlined",
            "svgz is written by convert_path and the command only",
        ],
    }];
    for spec in output_specs() {
        let (status, extra) = match runtime {
            Runtime::Wasm => (Support::Unsupported, Some(NATIVE_ONLY)),
            Runtime::Mcp if spec.id == "png" => (Support::Supported, None),
            Runtime::Mcp => (Support::Unsupported, Some(NOT_A_TOOL)),
            _ => (Support::Supported, None),
        };
        let mut reasons = spec.reasons.to_vec();
        if let Some(extra) = extra {
            reasons.push(extra);
        }
        outputs.push(OutputFormat {
            id: spec.id,
            extensions: spec.extensions.to_vec(),
            operation: if runtime == Runtime::Mcp && spec.id == "png" {
                "render_svg"
            } else {
                "reverse"
            },
            kind: spec.kind,
            status,
            output_as_image: spec.image,
            output_as_editable_shapes: spec.editable,
            reasons,
        });
    }
    outputs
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
