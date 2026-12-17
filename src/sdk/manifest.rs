//! The document manifest and the per-page element index, built straight
//! from the [`crate::ir::Page`] a reader drew.
//!
//! The manifest says which source bytes were converted (`sourceSha256`), by
//! which converter with which options (`converter`), and how each page is
//! laid out: its size, `viewBox`, the matrices between its coordinate
//! spaces and the reader's warnings. The element index lists every drawn
//! node of a page with a stable id, its parent, paint order, role, source
//! reference where the reader recorded one, its box on the page and its
//! text. Boxes of text are estimated from the font size and are marked
//! `approximate`; they are never presented as exact glyph outlines.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::ir::{IDENTITY, Matrix, Node, Page, Paint, TextAnchor, compose};
use crate::{ConvertOptions, Result};

use super::SCHEMA_VERSION;
use super::geometry::{Bounds, Point, Rect, path_bounds};
use super::locator::{SourceLocator, SourceLocatorCapability, format_capability, locate};

/// Everything about a converted document that annotations anchor to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentManifest {
    pub schema_version: String,
    /// The caller's id for the document, or `doc-` and the start of the
    /// source hash.
    pub document_id: String,
    /// SHA-256 of the source bytes, lower-case hex: the source identity.
    pub source_sha256: String,
    pub source_name: String,
    /// The detected format, lower case (`pdf`, `pptx`, `drawio`, ...).
    pub source_format: String,
    pub source_bytes: u64,
    /// The display identity: the same source drawn by the same converter
    /// version with the same options. Page geometry and element ids are
    /// only comparable between manifests with the same rendition id.
    pub rendition_id: String,
    pub converter: ConverterInfo,
    pub coordinate_system: CoordinateSystemInfo,
    pub page_count: usize,
    pub pages: Vec<PageManifest>,
    /// Document-level conversion warnings. A page that drew with warnings is
    /// approximate where they say.
    pub warnings: Vec<String>,
    pub source_locators: SourceLocatorCapability,
}

impl DocumentManifest {
    /// The page with this id.
    #[must_use]
    pub fn page(&self, page_id: &str) -> Option<&PageManifest> {
        self.pages.iter().find(|page| page.page_id == page_id)
    }
}

/// Which converter drew the pages, and with what.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConverterInfo {
    pub name: String,
    pub version: String,
    /// `sha256:` and the hash of `options` as compact JSON.
    pub options_digest: String,
    pub options: OptionsSummary,
}

/// The conversion options that change what is drawn. Limits and job counts
/// are left out: they decide whether a conversion succeeds, not its result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptionsSummary {
    pub include_metadata: bool,
    pub precision: usize,
    pub outline_embedded_pdf_text: bool,
    pub embed_drawio_source: bool,
    pub raster_tones: u8,
    pub raster_fidelity: String,
    /// File names of the stencil libraries given; their contents are not
    /// hashed.
    pub stencils: Vec<String>,
}

impl OptionsSummary {
    #[must_use]
    pub fn from_options(options: &ConvertOptions) -> Self {
        Self {
            include_metadata: options.include_metadata,
            precision: options.precision.min(12),
            outline_embedded_pdf_text: options.outline_embedded_pdf_text,
            embed_drawio_source: options.embed_drawio_source,
            raster_tones: options.raster_tones.clamp(1, 16),
            raster_fidelity: match options.raster_fidelity {
                crate::RasterFidelity::Standard => "standard",
                crate::RasterFidelity::High => "high",
            }
            .into(),
            stencils: options
                .stencil_paths
                .iter()
                .map(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default()
                })
                .collect(),
        }
    }

    /// `sha256:` and the hash of these options as compact JSON.
    #[must_use]
    pub fn digest(&self) -> String {
        let json = serde_json::to_string(self).unwrap_or_default();
        format!("sha256:{}", sha256_hex(json.as_bytes()))
    }
}

/// A fixed description of the canonical space, repeated in every manifest
/// so a reader of the JSON alone knows how to read the numbers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoordinateSystemInfo {
    pub unit: String,
    pub origin: String,
    pub y_axis: String,
    pub matrix: String,
    pub normalized: String,
}

impl Default for CoordinateSystemInfo {
    fn default() -> Self {
        Self {
            unit: "pt".into(),
            origin: "top-left".into(),
            y_axis: "down".into(),
            matrix: "[a, b, c, d, e, f] maps (x, y) to (a*x + c*y + e, b*x + d*y + f)".into(),
            normalized: "x / page width and y / page height, 0..1, top-left origin".into(),
        }
    }
}

