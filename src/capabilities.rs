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

mod operations;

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
