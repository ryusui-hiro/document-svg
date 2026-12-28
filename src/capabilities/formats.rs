//! The format tables: which formats each runtime reads, from a path or from
//! memory, which it writes, and what each conversion keeps or leaves out.

use super::{
    InputFormat, NATIVE_ONLY, NO_FILESYSTEM, NOT_A_TOOL, OutputFormat, Routes, Runtime, Support,
};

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
        serde_json::from_str(include_str!("../../site/assets/data/formats.json"))
            .expect("the bundled format list is valid JSON")
    }
}

/// The extensions a format list label names, without the dots, in order.
pub(super) fn label_extensions(label: &str) -> Vec<String> {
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
pub(super) fn input_formats(runtime: Runtime) -> Vec<InputFormat> {
    bytes_inputs(runtime)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn input_formats(runtime: Runtime) -> Vec<InputFormat> {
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
                        "D" => "summary only: names and counts, not the content itself",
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

pub(super) struct OutputSpec {
    id: &'static str,
    pub(super) extensions: &'static [&'static str],
    kind: &'static str,
    image: Support,
    editable: Support,
    reasons: &'static [&'static str],
}

const PICTURE_PAGES: &str =
    "by default each page is one vector picture; the source application's structure is not rebuilt";
const EDITABLE_OPTION: &str = "with the editable option, shapes, text, paragraphs and cells are rebuilt from the drawing where it allows; the rest stays a picture and the report lists it";

pub(super) fn output_specs() -> Vec<OutputSpec> {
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

pub(super) fn output_formats(runtime: Runtime) -> Vec<OutputFormat> {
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