/// One page of the manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageManifest {
    /// `page-0001` for page 1, as the page SVG is named.
    pub page_id: String,
    pub number: usize,
    /// Width in points.
    pub width: f64,
    /// Height in points.
    pub height: f64,
    /// The page SVG's `viewBox`: `[min-x, min-y, width, height]`.
    pub view_box: [f64; 4],
    /// The page SVG's file name, as `docsvg` writes it.
    pub svg: String,
    /// The file name of the page's element index, as
    /// [`write_indexed`] writes it.
    pub elements: String,
    /// SHA-256 of the page SVG, when it was written with the manifest: the
    /// identity of what is displayed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg_sha256: Option<String>,
    pub transforms: PageTransforms,
    /// The source document's coordinate space, when the reader records one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_space: Option<SourceSpaceInfo>,
    pub element_count: usize,
    /// True when the element index stopped at its limit.
    #[serde(default)]
    pub elements_truncated: bool,
    /// Length of the page text in Unicode code points.
    pub text_length: usize,
    pub warnings: Vec<String>,
}

/// The matrices between a page's spaces.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageTransforms {
    /// Page points to 0..1.
    pub page_to_normalized: Matrix,
    /// The page SVG's user space to page points. The identity for every
    /// page docsvg writes; kept so a client never has to assume it.
    pub svg_user_to_page: Matrix,
}

impl PageTransforms {
    pub(crate) fn page_to_normalized_inverse(&self) -> Matrix {
        super::geometry::invert(self.page_to_normalized).unwrap_or(IDENTITY)
    }
}

/// A source coordinate space and its matrix to page points.
///
/// Coordinates in this space are the source's own, untouched: for a PDF,
/// user space as the file's boxes and content give it. `to_page` is the only
/// conversion to points. In particular a PDF page with `/UserUnit` other
/// than 1 keeps `unit` `"pt"` and a `visible_box` in raw user space units,
/// and the scale is in `to_page` (issue #548); no field of this type was
/// renamed, relabelled or added for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceSpaceInfo {
    /// `pdf-user-space`, `dxf-model-space` or `svg-user-space`.
    pub name: String,
    /// The space's nominal unit, a label and not a conversion factor: `pt`
    /// for every PDF (the user space unit before `/UserUnit`), `px` or
    /// `drawing-unit` elsewhere. Do not read lengths in points off it.
    pub unit: String,
    /// Source point to page point: for a PDF the `/UserUnit` scale, the
    /// `/Rotate` turn, the flip to y down and the visible box's origin.
    pub to_page: Matrix,
    /// The part of the space the page shows, `[x0, y0, x1, y1]` in raw
    /// source coordinates (a PDF's visible CropBox as the file gives it).
    /// `to_page` takes its corners to the corners of the page in points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_box: Option<[f64; 4]>,
    /// Degrees clockwise the reader turned the page (PDF /Rotate).
    #[serde(default)]
    pub rotation: i32,
}

/// The drawn elements of one page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElementIndex {
    pub schema_version: String,
    pub document_id: String,
    pub page_id: String,
    pub page_number: usize,
    pub width: f64,
    pub height: f64,
    /// The page text: the text of every text element in paint order, one
    /// per line. Text position selectors count Unicode code points in it.
    pub text: String,
    /// True when the index stopped at its element limit.
    #[serde(default)]
    pub truncated: bool,
    pub elements: Vec<ElementEntry>,
}

impl ElementIndex {
    /// The element with this id.
    #[must_use]
    pub fn element(&self, element_id: &str) -> Option<&ElementEntry> {
        self.elements
            .iter()
            .find(|element| element.element_id == element_id)
    }

    /// The element and every element under it.
    #[must_use]
    pub fn subtree(&self, element_id: &str) -> Vec<&ElementEntry> {
        let Some(root) = self.element(element_id) else {
            return Vec::new();
        };
        let mut ids = vec![root.element_id.as_str()];
        let mut found = vec![root];
        for element in &self.elements {
            if element.paint_order > root.paint_order
                && let Some(parent) = &element.parent_id
                && ids.contains(&parent.as_str())
            {
                ids.push(&element.element_id);
                found.push(element);
            }
        }
        found
    }
}

/// What kind of IR node an element is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeType {
    Path,
    Text,
    Image,
    Group,
}

/// One drawn element.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElementEntry {
    /// Unique on the page and the same every time the same source is drawn
    /// with the same converter and options. It is the SVG `id` when the
    /// element has a unique one, else `@` and its path of child indices
    /// from the page root, such as `@3.0.2`.
    pub element_id: String,
    /// The element's `id` in the page SVG, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub depth: usize,
    /// Position in drawing order: later elements are drawn above earlier.
    pub paint_order: usize,
    pub node_type: NodeType,
    /// The reader's semantic role, or the node type when it gave none.
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<SourceLocator>,
    /// The element's box on the page, in page points, before clipping.
    /// Strokes are not included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    /// For text and images: the element's own rectangle on the page, which
    /// is a rotated quadrilateral when the element is rotated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quad: Option<[Point; 4]>,
    /// Local coordinates to page points.
    pub transform: Matrix,
    pub visible: bool,
    pub opacity: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_id: Option<String>,
    /// The page-space box of the clip in effect, nested clips intersected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_bbox: Option<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask_id: Option<String>,
    /// True when `bbox` is an estimate rather than the drawn geometry.
    pub approximate: bool,
    /// Why `bbox` is approximate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approximation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// `[start, end)` of `text` in the page text, in code points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_range: Option<[usize; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_text: Option<String>,
}

