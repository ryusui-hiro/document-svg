//! Package SVG pages as vector images in PPTX, DOCX, XLSX or draw.io files.
//!
//! By default this preserves the rendered SVG, not the source document's
//! semantic structure. A draw.io output built from SVG pages that still carry
//! their diagram source in the `content` attribute draw.io writes is restored
//! as the editable diagrams they came from.
//!
//! With [`ReverseOptions::editable`] the PPTX, DOCX, XLSX and draw.io writers
//! rebuild what they can as objects the target application edits: shapes,
//! text boxes, paragraphs, cells and pictures. What they cannot rebuild stays a
//! picture, and the report counts both, because the result is a reconstruction
//! from the drawing, not the document the drawing was made from.

mod docx;
mod drawingml;
mod drawio_shapes;
mod pptx;
pub(crate) mod scene;
mod table;
mod xlsx;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::{Display, Formatter};
use std::fs;
use std::io::{BufWriter, Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static SYSTEM_FONTDB: OnceLock<resvg::usvg::fontdb::Database> = OnceLock::new();

use base64::Engine;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use image_webp::WebPEncoder;
use lopdf::{Document, Object, Stream, dictionary};
use quick_xml::Reader;
use quick_xml::events::Event;
use serde::Serialize;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::convert::read_limited_file;
use crate::error::{Error, Result};
use crate::ooxml::{attribute, decode_xml_reference, local_name};

const EMU_PER_POINT: f64 = 12_700.0;
const FALLBACK_DPI: f64 = 96.0;
const MAX_FALLBACK_DIMENSION: f64 = 4_096.0;
const MAX_FALLBACK_PIXELS: f64 = 16_777_216.0;
const MAX_NESTED_SVG_DEPTH: usize = 4;
/// Elements nested deeper than this are refused before any parser recurses
/// into them: a renderer that walks the tree recursively would otherwise run
/// out of stack on a hostile file, which aborts the process.
const MAX_SVG_ELEMENT_DEPTH: usize = 256;
/// PowerPoint's slide size limits, 1 to 56 inches.
const PPTX_MIN_PAGE_POINTS: f64 = 72.0;
const PPTX_MAX_PAGE_POINTS: f64 = 4_032.0;
/// Word's largest page, 22 inches.
const DOCX_MAX_PAGE_POINTS: f64 = 1_584.0;
const MAX_RESIDENT_FALLBACK_PNG_BYTES: usize = 8 * 1024 * 1024;
const GENERIC_REVERSE_WARNING: &str =
    "SVG pages are embedded as vector images; original document semantics are not reconstructed";
const MARKDOWN_REVERSE_WARNING: &str =
    "SVG table grid lines and cell text were extracted into a Markdown table";
const PATH_DATA_REVERSE_WARNING: &str =
    "SVG path commands were extracted as raw path data; styling and non-path elements are omitted";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReverseFormat {
    Pptx,
    Docx,
    Xlsx,
    Pdf,
    Drawio,
    Dxf,
    Dot,
    Mermaid,
    Markdown,
    Csv,
    Tex,
    Jsx,
    Tsx,
    Vue,
    DataUri,
    Png,
    Gcode,
    Gerber,
    Hpgl,
    Excellon,
    Stl,
    Obj,
    Ply,
    Step,
    Gmsh,
    Vtk,
    ThreeMf,
    Iges,
    Svelte,
    PathData,
    Html,
    Webp,
}

impl ReverseFormat {
    pub(crate) fn detect(path: &Path) -> Result<Self> {
        let filename = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if filename.ends_with(".chart.json") {
            return Ok(Self::Csv);
        }
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .ok_or_else(|| Error::InvalidInput("output has no file extension".into()))?;
        match extension.as_str() {
            "pptx" | "pptm" | "potx" | "potm" | "ppsx" | "ppam" | "sldx" | "sldm" => Ok(Self::Pptx),
            "docx" | "docm" | "dotx" | "dotm" => Ok(Self::Docx),
            "xlsx" | "xlsm" | "xltx" | "xltm" | "xlam" => Ok(Self::Xlsx),
            "drawio" | "dio" => Ok(Self::Drawio),
            "dxf" => Ok(Self::Dxf),
            "gcode" | "nc" | "ngc" | "tap" | "gco" | "cnc" => Ok(Self::Gcode),
            "gbr" | "gerber" | "gtl" | "gbl" | "gts" | "gbs" | "gto" | "gbo" | "gko" | "gm1"
            | "gm2" | "art" | "pho" => Ok(Self::Gerber),
            "plt" | "hpgl" | "hpg" | "gl2" | "prn" => Ok(Self::Hpgl),
            "drl" | "drd" | "xln" | "exc" => Ok(Self::Excellon),
            "stl" => Ok(Self::Stl),
            "obj" => Ok(Self::Obj),
            "ply" => Ok(Self::Ply),
            "3mf" => Ok(Self::ThreeMf),
            "step" | "stp" | "p21" | "stpnc" => Ok(Self::Step),
            "iges" | "igs" => Ok(Self::Iges),
            "msh" => Ok(Self::Gmsh),
            "vtk" | "vtu" => Ok(Self::Vtk),
            "dot" | "gv" => Ok(Self::Dot),
            "mmd" | "mermaid" | "puml" | "plantuml" | "pu" | "wsd" => Ok(Self::Mermaid),
            "md" | "markdown" | "mdown" | "mkd" | "mdx" | "txt" => Ok(Self::Markdown),
            "csv" | "tsv" | "tab" | "chart" => Ok(Self::Csv),
            "tex" | "latex" | "ltx" => Ok(Self::Tex),
            "jsx" => Ok(Self::Jsx),
            "tsx" => Ok(Self::Tsx),
            "vue" => Ok(Self::Vue),
            "svelte" => Ok(Self::Svelte),
            "path" | "icon" => Ok(Self::PathData),
            "datauri" => Ok(Self::DataUri),
            "png" => Ok(Self::Png),
            "pdf" => Ok(Self::Pdf),
            "html" | "htm" => Ok(Self::Html),
            "webp" => Ok(Self::Webp),
            _ => Err(Error::Unsupported(format!(
                "output extension .{extension}; expected PPTX, DOCX, XLSX, PDF, DRAWIO, DXF, GCODE, GERBER, HPGL, EXCELLON, STL, OBJ, PLY, 3MF, STEP, IGES, MSH, VTK, DOT, MERMAID, MD, CSV, TEX, JSX, TSX, VUE, SVELTE, PATH/ICON, DATAURI, PNG, HTML, or WEBP"
            ))),
        }
    }

    /// Whether the output embeds each page as a picture that a viewer without
    /// SVG support still has to be able to show.
    const fn needs_raster_fallback(self) -> bool {
        matches!(
            self,
            Self::Pptx | Self::Docx | Self::Xlsx | Self::Pdf | Self::Png | Self::Webp
        )
    }

    /// Keep this match exhaustive so new output formats must choose a page policy.
    const fn requires_single_page(self) -> bool {
        match self {
            Self::Pptx
            | Self::Docx
            | Self::Xlsx
            | Self::Pdf
            | Self::Drawio
            | Self::Markdown
            | Self::PathData
            | Self::Html => false,
            Self::Dxf
            | Self::Dot
            | Self::Mermaid
            | Self::Csv
            | Self::Tex
            | Self::Png
            | Self::Webp
            | Self::Gcode
            | Self::Gerber
            | Self::Hpgl
            | Self::Excellon
            | Self::Stl
            | Self::Obj
            | Self::Ply
            | Self::ThreeMf
            | Self::Step
            | Self::Iges
            | Self::Gmsh
            | Self::Vtk
            | Self::Jsx
            | Self::Tsx
            | Self::Vue
            | Self::Svelte
            | Self::DataUri => true,
        }
    }
}

impl Display for ReverseFormat {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Pptx => "PPTX",
            Self::Docx => "DOCX",
            Self::Xlsx => "XLSX",
            Self::Pdf => "PDF",
            Self::Drawio => "DRAWIO",
            Self::Dxf => "DXF",
            Self::Dot => "DOT",
            Self::Mermaid => "MERMAID",
            Self::Markdown => "MARKDOWN",
            Self::Csv => "CSV",
            Self::Tex => "TEX",
            Self::Jsx => "JSX",
            Self::Tsx => "TSX",
            Self::Vue => "VUE",
            Self::DataUri => "DATAURI",
            Self::Png => "PNG",
            Self::Gcode => "GCODE",
            Self::Gerber => "GERBER",
            Self::Hpgl => "HPGL",
            Self::Excellon => "EXCELLON",
            Self::Stl => "STL",
            Self::Obj => "OBJ",
            Self::Ply => "PLY",
            Self::Step => "STEP",
            Self::Gmsh => "GMSH",
            Self::Vtk => "VTK",
            Self::ThreeMf => "3MF",
            Self::Iges => "IGES",
            Self::Svelte => "SVELTE",
            Self::PathData => "PATH",
            Self::Html => "HTML",
            Self::Webp => "WEBP",
        })
    }
}

#[derive(Clone, Debug)]
pub struct ReverseOptions {
    pub max_input_bytes: u64,
    pub max_pages: usize,
    /// Rebuild PPTX, DOCX, XLSX and draw.io output as objects the target
    /// application edits — shapes, text boxes, paragraphs, cells — instead of
    /// one picture per page. Elements that cannot be rebuilt stay pictures;
    /// [`ReverseReport::editable`] counts both. Other output formats refuse it.
    pub editable: bool,
}

impl Default for ReverseOptions {
    fn default() -> Self {
        Self {
            max_input_bytes: 512 * 1024 * 1024,
            max_pages: 10_000,
            editable: false,
        }
    }
}

/// What an editable reconstruction rebuilt and what stayed a picture.
#[derive(Clone, Debug, Default, Serialize)]
pub struct EditableSummary {
    /// Pages rebuilt as editable objects.
    pub pages_rebuilt: usize,
    /// Pages kept whole as one picture, with nothing on them editable.
    pub pages_kept_as_pictures: usize,
    pub shapes: usize,
    pub connectors: usize,
    pub text_boxes: usize,
    pub paragraphs: usize,
    pub cells: usize,
    /// Native tables, rebuilt from rectangles that tile a grid; their cells
    /// are counted in `cells`.
    pub tables: usize,
    pub images: usize,
    pub groups: usize,
    /// Single elements kept as pictures inside otherwise rebuilt pages.
    pub element_pictures: usize,
    /// Pages whose lines, fills and other vector art stayed one picture
    /// behind their editable text, as Word output keeps them.
    pub background_pictures: usize,
    /// The pages, numbered from 1, on which something stayed a picture: the
    /// whole page, an element of it, or the vector art behind its text. Every
    /// other rebuilt page is editable throughout.
    pub pages_with_pictures: Vec<usize>,
    /// Why elements or pages stayed pictures, with how many each time.
    pub picture_reasons: BTreeMap<String, usize>,
    /// Approximations and skipped content, with how many each time.
    pub approximations: BTreeMap<String, usize>,
}

impl EditableSummary {
    /// Everything counted so far that stayed a picture.
    pub(crate) fn pictures(&self) -> usize {
        self.element_pictures + self.pages_kept_as_pictures + self.background_pictures
    }

    /// Records page `number` as holding pictures if anything became one
    /// since `before`, which `pictures` gave when the page was started.
    pub(crate) fn mark_page(&mut self, number: usize, before: usize) {
        if self.pictures() > before && !self.pages_with_pictures.contains(&number) {
            self.pages_with_pictures.push(number);
        }
    }