/// Where the source bytes came from, for a manifest built from pages
/// drawn elsewhere.
#[derive(Clone, Debug)]
pub struct SourceDescription {
    pub name: String,
    /// Lower case, such as `pdf`.
    pub format: String,
    pub sha256: String,
    pub bytes: u64,
}

impl SourceDescription {
    /// Describes `bytes` named `name` of `format`.
    #[must_use]
    pub fn of_bytes(name: &str, format: &str, bytes: &[u8]) -> Self {
        Self {
            name: name.into(),
            format: format.to_ascii_lowercase(),
            sha256: sha256_hex(bytes),
            bytes: bytes.len() as u64,
        }
    }
}

/// Choices for building a manifest and index.
#[derive(Clone, Debug)]
pub struct IndexOptions {
    /// The document id to record. Default: `doc-` and the first 16 hex
    /// digits of the source hash.
    pub document_id: Option<String>,
    /// Also write each page as SVG, from the same page model, and record its
    /// hash in the manifest.
    pub include_svg: bool,
    /// Most elements indexed on one page; later ones are left out and the
    /// page is marked truncated.
    pub max_elements_per_page: usize,
}

impl Default for IndexOptions {
    fn default() -> Self {
        Self {
            document_id: None,
            include_svg: false,
            max_elements_per_page: 200_000,
        }
    }
}

/// A converted document: its manifest and, per page, its element index and
/// (when asked for) its SVG.
#[derive(Clone, Debug)]
pub struct IndexedDocument {
    pub manifest: DocumentManifest,
    pub pages: Vec<IndexedPage>,
}

impl IndexedDocument {
    /// The element indexes, page by page.
    #[must_use]
    pub fn indexes(&self) -> Vec<ElementIndex> {
        self.pages
            .iter()
            .map(|page| page.elements.clone())
            .collect()
    }
}

/// One page of an [`IndexedDocument`].
#[derive(Clone, Debug)]
pub struct IndexedPage {
    pub elements: ElementIndex,
    pub svg: Option<String>,
}

/// Lower-case hex SHA-256 of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    crate::digest::sha256_hex(bytes)
}

/// The display identity [`DocumentManifest::rendition_id`] records for a
/// source with this SHA-256 drawn by this converter version with options of
/// this digest ([`OptionsSummary::digest`]). Computed without converting, so
/// a client can tell whether a stored rendition id is still current.
#[must_use]
pub fn rendition_id_for(source_sha256: &str, options_digest: &str) -> String {
    let version = env!("CARGO_PKG_VERSION");
    format!(
        "rend-{}",
        &sha256_hex(format!("{source_sha256}\n{version}\n{options_digest}").as_bytes())[..16]
    )
}

/// The page id docsvg uses for page `number`.
#[must_use]
pub fn page_id(number: usize) -> String {
    format!("page-{number:04}")
}

/// Builds a manifest and element indexes page by page, as a reader emits
/// them.
pub struct DocumentIndexer {
    source: SourceDescription,
    document_id: String,
    options: OptionsSummary,
    svg_options: crate::svg::SvgOptions,
    index_options: IndexOptions,
    pages: Vec<IndexedPage>,
    page_manifests: Vec<PageManifest>,
}

impl DocumentIndexer {
    #[must_use]
    pub fn new(source: SourceDescription, convert: &ConvertOptions, options: IndexOptions) -> Self {
        let document_id = options
            .document_id
            .clone()
            .unwrap_or_else(|| format!("doc-{}", &source.sha256[..source.sha256.len().min(16)]));
        Self {
            source,
            document_id,
            options: OptionsSummary::from_options(convert),
            svg_options: crate::svg::SvgOptions {
                include_metadata: convert.include_metadata,
                precision: convert.precision,
            },
            index_options: options,
            pages: Vec::new(),
            page_manifests: Vec::new(),
        }
    }

    /// Indexes one page. The page should already be cleaned up as the
    /// converters do before writing it (they do so for every page they emit).
    ///
    /// # Errors
    ///
    /// When the page SVG cannot be written.
    pub fn add_page(&mut self, page: &Page) -> Result<()> {
        let id = page_id(page.number);
        let index = index_page(
            page,
            &id,
            &self.document_id,
            &self.source.format,
            self.index_options.max_elements_per_page,
        );
        let svg = if self.index_options.include_svg {
            let mut bytes = Vec::new();
            crate::svg::write_page(page, &mut bytes, self.svg_options)?;
            Some(String::from_utf8(bytes).map_err(|error| {
                crate::Error::InvalidInput(format!("SVG writer produced invalid UTF-8: {error}"))
            })?)
        } else {
            None
        };
        let mut warnings = page.warnings.clone();
        if index.truncated {
            warnings.push(format!(
                "the element index stops at {} elements; later elements are not indexed",
                self.index_options.max_elements_per_page
            ));
        }
        self.page_manifests.push(PageManifest {
            page_id: id.clone(),
            number: page.number,
            width: page.width,
            height: page.height,
            view_box: [0.0, 0.0, page.width, page.height],
            svg: format!("{id}.svg"),
            elements: format!("{id}.elements.json"),
            svg_sha256: svg.as_deref().map(|svg| sha256_hex(svg.as_bytes())),
            transforms: PageTransforms {
                page_to_normalized: [1.0 / page.width, 0.0, 0.0, 1.0 / page.height, 0.0, 0.0],
                svg_user_to_page: IDENTITY,
            },
            source_space: page.source_space.as_ref().map(|space| SourceSpaceInfo {
                name: space.name.clone(),
                unit: space.unit.clone(),
                to_page: space.to_page,
                visible_box: space.visible_box,
                rotation: space.rotation,
            }),
            element_count: index.elements.len(),
            elements_truncated: index.truncated,
            text_length: index.text.chars().count(),
            warnings,
        });
        self.pages.push(IndexedPage {
            elements: index,
            svg,
        });
        Ok(())
    }

    /// The manifest and the pages, with the document's warnings.
    #[must_use]
    pub fn finish(self, warnings: Vec<String>) -> IndexedDocument {
        let version = env!("CARGO_PKG_VERSION");
        let options_digest = self.options.digest();
        let rendition_id = rendition_id_for(&self.source.sha256, &options_digest);
        let elements_total = self
            .pages
            .iter()
            .map(|page| page.elements.elements.len())
            .sum();
        let elements_with_locator = self
            .pages
            .iter()
            .flat_map(|page| &page.elements.elements)
            .filter(|element| element.locator.is_some())
            .count();
        let (granularity, notes) = format_capability(&self.source.format);
        let manifest = DocumentManifest {
            schema_version: SCHEMA_VERSION.into(),
            document_id: self.document_id,
            source_sha256: self.source.sha256,
            source_name: self.source.name,
            source_format: self.source.format.clone(),
            source_bytes: self.source.bytes,
            rendition_id,
            converter: ConverterInfo {
                name: "document-svg".into(),
                version: version.into(),
                options_digest,
                options: self.options,
            },
            coordinate_system: CoordinateSystemInfo::default(),
            page_count: self.page_manifests.len(),
            pages: self.page_manifests,
            warnings,
            source_locators: SourceLocatorCapability {
                format: self.source.format,
                available: elements_with_locator > 0,
                granularity: granularity.into_iter().map(String::from).collect(),
                elements_with_locator,
                elements_total,
                notes: notes.into(),
            },
        };
        IndexedDocument {
            manifest,
            pages: self.pages,
        }
    }
}

/// Indexes pages a caller drew itself (custom IR), as if they were the
/// pages of `source`. Each page is cleaned up as the converters do first.
///
/// # Errors
///
/// When a page SVG cannot be written.
pub fn index_pages(
    pages: impl IntoIterator<Item = Page>,
    source: SourceDescription,
    convert: &ConvertOptions,
    options: IndexOptions,
) -> Result<IndexedDocument> {
    let mut indexer = DocumentIndexer::new(source, convert, options);
    for mut page in pages {
        page.drop_undrawable();
        indexer.add_page(&page)?;
    }
    Ok(indexer.finish(Vec::new()))
}

/// Converts a PDF, DOCX, XLSX, PPTX or Flat OPC document from memory and
/// indexes it: the same formats [`crate::convert_bytes`] reads, and the
/// same pages it draws.
///
/// # Errors
///
/// As [`crate::convert_bytes`].
pub fn index_bytes(
    file_name: &str,
    bytes: &[u8],
    convert: &ConvertOptions,
    options: IndexOptions,
) -> Result<IndexedDocument> {
    let format = crate::convert::detect_in_memory_format(file_name, bytes)?;
    let source = SourceDescription::of_bytes(file_name, &format.to_string(), bytes);
    let mut indexer = DocumentIndexer::new(source, convert, options);
    let warnings = index_with(&mut indexer, convert.max_pages, |consumer| {
        crate::convert::convert_bytes_with(file_name, bytes, convert, consumer)
            .map(|(_, warnings)| warnings)
    })?;
    Ok(indexer.finish(warnings))
}