    pub(crate) fn add_scene_notes(&mut self, scene: &scene::Scene) {
        for (reason, count) in &scene.picture_reasons {
            *self
                .picture_reasons
                .entry((*reason).to_owned())
                .or_default() += count;
        }
        for (note, count) in &scene.notes {
            *self.approximations.entry((*note).to_owned()).or_default() += count;
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ReverseReport {
    pub converter: &'static str,
    pub version: &'static str,
    pub source: String,
    pub output: String,
    pub output_format: ReverseFormat,
    pub page_count: usize,
    pub input_bytes: u64,
    pub warnings: Vec<String>,
    /// Present only for an editable reconstruction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editable: Option<EditableSummary>,
}

#[derive(Debug)]
struct SvgPage {
    bytes: Vec<u8>,
    fallback_png: Vec<u8>,
    fallback_png_spool: Option<tempfile::NamedTempFile>,
    fallback_webp: Vec<u8>,
    width_points: f64,
    height_points: f64,
    /// The `<diagram>` elements of the draw.io source this page was exported
    /// from, when the SVG still carries it.
    diagrams: Vec<String>,
}

impl SvgPage {
    fn fallback_png_bytes(&self) -> Result<Cow<'_, [u8]>> {
        match &self.fallback_png_spool {
            Some(file) => Ok(Cow::Owned(fs::read(file.path())?)),
            None => Ok(Cow::Borrowed(&self.fallback_png)),
        }
    }
}

fn store_fallback_png(
    mut png: Vec<u8>,
    format: ReverseFormat,
    resident_bytes: &mut usize,
    limit: usize,
) -> Result<(Vec<u8>, Option<tempfile::NamedTempFile>)> {
    if !matches!(
        format,
        ReverseFormat::Pptx | ReverseFormat::Docx | ReverseFormat::Xlsx
    ) {
        return Ok((png, None));
    }
    if resident_bytes.saturating_add(png.len()) <= limit {
        *resident_bytes += png.len();
        return Ok((png, None));
    }
    let mut spool = tempfile::NamedTempFile::new()?;
    spool.write_all(&png)?;
    png.clear();
    png.shrink_to_fit();
    Ok((png, Some(spool)))
}

pub fn svg_to_document(
    input: impl AsRef<Path>,
    output: impl AsRef<Path>,
    options: &ReverseOptions,
) -> Result<ReverseReport> {
    let input = input.as_ref();
    let output = output.as_ref();
    if output.exists() {
        return Err(Error::InvalidInput(format!(
            "output already exists: {}",
            output.display()
        )));
    }
    if options.max_pages == 0 {
        return Err(Error::InvalidInput("max_pages must be at least 1".into()));
    }
    let format = ReverseFormat::detect(output)?;
    if options.editable
        && !matches!(
            format,
            ReverseFormat::Pptx | ReverseFormat::Docx | ReverseFormat::Xlsx | ReverseFormat::Drawio
        )
    {
        return Err(Error::InvalidInput(format!(
            "editable reconstruction applies to PPTX, DOCX, XLSX and draw.io output, not {format}"
        )));
    }
    let paths = collect_svg_paths(input, options.max_pages)?;
    if format.requires_single_page() && paths.len() != 1 {
        return Err(Error::InvalidInput(format!(
            "{format} output requires one SVG page; input contains {}",
            paths.len()
        )));
    }
    if paths.len() > 1
        && matches!(
            format,
            ReverseFormat::Html | ReverseFormat::Markdown | ReverseFormat::PathData
        )
    {
        return write_multipage_direct_output(input, output, &paths, options, format);
    }
    let mut pages = Vec::with_capacity(paths.len());
    let mut input_bytes = 0u64;
    let mut resident_fallback_png_bytes = 0usize;
    let mut render_options = None;
    let mut scaled_pages = 0usize;
    for path in paths {
        let bytes = read_svg_page_with_budget(&path, &mut input_bytes, options.max_input_bytes)?;
        let diagrams = if format == ReverseFormat::Drawio {
            embedded_diagrams(&bytes)?
        } else {
            Vec::new()
        };
        // A page restored from its own diagram source contributes no bytes to
        // the output: the picture is dropped and the shapes are rebuilt. The
        // rules that keep an embedded picture inert therefore do not apply to
        // it, which is what lets a real draw.io export — whose labels are HTML
        // in `foreignObject` — be turned back into a diagram.
        if diagrams.is_empty() {
            validate_svg_document(&bytes, 0)?;
        }
        let (natural_width, natural_height) = svg_dimensions(&bytes)?;
        let (width_points, height_points) = fit_page_limits(format, natural_width, natural_height);
        if (width_points, height_points) != (natural_width, natural_height) {
            scaled_pages += 1;
        }
        let rendered_png = if format.needs_raster_fallback() && format != ReverseFormat::Webp {
            let render_options = render_options.get_or_insert_with(system_render_options);
            render_svg_fallback(&bytes, width_points, height_points, render_options)?
        } else {
            Vec::new()
        };
        let (fallback_png, fallback_png_spool) = store_fallback_png(
            rendered_png,
            format,
            &mut resident_fallback_png_bytes,
            MAX_RESIDENT_FALLBACK_PNG_BYTES,
        )?;
        let fallback_webp = if format == ReverseFormat::Webp {
            let render_options = render_options.get_or_insert_with(system_render_options);
            render_svg_webp(&bytes, width_points, height_points, render_options)?
        } else {
            Vec::new()
        };
        pages.push(SvgPage {
            bytes,
            fallback_png,
            fallback_png_spool,
            fallback_webp,
            width_points,
            height_points,
            diagrams,
        });
    }

    if let Some(parent) = output.parent().filter(|path| !path.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    let restored = pages
        .iter()
        .filter(|page| !page.diagrams.is_empty())
        .count();
    let mut editable = options.editable.then(EditableSummary::default);
    if editable.is_some() {
        render_options.get_or_insert_with(system_render_options);
    }
    if format == ReverseFormat::Drawio {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        let document = match (&mut editable, &render_options) {
            (Some(summary), Some(render)) => {
                drawio_shapes::write_editable(&pages, render, summary)?
            }
            _ => write_drawio(&pages),
        };
        writer.write_all(document.as_bytes())?;
        writer.flush()?;
    } else if format == ReverseFormat::Dxf {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let svg_str = std::str::from_utf8(&page.bytes)
                .map_err(|e| Error::InvalidInput(format!("SVG is not valid UTF-8: {e}")))?;
            crate::cad::dxf::writer::write_svg_to_dxf(svg_str, &mut writer)?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::Gcode {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let svg_str = std::str::from_utf8(&page.bytes)
                .map_err(|e| Error::InvalidInput(format!("SVG is not valid UTF-8: {e}")))?;
            crate::cad::gcode::writer::write_svg_to_gcode(svg_str, &mut writer)?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::Gerber {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let svg_str = std::str::from_utf8(&page.bytes)
                .map_err(|e| Error::InvalidInput(format!("SVG is not valid UTF-8: {e}")))?;
            crate::cad::gerber::writer::write_svg_to_gerber(svg_str, &mut writer)?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::Hpgl {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let svg_str = std::str::from_utf8(&page.bytes)
                .map_err(|e| Error::InvalidInput(format!("SVG is not valid UTF-8: {e}")))?;
            crate::cad::hpgl::writer::write_svg_to_hpgl(svg_str, &mut writer)?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::Excellon {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let svg_str = std::str::from_utf8(&page.bytes)
                .map_err(|e| Error::InvalidInput(format!("SVG is not valid UTF-8: {e}")))?;
            crate::cad::excellon::writer::write_svg_to_excellon(svg_str, &mut writer)?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::Stl {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let svg_str = std::str::from_utf8(&page.bytes)
                .map_err(|e| Error::InvalidInput(format!("SVG is not valid UTF-8: {e}")))?;
            crate::cad::stl::writer::write_svg_to_stl(svg_str, &mut writer)?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::Obj {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let svg_str = std::str::from_utf8(&page.bytes)
                .map_err(|e| Error::InvalidInput(format!("SVG is not valid UTF-8: {e}")))?;
            crate::cad::obj::writer::write_svg_to_obj(svg_str, &mut writer)?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::Ply {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let svg_str = std::str::from_utf8(&page.bytes)
                .map_err(|e| Error::InvalidInput(format!("SVG is not valid UTF-8: {e}")))?;
            crate::cad::ply::writer::write_svg_to_ply(svg_str, &mut writer)?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::Step {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let svg_str = std::str::from_utf8(&page.bytes)
                .map_err(|e| Error::InvalidInput(format!("SVG is not valid UTF-8: {e}")))?;
            crate::cad::step::writer::write_svg_to_step(svg_str, &mut writer)?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::ThreeMf {
        for page in &pages {
            let svg_str = std::str::from_utf8(&page.bytes)
                .map_err(|e| Error::InvalidInput(format!("SVG is not valid UTF-8: {e}")))?;
            crate::cad::threemf::write_svg_to_threemf(svg_str, temporary.as_file_mut())?;
        }
    } else if format == ReverseFormat::Iges {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let svg_str = std::str::from_utf8(&page.bytes)
                .map_err(|e| Error::InvalidInput(format!("SVG is not valid UTF-8: {e}")))?;
            crate::cad::iges::write_svg_to_iges(svg_str, &mut writer)?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::Gmsh {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let svg_str = std::str::from_utf8(&page.bytes)
                .map_err(|e| Error::InvalidInput(format!("SVG is not valid UTF-8: {e}")))?;
            crate::cad::simulation::writer::write_svg_to_gmsh(svg_str, &mut writer)?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::Vtk {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let svg_str = std::str::from_utf8(&page.bytes)
                .map_err(|e| Error::InvalidInput(format!("SVG is not valid UTF-8: {e}")))?;
            crate::cad::simulation::writer::write_svg_to_vtk(svg_str, &mut writer)?;
        }
        writer.flush()?;
    } else if matches!(format, ReverseFormat::Dot | ReverseFormat::Mermaid) {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let dot = crate::diagram::extract_diagram_from_svg(&page.bytes)?;
            writer.write_all(dot.as_bytes())?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::Markdown {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        let mut wrote_table = false;
        for page in &pages {
            let md = crate::table::extract_markdown_table_from_svg(&page.bytes)?;
            if !md.is_empty() {
                if wrote_table {
                    writer.write_all(b"\n")?;
                }
                writer.write_all(md.as_bytes())?;
                wrote_table = true;
            }
        }
        writer.flush()?;
    } else if format == ReverseFormat::Csv {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        let embedded_csv = pages.iter().find_map(|page| {
            (crate::svg::reader::extract_source_format(&page.bytes).as_deref() == Some("csv"))
                .then(|| crate::svg::reader::extract_embedded_source(&page.bytes))
                .flatten()
        });
        if let Some(csv) = embedded_csv {
            writer.write_all(csv.as_bytes())?;
        } else {
            for page in &pages {
                let csv = crate::chart::extract_csv_from_chart_svg(&page.bytes)?;
                writer.write_all(csv.as_bytes())?;
            }
        }
        writer.flush()?;
    } else if format == ReverseFormat::Tex {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let tex = crate::math::extract_latex_from_svg(&page.bytes)?;
            writer.write_all(tex.as_bytes())?;
        }
        writer.flush()?;
    } else if matches!(format, ReverseFormat::Jsx | ReverseFormat::Tsx) {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        let comp_name = output
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("SvgIcon");
        let mut comp = String::new();
        let mut capitalize = true;
        for c in comp_name.chars() {
            if c == '-' || c == '_' {
                capitalize = true;
            } else if capitalize {
                comp.extend(c.to_uppercase());
                capitalize = false;
            } else {
                comp.push(c);
            }
        }
        if comp.is_empty() || comp.chars().next().is_some_and(|c| !c.is_alphabetic()) {
            comp = format!("Icon{comp}");
        }
        for page in &pages {
            let jsx = crate::code::svg_to_jsx(&page.bytes, &comp, format == ReverseFormat::Tsx)?;
            writer.write_all(jsx.as_bytes())?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::Vue {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let vue = crate::code::svg_to_vue(&page.bytes)?;
            writer.write_all(vue.as_bytes())?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::Svelte {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let svelte = crate::code::svg_to_svelte(&page.bytes)?;
            writer.write_all(svelte.as_bytes())?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::PathData {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        let mut wrote_path = false;
        for page in &pages {
            let path_data = crate::code::svg_to_path_data(&page.bytes)?;
            if !path_data.is_empty() {
                if wrote_path {
                    writer.write_all(b"\n")?;
                }
                writer.write_all(path_data.as_bytes())?;
                wrote_path = true;
            }
        }
        writer.flush()?;
    } else if format == ReverseFormat::DataUri {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        for page in &pages {
            let uri = crate::code::svg_to_data_uri(&page.bytes)?;
            writer.write_all(uri.as_bytes())?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::Png {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        if let Some(page) = pages.first() {
            writer.write_all(&page.fallback_png)?;
        }
        writer.flush()?;
    } else if format == ReverseFormat::Html {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        let doc_title = output
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Document SVG");
        let html = crate::code::svg_to_html(&pages[0].bytes, doc_title)?;
        writer.write_all(html.as_bytes())?;
        writer.flush()?;
    } else if format == ReverseFormat::Pdf {
        write_pdf(&pages, temporary.as_file_mut())?;
    } else if format == ReverseFormat::Webp {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        if let Some(page) = pages.first() {
            writer.write_all(&page.fallback_webp)?;
        }
        writer.flush()?;
    } else {
        let writer = BufWriter::new(temporary.as_file_mut());
        let mut package = Package::new(writer);
        match (format, &mut editable, &render_options) {
            (ReverseFormat::Pptx, Some(summary), Some(render)) => {
                pptx::write_editable(&mut package, &pages, render, summary)?;
            }
            (ReverseFormat::Docx, Some(summary), Some(render)) => {
                docx::write_editable(&mut package, &pages, render, summary)?;
            }
            (ReverseFormat::Xlsx, Some(summary), Some(render)) => {
                xlsx::write_editable(&mut package, &pages, render, summary)?;
            }
            (ReverseFormat::Pptx, ..) => write_pptx(&mut package, &pages)?,
            (ReverseFormat::Docx, ..) => write_docx(&mut package, &pages)?,
            (ReverseFormat::Xlsx, ..) => write_xlsx(&mut package, &pages)?,
            (
                ReverseFormat::Drawio
                | ReverseFormat::Dxf
                | ReverseFormat::Dot
                | ReverseFormat::Mermaid
                | ReverseFormat::Markdown
                | ReverseFormat::Csv
                | ReverseFormat::Tex
                | ReverseFormat::Jsx
                | ReverseFormat::Tsx
                | ReverseFormat::Vue
                | ReverseFormat::DataUri
                | ReverseFormat::Png
                | ReverseFormat::Pdf
                | ReverseFormat::Html
                | ReverseFormat::Webp
                | ReverseFormat::Gcode
                | ReverseFormat::Gerber
                | ReverseFormat::Hpgl
                | ReverseFormat::Excellon
                | ReverseFormat::Stl
                | ReverseFormat::Obj
                | ReverseFormat::Ply
                | ReverseFormat::Step
                | ReverseFormat::Gmsh
                | ReverseFormat::Vtk
                | ReverseFormat::ThreeMf
                | ReverseFormat::Iges
                | ReverseFormat::Svelte
                | ReverseFormat::PathData,
                ..,
            ) => {
                unreachable!("non-package formats are written directly")
            }
        }
        package.finish()?;
    }
    temporary
        .persist_noclobber(output)
        .map_err(|error| error.error)?;

    let mut warnings = match (format, restored, pages.len()) {
        _ if editable.is_some() => Vec::new(),
        (ReverseFormat::Drawio, restored, total) if restored == total => vec![format!(
            "{restored} page(s) were restored from the diagram source the SVG carries; they are editable shapes again"
        )],
        (ReverseFormat::Drawio, 0, _) => vec![
            "SVG pages are embedded as pictures in the diagram; they are not editable shapes, because the SVG carries no diagram source"
                .into(),
        ],
        (ReverseFormat::Drawio, restored, total) => vec![format!(
            "{restored} of {total} page(s) were restored from the diagram source the SVG carries; the rest are embedded as pictures"
        )],
        (ReverseFormat::Dxf, _, _) => vec![
            "SVG vector shapes and text were converted to AutoCAD DXF entities"
                .into(),
        ],
        (ReverseFormat::Gcode, _, _) => vec![
            "SVG vector paths were converted to CNC G-code toolpath commands"
                .into(),
        ],
        (ReverseFormat::Gerber, _, _) => vec![
            "SVG pads, lines, and filled polygons were converted to Gerber RS-274X PCB artwork"
                .into(),
        ],
        (ReverseFormat::Hpgl, _, _) => vec![
            "SVG vector paths and circles were converted to HP-GL plotter commands"
                .into(),
        ],
        (ReverseFormat::Excellon, _, _) => vec![
            "SVG circles and drill pads were converted to Excellon NC drill commands"
                .into(),
        ],
        (ReverseFormat::Stl, _, _) => vec![
            "SVG vector contours were extruded into a 3D printable STL triangle mesh"
                .into(),
        ],
        (ReverseFormat::Obj, _, _) => vec![
            "SVG vector contours were extruded into a 3D Wavefront OBJ polygonal mesh"
                .into(),
        ],
        (ReverseFormat::Ply, _, _) => vec![
            "SVG vector contours were extruded into a Stanford PLY 3D mesh"
                .into(),
        ],
        (ReverseFormat::Step, _, _) => vec![
            "SVG vector elements were converted to ISO 10303-21 STEP mechanical CAD wireframe entities"
                .into(),
        ],
        (ReverseFormat::Gmsh, _, _) => vec![
            "SVG vector geometry was converted to a Gmsh 2.2 finite element mesh"
                .into(),
        ],
        (ReverseFormat::Vtk, _, _) => vec![
            "SVG vector polygons were converted to a VTK Legacy polygonal dataset"
                .into(),
        ],
        (ReverseFormat::ThreeMf, _, _) => vec![
            "SVG vector contours were extruded into a 3MF 3D manufacturing package"
                .into(),
        ],
        (ReverseFormat::Iges, _, _) => vec![
            "SVG vector elements were converted to ANSI IGES mechanical CAD entities"
                .into(),
        ],
        (ReverseFormat::Dot | ReverseFormat::Mermaid, _, _) => vec![
            "SVG shapes and text were extracted into a graph structure; topology is approximated from geometric elements"
                .into(),
        ],
        (ReverseFormat::Markdown, _, _) => vec![MARKDOWN_REVERSE_WARNING.into()],
        (ReverseFormat::Csv, _, _) => vec![
            "SVG chart elements and text were extracted into tabular CSV data"
                .into(),
        ],
        (ReverseFormat::Tex, _, _) => vec![
            "SVG mathematical elements were reconstructed into LaTeX math expressions"
                .into(),
        ],
        (ReverseFormat::Jsx | ReverseFormat::Tsx, _, _) => vec![
            "SVG element structure was compiled into a React component"
                .into(),
        ],
        (ReverseFormat::Vue, _, _) => vec![
            "SVG element structure was compiled into a Vue 3 component template"
                .into(),
        ],
        (ReverseFormat::DataUri, _, _) => vec![
            "SVG was base64-encoded into a Data URI"
                .into(),
        ],
        (ReverseFormat::PathData, _, _) => vec![PATH_DATA_REVERSE_WARNING.into()],
        (ReverseFormat::Png, _, _) => vec![
            "SVG was rendered directly to a raster PNG image"
                .into(),
        ],
        (ReverseFormat::Pdf, _, _) => vec![
            "SVG pages were packaged into a PDF document with exact page dimensions and raster imagery"
                .into(),
        ],
        _ => vec![GENERIC_REVERSE_WARNING.into()],
    };
    if let Some(summary) = &editable {
        warnings.extend(editable_warnings(format, summary, restored));
    }
    if scaled_pages > 0 {
        warnings.push(format!(
            "{scaled_pages} page(s) were scaled to fit the largest or smallest page {format} allows"
        ));
    }
    Ok(ReverseReport {
        converter: "document-svg",
        version: env!("CARGO_PKG_VERSION"),
        source: input.to_string_lossy().into_owned(),
        output: output.to_string_lossy().into_owned(),
        output_format: format,
        page_count: pages.len(),
        input_bytes,
        warnings,
        editable,
    })
}

/// fontdb can map the generic family to a name that is not installed
/// (e.g. Arial on a minimal Linux host). In that case usvg may discard the
/// whole text run before it even looks for individual fallback glyphs.
/// Keep existing system choices and explicit SVG families ahead of this.
fn resolve_missing_generic_fonts(db: &mut resvg::usvg::fontdb::Database) {
    use resvg::usvg::fontdb::{Family, Query};
    let available = |family| {
        db.query(&Query {
            families: &[family],
            ..Query::default()
        })
        .is_some()
    };
    let fallback = |generic, names: &[&'static str]| {
        if available(generic) {
            None
        } else {
            names
                .iter()
                .copied()
                .find(|name| available(Family::Name(name)))
        }
    };
    let sans = fallback(
        Family::SansSerif,
        &[
            "Arial",
            "Liberation Sans",
            "DejaVu Sans",
            "Noto Sans",
            "Noto Sans CJK JP",
        ],
    );
    // usvg also tries Serif last for a run with only unavailable named
    // fonts. Without that fallback the run disappears from the parsed
    // tree, so condition export cannot report the requested missing font.
    let serif = fallback(
        Family::Serif,
        &[
            "Times New Roman",
            "Liberation Serif",
            "DejaVu Serif",
            "Noto Serif",
            "Noto Serif CJK JP",
        ],
    );
    if let Some(name) = sans {
        db.set_sans_serif_family(name);
    }
    if let Some(name) = serif {
        db.set_serif_family(name);
    }
}

pub(crate) fn system_render_options() -> resvg::usvg::Options<'static> {
    let mut options = resvg::usvg::Options::default();
    let db = SYSTEM_FONTDB.get_or_init(|| {
        let mut db = resvg::usvg::fontdb::Database::new();
        db.load_system_fonts();
        resolve_missing_generic_fonts(&mut db);
        db
    });
    *options.fontdb_mut() = db.clone();
    options
}

/// The page size a format can hold, scaled uniformly where it can be and
/// clamped where it cannot; the picture is fitted into the result.
fn fit_page_limits(format: ReverseFormat, width: f64, height: f64) -> (f64, f64) {
    let (minimum, maximum) = match format {
        ReverseFormat::Pptx => (PPTX_MIN_PAGE_POINTS, PPTX_MAX_PAGE_POINTS),
        ReverseFormat::Docx => (1.0, DOCX_MAX_PAGE_POINTS),
        _ => return (width, height),
    };
    let larger = width.max(height);
    let smaller = width.min(height);
    let mut scale = 1.0f64;
    if larger > maximum {
        scale = maximum / larger;
    } else if smaller < minimum {
        scale = (minimum / smaller).min(maximum / larger);
    }
    (
        (width * scale).clamp(minimum, maximum),
        (height * scale).clamp(minimum, maximum),
    )
}

/// The report lines for an editable reconstruction: what became editable,
/// what stayed a picture and why, and what was approximated.
fn editable_warnings(
    format: ReverseFormat,
    summary: &EditableSummary,
    restored: usize,
) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut parts = Vec::new();
    for (count, singular, plural) in [
        (summary.shapes, "shape", "shapes"),
        (summary.connectors, "connector", "connectors"),
        (summary.text_boxes, "text box", "text boxes"),
        (summary.paragraphs, "paragraph", "paragraphs"),
        (summary.tables, "table", "tables"),
        (summary.cells, "cell", "cells"),
        (summary.images, "image", "images"),
        (summary.groups, "group", "groups"),
    ] {
        if count > 0 {
            parts.push(format!(
                "{count} {}",
                if count == 1 { singular } else { plural }
            ));
        }
    }
    let label = match format {
        ReverseFormat::Drawio => "draw.io".to_owned(),
        other => other.to_string(),
    };
    if summary.pages_rebuilt == 0 {
        warnings.push(format!(
            "editable reconstruction rebuilt no page as {label} objects; nothing in this output is editable beyond what the lines below name"
        ));
    } else {
        let rebuilt = if parts.is_empty() {
            "no shapes or text".to_owned()
        } else {
            parts.join(", ")
        };
        warnings.push(format!(
            "editable reconstruction rebuilt {rebuilt} on {} page(s) as {label} objects; this is rebuilt from the drawing, so the source application's semantics (styles, layouts, tables as the source defined them, charts, formulas) are not reconstructed and positions, fonts and line breaks are approximate",
            summary.pages_rebuilt
        ));
    }
    if restored > 0 {
        warnings.push(format!(
            "{restored} page(s) were restored from the diagram source the SVG carries; they are editable shapes again"
        ));
    }
    if summary.element_pictures > 0 || summary.pages_kept_as_pictures > 0 {
        let reasons = summary
            .picture_reasons
            .iter()
            .map(|(reason, count)| format!("{reason} ({count})"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut kept = Vec::new();
        if summary.element_pictures > 0 {
            kept.push(format!("{} element(s)", summary.element_pictures));
        }
        if summary.pages_kept_as_pictures > 0 {
            kept.push(format!("{} whole page(s)", summary.pages_kept_as_pictures));
        }
        warnings.push(format!(
            "{} stayed pictures and are not editable: {reasons}",
            kept.join(" and ")
        ));
    }
    if summary.background_pictures > 0 {
        warnings.push(format!(
            "the lines, fills and other vector art of {} page(s) stayed one picture behind the editable text of that page and are not editable",
            summary.background_pictures
        ));
    }
    // Pages restored from a diagram source the SVG carries are numbered
    // among the others, so they count in the total.
    let pages = summary.pages_rebuilt + summary.pages_kept_as_pictures + restored;
    // Named only when some pages are clean: on every page, as Word's page
    // drawings are, the lines above already say it.
    if pages > 1
        && !summary.pages_with_pictures.is_empty()
        && summary.pages_with_pictures.len() < pages
    {
        let numbers = summary
            .pages_with_pictures
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        warnings.push(format!(
            "pictures that are not editable are on page(s) {numbers} of {pages}; every other page is editable throughout"
        ));
    }
    if summary.pages_rebuilt > 0
        && summary.element_pictures == 0
        && summary.pages_kept_as_pictures == 0
        && summary.background_pictures == 0
    {
        warnings.push(format!(
            "nothing stayed a picture: everything drawn on the rebuilt pages is an editable {label} object"
        ));
    }
    for (note, count) in &summary.approximations {
        warnings.push(format!("{note} ({count})"));
    }
    warnings
}

fn write_multipage_direct_output(
    input: &Path,
    output: &Path,
    paths: &[PathBuf],
    options: &ReverseOptions,
    format: ReverseFormat,
) -> Result<ReverseReport> {
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    let title = output
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Document SVG");
    let mut input_bytes = 0u64;
    {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        if format == ReverseFormat::Html {
            write_html_gallery_header(&mut writer, title)?;
        }
        let mut wrote_text = false;
        for (index, path) in paths.iter().enumerate() {
            let bytes = read_svg_page_with_budget(path, &mut input_bytes, options.max_input_bytes)?;
            validate_svg_document(&bytes, 0)?;
            svg_dimensions(&bytes)?;
            match format {
                ReverseFormat::Html => write_html_gallery_page(&mut writer, &bytes, index + 1)?,
                ReverseFormat::Markdown | ReverseFormat::PathData => {
                    let text = if format == ReverseFormat::Markdown {
                        crate::table::extract_markdown_table_from_svg(&bytes)?
                    } else {
                        crate::code::svg_to_path_data(&bytes)?
                    };
                    if !text.is_empty() {
                        if wrote_text {
                            writer.write_all(b"\n")?;
                        }
                        writer.write_all(text.as_bytes())?;
                        wrote_text = true;
                    }
                }
                _ => unreachable!("only multipage direct outputs use this writer"),
            }
        }
        if format == ReverseFormat::Html {
            write_html_gallery_footer(&mut writer)?;
        }
        writer.flush()?;
    }
    temporary
        .persist_noclobber(output)
        .map_err(|error| error.error)?;
    Ok(ReverseReport {
        converter: "document-svg",
        version: env!("CARGO_PKG_VERSION"),
        source: input.to_string_lossy().into_owned(),
        output: output.to_string_lossy().into_owned(),
        output_format: format,
        page_count: paths.len(),
        input_bytes,
        warnings: vec![
            match format {
                ReverseFormat::Markdown => MARKDOWN_REVERSE_WARNING,
                ReverseFormat::PathData => PATH_DATA_REVERSE_WARNING,
                _ => GENERIC_REVERSE_WARNING,
            }
            .into(),
        ],
        editable: None,
    })
}

fn read_svg_page_with_budget(
    path: &Path,
    input_bytes: &mut u64,
    max_bytes: u64,
) -> Result<Vec<u8>> {
    let metadata = fs::metadata(path)?;
    let previous = *input_bytes;
    let total = previous.saturating_add(metadata.len());
    if total > max_bytes {
        return Err(Error::LimitExceeded(format!(
            "SVG input is {total} bytes; maximum is {max_bytes} bytes"
        )));
    }
    let remaining = max_bytes.saturating_sub(previous);
    let mut bytes = read_limited_file(path, remaining, "SVG input")?;
    if crate::svgz::is_compressed(&bytes) {
        // The budget is for what has to be held and parsed: the expanded SVG.
        bytes = crate::svgz::decompress(&bytes, remaining)?;
    }
    *input_bytes = previous.saturating_add(bytes.len() as u64);
    Ok(bytes)
}

fn write_html_gallery_header<W: Write>(writer: &mut W, title: &str) -> Result<()> {
    let title = crate::code::html_escape(title);
    write!(
        writer,
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n  <meta charset=\"utf-8\">\n  <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n  <title>{title}</title>\n  <style>\n    * {{ box-sizing: border-box; }}\n    body {{ margin: 0; background: #f8fafc; color: #0f172a; font-family: system-ui, sans-serif; }}\n    main {{ max-width: 1200px; margin: 0 auto; padding: 1.5rem; }}\n    h1 {{ font-size: 1.25rem; margin: 0 0 1.5rem; }}\n    figure {{ margin: 0 0 1.5rem; padding: 1rem; background: #fff; border-radius: 6px; box-shadow: 0 2px 8px #0002; }}\n    img {{ display: block; max-width: 100%; height: auto; margin: 0 auto; }}\n    figcaption {{ margin-top: 0.75rem; color: #475569; text-align: center; }}\n    @media (prefers-color-scheme: dark) {{ body {{ background: #0f172a; color: #e2e8f0; }} figure {{ background: #1e293b; }} figcaption {{ color: #cbd5e1; }} }}\n  </style>\n</head>\n<body>\n<main>\n  <h1>{title}</h1>\n"
    )?;
    Ok(())
}

fn write_html_gallery_page<W: Write>(writer: &mut W, svg: &[u8], number: usize) -> Result<()> {
    let uri = crate::code::svg_to_data_uri(svg)?;
    writeln!(
        writer,
        "  <figure><img src=\"{uri}\" alt=\"Page {number}\"><figcaption>Page {number}</figcaption></figure>"
    )?;
    Ok(())
}

fn write_html_gallery_footer<W: Write>(writer: &mut W) -> Result<()> {
    writer.write_all(b"</main>\n</body>\n</html>\n")?;
    Ok(())
}

fn collect_svg_paths(input: &Path, max_pages: usize) -> Result<Vec<PathBuf>> {
    let metadata = fs::metadata(input)?;
    let mut paths = if metadata.is_file() {
        if !has_svg_extension(input) {
            return Err(Error::Unsupported(format!(
                "input {}; expected an SVG or SVGZ file or directory",
                input.display()
            )));
        }
        vec![input.to_path_buf()]
    } else if metadata.is_dir() {
        let mut entries = Vec::new();
        for entry in fs::read_dir(input)? {
            let path = entry?.path();
            if path.is_file() && has_svg_extension(&path) {
                entries.push(path);
            }
        }
        entries.sort();
        entries
    } else {
        return Err(Error::InvalidInput(format!(
            "{} is not a regular file or directory",
            input.display()
        )));
    };
    if paths.is_empty() {
        return Err(Error::InvalidInput(format!(
            "{} contains no SVG files",
            input.display()
        )));
    }
    if paths.len() > max_pages {
        return Err(Error::LimitExceeded(format!(
            "SVG input has {} pages; maximum is {max_pages}",
            paths.len()
        )));
    }
    paths.shrink_to_fit();
    Ok(paths)
}

fn has_svg_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| {
            value.eq_ignore_ascii_case("svg") || value.eq_ignore_ascii_case("svgz")
        })
}

fn svg_dimensions(bytes: &[u8]) -> Result<(f64, f64)> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start)
                if local_name(start.name().as_ref()) == b"svg" =>
            {
                let width = attribute(&start, b"width").and_then(|value| parse_svg_length(&value));
                let height =
                    attribute(&start, b"height").and_then(|value| parse_svg_length(&value));
                let view_box = attribute(&start, b"viewBox").and_then(|value| {
                    let tokens = value
                        .split(|character: char| {
                            character.is_ascii_whitespace() || character == ','
                        })
                        .filter(|value| !value.is_empty())
                        .collect::<Vec<_>>();
                    if tokens.len() != 4 {
                        return None;
                    }
                    let values = tokens
                        .iter()
                        .map(|value| value.parse::<f64>())
                        .collect::<std::result::Result<Vec<_>, _>>()
                        .ok()?;
                    (values.iter().all(|value| value.is_finite())
                        && values[2] > 0.0
                        && values[3] > 0.0)
                        .then_some((values[2], values[3]))
                });
                let width = width.or_else(|| view_box.map(|value| value.0 * 0.75));
                let height = height.or_else(|| view_box.map(|value| value.1 * 0.75));
                let (width, height) = match (width, height) {
                    (Some(width), Some(height)) if width > 0.0 && height > 0.0 => (width, height),
                    _ => {
                        return Err(Error::InvalidInput(
                            "SVG root needs positive width/height or viewBox dimensions".into(),
                        ));
                    }
                };
                return Ok((width, height));
            }
            Event::Eof => {
                return Err(Error::InvalidInput(
                    "input does not contain an SVG root".into(),
                ));
            }
            _ => {}
        }
        buffer.clear();
    }
}

fn parse_svg_length(value: &str) -> Option<f64> {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    let (number, unit) = ["pt", "px", "in", "cm", "mm", "pc"]
        .into_iter()
        .find_map(|unit| lower.strip_suffix(unit).map(|number| (number.trim(), unit)))
        .unwrap_or((value, ""));
    let number = number.parse::<f64>().ok()?;
    let points = match unit {
        "pt" => number,
        "px" | "" => number * 0.75,
        "in" => number * 72.0,
        "cm" => number * 72.0 / 2.54,
        "mm" => number * 72.0 / 25.4,
        "pc" => number * 12.0,
        _ => unreachable!(),
    };
    points.is_finite().then_some(points)
}

/// Refuse an SVG that could do anything but draw: scripts, foreign content,
/// external references, entity declarations and CSS that reaches outside the
/// document. Shared with the draw.io reader, which embeds SVG pictures.
pub(crate) fn validate_svg_document(bytes: &[u8], depth: usize) -> Result<()> {
    if depth > MAX_NESTED_SVG_DEPTH {
        return Err(Error::LimitExceeded(format!(
            "nested SVG depth exceeds {MAX_NESTED_SVG_DEPTH}"
        )));
    }
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut saw_root = false;
    let mut root_closed = false;
    let mut element_depth = 0usize;
    let mut style_depth = None::<usize>;
    let mut style_text = String::new();
    loop {
        match reader.read_event_into(&mut buffer)? {
            Event::DocType(doctype) => {
                // Every draw.io SVG export starts with the standard SVG 1.1
                // document type, so refusing all of them would refuse the
                // files this converter most needs to read. What has to stay
                // out is an entity declaration, which needs an internal subset;
                // an external DTD is never fetched by this reader or written to
                // the output.
                let text = doctype
                    .decode()
                    .map_err(|error| {
                        Error::InvalidInput(format!("invalid SVG document type: {error}"))
                    })?
                    .to_ascii_uppercase();
                if text.contains('[') || text.contains("ENTITY") {
                    return Err(Error::InvalidInput(
                        "SVG document type entities are not allowed".into(),
                    ));
                }
            }
            Event::PI(_) => {
                return Err(Error::InvalidInput(
                    "SVG processing instructions are not allowed".into(),
                ));
            }
            // A reference inside a style rule is reported separately from the
            // text around it, so `u&#114;l(...)` would slip past a check that
            // only ever sees one chunk at a time. Resolving each reference into
            // the same buffer as the text, and checking the whole rule once the
            // element closes, is what makes the check see what CSS will.
            Event::GeneralRef(reference) if style_depth.is_some() => {
                push_style_text(
                    &mut style_text,
                    &decode_xml_reference(&reference, "SVG CSS")?,
                )?;
            }
            Event::Start(start) => {
                if root_closed {
                    return Err(Error::InvalidInput(
                        "input contains content after the SVG root".into(),
                    ));
                }
                if !saw_root {
                    if local_name(start.name().as_ref()) != b"svg" {
                        return Err(Error::InvalidInput(
                            "input must have an <svg> root element".into(),
                        ));
                    }
                    validate_svg_root_namespace(&start)?;
                    saw_root = true;
                }
                validate_svg_element(&start, reader.decoder(), depth)?;
                if local_name(start.name().as_ref()).eq_ignore_ascii_case(b"style") {
                    style_depth = Some(element_depth + 1);
                }
                element_depth += 1;
                if element_depth > MAX_SVG_ELEMENT_DEPTH {
                    return Err(Error::LimitExceeded(format!(
                        "SVG elements are nested more than {MAX_SVG_ELEMENT_DEPTH} levels deep"
                    )));
                }
            }
            Event::Empty(start) => {
                if root_closed {
                    return Err(Error::InvalidInput(
                        "input contains content after the SVG root".into(),
                    ));
                }
                if !saw_root {
                    if local_name(start.name().as_ref()) != b"svg" {
                        return Err(Error::InvalidInput(
                            "input must have an <svg> root element".into(),
                        ));
                    }
                    validate_svg_root_namespace(&start)?;
                    saw_root = true;
                    root_closed = true;
                }
                validate_svg_element(&start, reader.decoder(), depth)?;
            }
            Event::Text(text) => {
                let value = text.decode().map_err(|error| {
                    Error::InvalidInput(format!("invalid SVG text encoding: {error}"))
                })?;
                if (!saw_root || root_closed) && !value.trim().is_empty() {
                    return Err(Error::InvalidInput(
                        "input contains text outside the SVG root".into(),
                    ));
                }
                if style_depth.is_some() {
                    push_style_text(&mut style_text, &value)?;
                }
            }
            Event::CData(text) => {
                if !saw_root || root_closed {
                    return Err(Error::InvalidInput(
                        "input contains CDATA outside the SVG root".into(),
                    ));
                }
                if style_depth.is_some() {
                    let value = String::from_utf8_lossy(text.as_ref());
                    push_style_text(&mut style_text, &value)?;
                }
            }
            Event::End(end) => {
                element_depth = element_depth.saturating_sub(1);
                if element_depth == 0 {
                    root_closed = true;
                }
                if local_name(end.name().as_ref()).eq_ignore_ascii_case(b"style") {
                    style_depth = None;
                    validate_css_references(&style_text)?;
                    style_text.clear();
                }
            }
            Event::Eof => {
                if !style_text.is_empty() {
                    validate_css_references(&style_text)?;
                }
                break;
            }
            _ => {}
        }
        buffer.clear();
    }
    if !saw_root || !root_closed {
        return Err(Error::InvalidInput(
            "input does not contain an SVG root".into(),
        ));
    }
    Ok(())
}

fn validate_svg_root_namespace(start: &quick_xml::events::BytesStart<'_>) -> Result<()> {
    let raw_name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
    let namespace_key = raw_name.split_once(':').map_or_else(
        || "xmlns".to_owned(),
        |(prefix, _)| format!("xmlns:{prefix}"),
    );
    let mut namespace = None::<String>;
    for item in start.attributes().with_checks(true) {
        let item = item
            .map_err(|error| Error::InvalidInput(format!("invalid SVG root attribute: {error}")))?;
        if item.key.as_ref() == namespace_key.as_bytes() {
            namespace = Some(String::from_utf8_lossy(item.value.as_ref()).into_owned());
        }
    }
    if raw_name.contains(':') && namespace.as_deref() != Some("http://www.w3.org/2000/svg") {
        return Err(Error::InvalidInput(
            "prefixed SVG root must use the SVG namespace".into(),
        ));
    }
    if namespace
        .as_deref()
        .is_some_and(|value| value != "http://www.w3.org/2000/svg")
    {
        return Err(Error::InvalidInput(
            "SVG root uses an unsupported namespace".into(),
        ));
    }
    Ok(())
}

fn validate_svg_element(
    start: &quick_xml::events::BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    depth: usize,
) -> Result<()> {
    let name = String::from_utf8_lossy(local_name(start.name().as_ref())).to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "script"
            | "foreignobject"
            | "iframe"
            | "object"
            | "embed"
            | "animate"
            | "animatetransform"
            | "animatemotion"
            | "discard"
            | "set"
    ) {
        return Err(Error::InvalidInput(format!(
            "active SVG element <{name}> is not allowed"
        )));
    }
    for item in start.attributes().with_checks(true) {
        let item =
            item.map_err(|error| Error::InvalidInput(format!("invalid SVG attribute: {error}")))?;
        let key = String::from_utf8_lossy(local_name(item.key.as_ref())).to_ascii_lowercase();
        let value = item
            .decoded_and_normalized_value(quick_xml::XmlVersion::Implicit1_0, decoder)?
            .into_owned();
        if key.starts_with("on") || key == "base" {
            return Err(Error::InvalidInput(format!(
                "SVG event attribute {key} is not allowed"
            )));
        }
        if key == "href" {
            validate_svg_href(&value, depth)?;
        }
        if !is_inert_text_attribute(&key) {
            validate_css_references(&value)?;
        }
    }
    Ok(())
}

fn validate_svg_href(value: &str, depth: usize) -> Result<()> {
    let value = value.trim();
    if value.is_empty() || value.starts_with('#') {
        return Ok(());
    }
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("data:image/png;")
        || lower.starts_with("data:image/jpeg;")
        || lower.starts_with("data:image/gif;")
        || lower.starts_with("data:image/webp;")
    {
        return Ok(());
    }
    if lower.starts_with("data:image/svg+xml;base64,") {
        let encoded = value
            .split_once(',')
            .map(|(_, data)| data)
            .unwrap_or_default();
        let compact = encoded
            .bytes()
            .filter(|byte| !byte.is_ascii_whitespace())
            .collect::<Vec<_>>();
        let nested = base64::engine::general_purpose::STANDARD
            .decode(compact)
            .map_err(|error| {
                Error::InvalidInput(format!("invalid nested SVG data URI: {error}"))
            })?;
        return validate_svg_document(&nested, depth + 1);
    }
    Err(Error::InvalidInput(format!(
        "external or active SVG reference is not allowed: {}",
        value.chars().take(80).collect::<String>()
    )))
}

/// Attributes that carry document text and that no renderer reads as CSS or
/// as a reference, so the CSS rules would only reject ordinary text with a
/// backslash or a `/*` in it: a Windows path in a PDF text run's
/// `aria-label`, or an image's alt text.
///
/// `content` is where draw.io keeps a copy of the diagram; this converter
/// parses it as XML before trusting it. `aria-*` and `data-*` values are
/// accessibility and application data, never style, paint or links. Only
/// the attribute name decides, so `style`, presentation attributes and
/// `href` stay checked.
fn is_inert_text_attribute(key: &str) -> bool {
    key == "content" || key.starts_with("aria-") || key.starts_with("data-")
}

fn validate_css_references(value: &str) -> Result<()> {
    let lower = value.to_ascii_lowercase();
    if lower.contains('\\') || lower.contains("/*") {
        return Err(Error::InvalidInput(
            "SVG CSS escapes and comments are not allowed".into(),
        ));
    }
    if lower.contains("@import") || lower.contains("javascript:") {
        return Err(Error::InvalidInput(
            "external or active SVG CSS is not allowed".into(),
        ));
    }
    let mut remainder = value;
    while let Some(index) = remainder.to_ascii_lowercase().find("url(") {
        let after = &remainder[index + 4..];
        let Some(end) = after.find(')') else {
            return Err(Error::InvalidInput("unterminated SVG CSS url()".into()));
        };
        let target = after[..end]
            .trim()
            .trim_matches(|character| matches!(character, '\'' | '"'));
        if !target.starts_with('#') {
            return Err(Error::InvalidInput(
                "external SVG CSS url() reference is not allowed".into(),
            ));
        }
        remainder = &after[end + 1..];
    }
    Ok(())
}

fn render_svg_to_pixmap(
    bytes: &[u8],
    width_points: f64,
    height_points: f64,
    options: &resvg::usvg::Options<'_>,
) -> Result<resvg::tiny_skia::Pixmap> {
    let tree = resvg::usvg::Tree::from_data(bytes, options)
        .map_err(|error| Error::InvalidInput(format!("SVG fallback parse failed: {error}")))?;
    render_tree_to_pixmap(&tree, width_points, height_points)
}

fn render_tree_to_pixmap(
    tree: &resvg::usvg::Tree,
    width_points: f64,
    height_points: f64,
) -> Result<resvg::tiny_skia::Pixmap> {
    let (pixel_width, pixel_height) = fallback_pixel_size(width_points, height_points);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pixel_width, pixel_height).ok_or_else(|| {
        Error::LimitExceeded(format!(
            "SVG fallback raster allocation failed for {pixel_width}x{pixel_height} pixels"
        ))
    })?;
    let source = tree.size();
    let transform = resvg::tiny_skia::Transform::from_scale(
        pixel_width as f32 / source.width(),
        pixel_height as f32 / source.height(),
    );
    resvg::render(tree, transform, &mut pixmap.as_mut());
    Ok(pixmap)
}

/// One still SVG page drawn as PNG output draws it, with the map from the
/// root's user units (its `viewBox`) to the picture's pixels.
pub(crate) struct DrawnPage {
    /// Premultiplied RGBA, row by row.
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Pixels per user unit across and down.
    pub scale: (f64, f64),
    /// Where user point (0, 0) falls, in pixels.
    pub offset: (f64, f64),
}

/// Draw one SVG page for a pixel comparison with the checks, input limit,
/// pixel limits, fonts and renderer that PNG output uses: scripts, animation
/// elements and external references are refused, never run or fetched.
pub(crate) fn draw_page_for_comparison(bytes: &[u8]) -> Result<DrawnPage> {
    let limit = ReverseOptions::default().max_input_bytes;
    if bytes.len() as u64 > limit {
        return Err(Error::LimitExceeded(format!(
            "SVG input is {} bytes; maximum is {limit} bytes",
            bytes.len()
        )));
    }
    validate_svg_document(bytes, 0)?;
    let (width_points, height_points) = svg_dimensions(bytes)?;
    let tree = resvg::usvg::Tree::from_data(bytes, &system_render_options())
        .map_err(|error| Error::InvalidInput(format!("SVG parse failed: {error}")))?;
    let pixmap = render_tree_to_pixmap(&tree, width_points, height_points)?;
    let size = tree.size();
    let (width, height) = (f64::from(size.width()), f64::from(size.height()));
    let to_pixels = (
        f64::from(pixmap.width()) / width,
        f64::from(pixmap.height()) / height,
    );
    let ((scale_x, scale_y), (offset_x, offset_y)) = root_view_box_map(bytes, width, height);
    Ok(DrawnPage {
        width: pixmap.width(),
        height: pixmap.height(),
        scale: (scale_x * to_pixels.0, scale_y * to_pixels.1),
        offset: (offset_x * to_pixels.0, offset_y * to_pixels.1),
        pixels: pixmap.take(),
    })
}

/// The pixel size PNG output gives the SVG page `bytes`.
pub(crate) fn still_png_size(bytes: &[u8]) -> Result<(u32, u32)> {
    let (width_points, height_points) = svg_dimensions(bytes)?;
    Ok(fallback_pixel_size(width_points, height_points))
}

/// One still SVG page drawn as a PNG of `width` by `height` pixels with the
/// checks, input limit, fonts and renderer PNG output uses: scripts,
/// animation elements and external references are refused, never run or
/// fetched. Where the page draws nothing the PNG stays transparent.
pub(crate) fn draw_still_png(bytes: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let limit = ReverseOptions::default().max_input_bytes;
    if bytes.len() as u64 > limit {
        return Err(Error::LimitExceeded(format!(
            "SVG input is {} bytes; maximum is {limit} bytes",
            bytes.len()
        )));
    }
    validate_svg_document(bytes, 0)?;
    let tree = resvg::usvg::Tree::from_data(bytes, &system_render_options())
        .map_err(|error| Error::InvalidInput(format!("SVG parse failed: {error}")))?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height).ok_or_else(|| {
        Error::LimitExceeded(format!(
            "raster allocation failed for {width}x{height} pixels"
        ))
    })?;
    let size = tree.size();
    let transform = resvg::tiny_skia::Transform::from_scale(
        width as f32 / size.width(),
        height as f32 / size.height(),
    );
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    pixmap
        .encode_png()
        .map_err(|error| Error::InvalidInput(format!("PNG encoding failed: {error}")))
}

/// One still SVG page parsed with the checks, input limit and fonts PNG
/// output uses, and the map from its root user units to the tree's own
/// units, ready to be drawn at any size by [`draw_parsed_page`].
pub(crate) struct ParsedPage {
    pub tree: resvg::usvg::Tree,
    /// Tree units per user unit across and down.
    pub scale: (f64, f64),
    /// Where user point (0, 0) falls, in tree units.
    pub offset: (f64, f64),
}

/// Parse one still SVG page as [`draw_page_for_comparison`] does: scripts,
/// animation elements and external references are refused, never run or
/// fetched.
pub(crate) fn parse_page_for_drawing(bytes: &[u8]) -> Result<ParsedPage> {
    let limit = ReverseOptions::default().max_input_bytes;
    if bytes.len() as u64 > limit {
        return Err(Error::LimitExceeded(format!(
            "SVG input is {} bytes; maximum is {limit} bytes",
            bytes.len()
        )));
    }
    validate_svg_document(bytes, 0)?;
    let tree = resvg::usvg::Tree::from_data(bytes, &system_render_options())
        .map_err(|error| Error::InvalidInput(format!("SVG parse failed: {error}")))?;
    let size = tree.size();
    let (scale, offset) =
        root_view_box_map(bytes, f64::from(size.width()), f64::from(size.height()));
    Ok(ParsedPage {
        tree,
        scale,
        offset,
    })
}

/// Draw a parsed page into a transparent picture of `width` by `height`
/// pixels, with user point (x, y) landing on pixel
/// (a·x + c·y + e, b·x + d·y + f) for `page_to_pixel` = [a, b, c, d, e, f].
pub(crate) fn draw_parsed_page(
    page: &ParsedPage,
    width: u32,
    height: u32,
    page_to_pixel: [f64; 6],
) -> Result<resvg::tiny_skia::Pixmap> {
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height).ok_or_else(|| {
        Error::LimitExceeded(format!(
            "SVG raster allocation failed for {width}x{height} pixels"
        ))
    })?;
    let [a, b, c, d, e, f] = page_to_pixel.map(|value| value as f32);
    let ((scale_x, scale_y), (offset_x, offset_y)) = (page.scale, page.offset);
    let tree_to_page = resvg::tiny_skia::Transform::from_row(
        (1.0 / scale_x) as f32,
        0.0,
        0.0,
        (1.0 / scale_y) as f32,
        (-offset_x / scale_x) as f32,
        (-offset_y / scale_y) as f32,
    );
    let transform =
        resvg::tiny_skia::Transform::from_row(a, b, c, d, e, f).pre_concat(tree_to_page);
    resvg::render(&page.tree, transform, &mut pixmap.as_mut());
    Ok(pixmap)
}

/// The root `viewBox` and `preserveAspectRatio` as a scale and an offset
/// into a page of `width` by `height`, worked out as the renderer does.
/// Without a usable `viewBox`, user units are the page's own.
fn root_view_box_map(bytes: &[u8], width: f64, height: f64) -> ((f64, f64), (f64, f64)) {
    let identity = ((1.0, 1.0), (0.0, 0.0));
    let mut reader = Reader::from_reader(bytes);
    let mut buffer = Vec::new();
    let root = loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(start) | Event::Empty(start))
                if local_name(start.name().as_ref()) == b"svg" =>
            {
                break start.into_owned();
            }
            Ok(Event::Eof) | Err(_) => return identity,
            _ => buffer.clear(),
        }
    };
    let Some(view_box) = attribute(&root, b"viewBox")
        .and_then(|value| value.parse::<svgtypes::ViewBox>().ok())
        .filter(|view_box| view_box.w > 0.0 && view_box.h > 0.0)
    else {
        return identity;
    };
    let aspect = attribute(&root, b"preserveAspectRatio")
        .and_then(|value| value.parse::<svgtypes::AspectRatio>().ok())
        .unwrap_or_default();
    let (mut sx, mut sy) = (width / view_box.w, height / view_box.h);
    if aspect.align != svgtypes::Align::None {
        let scale = if aspect.slice { sx.max(sy) } else { sx.min(sy) };
        (sx, sy) = (scale, scale);
    }
    let (x, y) = (-view_box.x * sx, -view_box.y * sy);
    let (spare_w, spare_h) = (width - view_box.w * sx, height - view_box.h * sy);
    use svgtypes::Align;
    let (tx, ty) = match aspect.align {
        Align::None | Align::XMinYMin => (x, y),
        Align::XMidYMin => (x + spare_w / 2.0, y),
        Align::XMaxYMin => (x + spare_w, y),
        Align::XMinYMid => (x, y + spare_h / 2.0),
        Align::XMidYMid => (x + spare_w / 2.0, y + spare_h / 2.0),
        Align::XMaxYMid => (x + spare_w, y + spare_h / 2.0),
        Align::XMinYMax => (x, y + spare_h),
        Align::XMidYMax => (x + spare_w / 2.0, y + spare_h),
        Align::XMaxYMax => (x + spare_w, y + spare_h),
    };
    ((sx, sy), (tx, ty))
}

fn render_svg_fallback(
    bytes: &[u8],
    width_points: f64,
    height_points: f64,
    options: &resvg::usvg::Options<'_>,
) -> Result<Vec<u8>> {
    let pixmap = render_svg_to_pixmap(bytes, width_points, height_points, options)?;
    pixmap
        .encode_png()
        .map_err(|error| Error::InvalidInput(format!("SVG fallback PNG encoding failed: {error}")))
}

fn render_svg_webp(
    bytes: &[u8],
    width_points: f64,
    height_points: f64,
    options: &resvg::usvg::Options<'_>,
) -> Result<Vec<u8>> {
    let pixmap = render_svg_to_pixmap(bytes, width_points, height_points, options)?;
    let w = pixmap.width();
    let h = pixmap.height();
    let raw = pixmap.data();
    let mut unpremul = Vec::with_capacity(raw.len());
    for chunk in raw.chunks_exact(4) {
        let r = chunk[0];
        let g = chunk[1];
        let b = chunk[2];
        let a = chunk[3];
        if a == 0 {
            unpremul.extend_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            unpremul.extend_from_slice(&[r, g, b, 255]);
        } else {
            let fa = a as u32;
            let ur = ((r as u32 * 255 + fa / 2) / fa).min(255) as u8;
            let ug = ((g as u32 * 255 + fa / 2) / fa).min(255) as u8;
            let ub = ((b as u32 * 255 + fa / 2) / fa).min(255) as u8;
            unpremul.extend_from_slice(&[ur, ug, ub, a]);
        }
    }
    let mut out = Vec::new();
    let encoder = WebPEncoder::new(&mut out);
    encoder
        .encode(&unpremul, w, h, image_webp::ColorType::Rgba8)
        .map_err(|error| {
            Error::InvalidInput(format!("SVG fallback WebP encoding failed: {error}"))
        })?;
    Ok(out)
}

fn fallback_pixel_size(width_points: f64, height_points: f64) -> (u32, u32) {
    let mut width = (width_points * FALLBACK_DPI / 72.0).max(1.0);
    let mut height = (height_points * FALLBACK_DPI / 72.0).max(1.0);
    let scale = (MAX_FALLBACK_DIMENSION / width)
        .min(MAX_FALLBACK_DIMENSION / height)
        .min((MAX_FALLBACK_PIXELS / (width * height)).sqrt())
        .min(1.0);
    width *= scale;
    height *= scale;
    (
        width.round().max(1.0) as u32,
        height.round().max(1.0) as u32,
    )
}

struct Package<W: Write + std::io::Seek> {
    zip: ZipWriter<W>,
    options: SimpleFileOptions,
}

impl<W: Write + std::io::Seek> Package<W> {
    fn new(writer: W) -> Self {
        Self {
            zip: ZipWriter::new(writer),
            options: SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .unix_permissions(0o644),
        }
    }

    fn part(&mut self, name: &str, bytes: impl AsRef<[u8]>) -> Result<()> {
        self.zip.start_file(name, self.options)?;
        self.zip.write_all(bytes.as_ref())?;
        Ok(())
    }

    fn finish(self) -> Result<()> {
        self.zip.finish()?;
        Ok(())
    }
}

fn root_relationships(target: &str, relationship_type: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{relationship_type}" Target="{target}"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties" Target="docProps/app.xml"/></Relationships>"#
    )
}

fn property_content_type_overrides() -> &'static str {
    r#"<Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/><Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/>"#
}

fn write_common_properties<W: Write + std::io::Seek>(package: &mut Package<W>) -> Result<()> {
    package.part(
        "docProps/core.xml",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Document SVG</dc:title><dc:creator>document-svg</dc:creator><cp:lastModifiedBy>document-svg</cp:lastModifiedBy></cp:coreProperties>"#,
    )?;
    package.part(
        "docProps/app.xml",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"><Application>document-svg</Application><AppVersion>0.1</AppVersion></Properties>"#,
    )?;
    Ok(())
}

/// One slide's part, relationships and media, ready to be stored.
struct SlideParts<'a> {
    /// The children of the slide's shape tree.
    shapes: String,
    /// The slide background, when the page had one.
    background: Option<String>,
    /// Relationships after the layout's `rId1`, in `rId2…` order.
    relationships: Vec<(&'static str, String)>,
    media: Vec<(String, Cow<'a, [u8]>)>,
}

const IMAGE_RELATIONSHIP: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";

fn write_pptx<W: Write + std::io::Seek>(package: &mut Package<W>, pages: &[SvgPage]) -> Result<()> {
    write_pptx_package(package, pages, |number, page, first| {
        picture_slide(number, page, first)
    })
}

/// A slide holding the page as one picture, SVG first with a PNG fallback.
fn picture_slide<'a>(number: usize, page: &'a SvgPage, first: &SvgPage) -> Result<SlideParts<'a>> {
    let (x, y, cx, cy) = fit_rect(
        page.width_points,
        page.height_points,
        first.width_points,
        first.height_points,
    );
    Ok(SlideParts {
        shapes: format!(
            r#"<mc:AlternateContent><mc:Choice Requires="asvg">{choice}</mc:Choice><mc:Fallback>{fallback}</mc:Fallback></mc:AlternateContent>"#,
            choice = pptx_svg_picture(number, x, y, cx, cy, true),
            fallback = pptx_svg_picture(number, x, y, cx, cy, false),
        ),
        background: None,
        relationships: vec![
            (IMAGE_RELATIONSHIP, format!("../media/image{number}.svg")),
            (
                IMAGE_RELATIONSHIP,
                format!("../media/image{number}-fallback.png"),
            ),
        ],
        media: vec![
            (
                format!("ppt/media/image{number}.svg"),
                Cow::Borrowed(page.bytes.as_slice()),
            ),
            (
                format!("ppt/media/image{number}-fallback.png"),
                Cow::Owned(page.fallback_png_bytes()?.into_owned()),
            ),
        ],
    })
}

fn write_pptx_package<'a, W: Write + std::io::Seek>(
    package: &mut Package<W>,
    pages: &'a [SvgPage],
    mut slide_for: impl FnMut(usize, &'a SvgPage, &'a SvgPage) -> Result<SlideParts<'a>>,
) -> Result<()> {
    let mut overrides = String::new();
    let mut slide_ids = String::new();
    let mut presentation_rels = String::new();
    for (index, _) in pages.iter().enumerate() {
        let number = index + 1;
        overrides.push_str(&format!(r#"<Override PartName="/ppt/slides/slide{number}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>"#));
        slide_ids.push_str(&format!(
            r#"<p:sldId id="{}" r:id="rId{}"/>"#,
            256 + index,
            number + 1
        ));
        presentation_rels.push_str(&format!(r#"<Relationship Id="rId{}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide{number}.xml"/>"#, number + 1));
    }
    let content_types = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="svg" ContentType="image/svg+xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="jpeg" ContentType="image/jpeg"/><Default Extension="gif" ContentType="image/gif"/><Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/><Override PartName="/ppt/presProps.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presProps+xml"/><Override PartName="/ppt/slideMasters/slideMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"/><Override PartName="/ppt/slideLayouts/slideLayout1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"/><Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>{property_overrides}{overrides}</Types>"#,
        property_overrides = property_content_type_overrides(),
    );
    package.part("[Content_Types].xml", content_types)?;
    package.part(
        "_rels/.rels",
        root_relationships("ppt/presentation.xml", "officeDocument"),
    )?;
    write_common_properties(package)?;
    let first = &pages[0];
    let slide_width = points_to_emu(first.width_points);
    let slide_height = points_to_emu(first.height_points);
    let presentation = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>{slide_ids}</p:sldIdLst><p:sldSz cx="{slide_width}" cy="{slide_height}" type="custom"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#
    );
    package.part("ppt/presentation.xml", presentation)?;
    let presentation_relationships = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="slideMasters/slideMaster1.xml"/>{presentation_rels}<Relationship Id="rId{pres_props_id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/presProps" Target="presProps.xml"/></Relationships>"#,
        pres_props_id = pages.len() + 2,
    );
    package.part(
        "ppt/_rels/presentation.xml.rels",
        presentation_relationships,
    )?;
    package.part("ppt/slideMasters/slideMaster1.xml", pptx_slide_master())?;
    package.part("ppt/slideMasters/_rels/slideMaster1.xml.rels", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="../theme/theme1.xml"/></Relationships>"#)?;
    package.part("ppt/slideLayouts/slideLayout1.xml", pptx_slide_layout())?;
    package.part("ppt/slideLayouts/_rels/slideLayout1.xml.rels", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="../slideMasters/slideMaster1.xml"/></Relationships>"#)?;
    package.part("ppt/theme/theme1.xml", pptx_theme())?;
    package.part(
        "ppt/presProps.xml",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentationPr xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:showPr useTimings="0"/></p:presentationPr>"#,
    )?;
    for (index, page) in pages.iter().enumerate() {
        let number = index + 1;
        let parts = slide_for(number, page, first)?;
        let background = parts.background.unwrap_or_default();
        let slide = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main"><p:cSld>{background}<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>{shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#,
            shapes = parts.shapes,
        );
        package.part(&format!("ppt/slides/slide{number}.xml"), slide)?;
        let mut relationships = String::from(
            r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>"#,
        );
        for (offset, (kind, target)) in parts.relationships.iter().enumerate() {
            relationships.push_str(&format!(
                r#"<Relationship Id="rId{}" Type="{kind}" Target="{target}"/>"#,
                offset + 2
            ));
        }
        package.part(
            &format!("ppt/slides/_rels/slide{number}.xml.rels"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{relationships}</Relationships>"#
            ),
        )?;
        for (name, bytes) in &parts.media {
            package.part(name, bytes.as_ref())?;
        }
    }
    Ok(())
}

fn pptx_svg_picture(number: usize, x: i64, y: i64, cx: i64, cy: i64, svg: bool) -> String {
    let extension = if svg {
        r#"<a:extLst><a:ext uri="{96DAC541-7B7A-43D3-8B79-37D633B846F1}"><asvg:svgBlip r:embed="rId2"/></a:ext></a:extLst>"#
    } else {
        ""
    };
    format!(
        r#"<p:pic><p:nvPicPr><p:cNvPr id="2" name="SVG page {number}"/><p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId3">{extension}</a:blip><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></p:spPr></p:pic>"#
    )
}

fn pptx_slide_master() -> &'static str {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldMaster xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr></p:spTree></p:cSld><p:clrMap accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" bg1="lt1" bg2="lt2" folHlink="folHlink" hlink="hlink" tx1="dk1" tx2="dk2"/><p:sldLayoutIdLst><p:sldLayoutId id="1" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>"#
}

fn pptx_slide_layout() -> &'static str {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldLayout xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" type="blank" preserve="1"><p:cSld name="Blank"><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"#
}

fn pptx_theme() -> &'static str {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Document SVG"><a:themeElements><a:clrScheme name="Document SVG"><a:dk1><a:srgbClr val="000000"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="1F1F1F"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2><a:accent1><a:srgbClr val="4472C4"/></a:accent1><a:accent2><a:srgbClr val="ED7D31"/></a:accent2><a:accent3><a:srgbClr val="A5A5A5"/></a:accent3><a:accent4><a:srgbClr val="FFC000"/></a:accent4><a:accent5><a:srgbClr val="5B9BD5"/></a:accent5><a:accent6><a:srgbClr val="70AD47"/></a:accent6><a:hlink><a:srgbClr val="0563C1"/></a:hlink><a:folHlink><a:srgbClr val="954F72"/></a:folHlink></a:clrScheme><a:fontScheme name="Document SVG"><a:majorFont><a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont><a:minorFont><a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont></a:fontScheme><a:fmtScheme name="Document SVG"><a:fillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:fillStyleLst><a:lnStyleLst><a:ln w="9525"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln><a:ln w="25400"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln><a:ln w="38100"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln></a:lnStyleLst><a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst><a:bgFillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#
}

fn write_docx<W: Write + std::io::Seek>(package: &mut Package<W>, pages: &[SvgPage]) -> Result<()> {
    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="svg" ContentType="image/svg+xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/><Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    package.part("[Content_Types].xml", content_types)?;
    package.part(
        "_rels/.rels",
        root_relationships("word/document.xml", "officeDocument"),
    )?;
    write_common_properties(package)?;
    let mut body = String::new();
    let mut relationships = String::new();
    for (index, page) in pages.iter().enumerate() {
        let number = index + 1;
        let cx = points_to_emu(page.width_points);
        let cy = points_to_emu(page.height_points);
        body.push_str("<w:p><w:pPr><w:spacing w:before=\"0\" w:after=\"0\"/>");
        if number < pages.len() {
            body.push_str(&docx_section_properties(page, true));
        }
        body.push_str("</w:pPr>");
        let png_rel = number * 2 - 1;
        let svg_rel = number * 2;
        body.push_str(&format!(r#"<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="{number}" name="SVG page {number}"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{number}" name="SVG page {number}"/><pic:cNvPicPr><a:picLocks noChangeAspect="1"/></pic:cNvPicPr></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId{png_rel}"><a:extLst><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}"><asvg:svgBlip r:embed="rId{svg_rel}"/></a:ext></a:extLst></a:blip><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#));
        relationships.push_str(&format!(r#"<Relationship Id="rId{png_rel}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image{number}-fallback.png"/><Relationship Id="rId{svg_rel}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image{number}.svg"/>"#));
        package.part(&format!("word/media/image{number}.svg"), &page.bytes)?;
        let fallback_png = page.fallback_png_bytes()?;
        package.part(
            &format!("word/media/image{number}-fallback.png"),
            fallback_png.as_ref(),
        )?;
    }
    let final_section = docx_section_properties(&pages[pages.len() - 1], false);
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main"><w:body>{body}{final_section}</w:body></w:document>"#
    );
    package.part("word/document.xml", document)?;
    package.part("word/_rels/document.xml.rels", format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{relationships}</Relationships>"#))?;
    Ok(())
}

fn docx_section_properties(page: &SvgPage, section_break: bool) -> String {
    let page_width = points_to_twips(page.width_points);
    let page_height = points_to_twips(page.height_points);
    let orientation = if page.width_points > page.height_points {
        r#" w:orient="landscape""#
    } else {
        ""
    };
    let section_type = if section_break {
        r#"<w:type w:val="nextPage"/>"#
    } else {
        ""
    };
    format!(
        r#"<w:sectPr>{section_type}<w:pgSz w:w="{page_width}" w:h="{page_height}"{orientation}/><w:pgMar w:top="0" w:right="0" w:bottom="0" w:left="0" w:header="0" w:footer="0" w:gutter="0"/></w:sectPr>"#
    )
}

fn write_xlsx<W: Write + std::io::Seek>(package: &mut Package<W>, pages: &[SvgPage]) -> Result<()> {
    let mut overrides = String::new();
    let mut sheets = String::new();
    let mut workbook_rels = String::new();
    for (index, _) in pages.iter().enumerate() {
        let number = index + 1;
        overrides.push_str(&format!(r#"<Override PartName="/xl/worksheets/sheet{number}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/drawings/drawing{number}.xml" ContentType="application/vnd.openxmlformats-officedocument.drawing+xml"/>"#));
        sheets.push_str(&format!(
            r#"<sheet name="Page {number}" sheetId="{number}" r:id="rId{number}"/>"#
        ));
        workbook_rels.push_str(&format!(r#"<Relationship Id="rId{number}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{number}.xml"/>"#));
    }
    package.part("[Content_Types].xml", format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="svg" ContentType="image/svg+xml"/><Default Extension="png" ContentType="image/png"/>{property_overrides}<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>{overrides}</Types>"#,
        property_overrides = property_content_type_overrides(),
    ))?;
    package.part(
        "_rels/.rels",
        root_relationships("xl/workbook.xml", "officeDocument"),
    )?;
    write_common_properties(package)?;
    package.part("xl/workbook.xml", format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>{sheets}</sheets></workbook>"#))?;
    package.part("xl/_rels/workbook.xml.rels", format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{workbook_rels}</Relationships>"#))?;
    for (index, page) in pages.iter().enumerate() {
        let number = index + 1;
        let orientation = if page.width_points > page.height_points {
            "landscape"
        } else {
            "portrait"
        };
        package.part(&format!("xl/worksheets/sheet{number}.xml"), format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheetPr><pageSetUpPr fitToPage="1"/></sheetPr><dimension ref="A1"/><sheetViews><sheetView workbookViewId="0"/></sheetViews><sheetFormatPr defaultRowHeight="15"/><sheetData/><pageMargins left="0.25" right="0.25" top="0.25" bottom="0.25" header="0" footer="0"/><pageSetup paperSize="9" orientation="{orientation}" fitToWidth="1" fitToHeight="1"/><drawing r:id="rId1"/></worksheet>"#))?;
        package.part(&format!("xl/worksheets/_rels/sheet{number}.xml.rels"), format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing{number}.xml"/></Relationships>"#))?;
        let cx = points_to_emu(page.width_points);
        let cy = points_to_emu(page.height_points);
        package.part(&format!("xl/drawings/drawing{number}.xml"), format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main"><xdr:absoluteAnchor><xdr:pos x="0" y="0"/><xdr:ext cx="{cx}" cy="{cy}"/><xdr:pic><xdr:nvPicPr><xdr:cNvPr id="1" name="SVG page {number}"/><xdr:cNvPicPr><a:picLocks noChangeAspect="1"/></xdr:cNvPicPr></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="rId1"><a:extLst><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}"><asvg:svgBlip r:embed="rId2"/></a:ext></a:extLst></a:blip><a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></xdr:spPr></xdr:pic><xdr:clientData/></xdr:absoluteAnchor></xdr:wsDr>"#))?;
        package.part(&format!("xl/drawings/_rels/drawing{number}.xml.rels"), format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image{number}-fallback.png"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image{number}.svg"/></Relationships>"#))?;
        package.part(&format!("xl/media/image{number}.svg"), &page.bytes)?;
        let fallback_png = page.fallback_png_bytes()?;
        package.part(
            &format!("xl/media/image{number}-fallback.png"),
            fallback_png.as_ref(),
        )?;
    }
    Ok(())
}

fn points_to_emu(points: f64) -> i64 {
    (points * EMU_PER_POINT).round().clamp(1.0, i64::MAX as f64) as i64
}

fn points_to_twips(points: f64) -> i64 {
    (points * 20.0).round().clamp(1.0, 31_680.0) as i64
}

fn fit_rect(
    width: f64,
    height: f64,
    container_width: f64,
    container_height: f64,
) -> (i64, i64, i64, i64) {
    let scale = (container_width / width).min(container_height / height);
    let width = width * scale;
    let height = height * scale;
    let x = (container_width - width) / 2.0;
    let y = (container_height - height) / 2.0;
    (
        points_to_emu(x),
        points_to_emu(y),
        points_to_emu(width),
        points_to_emu(height),
    )
}

// ---------------------------------------------------------------------------
// draw.io
// ---------------------------------------------------------------------------

/// draw.io lays out in CSS pixels; SVG pages arrive in points.
const PIXELS_PER_POINT: f64 = 4.0 / 3.0;
/// Upper bound on one page's embedded diagram source.
const MAX_EMBEDDED_SOURCE_BYTES: usize = 32 * 1024 * 1024;

/// The `<diagram>` elements of the draw.io source an SVG carries.
///
/// draw.io puts a copy of the diagram in the root element's `content`
/// attribute when "Include a copy of my diagram" is on, which is what makes an
/// exported SVG openable as a diagram again. Returns an empty list for an SVG
/// that carries no source, which the caller turns into an embedded picture.
fn embedded_diagrams(bytes: &[u8]) -> Result<Vec<String>> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let source = loop {
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start) => {
                if local_name(start.name().as_ref()) != b"svg" {
                    return Ok(Vec::new());
                }
                break attribute(&start, b"content");
            }
            Event::Eof => return Ok(Vec::new()),
            _ => {}
        }
    };
    let Some(source) = source.filter(|value| !value.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    if source.len() > MAX_EMBEDDED_SOURCE_BYTES {
        return Err(Error::LimitExceeded(format!(
            "embedded diagram source is {} bytes; maximum is {MAX_EMBEDDED_SOURCE_BYTES} bytes",
            source.len()
        )));
    }
    // Releases before 2018 stored the copy as `encodeURIComponent` output
    // rather than as the diagram itself, and those exports are still in
    // circulation.
    let source = if source.trim_start().starts_with('<') {
        source
    } else {
        match crate::drawio::percent_decode(&source) {
            Ok(decoded) => decoded,
            // Other converters keep their own source in `content` too: this
            // one writes DOT or Mermaid text there. That is not a draw.io copy,
            // so the page is handled like any SVG without one.
            Err(_) => return Ok(Vec::new()),
        }
    };
    if !source.trim_start().starts_with('<') {
        return Ok(Vec::new());
    }
    split_embedded_diagrams(&source)
}

/// Take the `<diagram>` elements out of an embedded `mxfile` verbatim.
///
/// The source is data that arrived inside someone else's SVG, so it is parsed
/// before it is trusted: anything that is not a well-formed `mxfile` carrying
/// diagrams, or that declares a document type, is refused rather than copied
/// into the output.
fn split_embedded_diagrams(source: &str) -> Result<Vec<String>> {
    let bytes = source.as_bytes();
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut diagrams = Vec::new();
    let mut open = None::<usize>;
    let mut depth = 0usize;
    let mut saw_mxfile = false;
    loop {
        let position = usize::try_from(reader.buffer_position()).unwrap_or(usize::MAX);
        match reader.read_event_into(&mut buffer).map_err(|error| {
            Error::InvalidInput(format!("embedded diagram source is not valid XML: {error}"))
        })? {
            Event::DocType(_) | Event::PI(_) => {
                return Err(Error::InvalidInput(
                    "embedded diagram source may not declare a document type".into(),
                ));
            }
            Event::Start(start) => {
                let name = local_name(start.name().as_ref()).to_vec();
                if name == b"mxfile" {
                    saw_mxfile = true;
                } else if name == b"diagram" && open.is_none() {
                    open = Some(position);
                    depth = 0;
                } else if open.is_some() {
                    depth += 1;
                }
            }
            Event::End(end) => {
                if local_name(end.name().as_ref()) == b"diagram" && depth == 0 {
                    if let Some(start_offset) = open.take() {
                        let element = source
                            .get(
                                start_offset
                                    ..usize::try_from(reader.buffer_position())
                                        .unwrap_or(usize::MAX),
                            )
                            .unwrap_or_default();
                        diagrams.push(element.to_owned());
                    }
                } else if open.is_some() {
                    depth = depth.saturating_sub(1);
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    if !saw_mxfile || diagrams.is_empty() {
        return Err(Error::InvalidInput(
            "embedded diagram source is not an mxfile with diagrams".into(),
        ));
    }
    Ok(diagrams)
}

fn write_drawio(pages: &[SvgPage]) -> String {
    let mut diagrams = String::new();
    let mut count = 0usize;
    for (index, page) in pages.iter().enumerate() {
        let number = index + 1;
        if page.diagrams.is_empty() {
            diagrams.push_str(&drawio_picture_diagram(page, number));
            count += 1;
        } else {
            for diagram in &page.diagrams {
                diagrams.push_str(diagram);
                count += 1;
            }
        }
    }
    format!(
        "<mxfile host=\"document-svg\" agent=\"document-svg {}\" type=\"device\" pages=\"{count}\">{diagrams}</mxfile>\n",
        env!("CARGO_PKG_VERSION")
    )
}

/// One page held as a picture, for an SVG that arrived without its source.
///
/// draw.io stores a picture shape's data URI in the style, and reads the
/// `data:<mime>,<base64>` spelling it writes itself.
fn drawio_picture_diagram(page: &SvgPage, number: usize) -> String {
    let width = (page.width_points * PIXELS_PER_POINT).round().max(1.0);
    let height = (page.height_points * PIXELS_PER_POINT).round().max(1.0);
    let encoded = base64::engine::general_purpose::STANDARD.encode(&page.bytes);
    format!(
        "<diagram id=\"page-{number}\" name=\"Page {number}\">\
         <mxGraphModel dx=\"{width}\" dy=\"{height}\" grid=\"0\" gridSize=\"10\" guides=\"1\" \
         tooltips=\"1\" connect=\"1\" arrows=\"1\" fold=\"1\" page=\"1\" pageScale=\"1\" \
         pageWidth=\"{width}\" pageHeight=\"{height}\" math=\"0\" shadow=\"0\">\
         <root><mxCell id=\"0\"/><mxCell id=\"1\" parent=\"0\"/>\
         <mxCell id=\"page-{number}-image\" value=\"\" \
         style=\"shape=image;verticalLabelPosition=bottom;verticalAlign=top;imageAspect=0;aspect=fixed;image=data:image/svg+xml,{encoded}\" \
         vertex=\"1\" parent=\"1\">\
         <mxGeometry x=\"0\" y=\"0\" width=\"{width}\" height=\"{height}\" as=\"geometry\"/>\
         </mxCell></root></mxGraphModel></diagram>"
    )
}

/// Collect one `<style>` element's content, bounded so a pathological document
/// cannot make the check itself the problem.
fn push_style_text(buffer: &mut String, value: &str) -> Result<()> {
    const MAX_STYLE_BYTES: usize = 4 * 1024 * 1024;
    if buffer.len().saturating_add(value.len()) > MAX_STYLE_BYTES {
        return Err(Error::LimitExceeded(format!(
            "SVG style content exceeds {MAX_STYLE_BYTES} bytes"
        )));
    }
    buffer.push_str(value);
    Ok(())
}

fn write_pdf(pages: &[SvgPage], writer: &mut std::fs::File) -> Result<()> {
    let mut document = Document::with_version("1.4");
    let pages_id = document.add_object(lopdf::Dictionary::new());
    let mut page_ids = Vec::with_capacity(pages.len());

    for page in pages {
        let width_pts = if page.width_points > 0.0 {
            page.width_points
        } else {
            612.0
        };
        let height_pts = if page.height_points > 0.0 {
            page.height_points
        } else {
            792.0
        };

        if page.fallback_png.is_empty() {
            return Err(Error::InvalidInput(
                "missing raster fallback for PDF page".into(),
            ));
        }

        let decoder = png::Decoder::new(Cursor::new(page.fallback_png.as_slice()));
        let mut reader = decoder.read_info().map_err(|e| {
            Error::InvalidInput(format!("failed to read fallback PNG info for PDF: {e}"))
        })?;
        let output_size = reader
            .output_buffer_size()
            .ok_or_else(|| Error::InvalidInput("PNG output buffer size overflow".into()))?;
        let mut img_buf = vec![0u8; output_size];
        let info = reader.next_frame(&mut img_buf).map_err(|e| {
            Error::InvalidInput(format!("failed to decode fallback PNG frame for PDF: {e}"))
        })?;
        let img_bytes = &img_buf[..info.buffer_size()];

        let mut rgb = Vec::with_capacity((info.width * info.height * 3) as usize);
        let mut alpha = Vec::with_capacity((info.width * info.height) as usize);
        let mut has_transparency = false;

        match info.color_type {
            png::ColorType::Rgba => {
                for chunk in img_bytes.chunks_exact(4) {
                    rgb.push(chunk[0]);
                    rgb.push(chunk[1]);
                    rgb.push(chunk[2]);
                    let a = chunk[3];
                    if a < 255 {
                        has_transparency = true;
                    }
                    alpha.push(a);
                }
            }
            png::ColorType::Rgb => {
                rgb.extend_from_slice(img_bytes);
            }
            png::ColorType::GrayscaleAlpha => {
                for chunk in img_bytes.chunks_exact(2) {
                    let g = chunk[0];
                    rgb.push(g);
                    rgb.push(g);
                    rgb.push(g);
                    let a = chunk[1];
                    if a < 255 {
                        has_transparency = true;
                    }
                    alpha.push(a);
                }
            }
            png::ColorType::Grayscale => {
                for &g in img_bytes {
                    rgb.push(g);
                    rgb.push(g);
                    rgb.push(g);
                }
            }
            _ => {
                rgb.extend_from_slice(img_bytes);
            }
        }

        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&rgb)?;
        let compressed_rgb = encoder.finish()?;

        let mut image_dict = lopdf::dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => info.width as i64,
            "Height" => info.height as i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
            "Filter" => "FlateDecode",
        };

        if has_transparency {
            let mut smask_encoder = ZlibEncoder::new(Vec::new(), Compression::default());
            smask_encoder.write_all(&alpha)?;
            let compressed_alpha = smask_encoder.finish()?;

            let smask_dict = lopdf::dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => info.width as i64,
                "Height" => info.height as i64,
                "ColorSpace" => "DeviceGray",
                "BitsPerComponent" => 8,
                "Filter" => "FlateDecode",
            };
            let smask_stream = Stream::new(smask_dict, compressed_alpha);
            let smask_id = document.add_object(smask_stream);
            image_dict.set("SMask", Object::Reference(smask_id));
        }

        let image_stream = Stream::new(image_dict, compressed_rgb);
        let image_id = document.add_object(image_stream);

        let content_ops = format!(
            "q {:.2} 0 0 {:.2} 0 0 cm /Im1 Do Q\n",
            width_pts, height_pts
        );
        let content_stream = Stream::new(lopdf::Dictionary::new(), content_ops.into_bytes());
        let content_id = document.add_object(content_stream);

        let page_dict = lopdf::dictionary! {
            "Type" => "Page",
            "Parent" => Object::Reference(pages_id),
            "MediaBox" => vec![0.into(), 0.into(), width_pts.into(), height_pts.into()],
            "Contents" => Object::Reference(content_id),
            "Resources" => lopdf::dictionary! {
                "XObject" => lopdf::dictionary! {
                    "Im1" => Object::Reference(image_id),
                },
            },
        };
        let page_id = document.add_object(page_dict);
        page_ids.push(page_id);
    }

    let pages_dict = lopdf::dictionary! {
        "Type" => "Pages",
        "Kids" => page_ids.into_iter().map(Object::Reference).collect::<Vec<_>>(),
        "Count" => pages.len() as i64,
    };
    document.set_object(pages_id, pages_dict);

    let catalog_dict = lopdf::dictionary! {
        "Type" => "Catalog",
        "Pages" => Object::Reference(pages_id),
    };
    let catalog_id = document.add_object(catalog_dict);
    document.trailer.set("Root", Object::Reference(catalog_id));

    document.save_to(writer)?;

    Ok(())
}

#[cfg(test)]
mod fallback_tests {
    use super::*;

    #[test]
    fn generic_fonts_use_installed_families_only_when_the_mapping_is_missing() {
        use resvg::usvg::fontdb::{Database, FaceInfo, Family, ID, Language, Source};
        let mut db = Database::new();
        db.set_sans_serif_family("Absent");
        db.set_serif_family("Absent Serif");
        resolve_missing_generic_fonts(&mut db);
        assert_eq!(db.family_name(&Family::SansSerif), "Absent");
        assert_eq!(db.family_name(&Family::Serif), "Absent Serif");

        // Only the family metadata is queried. No system font or font
        // file is needed to verify the choice and the user's preference.
        for name in [
            "DejaVu Sans",
            "Chosen Sans",
            "Liberation Serif",
            "Chosen Serif",
        ] {
            db.push_face_info(FaceInfo {
                id: ID::dummy(),
                source: Source::Binary(std::sync::Arc::new(Vec::<u8>::new())),
                index: 0,
                families: vec![(name.into(), Language::English_UnitedStates)],
                post_script_name: name.into(),
                style: Default::default(),
                weight: Default::default(),
                stretch: Default::default(),
                monospaced: false,
            });
        }
        resolve_missing_generic_fonts(&mut db);
        assert_eq!(db.family_name(&Family::SansSerif), "DejaVu Sans");
        assert_eq!(db.family_name(&Family::Serif), "Liberation Serif");
        db.set_sans_serif_family("Chosen Sans");
        db.set_serif_family("Chosen Serif");
        resolve_missing_generic_fonts(&mut db);
        assert_eq!(db.family_name(&Family::SansSerif), "Chosen Sans");
        assert_eq!(db.family_name(&Family::Serif), "Chosen Serif");
    }

    #[test]
    fn spooled_png_keeps_bytes_and_cleans_up() {
        let mut resident = 0;
        let (small, no_spool) =
            store_fallback_png(vec![1, 2, 3], ReverseFormat::Pptx, &mut resident, 4).unwrap();
        assert_eq!(small, [1, 2, 3]);
        assert!(no_spool.is_none());
        assert_eq!(resident, 3);

        let (large, spool) =
            store_fallback_png(vec![4, 5, 6], ReverseFormat::Pptx, &mut resident, 4).unwrap();
        assert!(large.is_empty());
        assert_eq!(resident, 3);
        let spool = spool.unwrap();
        let spool_path = spool.path().to_path_buf();
        let page = SvgPage {
            bytes: Vec::new(),
            fallback_png: large,
            fallback_png_spool: Some(spool),
            fallback_webp: Vec::new(),
            width_points: 1.0,
            height_points: 1.0,
            diagrams: Vec::new(),
        };
        assert_eq!(page.fallback_png_bytes().unwrap().as_ref(), [4, 5, 6]);
        drop(page);
        assert!(!spool_path.exists());

        let (png, no_spool) =
            store_fallback_png(vec![7, 8, 9, 10, 11], ReverseFormat::Png, &mut resident, 4)
                .unwrap();
        assert_eq!(png, [7, 8, 9, 10, 11]);
        assert!(no_spool.is_none());
    }
}

#[cfg(test)]
mod css_reference_tests {
    use super::*;

    #[test]
    fn text_attributes_may_hold_backslashes_and_comment_markers() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><text x="1" y="5" aria-label="C:\Users\me /* note */" data-source-id="font:\F1"><tspan>C:\Users\me</tspan></text></svg>"#;
        validate_svg_document(svg, 0).unwrap();
    }

    #[test]
    fn style_and_presentation_attributes_stay_checked() {
        for attribute in [
            r#"style="fill:u\rl(https://example.com/x)""#,
            r#"fill="u\rl(https://example.com/x)""#,
            r#"style="fill:red/* x */""#,
        ] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="5" height="5" {attribute}/></svg>"#
            );
            assert!(
                validate_svg_document(svg.as_bytes(), 0).is_err(),
                "{attribute}"
            );
        }
    }
}