/// Converts any file docsvg reads and indexes it, without writing anything.
///
/// # Errors
///
/// As [`crate::convert_path`].
#[cfg(not(target_arch = "wasm32"))]
pub fn index_path(
    input: &std::path::Path,
    convert: &ConvertOptions,
    options: IndexOptions,
) -> Result<IndexedDocument> {
    let format = crate::SourceFormat::detect(input)?;
    let bytes = crate::convert::read_limited_file(input, convert.max_input_bytes, "input")?;
    let name = input
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let source = SourceDescription::of_bytes(&name, &format.to_string(), &bytes);
    drop(bytes);
    let mut indexer = DocumentIndexer::new(source, convert, options);
    let warnings = index_with(&mut indexer, convert.max_pages, |consumer| {
        crate::convert::convert_path_with(input, convert, consumer).map(|(_, _, warnings)| warnings)
    })?;
    Ok(indexer.finish(warnings))
}

/// Runs a conversion that hands its pages to `indexer` as they are drawn.
fn index_with(
    indexer: &mut DocumentIndexer,
    max_pages: usize,
    convert: impl FnOnce(&mut dyn crate::convert::PageConsumer) -> Result<Vec<String>>,
) -> Result<Vec<String>> {
    let mut consumer = crate::convert::FnPageConsumer(|page: Page| {
        if indexer.pages.len() >= max_pages {
            return Err(crate::Error::LimitExceeded(format!(
                "page count exceeds {max_pages}"
            )));
        }
        indexer.add_page(&page)
    });
    let warnings = convert(&mut consumer)?;
    if indexer.pages.is_empty() {
        return Err(crate::Error::InvalidInput(
            "input contains no renderable pages".into(),
        ));
    }
    Ok(warnings)
}

/// Writes `manifest.json`, one `page-NNNN.elements.json` per page and, when
/// the document carries them, the `page-NNNN.svg` pages into `directory`,
/// which must be empty or not exist yet. Returns the files written.
///
/// # Errors
///
/// When the directory holds files already, or a file cannot be written.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_indexed(
    document: &IndexedDocument,
    directory: &std::path::Path,
) -> Result<Vec<std::path::PathBuf>> {
    use std::io::Write;
    if directory.exists() && std::fs::read_dir(directory)?.next().is_some() {
        return Err(crate::Error::InvalidInput(format!(
            "{} must be empty",
            directory.display()
        )));
    }
    std::fs::create_dir_all(directory)?;
    let mut written = Vec::new();
    let mut write = |name: &str, bytes: &[u8]| -> Result<()> {
        if name.contains(['/', '\\']) || name.starts_with('.') {
            return Err(crate::Error::InvalidInput(format!(
                "{name} is not a plain file name"
            )));
        }
        let path = directory.join(name);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(bytes)?;
        written.push(path);
        Ok(())
    };
    for (page, manifest_page) in document.pages.iter().zip(&document.manifest.pages) {
        if let Some(svg) = &page.svg {
            write(&manifest_page.svg, svg.as_bytes())?;
        }
        let mut json = serde_json::to_vec(&page.elements)?;
        json.push(b'\n');
        write(&manifest_page.elements, &json)?;
    }
    let mut json = serde_json::to_vec_pretty(&document.manifest)?;
    json.push(b'\n');
    write("manifest.json", &json)?;
    Ok(written)
}

/// Reads a manifest and the element indexes beside it (the files its pages
/// name that exist).
///
/// # Errors
///
/// When the manifest cannot be read or parsed, or an element index that
/// exists does not parse or belongs to another document.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_indexed(
    manifest_path: &std::path::Path,
) -> Result<(DocumentManifest, Vec<ElementIndex>)> {
    let manifest: DocumentManifest = serde_json::from_slice(&crate::convert::read_limited_file(
        manifest_path,
        64 * 1024 * 1024,
        "manifest",
    )?)
    .map_err(|error| crate::Error::InvalidInput(format!("{}: {error}", manifest_path.display())))?;
    let directory = manifest_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    let mut indexes = Vec::new();
    for page in &manifest.pages {
        if page.elements.contains(['/', '\\']) {
            continue;
        }
        let path = directory.join(&page.elements);
        if !path.is_file() {
            continue;
        }
        let index: ElementIndex = serde_json::from_slice(&crate::convert::read_limited_file(
            &path,
            512 * 1024 * 1024,
            "element index",
        )?)
        .map_err(|error| crate::Error::InvalidInput(format!("{}: {error}", path.display())))?;
        if index.document_id != manifest.document_id || index.page_id != page.page_id {
            return Err(crate::Error::InvalidInput(format!(
                "{} is not the index of {} in {}",
                path.display(),
                page.page_id,
                manifest.document_id
            )));
        }
        indexes.push(index);
    }
    Ok((manifest, indexes))
}

/// Indexes the elements of one page.
#[must_use]
pub fn index_page(
    page: &Page,
    page_id: &str,
    document_id: &str,
    format: &str,
    max_elements: usize,
) -> ElementIndex {
    let mut id_counts: HashMap<&str, usize> = HashMap::new();
    count_ids(&page.nodes, &mut id_counts);
    let clips: HashMap<&str, &crate::ir::ClipPath> = page
        .clips
        .iter()
        .map(|clip| (clip.id.as_str(), clip))
        .collect();
    let mut walker = Walker {
        page,
        format,
        id_counts,
        clips,
        clip_cache: BTreeMap::new(),
        elements: Vec::new(),
        text: String::new(),
        text_chars: 0,
        max_elements,
        truncated: false,
    };
    walker.visit(&page.nodes, &Context::root(), &mut Vec::new());
    ElementIndex {
        schema_version: SCHEMA_VERSION.into(),
        document_id: document_id.into(),
        page_id: page_id.into(),
        page_number: page.number,
        width: page.width,
        height: page.height,
        text: walker.text,
        truncated: walker.truncated,
        elements: walker.elements,
    }
}

fn count_ids<'a>(nodes: &'a [Node], counts: &mut HashMap<&'a str, usize>) {
    for node in nodes {
        let id = node_id(node);
        if !id.is_empty() {
            *counts.entry(id).or_default() += 1;
        }
        if let Node::Group { nodes, .. } = node {
            count_ids(nodes, counts);
        }
    }
}

fn node_id(node: &Node) -> &str {
    match node {
        Node::Path { id, .. }
        | Node::Text { id, .. }
        | Node::Image { id, .. }
        | Node::Group { id, .. } => id,
    }
}

/// What a node inherits from the groups around it.
struct Context {
    matrix: Matrix,
    parent_id: Option<String>,
    depth: usize,
    visible: bool,
    opacity: f64,
    clip_bbox: Option<Rect>,
}

impl Context {
    fn root() -> Self {
        Self {
            matrix: IDENTITY,
            parent_id: None,
            depth: 0,
            visible: true,
            opacity: 1.0,
            clip_bbox: None,
        }
    }
}

struct Walker<'a> {
    page: &'a Page,
    format: &'a str,
    id_counts: HashMap<&'a str, usize>,
    clips: HashMap<&'a str, &'a crate::ir::ClipPath>,
    /// Clip boxes by clip id and the matrix they were drawn under.
    clip_cache: BTreeMap<(String, [u64; 6]), Option<Rect>>,
    elements: Vec<ElementEntry>,
    text: String,
    text_chars: usize,
    max_elements: usize,
    truncated: bool,
}

impl Walker<'_> {
    /// Visits `nodes`; returns the union of their boxes and whether any is
    /// approximate.
    fn visit(
        &mut self,
        nodes: &[Node],
        context: &Context,
        path: &mut Vec<usize>,
    ) -> (Option<Rect>, bool) {
        let mut bounds: Option<Rect> = None;
        let mut approximate = false;
        for (index, node) in nodes.iter().enumerate() {
            if self.elements.len() >= self.max_elements {
                self.truncated = true;
                return (bounds, approximate);
            }
            path.push(index);
            let (rect, inexact) = self.visit_node(node, context, path);
            path.pop();
            if let Some(rect) = rect {
                bounds = Some(bounds.map_or(rect, |bounds| bounds.union(&rect)));
            }
            approximate |= inexact;
        }
        (bounds, approximate)
    }

    fn visit_node(
        &mut self,
        node: &Node,
        context: &Context,
        path: &[usize],
    ) -> (Option<Rect>, bool) {
        let (svg_id, transform, clip_id, meta) = match node {
            Node::Path {
                id,
                transform,
                clip_id,
                meta,
                ..
            }
            | Node::Text {
                id,
                transform,
                clip_id,
                meta,
                ..
            }
            | Node::Image {
                id,
                transform,
                clip_id,
                meta,
                ..
            }
            | Node::Group {
                id,
                transform,
                clip_id,
                meta,
                ..
            } => (id, *transform, clip_id, meta),
        };
        let element_id = if !svg_id.is_empty() && self.id_counts.get(svg_id.as_str()) == Some(&1) {
            svg_id.clone()
        } else {
            format!(
                "@{}",
                path.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(".")
            )
        };
        let matrix = compose(context.matrix, transform);
        // A clip sits in the user space around the element, before its own
        // transform, as the SVG writer places it.
        let clip_bbox = match clip_id {
            Some(clip) => {
                let own = self.clip_bounds(clip, context.matrix, 0);
                match (own, context.clip_bbox) {
                    (Some(own), Some(outer)) => Some(own.intersection(&outer).unwrap_or(Rect {
                        x: own.x,
                        y: own.y,
                        width: 0.0,
                        height: 0.0,
                    })),
                    (own, outer) => own.or(outer),
                }
            }
            None => context.clip_bbox,
        };
        let own_opacity = match node {
            Node::Text { opacity, .. }
            | Node::Image { opacity, .. }
            | Node::Group { opacity, .. } => *opacity,
            Node::Path { .. } => 1.0,
        };
        let opacity = context.opacity * own_opacity.clamp(0.0, 1.0);
        let position = self.elements.len();
        let role = if meta.semantic_role.is_empty() {
            match node {
                Node::Path { .. } => "path",
                Node::Text { .. } => "text",
                Node::Image { .. } => "image",
                Node::Group { .. } => "group",
            }
            .to_string()
        } else {
            meta.semantic_role.clone()
        };
        let non_empty = |value: &str| (!value.is_empty()).then(|| value.to_string());
        let mut entry = ElementEntry {
            element_id: element_id.clone(),
            svg_id: non_empty(svg_id),
            parent_id: context.parent_id.clone(),
            depth: context.depth,
            paint_order: position,
            node_type: NodeType::Group,
            role,
            content_kind: non_empty(&meta.kind),
            source_id: non_empty(&meta.source_id),
            locator: locate(
                self.format,
                self.page.number,
                &meta.source_id,
                &meta.semantic_role,
            ),
            bbox: None,
            quad: None,
            transform: matrix,
            visible: context.visible && opacity > 0.0,
            opacity,
            clip_id: clip_id.clone(),
            clip_bbox,
            mask_id: non_empty(&meta.mask_id),
            approximate: false,
            approximation: None,
            text: None,
            text_range: None,
            font_size: None,
            alt_text: non_empty(&meta.alt_text),
        };
        self.elements.push(entry.clone());
        let (bbox, approximate) = match node {
            Node::Path {
                d, fill, stroke, ..
            } => {
                entry.node_type = NodeType::Path;
                let painted = !matches!(fill, Paint::None)
                    || (!matches!(stroke.paint, Paint::None) && stroke.width > 0.0);
                entry.visible &= painted;
                match path_bounds(d, matrix) {
                    Some((rect, exact)) => {
                        if !exact {
                            entry.approximation = Some(
                                "path data stops parsing part way; the box covers what parsed"
                                    .into(),
                            );
                        }
                        (Some(rect), !exact)
                    }
                    None => (None, false),
                }
            }
            Node::Text {
                x, y, runs, anchor, ..
            } => {
                entry.node_type = NodeType::Text;
                let text: String = runs.iter().map(|run| run.text.as_str()).collect();
                let width: f64 = runs.iter().map(estimated_run_width).sum();
                let font_size = runs
                    .iter()
                    .map(|run| run.font_size)
                    .filter(|size| size.is_finite() && *size > 0.0)
                    .fold(0.0_f64, f64::max)
                    .max(1.0);
                let left = match anchor {
                    TextAnchor::Start => *x,
                    TextAnchor::Middle => *x - width / 2.0,
                    TextAnchor::End => *x - width,
                };
                let local = Rect {
                    x: left,
                    y: *y - font_size * 0.85,
                    width: width.max(font_size * 0.25),
                    height: font_size * 1.35,
                };
                let (rect, quad) = local.transformed(matrix);
                entry.quad = Some(quad);
                entry.font_size = Some(font_size);
                if text.is_empty() {
                    entry.visible = false;
                } else {
                    if !self.text.is_empty() {
                        self.text.push('\n');
                        self.text_chars += 1;
                    }
                    let start = self.text_chars;
                    self.text.push_str(&text);
                    self.text_chars += text.chars().count();
                    entry.text_range = Some([start, self.text_chars]);
                }
                entry.text = Some(text);
                entry.approximation = Some(
                    "text box estimated from the font size and advances, not from glyph outlines"
                        .into(),
                );
                (Some(rect), true)
            }
            Node::Image {
                x,
                y,
                width,
                height,
                ..
            } => {
                entry.node_type = NodeType::Image;
                let local = Rect {
                    x: *x,
                    y: *y,
                    width: *width,
                    height: *height,
                };
                let (rect, quad) = local.transformed(matrix);
                entry.quad = Some(quad);
                (Some(rect), false)
            }
            Node::Group { nodes, .. } => {
                entry.node_type = NodeType::Group;
                let child_context = Context {
                    matrix,
                    parent_id: Some(element_id),
                    depth: context.depth + 1,
                    visible: entry.visible,
                    opacity,
                    clip_bbox,
                };
                let mut child_path = path.to_vec();
                let (rect, approximate) = self.visit(nodes, &child_context, &mut child_path);
                if approximate {
                    entry.approximation =
                        Some("the group holds elements whose boxes are estimated".into());
                }
                (rect, approximate)
            }
        };
        entry.bbox = bbox;
        entry.approximate = approximate;
        if let (Some(bbox), Some(clip)) = (bbox, clip_bbox)
            && bbox
                .intersection(&clip)
                .is_none_or(|overlap| overlap.area() <= 0.0 && bbox.area() > 0.0)
        {
            entry.visible = false;
        }
        self.elements[position] = entry;
        (bbox, approximate)
    }

    /// The page box of clip `id` drawn under `matrix`, intersected with its
    /// parent clips.
    fn clip_bounds(&mut self, id: &str, matrix: Matrix, depth: usize) -> Option<Rect> {
        if depth > 32 {
            return None;
        }
        let key = (id.to_string(), matrix.map(f64::to_bits));
        if let Some(cached) = self.clip_cache.get(&key) {
            return *cached;
        }
        let clip = *self.clips.get(id)?;
        let clip_matrix = compose(matrix, clip.transform);
        let mut bounds = Bounds::default();
        for (d, member_transform) in std::iter::once((&clip.d, IDENTITY)).chain(
            clip.additional_paths
                .iter()
                .map(|member| (&member.d, member.transform)),
        ) {
            if let Some((rect, _)) = path_bounds(d, compose(clip_matrix, member_transform)) {
                for corner in rect.corners() {
                    bounds.add(corner);
                }
            }
        }
        let mut rect = bounds.rect();
        if let Some(parent) = clip.parent_id.clone()
            && let Some(outer) = self.clip_bounds(&parent, matrix, depth + 1)
        {
            rect = rect.map(|rect| {
                rect.intersection(&outer).unwrap_or(Rect {
                    x: rect.x,
                    y: rect.y,
                    width: 0.0,
                    height: 0.0,
                })
            });
        }
        self.clip_cache.insert(key, rect);
        rect
    }
}

/// The advance of a run, as the browser text layer estimates it.
fn estimated_run_width(run: &crate::ir::TextRun) -> f64 {
    if let Some(width) = run
        .target_advance
        .filter(|width| width.is_finite() && *width > 0.0)
    {
        return width;
    }
    if run.glyph_x_offsets.len() > 1 {
        let first = run.glyph_x_offsets[0];
        let last = *run.glyph_x_offsets.last().unwrap_or(&first);
        return (last - first).abs() + run.font_size * 0.55;
    }
    run.text
        .chars()
        .map(|character| {
            let code = u32::from(character);
            if matches!(code, 0x2e80..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0x1f000..=0x1faff) {
                run.font_size
            } else if character.is_whitespace() {
                run.font_size * 0.3
            } else {
                run.font_size * 0.55
            }
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{SourceMeta, Stroke, TextRun};

    fn rect_path(id: &str, d: &str, transform: Matrix) -> Node {
        Node::Path {
            id: id.into(),
            d: d.into(),
            fill_rule: "nonzero".into(),
            fill: Paint::solid("#000000"),
            stroke: Stroke::default(),
            transform,
            clip_id: None,
            meta: SourceMeta::default(),
        }
    }

    #[test]
    fn nested_transforms_put_elements_where_they_are_drawn() {
        let mut page = Page::new(1, 200.0, 100.0, "test");
        page.nodes.push(Node::Group {
            id: "outer".into(),
            nodes: vec![
                rect_path("box", "M0 0 H10 V10 H0 Z", [2.0, 0.0, 0.0, 2.0, 5.0, 5.0]),
                rect_path("", "M0 0 H1 V1 H0 Z", IDENTITY),
                rect_path("dup", "M0 0 H1 V1 H0 Z", IDENTITY),
                rect_path("dup", "M0 0 H1 V1 H0 Z", IDENTITY),
                Node::Text {
                    id: "label".into(),
                    x: 0.0,
                    y: 10.0,
                    runs: vec![TextRun {
                        text: "Hi".into(),
                        font_size: 10.0,
                        ..TextRun::default()
                    }],
                    anchor: TextAnchor::Start,
                    transform: IDENTITY,
                    opacity: 1.0,
                    stroke: Stroke::default(),
                    clip_id: None,
                    meta: SourceMeta::default(),
                },
            ],
            transform: [1.0, 0.0, 0.0, 1.0, 100.0, 0.0],
            opacity: 1.0,
            clip_id: None,
            meta: SourceMeta::default(),
        });
        let index = index_page(&page, "page-0001", "doc", "test", 1000);
        let ids: Vec<_> = index
            .elements
            .iter()
            .map(|e| e.element_id.as_str())
            .collect();
        assert_eq!(ids, ["outer", "box", "@0.1", "@0.2", "@0.3", "label"]);
        assert_eq!(
            index.element("box").unwrap().bbox,
            Some(Rect::from_corners(105.0, 5.0, 125.0, 25.0))
        );
        assert_eq!(
            index.element("@0.2").unwrap().svg_id.as_deref(),
            Some("dup")
        );
        assert_eq!(
            index.element("label").unwrap().parent_id.as_deref(),
            Some("outer")
        );
        assert!(index.element("label").unwrap().approximate);
        assert!(index.element("outer").unwrap().approximate);
        assert_eq!(index.text, "Hi");
        assert_eq!(index.element("label").unwrap().text_range, Some([0, 2]));
        assert_eq!(index.subtree("outer").len(), 6);
        let limited = index_page(&page, "page-0001", "doc", "test", 2);
        assert!(limited.truncated);
        assert_eq!(limited.elements.len(), 2);
    }
}
