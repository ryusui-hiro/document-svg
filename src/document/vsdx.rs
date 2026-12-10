//! Bounded Visio Open XML drawing preview.
//!
//! A VSDX package stores page order and page relationships separately from
//! each page's ShapeSheet XML. This reader follows only internal package
//! relationships and renders direct page geometry, direct styles, and text;
//! it never opens external links or executes embedded macros.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::{Error, Result};
use crate::ir::{
    GlowEffect, GradientStop, LineCap, LineJoin, LinearGradient, Node, OuterShadow, Page, Paint,
    RadialGradient, SourceMeta, Stroke, TextAnchor, TextRun, TilingPatternDefinition,
};
use crate::ooxml::{
    Relationships, ZipPackage, attribute, decode_xml_reference, local_name, sniff_image_mime,
    text_advance_factor,
};

mod geometry;
mod ole;
mod text;

use geometry::{GeometryNotes, GeometryRow, GeometrySection, SectionPath, section_paths};
use text::{PARAGRAPH_PREFIX, TextMark, row_prefix};

const MAX_VSDX_PART_BYTES: u64 = 32 * 1024 * 1024;
const MAX_VSDX_TOTAL_XML_BYTES: u64 = 512 * 1024 * 1024;
const MAX_VSDX_ENTRIES: usize = 100_000;
const MAX_VSDX_PAGES: usize = 10_000;
const MAX_VSDX_SHAPES_PER_PAGE: usize = 100_000;
const MAX_VSDX_TEXT_BYTES: usize = 16 * 1024 * 1024;
const MAX_VSDX_TEXT_LINES: usize = 100_000;
const MAX_VSDX_DEPTH: usize = 256;
/// Geometry rows kept for one shape. Each row becomes a few dozen bytes of
/// path data, and one path past 10,000,000 bytes is an attribute libxml2
/// (and so rsvg) refuses to read: 500,000 rows made such a page.
const MAX_VSDX_GEOMETRY_ROWS: usize = 100_000;
const DEFAULT_PAGE_WIDTH_IN: f64 = 8.5;
const DEFAULT_PAGE_HEIGHT_IN: f64 = 11.0;
const MIN_PAGE_IN: f64 = 0.1;
const MAX_PAGE_IN: f64 = 10_000.0;
const MAX_COORD_IN: f64 = 100_000.0;

#[derive(Clone, Debug, Default)]
pub(crate) struct PageRef {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) relationship_id: String,
    pub(crate) page_sheet_cells: HashMap<String, String>,
    pub(crate) is_background: bool,
    /// The `ID` of the background page drawn behind this one.
    pub(crate) back_page: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct VisioShape {
    id: String,
    name: String,
    shape_type: String,
    master: Option<String>,
    master_shape: Option<String>,
    line_style: Option<String>,
    fill_style: Option<String>,
    text_style: Option<String>,
    cells: HashMap<String, String>,
    character_cells: HashMap<String, String>,
    geometry: Vec<GeometrySection>,
    /// Geometry rows read for this shape, kept or not.
    geometry_rows: usize,
    geometry_truncated: bool,
    text: String,
    /// Where the text switches to another Character or Paragraph row, as
    /// byte offsets into `text`.
    text_marks: Vec<(usize, TextMark)>,
    has_text: bool,
    children: Vec<VisioShape>,
    foreign: Option<ForeignImage>,
}

/// The picture of a foreign (picture or embedded object) shape: a package
/// relationship in `.vsdx`, base64 text in `.vdx`. `href` is the data URI
/// once the picture has been read; `problem` says why it could not be.
#[derive(Clone, Debug, Default)]
struct ForeignImage {
    kind: String,
    relationship: Option<String>,
    inline: String,
    href: Option<String>,
    problem: Option<String>,
}

const MAX_VSDX_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_VSDX_TOTAL_IMAGE_BYTES: u64 = 128 * 1024 * 1024;

/// Turns picture bytes into a data URI for the formats browsers draw. An
/// embedded OLE object is drawn as the preview picture it keeps.
fn image_href(bytes: &[u8]) -> std::result::Result<String, String> {
    if bytes.starts_with(&ole::SIGNATURE) {
        return match ole::preview(bytes)? {
            ole::Preview::Metafile(metafile) => {
                metafile_href(&metafile, "an embedded object's preview picture")
            }
            ole::Preview::Bitmap(bitmap) => Ok(format!(
                "data:image/bmp;base64,{}",
                BASE64_STANDARD.encode(bitmap)
            )),
        };
    }
    let mime = if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else {
        sniff_image_mime(bytes)
    };
    match mime {
        Some(mime @ ("image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/bmp")) => Ok(
            format!("data:{mime};base64,{}", BASE64_STANDARD.encode(bytes)),
        ),
        Some("image/x-emf") => metafile_href(bytes, "an EMF picture"),
        Some("image/x-wmf") => metafile_href(bytes, "a WMF picture"),
        _ if is_unplaceable_wmf(bytes) => metafile_href(bytes, "a WMF picture"),
        _ => Err("a picture or embedded object in a format that is not drawn".into()),
    }
}

/// The largest EMF or WMF picture converted to SVG.
const MAX_VSDX_METAFILE_BYTES: usize = 12 * 1024 * 1024;

/// Draws an EMF or WMF picture as an SVG picture, as PowerPoint pictures
/// are drawn.
fn metafile_href(bytes: &[u8], label: &str) -> std::result::Result<String, String> {
    if bytes.len() > MAX_VSDX_METAFILE_BYTES {
        return Err(format!(
            "{label} larger than the {MAX_VSDX_METAFILE_BYTES}-byte conversion limit"
        ));
    }
    match emf_core::converter::convert_to_svg(bytes) {
        Ok(svg) => Ok(format!(
            "data:image/svg+xml;base64,{}",
            BASE64_STANDARD.encode(svg)
        )),
        Err(error) => Err(format!("{label} that could not be converted ({error})")),
    }
}

/// Whether `bytes` start with the header of a WMF without the placeable
/// header in front, as Visio stores them: a memory or disk metafile type, a
/// header nine words long and a Windows 3.0 or 2.0 version.
fn is_unplaceable_wmf(bytes: &[u8]) -> bool {
    bytes.len() >= 18
        && matches!(bytes[0..2], [1, 0] | [2, 0])
        && bytes[2..4] == [9, 0]
        && matches!(bytes[4..6], [0, 3] | [0, 1])
}

/// Reads the pictures that the shapes of one part refer to through its
/// relationships, counting their size against the document's image budget.
fn attach_package_images(
    shapes: &mut [VisioShape],
    package: &mut ZipPackage<File>,
    part: &str,
    image_bytes: &mut u64,
    options: &ConvertOptions,
) -> Result<()> {
    fn wants(shapes: &[VisioShape]) -> bool {
        shapes.iter().any(|shape| {
            shape
                .foreign
                .as_ref()
                .is_some_and(|foreign| foreign.relationship.is_some())
                || wants(&shape.children)
        })
    }
    if !wants(shapes) {
        return Ok(());
    }
    let (relationships, _) =
        package.relationships_with_size(part, options.max_xml_events, MAX_VSDX_PART_BYTES)?;
    fn attach(
        shapes: &mut [VisioShape],
        package: &mut ZipPackage<File>,
        part: &str,
        relationships: &Relationships,
        image_bytes: &mut u64,
    ) -> Result<()> {
        for shape in shapes {
            if let Some(foreign) = shape.foreign.as_mut()
                && foreign.href.is_none()
                && let Some(relationship) = foreign.relationship.clone()
            {
                let Some(target) = relationships.target(&relationship, part) else {
                    foreign.problem = Some("a picture whose package part is missing".into());
                    continue;
                };
                if !package.contains(&target) {
                    foreign.problem = Some("a picture whose package part is missing".into());
                    continue;
                }
                let bytes = package.read_limited(&target, MAX_VSDX_IMAGE_BYTES)?;
                *image_bytes = image_bytes.saturating_add(bytes.len() as u64);
                if *image_bytes > MAX_VSDX_TOTAL_IMAGE_BYTES {
                    foreign.problem = Some(format!(
                        "a picture past the document's {MAX_VSDX_TOTAL_IMAGE_BYTES}-byte picture limit"
                    ));
                    continue;
                }
                match image_href(&bytes) {
                    Ok(href) => foreign.href = Some(href),
                    Err(problem) => foreign.problem = Some(problem),
                }
            }
            attach(
                &mut shape.children,
                package,
                part,
                relationships,
                image_bytes,
            )?;
        }
        Ok(())
    }
    attach(shapes, package, part, &relationships, image_bytes)
}

/// What shapes inherit from outside their page: the masters (stencil
/// shapes) a drawing uses, by master ID, and the document's style sheets.
#[derive(Debug, Default)]
pub(crate) struct MasterLibrary {
    masters: HashMap<String, Vec<VisioShape>>,
    styles: HashMap<String, VisioShape>,
}

#[derive(Clone, Debug)]
pub(crate) struct ParsedPage {
    width_in: f64,
    height_in: f64,
    has_width: bool,
    has_height: bool,
    /// The page's default shadow offset in inches, right and up.
    shadow_offset: (f64, f64),
    /// Indices of the page's layers that are hidden.
    hidden_layers: HashSet<u32>,
    /// Paper inches per drawing unit: `PageScale / DrawingScale`. Shape
    /// coordinates and the page size are in drawing units; line weights,
    /// font sizes and text margins are in paper inches.
    scale: f64,
    pub(crate) shapes: Vec<VisioShape>,
}

pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let mut package = ZipPackage::open(path, options.max_zip_entry_bytes.min(MAX_VSDX_PART_BYTES))
        .map_err(|error| Error::InvalidInput(format!("failed to open Visio package: {error}")))?;
    if package.entry_count() > MAX_VSDX_ENTRIES {
        return Err(Error::LimitExceeded(format!(
            "Visio package contains {} entries; maximum is {MAX_VSDX_ENTRIES}",
            package.entry_count()
        )));
    }

    let mut total_xml_bytes = 0u64;
    let (package_rels, rel_bytes) = package.package_relationships(options.max_xml_events)?;
    total_xml_bytes = total_xml_bytes.saturating_add(rel_bytes as u64);
    let document_part = package_rels
        .ids_of_type("visioDocument")
        .chain(package_rels.ids_of_type("officeDocument"))
        .find_map(|(id, _)| package_rels.target(id, ""))
        .or_else(|| {
            package
                .contains("visio/document.xml")
                .then(|| "visio/document.xml".into())
        })
        .ok_or_else(|| Error::InvalidInput("Visio package has no internal document part".into()))?;

    // Reading the document part verifies the package target and rejects a
    // missing/truncated part before following its page relationship table.
    let document_xml = read_xml_part(&mut package, &document_part, &mut total_xml_bytes, options)?;
    validate_xml_root(
        &document_xml,
        "VisioDocument",
        options.max_xml_events,
        &document_part,
    )?;
    let (document_rels, relationship_bytes) = package.relationships_with_size(
        &document_part,
        options.max_xml_events,
        MAX_VSDX_PART_BYTES,
    )?;
    add_xml_bytes(&mut total_xml_bytes, relationship_bytes, options)?;
    let pages_part = document_rels
        .ids_of_type("pages")
        .find_map(|(id, _)| document_rels.target(id, &document_part))
        .or_else(|| {
            package
                .contains("visio/pages/pages.xml")
                .then(|| "visio/pages/pages.xml".into())
        })
        .ok_or_else(|| Error::InvalidInput("Visio document has no pages part".into()))?;
    let pages_xml = read_xml_part(&mut package, &pages_part, &mut total_xml_bytes, options)?;
    let all_page_refs = parse_page_refs(&pages_xml, options.max_xml_events)?;
    let page_refs = all_page_refs
        .iter()
        .filter(|page| !page.is_background)
        .collect::<Vec<_>>();
    if page_refs.is_empty() {
        return Err(Error::InvalidInput(
            "Visio drawing contains no pages".into(),
        ));
    }
    if page_refs.len() > options.max_pages.min(MAX_VSDX_PAGES) {
        return Err(Error::LimitExceeded(format!(
            "Visio drawing contains {} pages; maximum is {}",
            page_refs.len(),
            options.max_pages.min(MAX_VSDX_PAGES)
        )));
    }

    let (pages_rels, relationship_bytes) = package.relationships_with_size(
        &pages_part,
        options.max_xml_events,
        MAX_VSDX_PART_BYTES,
    )?;
    add_xml_bytes(&mut total_xml_bytes, relationship_bytes, options)?;
    let colors = read_color_table(&document_xml, options.max_xml_events)?;
    let mut image_bytes = 0u64;
    let mut library = MasterLibrary::default();
    add_style_sheets(
        &mut library,
        &document_xml,
        options.max_xml_events,
        &document_part,
        &colors,
    )?;
    let mut masters = MasterSource::locate(
        &mut package,
        &document_rels,
        &document_part,
        &colors,
        &mut total_xml_bytes,
        options,
    )?;
    let mut warnings = Vec::new();
    let mut backgrounds = Backgrounds::default();
    for (index, page_ref) in page_refs.iter().enumerate() {
        let Some(page_part) = pages_rels.target(&page_ref.relationship_id, &pages_part) else {
            return Err(Error::InvalidInput(format!(
                "Visio page '{}' has no safe internal page relationship",
                page_ref.name
            )));
        };
        let xml = read_xml_part(&mut package, &page_part, &mut total_xml_bytes, options)?;
        validate_xml_root(&xml, "PageContents", options.max_xml_events, &page_part)?;
        let mut parsed = parse_page_with_colors(&xml, options.max_xml_events, &page_part, &colors)?;
        attach_package_images(
            &mut parsed.shapes,
            &mut package,
            &page_part,
            &mut image_bytes,
            options,
        )?;
        let mut background_notes = Vec::new();
        let behind = backgrounds.behind(
            page_ref,
            &all_page_refs,
            &mut background_notes,
            |background| -> Result<Vec<VisioShape>> {
                let Some(part) = pages_rels.target(&background.relationship_id, &pages_part) else {
                    return Err(Error::InvalidInput(format!(
                        "Visio background page '{}' has no safe internal page relationship",
                        background.name
                    )));
                };
                let xml = read_xml_part(&mut package, &part, &mut total_xml_bytes, options)?;
                validate_xml_root(&xml, "PageContents", options.max_xml_events, &part)?;
                let mut parsed =
                    parse_page_with_colors(&xml, options.max_xml_events, &part, &colors)?;
                attach_package_images(
                    &mut parsed.shapes,
                    &mut package,
                    &part,
                    &mut image_bytes,
                    options,
                )?;
                parsed
                    .hidden_layers
                    .extend(hidden_layers(&background.page_sheet_cells));
                Ok(background_shapes(parsed))
            },
        )?;
        parsed.shapes.splice(0..0, behind);
        if let Some(masters) = masters.as_mut() {
            let mut needed = BTreeSet::new();
            referenced_masters(&parsed.shapes, &mut needed);
            masters.load(
                &mut package,
                &mut library,
                needed,
                &mut image_bytes,
                &mut total_xml_bytes,
                options,
            )?;
        }
        if let Some(scale) = drawing_scale(&page_ref.page_sheet_cells) {
            parsed.scale = scale;
        }
        if page_ref.page_sheet_cells.contains_key("PageWidth") {
            parsed.width_in = page_dimension(
                &page_ref.page_sheet_cells,
                "PageWidth",
                parsed.width_in,
                &pages_part,
                parsed.scale,
            )?;
            parsed.has_width = true;
        }
        if page_ref.page_sheet_cells.contains_key("PageHeight") {
            parsed.height_in = page_dimension(
                &page_ref.page_sheet_cells,
                "PageHeight",
                parsed.height_in,
                &pages_part,
                parsed.scale,
            )?;
            parsed.has_height = true;
        }
        if let Some(x) = page_ref.page_sheet_cells.get("ShdwOffsetX")
            && let Ok(x) = x.parse::<f64>()
        {
            parsed.shadow_offset.0 = x;
        }
        if let Some(y) = page_ref.page_sheet_cells.get("ShdwOffsetY")
            && let Ok(y) = y.parse::<f64>()
        {
            parsed.shadow_offset.1 = y;
        }
        parsed
            .hidden_layers
            .extend(hidden_layers(&page_ref.page_sheet_cells));
        let mut page =
            render_page_with_masters(parsed, &library, index + 1, &page_ref.name, &page_ref.id);
        for note in background_notes {
            page.warn(note);
        }
        if page_ref.name.is_empty() {
            page.warn(format!(
                "Visio page {} has no name; a generic title is used",
                index + 1
            ));
        }
        if page.nodes.is_empty() {
            page.warn("Visio page contains no supported visible shapes");
        }
        for warning in &page.warnings {
            if !warnings.contains(warning) {
                warnings.push(warning.clone());
            }
        }
        sink.consume(page)?;
    }
    Ok(warnings)
}

const MAX_VSDX_MASTERS: usize = 10_000;
/// Layers read from one page's Layer section.
const MAX_VSDX_LAYERS: usize = 10_000;
/// Prefix of the cells of a page's Layer rows: `Layer.2.Visible`.
const LAYER_PREFIX: &str = "Layer.";

/// The indices of the layers whose `Visible` cell is 0.
fn hidden_layers(cells: &HashMap<String, String>) -> HashSet<u32> {
    cells
        .iter()
        .filter_map(|(name, value)| {
            let ix = name.strip_prefix(LAYER_PREFIX)?.strip_suffix(".Visible")?;
            let hidden = value.trim() == "0" || value.trim().eq_ignore_ascii_case("false");
            hidden.then(|| ix.parse::<u32>().ok()).flatten()
        })
        .collect()
}

/// The shapes of a background page that its own layers leave visible. Its
/// layer numbers mean nothing on the page it is drawn behind, so the copies
/// no longer name them.
pub(crate) fn background_shapes(parsed: ParsedPage) -> Vec<VisioShape> {
    fn keep(shapes: &mut Vec<VisioShape>, hidden: &HashSet<u32>) {
        shapes.retain(|shape| !on_hidden_layers(&shape.cells, hidden));
        for shape in shapes {
            shape.cells.remove("LayerMember");
            keep(&mut shape.children, hidden);
        }
    }
    let mut shapes = parsed.shapes;
    keep(&mut shapes, &parsed.hidden_layers);
    shapes
}

/// Whether a shape belongs only to hidden layers. A shape on no layer, or
/// on at least one visible layer, is drawn, as in Visio.
fn on_hidden_layers(cells: &HashMap<String, String>, hidden: &HashSet<u32>) -> bool {
    if hidden.is_empty() {
        return false;
    }
    let Some(members) = cells.get("LayerMember") else {
        return false;
    };
    let mut layers = members
        .split([';', ','])
        .filter_map(|layer| layer.trim().parse::<u32>().ok())
        .peekable();
    layers.peek().is_some() && layers.all(|layer| hidden.contains(&layer))
}
/// Cells, rows and shapes that background pages may add to the drawing's
/// pages together: a background is copied behind every page that uses it.
const MAX_VSDX_BACKGROUND_ITEMS: usize = 20_000_000;
/// Backgrounds of backgrounds that are followed behind one page.
pub(crate) const MAX_VSDX_BACKGROUND_DEPTH: usize = 16;

/// Background pages, read the first time a page names one, and copied
/// behind each page that uses them, the farthest background first.
#[derive(Default)]
pub(crate) struct Backgrounds {
    read: HashMap<String, Vec<VisioShape>>,
    budget_used: usize,
    over_budget: bool,
}

impl Backgrounds {
    /// The shapes to draw behind `page`, with IDs made distinct from the
    /// page's own. `read_page` reads a background page's shapes.
    pub(crate) fn behind(
        &mut self,
        page: &PageRef,
        pages: &[PageRef],
        notes: &mut Vec<String>,
        mut read_page: impl FnMut(&PageRef) -> Result<Vec<VisioShape>>,
    ) -> Result<Vec<VisioShape>> {
        let mut chain: Vec<&PageRef> = Vec::new();
        let mut next = page.back_page.as_deref();
        while let Some(id) = next {
            let Some(background) = pages.iter().find(|candidate| candidate.id == id) else {
                notes.push(format!(
                    "Visio page '{}' has a background page (ID {id}) that the file does not include",
                    page.name
                ));
                break;
            };
            if background.id == page.id || chain.iter().any(|seen| seen.id == background.id) {
                notes.push(format!(
                    "Visio background pages behind '{}' refer back to each other; each is drawn once",
                    page.name
                ));
                break;
            }
            if chain.len() >= MAX_VSDX_BACKGROUND_DEPTH {
                notes.push(format!(
                    "Visio page '{}' has backgrounds more than {MAX_VSDX_BACKGROUND_DEPTH} deep; the farther ones are not drawn",
                    page.name
                ));
                break;
            }
            chain.push(background);
            next = background.back_page.as_deref();
        }
        let mut shapes = Vec::new();
        for (depth, background) in chain.iter().enumerate().rev() {
            if !self.read.contains_key(&background.id) {
                let read = read_page(background)?;
                self.read.insert(background.id.clone(), read);
            }
            let source = &self.read[&background.id];
            let weight: usize = source.iter().map(shape_weight).sum();
            if self.over_budget
                || self.budget_used.saturating_add(weight) > MAX_VSDX_BACKGROUND_ITEMS
            {
                if !self.over_budget {
                    notes.push(format!(
                        "Visio background pages would add more than {MAX_VSDX_BACKGROUND_ITEMS} cells and rows to the drawing; the backgrounds of this page and later ones are not drawn"
                    ));
                }
                self.over_budget = true;
                return Ok(Vec::new());
            }
            self.budget_used += weight;
            let prefix = format!("bg{depth}-");
            shapes.extend(source.iter().cloned().map(|mut shape| {
                prefix_ids(&mut shape, &prefix);
                shape
            }));
        }
        Ok(shapes)
    }
}

fn prefix_ids(shape: &mut VisioShape, prefix: &str) {
    shape.id.insert_str(0, prefix);
    for child in &mut shape.children {
        prefix_ids(child, prefix);
    }
}

/// The masters part of a package and the masters it lists, read on demand:
/// only masters that a page actually uses are parsed.
struct MasterSource {
    part: String,
    relationships: Relationships,
    entries: HashMap<String, String>,
    attempted: HashSet<String>,
    colors: DocumentTables,
}

impl MasterSource {
    fn locate(
        package: &mut ZipPackage<File>,
        document_rels: &Relationships,
        document_part: &str,
        colors: &DocumentTables,
        total_xml_bytes: &mut u64,
        options: &ConvertOptions,
    ) -> Result<Option<Self>> {
        let Some(part) = document_rels
            .ids_of_type("masters")
            .find_map(|(id, _)| document_rels.target(id, document_part))
            .or_else(|| {
                package
                    .contains("visio/masters/masters.xml")
                    .then(|| "visio/masters/masters.xml".into())
            })
        else {
            return Ok(None);
        };
        if !package.contains(&part) {
            return Ok(None);
        }
        let xml = read_xml_part(package, &part, total_xml_bytes, options)?;
        validate_xml_root(&xml, "Masters", options.max_xml_events, &part)?;
        let entries = parse_master_entries(&xml, options.max_xml_events)?;
        let (relationships, relationship_bytes) =
            package.relationships_with_size(&part, options.max_xml_events, MAX_VSDX_PART_BYTES)?;
        add_xml_bytes(total_xml_bytes, relationship_bytes, options)?;
        Ok(Some(Self {
            part,
            relationships,
            entries,
            attempted: HashSet::new(),
            colors: colors.clone(),
        }))
    }

    fn load(
        &mut self,
        package: &mut ZipPackage<File>,
        library: &mut MasterLibrary,
        needed: BTreeSet<String>,
        image_bytes: &mut u64,
        total_xml_bytes: &mut u64,
        options: &ConvertOptions,
    ) -> Result<()> {
        for id in needed {
            if !self.attempted.insert(id.clone()) {
                continue;
            }
            let Some(target) = self
                .entries
                .get(&id)
                .and_then(|relationship| self.relationships.target(relationship, &self.part))
            else {
                continue;
            };
            if !package.contains(&target) {
                continue;
            }
            let xml = read_xml_part(package, &target, total_xml_bytes, options)?;
            validate_xml_root(&xml, "MasterContents", options.max_xml_events, &target)?;
            let mut parsed =
                parse_page_with_colors(&xml, options.max_xml_events, &target, &self.colors)?;
            attach_package_images(&mut parsed.shapes, package, &target, image_bytes, options)?;
            library.masters.insert(id, parsed.shapes);
        }
        Ok(())
    }
}

/// The tables of a document that cells refer to by index: colors from
/// `<Colors>` and font names from `<FaceNames>`.
#[derive(Clone, Debug, Default)]
pub(crate) struct DocumentTables {
    colors: HashMap<u32, String>,
    fonts: HashMap<u32, String>,
}

/// Reads the `<Colors>` and `<FaceNames>` tables of a document part.
fn read_color_table(xml: &[u8], max_events: usize) -> Result<DocumentTables> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut colors = DocumentTables::default();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "Visio document part exceeds {max_events} XML events"
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start)
                if matches!(
                    local_name(start.name().as_ref()),
                    b"ColorEntry" | b"FaceName"
                ) =>
            {
                read_color_entry(&start, &mut colors);
            }
            Event::DocType(_) => {
                return Err(Error::InvalidInput(
                    "Visio document part contains a document type declaration".into(),
                ));
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(colors)
}

/// Reads one `<ColorEntry IX="24" RGB="#3366CC"/>` or
/// `<FaceName ID="4" Name="Arial"/>` of a document's tables.
pub(crate) fn read_color_entry(start: &BytesStart<'_>, tables: &mut DocumentTables) {
    if tables.colors.len() + tables.fonts.len() >= 65_536 {
        return;
    }
    if local_name(start.name().as_ref()) == b"FaceName" {
        if let (Some(id), Some(name)) = (
            attribute(start, b"ID").and_then(|value| value.parse::<u32>().ok()),
            attribute(start, b"NameU")
                .filter(|value| !value.is_empty())
                .or_else(|| attribute(start, b"Name")),
        ) {
            tables.fonts.insert(id, name);
        }
        return;
    }
    let colors = &mut tables.colors;
    if let (Some(index), Some(rgb)) = (
        attribute(start, b"IX").and_then(|value| value.parse::<u32>().ok()),
        attribute(start, b"RGB"),
    ) {
        let hex = rgb.trim().trim_start_matches('#');
        if hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            colors.insert(index, format!("#{}", hex.to_ascii_uppercase()));
        }
    }
}

/// Reads `masters.xml`: each Master's ID and the relationship to its contents.
fn parse_master_entries(xml: &[u8], max_events: usize) -> Result<HashMap<String, String>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut events = 0usize;
    let mut entries = HashMap::new();
    let mut current: Option<String> = None;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "Visio masters part exceeds {max_events} XML events"
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) if local_name(start.name().as_ref()) == b"Master" => {
                current = attribute(&start, b"ID");
            }
            Event::Start(start) | Event::Empty(start)
                if local_name(start.name().as_ref()) == b"Rel" =>
            {
                if let (Some(id), Some(relationship)) = (current.clone(), attribute(&start, b"id"))
                {
                    if entries.len() >= MAX_VSDX_MASTERS {
                        return Err(Error::LimitExceeded(format!(
                            "Visio masters part lists more than {MAX_VSDX_MASTERS} masters"
                        )));
                    }
                    entries.insert(id, relationship);
                }
            }
            Event::End(end) if local_name(end.name().as_ref()) == b"Master" => current = None,
            Event::DocType(_) => {
                return Err(Error::InvalidInput(
                    "Visio masters part contains a document type declaration".into(),
                ));
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(entries)
}

fn read_xml_part(
    package: &mut ZipPackage<File>,
    part: &str,
    total_bytes: &mut u64,
    options: &ConvertOptions,
) -> Result<Vec<u8>> {
    let bytes = package.read_limited(part, MAX_VSDX_PART_BYTES)?;
    *total_bytes = total_bytes
        .checked_add(bytes.len() as u64)
        .ok_or_else(|| Error::LimitExceeded("Visio XML byte count overflowed".into()))?;
    let limit = options.max_input_bytes.min(MAX_VSDX_TOTAL_XML_BYTES);
    if *total_bytes > limit {
        return Err(Error::LimitExceeded(format!(
            "Visio package XML exceeds the {limit}-byte total read limit"
        )));
    }
    Ok(bytes)
}

fn add_xml_bytes(total_bytes: &mut u64, bytes: usize, options: &ConvertOptions) -> Result<()> {
    *total_bytes = total_bytes
        .checked_add(bytes as u64)
        .ok_or_else(|| Error::LimitExceeded("Visio XML byte count overflowed".into()))?;
    let limit = options.max_input_bytes.min(MAX_VSDX_TOTAL_XML_BYTES);
    if *total_bytes > limit {
        return Err(Error::LimitExceeded(format!(
            "Visio package XML exceeds the {limit}-byte total read limit"
        )));
    }
    Ok(())
}

fn validate_xml_root(xml: &[u8], expected: &str, max_events: usize, part: &str) -> Result<()> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "Visio XML part {part} exceeds {max_events} events"
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start) => {
                let root = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                if root != expected {
                    return Err(Error::InvalidInput(format!(
                        "Visio part {part} has root <{root}>; expected <{expected}>"
                    )));
                }
                return Ok(());
            }
            Event::DocType(_) => {
                return Err(Error::InvalidInput(format!(
                    "Visio XML part {part} contains a document type declaration"
                )));
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Err(Error::InvalidInput(format!(
        "Visio XML part {part} is empty"
    )))
}

fn parse_page_refs(xml: &[u8], max_events: usize) -> Result<Vec<PageRef>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut events = 0usize;
    let mut pages = Vec::new();
    let mut current_page: Option<PageRef> = None;
    let mut in_page_sheet = false;
    let mut in_layers = false;
    let mut layer_rows = 0usize;
    let mut layer_row: Option<String> = None;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "Visio pages part exceeds {max_events} XML events"
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) if local_name(start.name().as_ref()) == b"Page" => {
                if current_page.is_some() {
                    return Err(Error::InvalidInput(
                        "Visio pages part contains nested Page entries".into(),
                    ));
                }
                current_page = Some(page_ref_from_start(&start));
            }
            Event::Empty(start) if local_name(start.name().as_ref()) == b"Page" => {
                let page = page_ref_from_start(&start);
                push_page_ref(&mut pages, page)?;
            }
            Event::Start(start) | Event::Empty(start)
                if local_name(start.name().as_ref()) == b"Rel" && current_page.is_some() =>
            {
                if let Some(relationship_id) = attribute(&start, b"id")
                    && let Some(page) = current_page.as_mut()
                {
                    page.relationship_id = relationship_id;
                }
            }
            Event::Start(start)
                if local_name(start.name().as_ref()) == b"PageSheet" && current_page.is_some() =>
            {
                in_page_sheet = true;
            }
            Event::Start(start)
                if local_name(start.name().as_ref()) == b"Section" && in_page_sheet =>
            {
                in_layers = attribute(&start, b"N").as_deref() == Some("Layer");
                layer_rows = 0;
            }
            Event::Start(start) | Event::Empty(start)
                if local_name(start.name().as_ref()) == b"Row" && in_layers =>
            {
                let ix = attribute(&start, b"IX").unwrap_or_else(|| layer_rows.to_string());
                layer_rows += 1;
                layer_row = (layer_rows <= MAX_VSDX_LAYERS).then(|| format!("{LAYER_PREFIX}{ix}."));
            }
            Event::Start(start) | Event::Empty(start)
                if local_name(start.name().as_ref()) == b"Cell"
                    && in_page_sheet
                    && current_page.is_some() =>
            {
                if let Some(prefix) = &layer_row {
                    if let (Some(name), Some(value), Some(page)) = (
                        attribute(&start, b"N"),
                        attribute(&start, b"V"),
                        current_page.as_mut(),
                    ) && name == "Visible"
                    {
                        page.page_sheet_cells
                            .insert(format!("{prefix}{name}"), value);
                    }
                } else if !in_layers {
                    capture_page_dimension_cell(&start, current_page.as_mut());
                }
            }
            Event::End(end) if local_name(end.name().as_ref()) == b"Row" => {
                layer_row = None;
            }
            Event::End(end) if local_name(end.name().as_ref()) == b"Section" => {
                in_layers = false;
                layer_row = None;
            }
            Event::End(end) if local_name(end.name().as_ref()) == b"Page" => {
                if let Some(page) = current_page.take() {
                    push_page_ref(&mut pages, page)?;
                }
            }
            Event::End(end) if local_name(end.name().as_ref()) == b"PageSheet" => {
                in_page_sheet = false;
            }
            Event::DocType(_) => {
                return Err(Error::InvalidInput(
                    "Visio pages part contains a document type declaration".into(),
                ));
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    if current_page.is_some() {
        return Err(Error::InvalidInput(
            "Visio pages part ended inside a Page entry".into(),
        ));
    }
    Ok(pages)
}

fn page_ref_from_start(start: &BytesStart<'_>) -> PageRef {
    let background_reference = attribute(start, b"BackPage").unwrap_or_default();
    PageRef {
        id: attribute(start, b"ID").unwrap_or_default(),
        name: attribute(start, b"NameU")
            .filter(|value| !value.is_empty())
            .or_else(|| attribute(start, b"Name"))
            .unwrap_or_default(),
        relationship_id: attribute(start, b"id").unwrap_or_default(),
        page_sheet_cells: HashMap::new(),
        is_background: attribute(start, b"IsBackground")
            .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true")),
        back_page: (!background_reference.is_empty()).then_some(background_reference),
    }
}

fn capture_page_dimension_cell(cell: &BytesStart<'_>, page: Option<&mut PageRef>) {
    let (Some(name), Some(value), Some(page)) =
        (attribute(cell, b"N"), attribute(cell, b"V"), page)
    else {
        return;
    };
    if matches!(
        name.as_str(),
        "PageWidth" | "PageHeight" | "ShdwOffsetX" | "ShdwOffsetY" | "PageScale" | "DrawingScale"
    ) {
        page.page_sheet_cells.insert(name, value);
    }
}

fn push_page_ref(pages: &mut Vec<PageRef>, page: PageRef) -> Result<()> {
    if page.id.is_empty() || page.relationship_id.is_empty() {
        return Err(Error::InvalidInput(
            "Visio Page entry is missing ID or relationship id".into(),
        ));
    }
    if pages.len() >= MAX_VSDX_PAGES {
        return Err(Error::LimitExceeded(format!(
            "Visio pages part exceeds {MAX_VSDX_PAGES} pages"
        )));
    }
    pages.push(page);
    Ok(())
}

#[cfg(test)]
pub(crate) fn parse_page(xml: &[u8], max_events: usize, part: &str) -> Result<ParsedPage> {
    parse_page_with_colors(xml, max_events, part, &DocumentTables::default())
}

/// Parses a page or master. `colors` is the document's color table, used for
/// colors written as an index, as Visio 2003 XML writes them.
pub(crate) fn parse_page_with_colors(
    xml: &[u8],
    max_events: usize,
    part: &str,
    colors: &DocumentTables,
) -> Result<ParsedPage> {
    parse_shapes(xml, max_events, part, colors, "Shape")
}

/// Reads the `<StyleSheet>` entries of a document part into the library.
/// They are spelled like shapes, so the shape parser reads them.
pub(crate) fn add_style_sheets(
    library: &mut MasterLibrary,
    xml: &[u8],
    max_events: usize,
    part: &str,
    colors: &DocumentTables,
) -> Result<()> {
    let parsed = parse_shapes(xml, max_events, part, colors, "StyleSheet")?;
    for style in parsed.shapes {
        if library.styles.len() >= MAX_VSDX_STYLES {
            return Err(Error::LimitExceeded(format!(
                "Visio document has more than {MAX_VSDX_STYLES} style sheets"
            )));
        }
        library.styles.insert(style.id.clone(), style);
    }
    Ok(())
}

const MAX_VSDX_STYLES: usize = 10_000;

fn parse_shapes(
    xml: &[u8],
    max_events: usize,
    part: &str,
    colors: &DocumentTables,
    shape_element: &'static str,
) -> Result<ParsedPage> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut stack = Vec::<String>::new();
    let mut events = 0usize;
    let mut page_cells = HashMap::<String, String>::new();
    let mut parser = ShapeParser {
        colors: colors.clone(),
        shape_element,
        ..ShapeParser::default()
    };

    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "Visio page part {part} exceeds {max_events} XML events"
            )));
        }
        let event = reader.read_event_into(&mut buffer)?;
        match event {
            Event::Start(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                parser.start(&name, &start, &stack, &mut page_cells, part)?;
                stack.push(name);
                if stack.len() > MAX_VSDX_DEPTH {
                    return Err(Error::LimitExceeded(format!(
                        "Visio page {part} exceeds XML nesting limit {MAX_VSDX_DEPTH}"
                    )));
                }
            }
            Event::Empty(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                parser.start(&name, &start, &stack, &mut page_cells, part)?;
                parser.end(&name, &mut page_cells);
            }
            Event::Text(text) if parser.wants_text() => {
                let decoded = text.decode().map_err(|error| {
                    Error::InvalidInput(format!("invalid Visio text in {part}: {error}"))
                })?;
                parser.push_text(&decoded, part)?;
            }
            Event::CData(text) if parser.wants_text() => {
                let decoded = text.decode().map_err(|error| {
                    Error::InvalidInput(format!("invalid Visio CDATA in {part}: {error}"))
                })?;
                parser.push_text(&decoded, part)?;
            }
            Event::GeneralRef(reference) if parser.wants_text() => {
                let decoded = decode_xml_reference(&reference, "Visio shape text")?;
                parser.push_text(&decoded, part)?;
            }
            Event::End(end) => {
                let name = String::from_utf8_lossy(local_name(end.name().as_ref())).into_owned();
                parser.end(&name, &mut page_cells);
                stack.pop();
            }
            Event::DocType(_) => {
                return Err(Error::InvalidInput(format!(
                    "Visio page part {part} contains a document type declaration"
                )));
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    if !parser.open.is_empty() || parser.row.is_some() {
        return Err(Error::InvalidInput(format!(
            "Visio page part {part} ended inside a shape or geometry row"
        )));
    }
    let scale = drawing_scale(&page_cells).unwrap_or(1.0);
    let width_in = page_dimension(
        &page_cells,
        "PageWidth",
        DEFAULT_PAGE_WIDTH_IN / scale,
        part,
        scale,
    )?;
    let height_in = page_dimension(
        &page_cells,
        "PageHeight",
        DEFAULT_PAGE_HEIGHT_IN / scale,
        part,
        scale,
    )?;
    Ok(ParsedPage {
        width_in,
        height_in,
        has_width: page_cells.contains_key("PageWidth"),
        has_height: page_cells.contains_key("PageHeight"),
        shadow_offset: (
            cell_number(&page_cells, "ShdwOffsetX", DEFAULT_SHADOW_OFFSET.0),
            cell_number(&page_cells, "ShdwOffsetY", DEFAULT_SHADOW_OFFSET.1),
        ),
        hidden_layers: hidden_layers(&page_cells),
        scale,
        shapes: parser.shapes,
    })
}

/// Builds the shape tree of one page or master. Shapes nest inside groups;
/// cells, geometry and text always belong to the innermost open shape.
///
/// Two spellings of the ShapeSheet are read. VSDX (and Visio 2013 XML) writes
/// `<Cell N="PinX" V="4.25"/>` inside `<Section>` and `<Row>` elements. Visio
/// 2003–2010 XML (`.vdx`) writes each cell as an element of its own inside a
/// group, `<XForm><PinX>4.25</PinX></XForm>`, geometry as
/// `<Geom><MoveTo><X>0</X></MoveTo></Geom>`, and character formats as `<Char>`.
#[derive(Default)]
struct ShapeParser {
    open: Vec<VisioShape>,
    shapes: Vec<VisioShape>,
    shape_count: usize,
    section: Option<String>,
    geometry: Option<GeometrySection>,
    row: Option<GeometryRow>,
    in_text: bool,
    text_bytes: usize,
    colors: DocumentTables,
    pending: Option<PendingCell>,
    element_geometry: bool,
    row_element: Option<String>,
    in_char: bool,
    in_para: bool,
    in_foreign: bool,
    foreign_bytes: usize,
    /// The row of the `FillGradient` section being read, as the prefix its
    /// cells are stored under; `None` past the rows Visio uses.
    gradient_row: Option<String>,
    gradient_rows: usize,
    /// The key prefix of the Character and Paragraph row being read: empty
    /// for row 0, `"2."` and `"Para.2."` for row 2.
    char_row: String,
    para_row: String,
    text_rows: usize,
    /// The page's Layer row being read, as the prefix of its cells.
    layer_row: Option<String>,
    in_page_layers: bool,
    layer_rows: usize,
    /// `Shape`, or `StyleSheet` when reading a document's style sheets.
    shape_element: &'static str,
}

/// A cell written as an element, waiting for its text.
struct PendingCell {
    element: String,
    formula: Option<String>,
    value: String,
    target: CellTarget,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CellTarget {
    Shape,
    Character,
    Paragraph,
    Section,
    Row,
    Page,
}

/// ShapeSheet groups whose child elements are plain shape cells in `.vdx`.
const ELEMENT_CELL_GROUPS: &[&str] = &[
    "XForm",
    "XForm1D",
    "Line",
    "Fill",
    "TextXForm",
    "TextBlock",
    "Misc",
    "Protection",
    "Group",
    "Foreign",
    "LayerMem",
];
const ELEMENT_ROW_KINDS: &[&str] = &[
    "MoveTo",
    "LineTo",
    "ArcTo",
    "EllipticalArcTo",
    "Ellipse",
    "InfiniteLine",
    "NURBSTo",
    "PolylineTo",
    "SplineStart",
    "SplineKnot",
    "RelMoveTo",
    "RelLineTo",
    "RelCubBezTo",
    "RelQuadBezTo",
    "RelEllipticalArcTo",
];
const COLOR_CELLS: &[&str] = &[
    "LineColor",
    "FillForegnd",
    "FillBkgnd",
    "Color",
    "ShdwForegnd",
    "ShdwBkgnd",
    "GradientStopColor",
];

impl ShapeParser {
    fn in_text(&self) -> bool {
        self.in_text && !self.open.is_empty()
    }

    /// Replaces a color or font given by index with the document's entry.
    fn table_value(&self, name: &str, value: String) -> String {
        let Ok(index) = value.parse::<u32>() else {
            return value;
        };
        if name == "TextBkgnd" {
            // A color index plus one; 0 means no background.
            return index
                .checked_sub(1)
                .and_then(|index| self.colors.colors.get(&index).cloned())
                .unwrap_or(value);
        }
        let table = if COLOR_CELLS.contains(&name) {
            &self.colors.colors
        } else if name == "Font" {
            &self.colors.fonts
        } else {
            return value;
        };
        table.get(&index).cloned().unwrap_or(value)
    }

    fn wants_text(&self) -> bool {
        self.in_text() || self.pending.is_some() || self.in_foreign
    }

    fn element_cell_target(&self, name: &str, stack: &[String]) -> Option<CellTarget> {
        let parent = stack.last().map(String::as_str)?;
        let grandparent = stack
            .len()
            .checked_sub(2)
            .map(|index| stack[index].as_str());
        if self.row_element.as_deref() == Some(parent) {
            return matches!(name, "X" | "Y" | "A" | "B" | "C" | "D" | "E")
                .then_some(CellTarget::Row);
        }
        if self.element_geometry && self.row.is_none() && parent == "Geom" {
            return matches!(name, "NoFill" | "NoLine" | "NoShow" | "NoSnap")
                .then_some(CellTarget::Section);
        }
        if self.in_char && parent == "Char" {
            return Some(CellTarget::Character);
        }
        if self.in_para && parent == "Para" {
            return Some(CellTarget::Paragraph);
        }
        if !self.open.is_empty()
            && grandparent == Some(self.shape_element)
            && ELEMENT_CELL_GROUPS.contains(&parent)
        {
            return Some(CellTarget::Shape);
        }
        if self.open.is_empty()
            && parent == "PageProps"
            && stack.iter().any(|name| name == "PageSheet")
        {
            return Some(CellTarget::Page);
        }
        if self.open.is_empty() && parent == "Layer" && self.layer_row.is_some() {
            return (name == "Visible").then_some(CellTarget::Page);
        }
        None
    }

    fn commit(&mut self, pending: PendingCell, page_cells: &mut HashMap<String, String>) {
        let PendingCell {
            element: name,
            formula,
            value,
            target,
        } = pending;
        let mut value = value.trim().to_owned();
        if value.is_empty() {
            match (target, formula) {
                (CellTarget::Row, Some(formula)) => value = formula,
                _ => return,
            }
        }
        if value.eq_ignore_ascii_case("true") {
            value = "1".into();
        } else if value.eq_ignore_ascii_case("false") {
            value = "0".into();
        }
        value = self.table_value(&name, value);
        match target {
            CellTarget::Row => {
                if let Some(row) = self.row.as_mut() {
                    match value.parse::<f64>() {
                        Ok(number) => {
                            row.values.insert(name, number);
                        }
                        Err(_) => {
                            row.values.insert(name.clone(), f64::NAN);
                            row.formulas.insert(name, value);
                        }
                    }
                }
            }
            CellTarget::Section => {
                if let Some(section) = self.geometry.as_mut() {
                    section
                        .cells
                        .insert(name, value.parse::<f64>().unwrap_or(f64::NAN));
                }
            }
            CellTarget::Character => {
                if let Some(shape) = self.open.last_mut() {
                    shape
                        .character_cells
                        .entry(format!("{}{name}", self.char_row))
                        .or_insert(value);
                }
            }
            CellTarget::Paragraph => {
                if let Some(shape) = self.open.last_mut() {
                    shape
                        .cells
                        .entry(format!("{}{name}", self.para_row))
                        .or_insert(value);
                }
            }
            CellTarget::Shape => {
                if let Some(shape) = self.open.last_mut() {
                    shape.cells.entry(name).or_insert(value);
                }
            }
            CellTarget::Page => match &self.layer_row {
                Some(prefix) => {
                    page_cells.insert(format!("{prefix}{name}"), value);
                }
                None => {
                    page_cells.insert(name, value);
                }
            },
        }
    }

    fn start(
        &mut self,
        name: &str,
        start: &BytesStart<'_>,
        stack: &[String],
        page_cells: &mut HashMap<String, String>,
        part: &str,
    ) -> Result<()> {
        let deleted = attribute(start, b"Del").is_some_and(|value| value == "1");
        if self.pending.is_none()
            && let Some(target) = self.element_cell_target(name, stack)
        {
            self.pending = Some(PendingCell {
                element: name.to_owned(),
                formula: attribute(start, b"F"),
                value: String::new(),
                target,
            });
            return Ok(());
        }
        let parent = stack.last().map(String::as_str);
        match name {
            "Geom" if !self.open.is_empty() && parent == Some(self.shape_element) => {
                self.geometry = Some(GeometrySection {
                    ix: attribute(start, b"IX"),
                    deleted,
                    ..GeometrySection::default()
                });
                self.element_geometry = true;
                return Ok(());
            }
            kind if self.element_geometry
                && self.row.is_none()
                && parent == Some("Geom")
                && ELEMENT_ROW_KINDS.contains(&kind) =>
            {
                self.row = Some(GeometryRow {
                    ix: attribute(start, b"IX"),
                    kind: kind.to_owned(),
                    deleted,
                    ..GeometryRow::default()
                });
                self.row_element = Some(kind.to_owned());
                return Ok(());
            }
            "Char" if !self.open.is_empty() && parent == Some(self.shape_element) => {
                self.in_char = true;
                self.char_row = row_prefix(attribute(start, b"IX"), "");
                return Ok(());
            }
            "Para" if !self.open.is_empty() && parent == Some(self.shape_element) => {
                self.in_para = true;
                self.para_row = row_prefix(attribute(start, b"IX"), PARAGRAPH_PREFIX);
                return Ok(());
            }
            "Layer" if self.open.is_empty() && parent == Some("PageSheet") => {
                self.layer_rows += 1;
                self.layer_row = (self.layer_rows <= MAX_VSDX_LAYERS).then(|| {
                    let ix = attribute(start, b"IX")
                        .unwrap_or_else(|| (self.layer_rows - 1).to_string());
                    format!("{LAYER_PREFIX}{ix}.")
                });
                return Ok(());
            }
            "Section" if self.open.is_empty() && stack.iter().any(|name| name == "PageSheet") => {
                self.in_page_layers = attribute(start, b"N").as_deref() == Some("Layer");
                self.layer_rows = 0;
                return Ok(());
            }
            "Row" if self.in_page_layers => {
                self.layer_rows += 1;
                self.layer_row = (self.layer_rows <= MAX_VSDX_LAYERS).then(|| {
                    let ix = attribute(start, b"IX")
                        .unwrap_or_else(|| (self.layer_rows - 1).to_string());
                    format!("{LAYER_PREFIX}{ix}.")
                });
                return Ok(());
            }
            "cp" | "pp" if self.in_text() && parent == Some("Text") => {
                if let Some(shape) = self.open.last_mut()
                    && shape.text_marks.len() < MAX_VSDX_TEXT_MARKS
                {
                    let ix = attribute(start, b"IX")
                        .and_then(|ix| ix.parse::<u32>().ok())
                        .unwrap_or(0);
                    let mark = if name == "cp" {
                        TextMark::Character(ix)
                    } else {
                        TextMark::Paragraph(ix)
                    };
                    shape.text_marks.push((shape.text.len(), mark));
                }
                return Ok(());
            }
            "ForeignData" if parent == Some(self.shape_element) => {
                if let Some(shape) = self.open.last_mut() {
                    shape.foreign = Some(ForeignImage {
                        kind: attribute(start, b"ForeignType").unwrap_or_default(),
                        ..ForeignImage::default()
                    });
                    self.in_foreign = true;
                }
                return Ok(());
            }
            "Rel" if self.in_foreign => {
                if let Some(foreign) = self
                    .open
                    .last_mut()
                    .and_then(|shape| shape.foreign.as_mut())
                {
                    foreign.relationship = attribute(start, b"id");
                }
                return Ok(());
            }
            _ => {}
        }
        match name {
            shape if shape == self.shape_element => {
                if self.shape_count >= MAX_VSDX_SHAPES_PER_PAGE {
                    return Err(Error::LimitExceeded(format!(
                        "Visio page {part} exceeds {MAX_VSDX_SHAPES_PER_PAGE} shapes"
                    )));
                }
                self.shape_count += 1;
                self.open.push(shape_from_start(start)?);
                self.section = None;
                self.geometry = None;
                self.row = None;
            }
            "Section" if !self.open.is_empty() => {
                let section = attribute(start, b"N");
                if section.as_deref() == Some("Geometry") {
                    self.geometry = Some(GeometrySection {
                        ix: attribute(start, b"IX"),
                        deleted,
                        ..GeometrySection::default()
                    });
                }
                if section.as_deref() == Some("FillGradient") {
                    self.gradient_rows = 0;
                }
                self.text_rows = 0;
                self.section = section;
            }
            "Row" if self.geometry.is_some() => {
                self.row = Some(GeometryRow {
                    ix: attribute(start, b"IX"),
                    kind: attribute(start, b"T").unwrap_or_default(),
                    deleted,
                    ..GeometryRow::default()
                });
            }
            "Row" if matches!(self.section.as_deref(), Some("Character" | "Paragraph")) => {
                let ix = attribute(start, b"IX").or_else(|| Some(self.text_rows.to_string()));
                self.text_rows += 1;
                if self.section.as_deref() == Some("Character") {
                    self.char_row = row_prefix(ix, "");
                } else {
                    self.para_row = row_prefix(ix, PARAGRAPH_PREFIX);
                }
            }
            "Row" if self.section.as_deref() == Some("FillGradient") => {
                // Visio uses the first ten stops and ignores the rest.
                self.gradient_row = (self.gradient_rows < MAX_GRADIENT_STOPS).then(|| {
                    let ix =
                        attribute(start, b"IX").unwrap_or_else(|| self.gradient_rows.to_string());
                    format!("{GRADIENT_PREFIX}{ix}.")
                });
                self.gradient_rows += 1;
                if deleted
                    && let (Some(prefix), Some(shape)) = (&self.gradient_row, self.open.last_mut())
                {
                    shape
                        .cells
                        .entry(format!("{prefix}Del"))
                        .or_insert_with(|| "1".into());
                }
            }
            "Text"
                if stack
                    .last()
                    .is_some_and(|parent| parent == self.shape_element) =>
            {
                if let Some(shape) = self.open.last_mut() {
                    shape.has_text = true;
                    self.in_text = true;
                }
            }
            "Cell" => self.cell(start, stack, page_cells),
            _ => {}
        }
        Ok(())
    }

    fn cell(
        &mut self,
        cell: &BytesStart<'_>,
        stack: &[String],
        page_cells: &mut HashMap<String, String>,
    ) {
        let Some(name) = attribute(cell, b"N") else {
            return;
        };
        if let Some(row) = self.row.as_mut() {
            let Some(raw) = attribute(cell, b"V").or_else(|| attribute(cell, b"F")) else {
                return;
            };
            match raw.parse::<f64>() {
                Ok(value) => {
                    row.values.insert(name, value);
                }
                Err(_) => {
                    row.values.insert(name.clone(), f64::NAN);
                    row.formulas.insert(name, raw);
                }
            }
            return;
        }
        let Some(value) = attribute(cell, b"V") else {
            return;
        };
        let value = self.table_value(&name, value);
        if let Some(section) = self.geometry.as_mut() {
            section
                .cells
                .insert(name, value.parse::<f64>().unwrap_or(f64::NAN));
        } else if let Some(shape) = self.open.last_mut() {
            match self.section.as_deref() {
                Some("Character") => {
                    shape
                        .character_cells
                        .entry(format!("{}{name}", self.char_row))
                        .or_insert(value);
                }
                Some("Paragraph") => {
                    shape
                        .cells
                        .entry(format!("{}{name}", self.para_row))
                        .or_insert(value);
                }
                Some("LayerMem") => {
                    shape.cells.entry(name).or_insert(value);
                }
                Some("FillGradient") => {
                    if let Some(prefix) = &self.gradient_row {
                        shape
                            .cells
                            .entry(format!("{prefix}{name}"))
                            .or_insert(value);
                    }
                }
                None => {
                    shape.cells.entry(name).or_insert(value);
                }
                Some(_) => {}
            }
        } else if stack.iter().any(|name| name == "PageSheet") {
            if self.in_page_layers {
                if let Some(prefix) = &self.layer_row
                    && name == "Visible"
                {
                    page_cells.insert(format!("{prefix}{name}"), value);
                }
            } else {
                page_cells.insert(name, value);
            }
        }
    }

    /// Adds a row to the open geometry section, up to
    /// `MAX_VSDX_GEOMETRY_ROWS` rows for the shape.
    fn push_geometry_row(&mut self, row: GeometryRow) {
        let Some(section) = self.geometry.as_mut() else {
            return;
        };
        if let Some(shape) = self.open.last_mut() {
            shape.geometry_rows += 1;
            if shape.geometry_rows > MAX_VSDX_GEOMETRY_ROWS {
                shape.geometry_truncated = true;
                return;
            }
        }
        section.rows.push(row);
    }

    fn end(&mut self, name: &str, page_cells: &mut HashMap<String, String>) {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.element == name)
        {
            let pending = self.pending.take().expect("checked above");
            self.commit(pending, page_cells);
            return;
        }
        if self.row_element.as_deref() == Some(name) {
            self.row_element = None;
            if let Some(row) = self.row.take() {
                self.push_geometry_row(row);
            }
            return;
        }
        match name {
            "Geom" if self.element_geometry => {
                self.element_geometry = false;
                if let (Some(section), Some(shape)) = (self.geometry.take(), self.open.last_mut()) {
                    shape.geometry.push(section);
                }
                return;
            }
            "Char" => {
                self.in_char = false;
                self.char_row.clear();
                return;
            }
            "Layer" if self.open.is_empty() => {
                self.layer_row = None;
                return;
            }
            "Para" => {
                self.in_para = false;
                self.para_row.clear();
                return;
            }
            "ForeignData" if self.in_foreign => {
                self.in_foreign = false;
                if let Some(foreign) = self
                    .open
                    .last_mut()
                    .and_then(|shape| shape.foreign.as_mut())
                    && !foreign.inline.is_empty()
                {
                    let encoded = std::mem::take(&mut foreign.inline)
                        .split_ascii_whitespace()
                        .collect::<String>();
                    match BASE64_STANDARD.decode(encoded) {
                        Ok(bytes) => match image_href(&bytes) {
                            Ok(href) => foreign.href = Some(href),
                            Err(problem) => foreign.problem = Some(problem),
                        },
                        Err(_) => {
                            foreign.problem = Some("picture data that cannot be decoded".into());
                        }
                    }
                }
                return;
            }
            _ => {}
        }
        match name {
            "Text" => self.in_text = false,
            "Row" => {
                if let Some(row) = self.row.take() {
                    self.push_geometry_row(row);
                }
                self.gradient_row = None;
                self.char_row.clear();
                self.para_row.clear();
                self.layer_row = None;
            }
            "Section" => {
                if let (Some(section), Some(shape)) = (self.geometry.take(), self.open.last_mut()) {
                    shape.geometry.push(section);
                }
                self.section = None;
                self.in_page_layers = false;
                self.layer_row = None;
            }
            shape if shape == self.shape_element => {
                self.section = None;
                self.geometry = None;
                self.row = None;
                self.in_text = false;
                self.pending = None;
                self.element_geometry = false;
                self.row_element = None;
                self.in_char = false;
                self.in_para = false;
                self.in_foreign = false;
                self.gradient_row = None;
                if let Some(mut shape) = self.open.pop() {
                    let trimmed = shape.text.trim();
                    let leading = shape.text.len() - shape.text.trim_start().len();
                    let kept = trimmed.len();
                    shape.text = trimmed.to_owned();
                    for (offset, _) in &mut shape.text_marks {
                        *offset = offset.saturating_sub(leading).min(kept);
                    }
                    match self.open.last_mut() {
                        Some(parent) => parent.children.push(shape),
                        None => self.shapes.push(shape),
                    }
                }
            }
            _ => {}
        }
    }

    fn push_text(&mut self, text: &str, part: &str) -> Result<()> {
        if self.in_foreign {
            self.foreign_bytes = self.foreign_bytes.saturating_add(text.len());
            if self.foreign_bytes as u64 > MAX_VSDX_TOTAL_IMAGE_BYTES {
                return Err(Error::LimitExceeded(format!(
                    "Visio page {part} picture data exceeds {MAX_VSDX_TOTAL_IMAGE_BYTES} bytes"
                )));
            }
            if let Some(foreign) = self
                .open
                .last_mut()
                .and_then(|shape| shape.foreign.as_mut())
            {
                foreign.inline.push_str(text);
            }
            return Ok(());
        }
        self.text_bytes = self.text_bytes.saturating_add(text.len());
        if self.text_bytes > MAX_VSDX_TEXT_BYTES {
            return Err(Error::LimitExceeded(format!(
                "Visio page {part} text exceeds {MAX_VSDX_TEXT_BYTES} bytes"
            )));
        }
        if let Some(pending) = self.pending.as_mut() {
            pending.value.push_str(text);
        } else if let Some(shape) = self.open.last_mut() {
            shape.text.push_str(text);
        }
        Ok(())
    }
}

fn shape_from_start(start: &BytesStart<'_>) -> Result<VisioShape> {
    let id = attribute(start, b"ID")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| Error::InvalidInput("Visio Shape is missing its required ID".into()))?;
    Ok(VisioShape {
        id,
        name: attribute(start, b"NameU")
            .filter(|value| !value.is_empty())
            .or_else(|| attribute(start, b"Name"))
            .unwrap_or_default(),
        shape_type: attribute(start, b"Type").unwrap_or_default(),
        master: attribute(start, b"Master").filter(|value| !value.is_empty()),
        master_shape: attribute(start, b"MasterShape").filter(|value| !value.is_empty()),
        line_style: attribute(start, b"LineStyle").filter(|value| !value.is_empty()),
        fill_style: attribute(start, b"FillStyle").filter(|value| !value.is_empty()),
        text_style: attribute(start, b"TextStyle").filter(|value| !value.is_empty()),
        ..VisioShape::default()
    })
}

/// Adds a parsed master to the library, for readers that find masters
/// inline rather than in package parts.
pub(crate) fn add_master(library: &mut MasterLibrary, id: String, parsed: ParsedPage) {
    library.masters.insert(id, parsed.shapes);
}

/// Lists the master IDs that shapes refer to, nested shapes included.
fn referenced_masters(shapes: &[VisioShape], found: &mut BTreeSet<String>) {
    for shape in shapes {
        if let Some(master) = &shape.master {
            found.insert(master.clone());
        }
        referenced_masters(&shape.children, found);
    }
}

fn find_shape<'a>(shapes: &'a [VisioShape], id: &str) -> Option<&'a VisioShape> {
    shapes.iter().find_map(|shape| {
        if shape.id == id {
            Some(shape)
        } else {
            find_shape(&shape.children, id)
        }
    })
}

/// Applies a shape's master: cells, geometry rows and text the instance does
/// not set itself come from the master shape. Returns `true` as the second
/// value when the shape names a master the file does not provide.
/// Largest number of cells, geometry rows and shapes one page may copy from
/// its masters. A small master placed a hundred thousand times stays well
/// inside it; a huge master placed as often does not.
const MAX_VSDX_INHERITED_ITEMS: usize = 20_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Resolution {
    /// The shape has no master, or its master was applied.
    Applied,
    /// The shape names a master or master shape the file does not include.
    Missing,
    /// Applying the master would pass the page's inheritance budget.
    OverBudget,
}

fn shape_weight(shape: &VisioShape) -> usize {
    1 + shape.cells.len()
        + shape.character_cells.len()
        + shape.text.len() / 64
        + shape.text_marks.len()
        + shape
            .geometry
            .iter()
            .map(|section| 1 + section.cells.len() + section.rows.len())
            .sum::<usize>()
        + shape.children.iter().map(shape_weight).sum::<usize>()
}

fn take_budget(budget: &mut usize, weight: usize) -> bool {
    match budget.checked_sub(weight) {
        Some(rest) => {
            *budget = rest;
            true
        }
        None => false,
    }
}

fn resolve_master(
    mut shape: VisioShape,
    library: &MasterLibrary,
    inherited: Option<&str>,
    budget: &mut usize,
) -> (VisioShape, Resolution) {
    let Some(master_id) = shape
        .master
        .clone()
        .or_else(|| inherited.map(str::to_owned))
    else {
        return (shape, Resolution::Applied);
    };
    let Some(master_shapes) = library.masters.get(&master_id) else {
        let refers = shape.master.is_some() || shape.master_shape.is_some();
        let resolution = if refers {
            Resolution::Missing
        } else {
            Resolution::Applied
        };
        return (shape, resolution);
    };
    let base = match shape.master_shape.as_deref() {
        Some(id) => find_shape(master_shapes, id),
        None if shape.master.is_some() => match master_shapes.as_slice() {
            [single] => Some(single),
            many => {
                // A master made of several shapes is placed as a group.
                if shape.children.is_empty() {
                    if !take_budget(budget, many.iter().map(shape_weight).sum()) {
                        return (shape, Resolution::OverBudget);
                    }
                    shape.children = many.to_vec();
                }
                return (shape, Resolution::Applied);
            }
        },
        None => return (shape, Resolution::Applied),
    };
    match base {
        Some(base) if take_budget(budget, shape_weight(base)) => {
            (inherit(shape, base), Resolution::Applied)
        }
        Some(_) => (shape, Resolution::OverBudget),
        None => (shape, Resolution::Missing),
    }
}

const LINE_STYLE_CELLS: &[&str] = &[
    "LineWeight",
    "LineColor",
    "LinePattern",
    "LineCap",
    "Rounding",
    "BeginArrow",
    "EndArrow",
    "BeginArrowSize",
    "EndArrowSize",
];
const FILL_STYLE_CELLS: &[&str] = &[
    "FillForegnd",
    "FillForegndTrans",
    "FillBkgnd",
    "FillBkgndTrans",
    "FillPattern",
    "FillGradientEnabled",
    "FillGradientDir",
    "FillGradientAngle",
    "RotateGradientWithShape",
    "ShdwForegnd",
    "ShdwForegndTrans",
    "ShdwBkgnd",
    "ShdwPattern",
    "ShapeShdwType",
    "ShapeShdwOffsetX",
    "ShapeShdwOffsetY",
    "ShapeShdwBlur",
    "GlowColor",
    "GlowColorTrans",
    "GlowSize",
];
const TEXT_STYLE_CELLS: &[&str] = &[
    "LeftMargin",
    "RightMargin",
    "TopMargin",
    "BottomMargin",
    "VerticalAlign",
    "TextDirection",
    "HorzAlign",
    "IndFirst",
    "IndLeft",
    "IndRight",
    "SpLine",
    "SpBefore",
    "SpAfter",
    "Bullet",
    "BulletStr",
    "TextBkgnd",
    "TextBkgndTrans",
];
const MAX_STYLE_DEPTH: usize = 32;

/// Fills the line, fill and text cells a shape and its master leave unset
/// from the shape's style sheets, following each style's own base style.
fn apply_styles(shape: &mut VisioShape, styles: &HashMap<String, VisioShape>) {
    if styles.is_empty() {
        return;
    }
    let chain = |start: &Option<String>, next: fn(&VisioShape) -> &Option<String>| {
        let mut found = Vec::new();
        let mut current = start.clone();
        while let Some(id) = current {
            if found.len() >= MAX_STYLE_DEPTH {
                break;
            }
            let Some(style) = styles.get(&id) else {
                break;
            };
            if found.iter().any(|seen: &&VisioShape| seen.id == style.id) {
                break;
            }
            found.push(style);
            current = next(style).clone();
        }
        found
    };
    for style in chain(&shape.line_style, |style| &style.line_style) {
        copy_cells(&mut shape.cells, &style.cells, LINE_STYLE_CELLS);
    }
    for style in chain(&shape.fill_style, |style| &style.fill_style) {
        copy_cells(&mut shape.cells, &style.cells, FILL_STYLE_CELLS);
        for (name, value) in &style.cells {
            if name.starts_with(GRADIENT_PREFIX) {
                shape
                    .cells
                    .entry(name.clone())
                    .or_insert_with(|| value.clone());
            }
        }
    }
    for style in chain(&shape.text_style, |style| &style.text_style) {
        copy_cells(&mut shape.cells, &style.cells, TEXT_STYLE_CELLS);
        for (name, value) in &style.character_cells {
            shape
                .character_cells
                .entry(name.clone())
                .or_insert_with(|| value.clone());
        }
    }
}

fn copy_cells(cells: &mut HashMap<String, String>, from: &HashMap<String, String>, names: &[&str]) {
    for name in names {
        if let Some(value) = from.get(*name) {
            cells
                .entry((*name).to_owned())
                .or_insert_with(|| value.clone());
        }
    }
}

fn inherit(mut shape: VisioShape, base: &VisioShape) -> VisioShape {
    for (name, value) in &base.cells {
        shape
            .cells
            .entry(name.clone())
            .or_insert_with(|| value.clone());
    }
    for (name, value) in &base.character_cells {
        shape
            .character_cells
            .entry(name.clone())
            .or_insert_with(|| value.clone());
    }
    shape.geometry = merge_geometry(&base.geometry, std::mem::take(&mut shape.geometry));
    if !shape.has_text {
        shape.text = base.text.clone();
        shape.text_marks.clone_from(&base.text_marks);
        shape.has_text = base.has_text;
    }
    if shape.children.is_empty() {
        shape.children = base.children.clone();
    }
    if shape.foreign.is_none() {
        shape.foreign.clone_from(&base.foreign);
    }
    if shape.name.is_empty() {
        shape.name = base.name.clone();
    }
    if shape.shape_type.is_empty() {
        shape.shape_type = base.shape_type.clone();
    }
    for (own, inherited) in [
        (&mut shape.line_style, &base.line_style),
        (&mut shape.fill_style, &base.fill_style),
        (&mut shape.text_style, &base.text_style),
    ] {
        if own.is_none() {
            own.clone_from(inherited);
        }
    }
    shape
}

/// Overlays an instance's Geometry sections on its master's, section by
/// section and row by row (matched by IX), honouring deleted rows and sections.
fn merge_geometry(base: &[GeometrySection], own: Vec<GeometrySection>) -> Vec<GeometrySection> {
    let mut merged = base.to_vec();
    for section in own {
        let position = section.ix.as_ref().and_then(|ix| {
            merged
                .iter()
                .position(|candidate| candidate.ix.as_ref() == Some(ix))
        });
        let Some(position) = position else {
            merged.push(section);
            continue;
        };
        let target = &mut merged[position];
        if section.deleted {
            target.deleted = true;
            continue;
        }
        target.cells.extend(section.cells);
        for row in section.rows {
            let row_position = row.ix.as_ref().and_then(|ix| {
                target
                    .rows
                    .iter()
                    .position(|candidate| candidate.ix.as_ref() == Some(ix))
            });
            match row_position {
                Some(index) => {
                    let existing = &mut target.rows[index];
                    if row.deleted {
                        existing.deleted = true;
                        continue;
                    }
                    if !row.kind.is_empty() {
                        existing.kind = row.kind;
                    }
                    for name in row.values.keys() {
                        existing.formulas.remove(name);
                    }
                    existing.values.extend(row.values);
                    existing.formulas.extend(row.formulas);
                }
                None => target.rows.push(row),
            }
        }
        let indices = target
            .rows
            .iter()
            .map(|row| row.ix.as_deref().and_then(|ix| ix.parse::<u32>().ok()))
            .collect::<Option<Vec<_>>>();
        if let Some(indices) = indices {
            let mut ordered = indices
                .into_iter()
                .zip(target.rows.drain(..))
                .collect::<Vec<_>>();
            ordered.sort_by_key(|(index, _)| *index);
            target.rows = ordered.into_iter().map(|(_, row)| row).collect();
        }
    }
    merged
}

fn page_dimension(
    cells: &HashMap<String, String>,
    name: &str,
    fallback: f64,
    part: &str,
    scale: f64,
) -> Result<f64> {
    let Some(value) = cells.get(name) else {
        return Ok(fallback);
    };
    let parsed = value.parse::<f64>().map_err(|_| {
        Error::InvalidInput(format!(
            "Visio {name} is not a plain numeric value in {part}"
        ))
    })?;
    // The page is drawn at its paper size, so that is what is bounded.
    if !parsed.is_finite()
        || parsed > MAX_COORD_IN
        || !(MIN_PAGE_IN..=MAX_PAGE_IN).contains(&(parsed * scale))
    {
        return Err(Error::InvalidInput(format!(
            "Visio {name} is outside supported page bounds in {part}"
        )));
    }
    Ok(parsed)
}

/// Paper inches per drawing unit, from `PageScale` (a length on paper) and
/// `DrawingScale` (the length it stands for), when the page sets either and
/// the ratio is usable.
fn drawing_scale(cells: &HashMap<String, String>) -> Option<f64> {
    if !cells.contains_key("PageScale") && !cells.contains_key("DrawingScale") {
        return None;
    }
    let scale = cell_number(cells, "PageScale", 1.0) / cell_number(cells, "DrawingScale", 1.0);
    (scale.is_finite() && (1e-6..=1e6).contains(&scale)).then_some(scale)
}

#[cfg(test)]
pub(crate) fn render_page(parsed: ParsedPage, number: usize, name: &str, page_id: &str) -> Page {
    render_page_with_masters(parsed, &MasterLibrary::default(), number, name, page_id)
}

struct RenderContext<'a> {
    page: Page,
    library: &'a MasterLibrary,
    text_lines: usize,
    inheritance_budget: usize,
    /// Masters whose instances are being drawn, outermost first. A master
    /// that contains an instance of itself would otherwise expand forever.
    master_chain: Vec<String>,
    depth: usize,
    shadow_offset: (f64, f64),
    hidden_layers: HashSet<u32>,
    /// Hatch patterns already defined on the page, by their colors.
    patterns: HashMap<String, String>,
    /// Paper inches per drawing unit, as in [`ParsedPage::scale`].
    scale: f64,
}

impl RenderContext<'_> {
    /// A length in paper inches, such as a line weight or a font size, in
    /// the drawing units shapes are placed in.
    fn paper(&self, inches: f64) -> f64 {
        inches / self.scale
    }
}

/// Deepest nesting of groups and master instances that is drawn.
const MAX_VSDX_RENDER_DEPTH: usize = 128;
/// Format changes (`cp` and `pp`) kept in one shape's text.
const MAX_VSDX_TEXT_MARKS: usize = 65_536;

impl RenderContext<'_> {
    fn warn(&mut self, warning: String) {
        self.page.warn(warning);
    }
}

pub(crate) fn render_page_with_masters(
    parsed: ParsedPage,
    library: &MasterLibrary,
    number: usize,
    name: &str,
    page_id: &str,
) -> Page {
    let points = 72.0 * parsed.scale;
    let mut page = Page::new(
        number,
        parsed.width_in * points,
        parsed.height_in * points,
        "visio",
    );
    page.title = if name.is_empty() {
        format!("Visio page {number}")
    } else {
        name.to_owned()
    };
    page.description = format!("Visio page {page_id}");
    if !parsed.has_width || !parsed.has_height {
        page.warn("Visio page dimensions are missing; an 8.5 × 11 inch fallback is used for missing values");
    }
    let mut context = RenderContext {
        page,
        library,
        text_lines: 0,
        inheritance_budget: MAX_VSDX_INHERITED_ITEMS,
        master_chain: Vec::new(),
        depth: 0,
        shadow_offset: parsed.shadow_offset,
        hidden_layers: parsed.hidden_layers,
        patterns: HashMap::new(),
        scale: parsed.scale,
    };
    let page_transform = [points, 0.0, 0.0, -points, 0.0, parsed.height_in * points];
    for shape in parsed.shapes {
        render_shape(&mut context, shape, page_transform, 0.0, None);
    }
    context.page
}

fn render_shape(
    context: &mut RenderContext<'_>,
    shape: VisioShape,
    parent: [f64; 6],
    parent_angle: f64,
    inherited_master: Option<&str>,
) {
    let mut shape = shape;
    if shape.geometry_truncated {
        context.warn(format!(
            "Visio shape '{}' has more than {MAX_VSDX_GEOMETRY_ROWS} geometry rows; the rest were omitted",
            shape.name
        ));
    }
    if let Some(master) = shape.master.clone()
        && context.master_chain.contains(&master)
    {
        context.warn(format!(
            "Visio master {master} contains an instance of itself; that instance is drawn from its own ShapeSheet data only"
        ));
        shape.master = None;
        shape.master_shape = None;
    }
    let effective_master = shape
        .master
        .clone()
        .or_else(|| inherited_master.map(str::to_owned));
    let (mut shape, resolution) = resolve_master(
        shape,
        context.library,
        inherited_master,
        &mut context.inheritance_budget,
    );
    apply_styles(&mut shape, &context.library.styles);
    if cell_number(&shape.cells, "NoShow", 0.0) != 0.0
        || on_hidden_layers(&shape.cells, &context.hidden_layers)
    {
        return;
    }
    match resolution {
        Resolution::Applied => {}
        Resolution::Missing => context.warn(format!(
            "Visio shape '{}' uses a master that the file does not include; only its own ShapeSheet data is drawn",
            shape.name
        )),
        Resolution::OverBudget => context.warn(format!(
            "Visio page copies more than {MAX_VSDX_INHERITED_ITEMS} cells and rows from its masters; the shapes past that are drawn from their own ShapeSheet data"
        )),
    }
    if line_endpoints(&shape.cells).is_some() {
        render_connector(context, shape, parent, parent_angle);
        return;
    }
    let width = cell_number(&shape.cells, "Width", 0.0);
    let height = cell_number(&shape.cells, "Height", 0.0);
    let angle = cell_number(&shape.cells, "Angle", 0.0);
    let Some(local) = local_transform_from_cells(&shape.cells, width, height) else {
        context.warn(format!(
            "Visio shape '{}' has invalid or out-of-range position cells and was skipped",
            shape.name
        ));
        return;
    };
    let transform = compose(parent, local);
    let children = std::mem::take(&mut shape.children);
    let is_group = !children.is_empty() || shape.shape_type.eq_ignore_ascii_case("Group");

    let mut notes = GeometryNotes::default();
    let mut paths = section_paths(
        &shape.geometry,
        width,
        height,
        cell_number(&shape.cells, "Rounding", 0.0),
        &mut notes,
    );
    let picture = shape.foreign.take();
    let has_picture = picture
        .as_ref()
        .is_some_and(|picture| picture.href.is_some());
    if paths.is_empty() && !is_group && !has_picture {
        match fallback_shape_path(&shape.name, width, height) {
            Some(d) => paths.push(SectionPath {
                d,
                no_fill: false,
                no_line: false,
                start: None,
                end: None,
            }),
            None => {
                context.warn(format!(
                    "Visio shape '{}' has no supported geometry and was skipped",
                    shape.name
                ));
                return;
            }
        }
    }
    report_geometry_notes(context, &shape.name, notes);
    let meta = SourceMeta {
        kind: "visio-shape".into(),
        source_id: shape.id.clone(),
        semantic_role: "office:visio-shape".into(),
        ..SourceMeta::default()
    };
    let stroke = line_stroke(&shape.cells, context.scale);
    let fill = hatch_fill(context, &shape.cells)
        .unwrap_or_else(|| fill_paint(&shape.cells, width, height, parent_angle + angle));
    let shadow = shape_shadow(&shape.cells, context.shadow_offset);
    // A blurred shadow and a glow are SVG filters on a group of the shape's
    // drawing; a sharp shadow is a copy of the outline underneath.
    let blurred = shadow
        .as_ref()
        .filter(|shadow| shadow.blur > 0.0)
        .map(Shadow::outer);
    let glow = shape_glow(&shape.cells);
    let first_node = context.page.nodes.len();
    push_paths(
        context,
        &shape.id,
        &paths,
        (fill, &stroke),
        shadow.as_ref().filter(|_| blurred.is_none()),
        transform,
        &meta,
    );
    push_arrowheads(context, &shape, &paths, &stroke, transform, &meta);
    if let Some(picture) = picture {
        push_picture(context, &shape, picture, transform, width, height);
    }
    if (blurred.is_some() || glow.is_some()) && context.page.nodes.len() > first_node {
        let nodes = context.page.nodes.split_off(first_node);
        context.page.nodes.push(Node::Group {
            id: format!("visio-effects-{}", safe_id(&shape.id)),
            nodes,
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            opacity: 1.0,
            clip_id: None,
            meta: SourceMeta {
                outer_shadow: blurred,
                glow,
                ..meta.clone()
            },
        });
    }

    let total_angle = parent_angle + angle;
    if !children.is_empty() && context.depth >= MAX_VSDX_RENDER_DEPTH {
        context.warn(format!(
            "Visio groups nested more than {MAX_VSDX_RENDER_DEPTH} deep are not drawn"
        ));
    } else if !children.is_empty() {
        let own_master = shape.master.clone();
        if let Some(master) = &own_master {
            context.master_chain.push(master.clone());
        }
        context.depth += 1;
        for child in children {
            render_shape(
                context,
                child,
                transform,
                total_angle,
                effective_master.as_deref(),
            );
        }
        context.depth -= 1;
        if own_master.is_some() {
            context.master_chain.pop();
        }
    }
    if !shape.text.is_empty() {
        render_shape_text(
            context,
            &shape,
            transform,
            total_angle,
            width,
            height,
            &meta,
        );
    }
}

/// Places a foreign shape's picture in the rectangle its Img cells give, in
/// the shape's local coordinates, the right way up.
fn push_picture(
    context: &mut RenderContext<'_>,
    shape: &VisioShape,
    picture: ForeignImage,
    transform: [f64; 6],
    width: f64,
    height: f64,
) {
    let Some(href) = picture.href else {
        let problem = picture.problem.unwrap_or_else(|| {
            if picture.kind.is_empty() {
                "an embedded object".into()
            } else {
                format!("an embedded {} object", picture.kind)
            }
        });
        context.warn(format!(
            "Visio shape '{}' contains {problem}, which is not drawn",
            shape.name
        ));
        return;
    };
    let offset_x = cell_number(&shape.cells, "ImgOffsetX", 0.0);
    let offset_y = cell_number(&shape.cells, "ImgOffsetY", 0.0);
    let image_width = cell_number(&shape.cells, "ImgWidth", width);
    let image_height = cell_number(&shape.cells, "ImgHeight", height);
    if [offset_x, offset_y, image_width, image_height]
        .iter()
        .any(|value| !value.is_finite() || value.abs() > MAX_COORD_IN)
        || image_width <= 0.0
        || image_height <= 0.0
    {
        context.warn(format!(
            "Visio shape '{}' has a picture with an invalid size or position, which is not drawn",
            shape.name
        ));
        return;
    }
    let upright = [1.0, 0.0, 0.0, -1.0, offset_x, offset_y + image_height];
    context.page.nodes.push(Node::Image {
        id: format!("visio-picture-{}", safe_id(&shape.id)),
        href,
        x: 0.0,
        y: 0.0,
        width: image_width,
        height: image_height,
        transform: compose(transform, upright),
        opacity: 1.0,
        clip_id: None,
        meta: SourceMeta {
            kind: "visio-picture".into(),
            source_id: shape.id.clone(),
            semantic_role: "office:visio-picture".into(),
            ..SourceMeta::default()
        },
    });
}

fn render_connector(
    context: &mut RenderContext<'_>,
    shape: VisioShape,
    parent: [f64; 6],
    parent_angle: f64,
) {
    let (begin_x, begin_y, end_x, end_y) =
        line_endpoints(&shape.cells).expect("connectors have endpoints");
    let meta = SourceMeta {
        kind: "visio-connector".into(),
        source_id: shape.id.clone(),
        semantic_role: "office:visio-connector".into(),
        ..SourceMeta::default()
    };
    let width = cell_number(&shape.cells, "Width", 0.0);
    let height = cell_number(&shape.cells, "Height", 0.0);
    // A routed connector draws its own geometry in its local coordinates; one
    // without geometry, or without a position, is the line between its ends.
    let mut notes = GeometryNotes::default();
    let routed = (shape.cells.contains_key("PinX") && shape.cells.contains_key("PinY"))
        .then(|| local_transform_from_cells(&shape.cells, width, height))
        .flatten()
        .and_then(|local| {
            let paths = section_paths(
                &shape.geometry,
                width,
                height,
                cell_number(&shape.cells, "Rounding", 0.0),
                &mut notes,
            );
            (!paths.is_empty()).then(|| (compose(parent, local), paths))
        });
    let (transform, paths) = routed.unwrap_or_else(|| {
        let direction = {
            let (dx, dy) = (end_x - begin_x, end_y - begin_y);
            let length = dx.hypot(dy);
            (length > 1e-12).then(|| (dx / length, dy / length))
        };
        (
            parent,
            vec![SectionPath {
                d: one_dimensional_path(&shape.cells).expect("connectors have endpoints"),
                no_fill: true,
                no_line: false,
                start: direction.map(|direction| ((begin_x, begin_y), direction)),
                end: direction.map(|direction| ((end_x, end_y), direction)),
            }],
        )
    });
    report_geometry_notes(context, &shape.name, notes);
    let stroke = line_stroke(&shape.cells, context.scale);
    let shadow = shape_shadow(&shape.cells, context.shadow_offset);
    push_paths(
        context,
        &shape.id,
        &paths,
        (Paint::None, &stroke),
        shadow.as_ref(),
        transform,
        &meta,
    );
    push_arrowheads(context, &shape, &paths, &stroke, transform, &meta);

    if shape.text.is_empty() {
        return;
    }
    // A connector's label sits at its text pin, in the connector's own
    // coordinates, when the file gives one; otherwise halfway between its ends.
    let local = (shape.cells.contains_key("PinX") && shape.cells.contains_key("PinY"))
        .then(|| local_transform_from_cells(&shape.cells, width, height))
        .flatten();
    let has_text_pin = shape.cells.contains_key("TxtPinX") && shape.cells.contains_key("TxtPinY");
    let (text_transform, base_angle, centre) = match local {
        Some(local) if has_text_pin => (
            compose(parent, local),
            parent_angle + cell_number(&shape.cells, "Angle", 0.0),
            text_block_centre(&shape.cells, width, height),
        ),
        _ => (
            parent,
            parent_angle,
            ((begin_x + end_x) / 2.0, (begin_y + end_y) / 2.0),
        ),
    };
    let available_width = cell_number(
        &shape.cells,
        "TxtWidth",
        ((end_x - begin_x).hypot(end_y - begin_y) * 0.8).max(1.0),
    )
    .clamp(0.05, MAX_COORD_IN);
    let (lines, formats) = layout_text(context, &shape, available_width, "connector");
    let baselines = text::baselines(&lines, centre.1 + text::block_height(&lines) / 2.0, 0.95);
    let placed = lines
        .into_iter()
        .zip(baselines)
        .map(|(line, baseline)| {
            let x = centre.0 + (line.left - line.right) / 2.0;
            PlacedLine::new(
                split_bullet(line, TextAnchor::Middle).0,
                TextAnchor::Middle,
                x,
                baseline,
            )
        })
        .collect();
    push_text_block(
        context,
        &shape,
        placed,
        &formats,
        TextFrame {
            transform: text_transform,
            angle: base_angle,
            pin: centre,
        },
        &meta,
    );
}

/// Takes a line's hanging bullet: as a line of its own, at its indent, for
/// left-aligned text; in front of the text otherwise.
fn split_bullet(mut line: text::Line, anchor: TextAnchor) -> (text::Line, Option<text::Line>) {
    let Some((bullet, row, indent)) = line.bullet.take() else {
        return (line, None);
    };
    if !matches!(anchor, TextAnchor::Start) {
        line.runs.insert(0, (format!("{bullet} "), row));
        return (line, None);
    }
    let alone = text::Line {
        runs: vec![(bullet, row)],
        paragraph: line.paragraph,
        size: line.size,
        left: indent,
        right: 0.0,
        before: line.before,
        advance: line.advance,
        after: line.after,
        bullet: None,
    };
    (line, Some(alone))
}

/// Where a shape's text block is drawn: the shape's local-to-page transform,
/// the shape's rotation on the page and the text pin the block turns about
/// by `TxtAngle`.
struct TextFrame {
    transform: [f64; 6],
    angle: f64,
    pin: (f64, f64),
}

/// The centre of a shape's text block in its local coordinates.
fn text_block_centre(cells: &HashMap<String, String>, width: f64, height: f64) -> (f64, f64) {
    let block_width = text_cell(cells, "TxtWidth", width);
    let block_height = text_cell(cells, "TxtHeight", height);
    let pin_x = text_cell(cells, "TxtPinX", width / 2.0);
    let pin_y = text_cell(cells, "TxtPinY", height / 2.0);
    (
        pin_x - text_cell(cells, "TxtLocPinX", block_width / 2.0) + block_width / 2.0,
        pin_y - text_cell(cells, "TxtLocPinY", block_height / 2.0) + block_height / 2.0,
    )
}

/// The text background color of `TextBkgnd`: 0 is none, other numbers are
/// a color index plus one, as Visio writes them.
fn text_background(cells: &HashMap<String, String>) -> Option<Paint> {
    let value = cells.get("TextBkgnd")?.trim();
    let color = match value.parse::<f64>() {
        Ok(number) if number < 1.0 || !number.is_finite() => return None,
        Ok(number) => parse_visio_color(&((number as usize).saturating_sub(1)).to_string())?,
        Err(_) => parse_visio_color(value)?,
    };
    let opacity = opacity(cells, "TextBkgndTrans");
    (opacity > 0.0).then_some(Paint::Solid { color, opacity })
}

/// Draws placed lines of text: each line with its anchor and position in
/// the text block, turned about the frame's pin by `TxtAngle`, over the
/// text background when the shape sets one.
/// A line of text placed in its text block: its anchor and baseline point,
/// and whether it is turned a quarter turn clockwise to read downward, as
/// Latin text in a vertical text block is.
struct PlacedLine {
    line: text::Line,
    anchor: TextAnchor,
    x: f64,
    y: f64,
    sideways: bool,
}

impl PlacedLine {
    fn new(line: text::Line, anchor: TextAnchor, x: f64, y: f64) -> Self {
        Self {
            line,
            anchor,
            x,
            y,
            sideways: false,
        }
    }
}

fn push_text_block(
    context: &mut RenderContext<'_>,
    shape: &VisioShape,
    lines: Vec<PlacedLine>,
    formats: &HashMap<u32, RunFormat>,
    frame: TextFrame,
    meta: &SourceMeta,
) {
    let text_angle = text_cell(&shape.cells, "TxtAngle", 0.0);
    let (sin, cos) = text_angle.sin_cos();
    let (pin_x, pin_y) = frame.pin;
    let turn = |x: f64, y: f64| {
        let (dx, dy) = (x - pin_x, y - pin_y);
        (pin_x + dx * cos - dy * sin, pin_y + dx * sin + dy * cos)
    };
    if let Some(background) = text_background(&shape.cells) {
        let mut extent: Option<(f64, f64, f64, f64)> = None;
        for placed in &lines {
            let (line, anchor, x, baseline) = (&placed.line, &placed.anchor, &placed.x, &placed.y);
            if line.runs.is_empty() {
                continue;
            }
            let width: f64 = line
                .runs
                .iter()
                .map(|(text, row)| {
                    let size =
                        context.paper(formats.get(row).map_or(12.0 / 72.0, |format| format.size));
                    text.chars()
                        .map(|character| text_advance_factor(character) * size)
                        .sum::<f64>()
                })
                .sum();
            let left = match anchor {
                TextAnchor::Start => *x,
                TextAnchor::Middle => x - width / 2.0,
                TextAnchor::End => x - width,
            };
            // A sideways line reads down from its point, its tops to the right.
            let (x0, y0, x1, y1) = if placed.sideways {
                (
                    x - 0.25 * line.size,
                    baseline - width,
                    x + 0.85 * line.size,
                    *baseline,
                )
            } else {
                (
                    left,
                    baseline - 0.25 * line.size,
                    left + width,
                    baseline + 0.85 * line.size,
                )
            };
            extent = Some(match extent {
                None => (x0, y0, x1, y1),
                Some((a, b, c, d)) => (a.min(x0), b.min(y0), c.max(x1), d.max(y1)),
            });
        }
        if let Some((x0, y0, x1, y1)) = extent {
            let padding = context.paper(0.03);
            let corners = [
                turn(x0 - padding, y0 - padding),
                turn(x1 + padding, y0 - padding),
                turn(x1 + padding, y1 + padding),
                turn(x0 - padding, y1 + padding),
            ];
            let d = format!(
                "M {} {} L {} {} L {} {} L {} {} Z",
                corners[0].0,
                corners[0].1,
                corners[1].0,
                corners[1].1,
                corners[2].0,
                corners[2].1,
                corners[3].0,
                corners[3].1
            );
            context.page.nodes.push(Node::Path {
                id: format!("visio-text-background-{}", safe_id(&shape.id)),
                d,
                fill_rule: "nonzero".into(),
                fill: background,
                stroke: Stroke::default(),
                transform: frame.transform,
                clip_id: None,
                meta: meta.clone(),
            });
        }
    }
    for (line_index, placed) in lines.iter().enumerate() {
        if placed.line.runs.is_empty() {
            continue;
        }
        let (x, y) = turn(placed.x, placed.y);
        let sideways = if placed.sideways {
            -std::f64::consts::FRAC_PI_2
        } else {
            0.0
        };
        context.page.nodes.push(Node::Text {
            id: format!("visio-text-{}-{line_index}", safe_id(&shape.id)),
            x: 0.0,
            y: 0.0,
            runs: text_runs(&placed.line, formats),
            anchor: placed.anchor,
            transform: shape_text_transform(
                frame.transform,
                frame.angle + text_angle + sideways,
                x,
                y,
            ),
            opacity: 1.0,
            stroke: Stroke::default(),
            clip_id: None,
            meta: meta.clone(),
        });
    }
}

/// A cell of Paragraph row `row`, falling back to row 0 for cells the row
/// leaves unset.
fn paragraph_cell<'a>(
    cells: &'a HashMap<String, String>,
    row: u32,
    name: &str,
) -> Option<&'a String> {
    if row == 0 {
        return cells.get(name);
    }
    cells
        .get(&format!("{PARAGRAPH_PREFIX}{row}.{name}"))
        .or_else(|| cells.get(name))
}

/// The indents and spacing of Paragraph row `row`, from paper inches into
/// drawing units, `scale` paper inches each. `SpLine` below zero is a share
/// of the font size and stays as it is.
fn paragraph_format(
    cells: &HashMap<String, String>,
    row: u32,
    scale: f64,
) -> text::ParagraphFormat {
    let length = |name: &str, low: f64| {
        paragraph_cell(cells, row, name)
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite())
            .map_or(0.0, |value| value.clamp(low, 100.0))
    };
    let line = length("SpLine", -10.0);
    text::ParagraphFormat {
        first: length("IndFirst", -100.0) / scale,
        left: length("IndLeft", 0.0) / scale,
        right: length("IndRight", 0.0) / scale,
        line: if line > 0.0 { line / scale } else { line },
        before: length("SpBefore", 0.0) / scale,
        after: length("SpAfter", 0.0) / scale,
    }
}

/// The bullet of Paragraph row `row`: its `BulletStr`, or a round bullet
/// for any `Bullet` style without one. `None` when the row has no bullet.
fn bullet(cells: &HashMap<String, String>, row: u32) -> Option<String> {
    let style = paragraph_cell(cells, row, "Bullet")
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(0.0);
    if !(style.is_finite() && style >= 1.0) {
        return None;
    }
    let custom = paragraph_cell(cells, row, "BulletStr")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(|value| value.chars().take(8).collect::<String>());
    Some(custom.unwrap_or_else(|| "\u{2022}".to_owned()))
}

/// The look of one Character row.
struct RunFormat {
    family: String,
    size: f64,
    bold: bool,
    italic: bool,
    color: String,
}

/// A cell of Character row `row`, falling back to row 0 for cells the row
/// leaves unset.
fn character_cell<'a>(
    cells: &'a HashMap<String, String>,
    row: u32,
    name: &str,
) -> Option<&'a String> {
    if row == 0 {
        return cells.get(name);
    }
    cells
        .get(&format!("{row}.{name}"))
        .or_else(|| cells.get(name))
}

fn run_format(shape: &VisioShape, row: u32, unsupported_size: &mut bool) -> RunFormat {
    let cells = &shape.character_cells;
    let size = character_cell(cells, row, "Size")
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(12.0 / 72.0);
    let size = if size.is_finite() && (4.0 / 72.0..=2.0).contains(&size) {
        size
    } else {
        *unsupported_size = true;
        12.0 / 72.0
    };
    let color = character_cell(cells, row, "Color")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#1f2937".into());
    let mut row_cells = HashMap::new();
    for name in ["Font", "Style"] {
        if let Some(value) = character_cell(cells, row, name) {
            row_cells.insert(name.to_owned(), value.clone());
        }
    }
    let (family, bold, italic) = character_style(&row_cells);
    RunFormat {
        family,
        size,
        bold,
        italic,
        color,
    }
}

/// A shape's text, wrapped to `available_width` inches, with the formats
/// of the Character rows it uses. Lines past the page's limit are dropped
/// with a warning.
fn layout_text(
    context: &mut RenderContext<'_>,
    shape: &VisioShape,
    available_width: f64,
    kind: &str,
) -> (Vec<text::Line>, HashMap<u32, RunFormat>) {
    let mut paragraphs = text::paragraphs(&shape.text, &shape.text_marks);
    for paragraph in &mut paragraphs {
        paragraph.bullet = bullet(&shape.cells, paragraph.row);
    }
    let mut unsupported_size = false;
    let mut formats = HashMap::new();
    formats.insert(0, run_format(shape, 0, &mut unsupported_size));
    for paragraph in &paragraphs {
        for &(_, row) in &paragraph.characters {
            formats
                .entry(row)
                .or_insert_with(|| run_format(shape, row, &mut unsupported_size));
        }
    }
    if unsupported_size {
        context.warn(format!(
            "Visio {kind} '{}' has unsupported character sizing; 12-point text is used",
            shape.name
        ));
    }
    let scale = context.scale;
    let mut lines = text::wrap(
        &paragraphs,
        available_width,
        &|row| formats.get(&row).map_or(12.0 / 72.0, |format| format.size) / scale,
        &|row| paragraph_format(&shape.cells, row, scale),
    );
    let remaining_lines = MAX_VSDX_TEXT_LINES.saturating_sub(context.text_lines);
    if lines.len() > remaining_lines {
        context.warn(format!(
            "Visio {kind} '{}' text lines were truncated at the page limit of {MAX_VSDX_TEXT_LINES}",
            shape.name
        ));
        lines.truncate(remaining_lines);
    }
    context.text_lines = context.text_lines.saturating_add(lines.len());
    (lines, formats)
}

fn text_runs(line: &text::Line, formats: &HashMap<u32, RunFormat>) -> Vec<TextRun> {
    line.runs
        .iter()
        .filter_map(|(text, row)| {
            let format = formats.get(row).or_else(|| formats.get(&0))?;
            Some(TextRun {
                text: text.clone(),
                font_family: format.family.clone(),
                font_size: format.size * 72.0,
                bold: format.bold,
                italic: format.italic,
                fill: Paint::solid(format.color.clone()),
                ..TextRun::default()
            })
        })
        .collect()
}

const VISIO_FONT_FAMILY: &str = "Arial, 'Hiragino Sans', 'Yu Gothic', sans-serif";

/// The font family, bold and italic of a shape's first character format.
/// `Style` is a bit field: 1 bold, 2 italic.
fn character_style(cells: &HashMap<String, String>) -> (String, bool, bool) {
    let style = cell_number(cells, "Style", 0.0);
    let style = if style.is_finite() && style >= 0.0 {
        style as u32
    } else {
        0
    };
    let family = cells
        .get("Font")
        .map(|font| {
            font.chars()
                .filter(|character| !matches!(character, '\'' | '"' | ';' | '<' | '>' | '\\'))
                .collect::<String>()
        })
        .map(|font| font.trim().to_owned())
        .filter(|font| {
            !font.is_empty()
                && !font.eq_ignore_ascii_case("Themed")
                && font.parse::<f64>().is_err()
                && font.len() <= 64
        })
        .map(|font| format!("'{font}', {VISIO_FONT_FAMILY}"))
        .unwrap_or_else(|| VISIO_FONT_FAMILY.to_owned());
    (family, style & 1 != 0, style & 2 != 0)
}

/// Where a shape's lines of text start, as the top of their stack and the
/// share of a line's size its baseline sits below the line's top, for the
/// text block, its margins and `VerticalAlign`. `content` is the height of
/// the lines. Margins are in paper inches, `scale` to a drawing unit.
fn text_block_top(
    cells: &HashMap<String, String>,
    height: f64,
    content: f64,
    scale: f64,
) -> (f64, f64) {
    let block_height = text_cell(cells, "TxtHeight", height);
    let block_bottom = text_cell(cells, "TxtPinY", height / 2.0)
        - text_cell(cells, "TxtLocPinY", block_height / 2.0);
    let top = block_bottom + block_height - text_cell(cells, "TopMargin", 0.0).max(0.0) / scale;
    let bottom = block_bottom + text_cell(cells, "BottomMargin", 0.0).max(0.0) / scale;
    match cell_number(cells, "VerticalAlign", 1.0) as i32 {
        0 => (top, 0.85),
        2 => (bottom + content, 0.95),
        _ => ((top + bottom) / 2.0 + content / 2.0, 0.95),
    }
}

fn report_geometry_notes(context: &mut RenderContext<'_>, name: &str, notes: GeometryNotes) {
    if !notes.unsupported.is_empty() {
        let rows = notes.unsupported.into_iter().collect::<Vec<_>>().join(", ");
        context.warn(format!(
            "Visio shape '{name}' uses geometry rows that are not drawn: {rows}"
        ));
    }
    for note in notes.approximated {
        context.warn(format!("Visio shape '{name}': {note}"));
    }
    if notes.invalid_rows {
        context.warn(format!(
            "Visio shape '{name}' has geometry rows with missing or out-of-range values; those rows were omitted"
        ));
    }
}

/// Writes the outlines of a shape. Sections that share their fill and line
/// settings become one path; a section without fill (an open line inside a
/// filled shape, say) gets a path of its own.
/// Draws a shape's geometry sections, joining neighbours that are filled and
/// stroked alike into one path. A shadow goes underneath all of them.
fn push_paths(
    context: &mut RenderContext<'_>,
    shape_id: &str,
    paths: &[SectionPath],
    (fill, stroke): (Paint, &Stroke),
    shadow: Option<&Shadow>,
    transform: [f64; 6],
    meta: &SourceMeta,
) {
    let mut runs: Vec<(bool, bool, String)> = Vec::new();
    for path in paths {
        match runs.last_mut() {
            Some((no_fill, no_line, d)) if *no_fill == path.no_fill && *no_line == path.no_line => {
                d.push(' ');
                d.push_str(&path.d);
            }
            _ => runs.push((path.no_fill, path.no_line, path.d.clone())),
        }
    }
    if let Some(shadow) = shadow {
        let shadow_paint = Paint::Solid {
            color: shadow.color.clone(),
            opacity: shadow.opacity,
        };
        let mut shifted = transform;
        shifted[4] += shadow.dx;
        shifted[5] += shadow.dy;
        let mut written = 0usize;
        for (no_fill, no_line, d) in &runs {
            let fill = if *no_fill || matches!(fill, Paint::None) {
                Paint::None
            } else {
                shadow_paint.clone()
            };
            let stroke = if *no_line || matches!(stroke.paint, Paint::None) {
                Stroke::default()
            } else {
                Stroke {
                    paint: shadow_paint.clone(),
                    ..stroke.clone()
                }
            };
            if matches!(fill, Paint::None) && matches!(stroke.paint, Paint::None) {
                continue;
            }
            let id = if written == 0 {
                format!("visio-shadow-{}", safe_id(shape_id))
            } else {
                format!("visio-shadow-{}-{written}", safe_id(shape_id))
            };
            written += 1;
            context.page.nodes.push(Node::Path {
                id,
                d: d.clone(),
                fill_rule: "nonzero".into(),
                fill,
                stroke,
                transform: shifted,
                clip_id: None,
                meta: SourceMeta {
                    kind: "visio-shadow".into(),
                    ..meta.clone()
                },
            });
        }
    }
    let mut written = 0usize;
    for (no_fill, no_line, d) in runs {
        let fill = if no_fill { Paint::None } else { fill.clone() };
        let stroke = if no_line {
            Stroke::default()
        } else {
            stroke.clone()
        };
        if matches!(fill, Paint::None) && matches!(stroke.paint, Paint::None) {
            continue;
        }
        let id = if written == 0 {
            format!("visio-shape-{}", safe_id(shape_id))
        } else {
            format!("visio-shape-{}-{written}", safe_id(shape_id))
        };
        written += 1;
        context.page.nodes.push(Node::Path {
            id,
            d,
            fill_rule: "nonzero".into(),
            fill,
            stroke,
            transform,
            clip_id: None,
            meta: meta.clone(),
        });
    }
}

/// Arrowhead lengths in points for Visio's seven sizes, from very small to colossal.
const ARROW_LENGTHS: [f64; 7] = [4.0, 5.5, 7.0, 9.0, 12.0, 16.0, 22.0];

fn push_arrowheads(
    context: &mut RenderContext<'_>,
    shape: &VisioShape,
    paths: &[SectionPath],
    stroke: &Stroke,
    transform: [f64; 6],
    meta: &SourceMeta,
) {
    if matches!(stroke.paint, Paint::None) {
        return;
    }
    let Paint::Solid { color, .. } = &stroke.paint else {
        return;
    };
    let line_width = stroke.width * 72.0 * context.scale;
    let ends = [
        (
            "BeginArrow",
            "BeginArrowSize",
            paths.first().and_then(|path| path.start),
            true,
        ),
        (
            "EndArrow",
            "EndArrowSize",
            paths.last().and_then(|path| path.end),
            false,
        ),
    ];
    let mut approximated = false;
    for (kind_cell, size_cell, tangent, backwards) in ends {
        let kind = cell_number(&shape.cells, kind_cell, 0.0);
        if kind < 1.0 || !kind.is_finite() {
            continue;
        }
        let Some((point, direction)) = tangent else {
            continue;
        };
        let direction = if backwards {
            (-direction.0, -direction.1)
        } else {
            direction
        };
        let tip = apply(transform, point);
        let ahead = apply(transform, (point.0 + direction.0, point.1 + direction.1));
        let (dx, dy) = (ahead.0 - tip.0, ahead.1 - tip.1);
        let length = dx.hypot(dy);
        if length <= 1e-12 {
            continue;
        }
        let (ux, uy) = (dx / length, dy / length);
        let size = cell_number(&shape.cells, size_cell, 2.0).clamp(0.0, 6.0) as usize;
        let arrow_length = ARROW_LENGTHS[size] + line_width * 1.5;
        let (parts, exact) = arrowhead(kind as i64, tip, (ux, uy), arrow_length);
        approximated |= !exact;
        let end = if backwards { "begin" } else { "end" };
        for (index, (d, fill)) in parts.into_iter().enumerate() {
            context.page.nodes.push(Node::Path {
                id: if index == 0 {
                    format!("visio-arrow-{}-{end}", safe_id(&shape.id))
                } else {
                    format!("visio-arrow-{}-{end}-{index}", safe_id(&shape.id))
                },
                d,
                fill_rule: "nonzero".into(),
                fill: match fill {
                    ArrowFill::Solid => Paint::solid(color.clone()),
                    // Visio draws a hollow head over the line it ends, so
                    // the line does not show through it.
                    ArrowFill::Hollow => Paint::solid("#FFFFFF"),
                    ArrowFill::Lines => Paint::None,
                },
                stroke: Stroke {
                    paint: Paint::solid(color.clone()),
                    width: line_width.max(0.5),
                    line_cap: LineCap::Butt,
                    line_join: LineJoin::Miter,
                    miter_limit: 10.0,
                    ..Stroke::default()
                },
                transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                clip_id: None,
                meta: meta.clone(),
            });
        }
    }
    if approximated {
        context.warn(format!(
            "Visio shape '{}' uses an arrowhead style that is drawn as a filled triangle",
            shape.name
        ));
    }
}

#[derive(Clone, Copy)]
enum ArrowFill {
    /// Filled with the line colour.
    Solid,
    /// Outlined, with the inside covering the line under it.
    Hollow,
    /// Strokes only.
    Lines,
}

/// The outline of Visio line end `kind`, `length` long, with its tip at
/// `tip` and `forward` the unit direction the line runs out of it, as page
/// coordinates. The styles follow Visio's line-end gallery: triangles of
/// three proportions, filled or hollow, with straight, notched or rounded
/// backs; dots, rings and squares centred on the end; a diamond; ticks; and
/// the crow's feet and bars of database diagrams. Returns `false` beside
/// the parts when `kind` has no shape of its own here and a filled triangle
/// stands in for it.
fn arrowhead(
    kind: i64,
    tip: (f64, f64),
    forward: (f64, f64),
    length: f64,
) -> (Vec<(String, ArrowFill)>, bool) {
    // A point `along` back from the tip and `across` to one side of the line.
    let at = |along: f64, across: f64| {
        (
            tip.0 - forward.0 * along - forward.1 * across,
            tip.1 - forward.1 * along + forward.0 * across,
        )
    };
    let path = |points: &[(f64, f64)], close: bool| {
        let mut d = String::new();
        for (index, (x, y)) in points.iter().enumerate() {
            d.push_str(if index == 0 { "M " } else { " L " });
            d.push_str(&format!("{} {}", clean_number(*x), clean_number(*y)));
        }
        if close {
            d.push_str(" Z");
        }
        d
    };
    let circle = |centre: (f64, f64), radius: f64| {
        format!(
            "M {} {} A {r} {r} 0 1 0 {} {} A {r} {r} 0 1 0 {} {} Z",
            clean_number(centre.0 - radius),
            clean_number(centre.1),
            clean_number(centre.0 + radius),
            clean_number(centre.1),
            clean_number(centre.0 - radius),
            clean_number(centre.1),
            r = clean_number(radius)
        )
    };
    let l = length;
    let triangle =
        |long: f64, half: f64| path(&[at(0.0, 0.0), at(long, half), at(long, -half)], true);
    let notched = |depth: f64| {
        path(
            &[
                at(0.0, 0.0),
                at(l, 0.5 * l),
                at(l * (1.0 - depth), 0.0),
                at(l, -0.5 * l),
            ],
            true,
        )
    };
    let crows_foot = || {
        [0.5, 0.0, -0.5]
            .iter()
            .map(|side| path(&[at(l, 0.0), at(0.0, side * l)], false))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let bar = |along: f64| path(&[at(along, 0.5 * l), at(along, -0.5 * l)], false);
    let square = |centre: f64, half: f64| {
        path(
            &[
                at(centre - half, half),
                at(centre + half, half),
                at(centre + half, -half),
                at(centre - half, -half),
            ],
            true,
        )
    };
    use ArrowFill::{Hollow, Lines, Solid};
    let parts = match kind {
        1 => vec![(
            path(&[at(l, 0.4 * l), at(0.0, 0.0), at(l, -0.4 * l)], false),
            Lines,
        )],
        2 => vec![(triangle(0.5 * l, 0.5 * l), Solid)],
        3 | 43..=45 => vec![(triangle(l, 0.45 * l), Solid)],
        4 => vec![(triangle(l, 0.5 * l), Solid)],
        5 => vec![(notched(0.25), Solid)],
        6 => vec![(notched(-0.2), Solid)],
        12 => vec![(triangle(l, 0.4 * l), Solid)],
        13 => vec![(triangle(l, l / 3.0), Solid)],
        14 => vec![(triangle(l, l / 3.0), Hollow)],
        15 => vec![(triangle(0.5 * l, 0.5 * l), Hollow)],
        16 => vec![(triangle(l, 0.5 * l), Hollow)],
        17 => vec![(notched(0.25), Hollow)],
        18 => vec![(notched(-0.2), Hollow)],
        10 | 38 => vec![(circle(tip, 0.35 * l), Solid)],
        42 => vec![(circle(at(0.5 * l, 0.0), 0.5 * l), Solid)],
        11 => vec![(square(0.0, 0.35 * l), Solid)],
        20 => vec![(circle(tip, 0.5 * l), Hollow)],
        31..=34 | 41 => vec![(circle(at(0.5 * l, 0.0), 0.5 * l), Hollow)],
        21 => vec![(square(0.0, 0.5 * l), Hollow)],
        22 => vec![(
            path(
                &[
                    at(0.0, 0.0),
                    at(0.5 * l, 0.25 * l),
                    at(l, 0.0),
                    at(0.5 * l, -0.25 * l),
                ],
                true,
            ),
            Hollow,
        )],
        9 => vec![(
            path(&[at(-0.35 * l, -0.35 * l), at(0.35 * l, 0.35 * l)], false),
            Lines,
        )],
        23 => vec![(
            path(&[at(0.2 * l, -0.4 * l), at(0.6 * l, 0.4 * l)], false),
            Lines,
        )],
        // Database notation: one, one and only one, many, one or many, zero
        // or many, zero or one.
        24 => vec![(bar(0.35 * l), Lines)],
        25 | 26 => vec![(format!("{} {}", bar(0.35 * l), bar(0.7 * l)), Lines)],
        27 => vec![(crows_foot(), Lines)],
        28 => vec![(format!("{} {}", crows_foot(), bar(1.2 * l)), Lines)],
        29 => vec![
            (crows_foot(), Lines),
            (circle(at(1.35 * l, 0.0), 0.3 * l), Hollow),
        ],
        30 => vec![
            (bar(0.35 * l), Lines),
            (circle(at(1.0 * l, 0.0), 0.3 * l), Hollow),
        ],
        _ => return (vec![(triangle(l, 0.4 * l), Solid)], false),
    };
    (parts, true)
}

/// The form a character takes in vertical text, where fonts have one:
/// punctuation and brackets move to the top right of their square or turn
/// with the column.
fn vertical_form(character: char) -> char {
    match character {
        '\u{3001}' => '\u{FE11}',
        '\u{3002}' => '\u{FE12}',
        '\u{FF0C}' => '\u{FE10}',
        '\u{FF1A}' => '\u{FE13}',
        '\u{FF1B}' => '\u{FE14}',
        '\u{FF01}' => '\u{FE15}',
        '\u{FF1F}' => '\u{FE16}',
        '\u{3016}' => '\u{FE17}',
        '\u{3017}' => '\u{FE18}',
        '\u{FF08}' => '\u{FE35}',
        '\u{FF09}' => '\u{FE36}',
        '\u{FF5B}' => '\u{FE37}',
        '\u{FF5D}' => '\u{FE38}',
        '\u{3014}' => '\u{FE39}',
        '\u{3015}' => '\u{FE3A}',
        '\u{3010}' => '\u{FE3B}',
        '\u{3011}' => '\u{FE3C}',
        '\u{300A}' => '\u{FE3D}',
        '\u{300B}' => '\u{FE3E}',
        '\u{3008}' => '\u{FE3F}',
        '\u{3009}' => '\u{FE40}',
        '\u{300C}' => '\u{FE41}',
        '\u{300D}' => '\u{FE42}',
        '\u{300E}' => '\u{FE43}',
        '\u{300F}' => '\u{FE44}',
        other => other,
    }
}

/// Small kana, which sit toward the top right of their square in vertical
/// text.
fn small_kana(character: char) -> bool {
    "ぁぃぅぇぉっゃゅょゎゕゖァィゥェォッャュョヮヵヶㇰㇱㇲㇳㇴㇵㇶㇷㇸㇹㇺㇻㇼㇽㇾㇿ"
        .contains(character)
}

/// Characters that stand upright in vertical text: CJK ideographs, kana,
/// Hangul, full-width forms and CJK punctuation. Other characters are
/// turned to read downward with their neighbours, and so are the long
/// vowel mark, wave dash and ellipses, which run along the column.
fn upright_in_vertical_text(character: char) -> bool {
    if matches!(
        character,
        '\u{30FC}'
            | '\u{301C}'
            | '\u{FF5E}'
            | '\u{2026}'
            | '\u{2025}'
            | '\u{2014}'
            | '\u{2015}'
            | '\u{FF0D}'
    ) {
        return false;
    }
    matches!(character as u32,
        0x1100..=0x11FF
        | 0x2E80..=0x303F
        | 0x3040..=0x30FF
        | 0x3100..=0x31FF
        | 0x3200..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA960..=0xA97F
        | 0xAC00..=0xD7FF
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFFEF
        | 0x20000..=0x3FFFF)
}

/// Text of `TextDirection` 1, as East Asian drawings set it: columns read
/// top to bottom and follow each other from right to left. CJK characters
/// stand upright, one after another; runs of other characters are turned a
/// quarter turn to read downward. `VerticalAlign` places the columns across
/// the block (top is the right edge) and each paragraph's `HorzAlign`
/// places its text along the column (left is the top).
fn render_vertical_text(
    context: &mut RenderContext<'_>,
    shape: &VisioShape,
    transform: [f64; 6],
    angle: f64,
    width: f64,
    height: f64,
    meta: &SourceMeta,
) {
    let cells = &shape.cells;
    let block_width = text_cell(cells, "TxtWidth", width).clamp(0.0, MAX_COORD_IN);
    let block_height = text_cell(cells, "TxtHeight", height).clamp(0.0, MAX_COORD_IN);
    let block_left = text_cell(cells, "TxtPinX", width / 2.0)
        - text_cell(cells, "TxtLocPinX", block_width / 2.0);
    let block_bottom = text_cell(cells, "TxtPinY", height / 2.0)
        - text_cell(cells, "TxtLocPinY", block_height / 2.0);
    let margin = |name: &str, fallback: f64| {
        context
            .paper(text_cell(cells, name, fallback))
            .clamp(0.0, block_width.max(block_height))
    };
    let (left, right) = (margin("LeftMargin", 0.1), margin("RightMargin", 0.1));
    let (top, bottom) = (margin("TopMargin", 0.1), margin("BottomMargin", 0.1));
    let column_top = block_bottom + block_height - top;
    let column_bottom = block_bottom + bottom;
    let column_length = (column_top - column_bottom).clamp(0.05, MAX_COORD_IN);
    let (columns, formats) = layout_text(context, shape, column_length, "shape");
    let across = text::block_height(&columns);
    let (right_edge, left_edge) = (block_left + block_width - right, block_left + left);
    let mut cursor = match cell_number(cells, "VerticalAlign", 1.0) as i32 {
        0 => right_edge,
        2 => left_edge + across,
        _ => (left_edge + right_edge) / 2.0 + across / 2.0,
    };
    let size_of = |row: &u32| context.paper(formats.get(row).map_or(12.0 / 72.0, |f| f.size));
    let mut placed = Vec::new();
    for column in columns {
        cursor -= column.before;
        let centre = cursor - column.advance / 2.0;
        cursor -= column.advance + column.after;
        let length: f64 = column
            .runs
            .iter()
            .map(|(text, row)| {
                let size = size_of(row);
                text.chars()
                    .map(|character| text_advance_factor(character) * size)
                    .sum::<f64>()
            })
            .sum();
        let align = paragraph_cell(cells, column.paragraph, "HorzAlign")
            .and_then(|value| value.parse::<f64>().ok())
            .map_or(1, |value| value as i32);
        let mut y = match align {
            0 => column_top - column.left,
            2 => column_bottom + column.right + length,
            _ => (column_top - column.left + column_bottom + column.right) / 2.0 + length / 2.0,
        };
        let line = |text: String, row: u32, size: f64| text::Line {
            runs: vec![(text, row)],
            paragraph: column.paragraph,
            size,
            left: 0.0,
            right: 0.0,
            before: 0.0,
            advance: 0.0,
            after: 0.0,
            bullet: None,
        };
        for (text, row) in &column.runs {
            let size = size_of(row);
            let mut sideways = String::new();
            let mut sideways_start = y;
            let flush = |sideways: &mut String, start: f64, placed: &mut Vec<PlacedLine>| {
                if !sideways.trim().is_empty() {
                    placed.push(PlacedLine {
                        line: line(std::mem::take(sideways), *row, size),
                        anchor: TextAnchor::Start,
                        x: centre - 0.3 * size,
                        y: start,
                        sideways: true,
                    });
                }
                sideways.clear();
            };
            for character in text.chars() {
                let advance = text_advance_factor(character) * size;
                if upright_in_vertical_text(character) {
                    flush(&mut sideways, sideways_start, &mut placed);
                    let nudge = if small_kana(character) {
                        0.1 * size
                    } else {
                        0.0
                    };
                    placed.push(PlacedLine::new(
                        line(vertical_form(character).to_string(), *row, size),
                        TextAnchor::Middle,
                        centre + nudge,
                        y - advance / 2.0 - 0.35 * size + nudge,
                    ));
                    y -= advance;
                    sideways_start = y;
                } else {
                    if sideways.is_empty() {
                        sideways_start = y;
                    }
                    sideways.push(character);
                    y -= advance;
                }
            }
            flush(&mut sideways, sideways_start, &mut placed);
        }
    }
    let pin = (
        text_cell(cells, "TxtPinX", width / 2.0),
        text_cell(cells, "TxtPinY", height / 2.0),
    );
    push_text_block(
        context,
        shape,
        placed,
        &formats,
        TextFrame {
            transform,
            angle,
            pin,
        },
        meta,
    );
}

fn render_shape_text(
    context: &mut RenderContext<'_>,
    shape: &VisioShape,
    transform: [f64; 6],
    angle: f64,
    width: f64,
    height: f64,
    meta: &SourceMeta,
) {
    if cell_number(&shape.cells, "TextDirection", 0.0) == 1.0 {
        render_vertical_text(context, shape, transform, angle, width, height, meta);
        return;
    }
    let block_width = text_cell(&shape.cells, "TxtWidth", width).clamp(0.0, MAX_COORD_IN);
    let block_left = text_cell(&shape.cells, "TxtPinX", width / 2.0)
        - text_cell(&shape.cells, "TxtLocPinX", block_width / 2.0);
    let left_margin = context
        .paper(text_cell(&shape.cells, "LeftMargin", 0.1))
        .clamp(0.0, block_width);
    let right_margin = context
        .paper(text_cell(&shape.cells, "RightMargin", 0.1))
        .clamp(0.0, block_width);
    let available_width = (block_width - left_margin - right_margin).clamp(0.05, MAX_COORD_IN);
    let (lines, formats) = layout_text(context, shape, available_width, "shape");
    let (top, ascent) = text_block_top(
        &shape.cells,
        height,
        text::block_height(&lines),
        context.scale,
    );
    let baselines = text::baselines(&lines, top, ascent);
    let placed = lines
        .into_iter()
        .zip(baselines)
        .flat_map(|(line, local_y)| {
            let align = if line.paragraph == 0 {
                shape.cells.get("HorzAlign")
            } else {
                shape
                    .cells
                    .get(&format!("{PARAGRAPH_PREFIX}{}.HorzAlign", line.paragraph))
                    .or_else(|| shape.cells.get("HorzAlign"))
            };
            let anchor = match align.and_then(|value| value.parse::<f64>().ok()) {
                Some(value) if value as i32 == 0 => TextAnchor::Start,
                Some(value) if value as i32 == 2 => TextAnchor::End,
                _ => TextAnchor::Middle,
            };
            let local_x = match anchor {
                TextAnchor::Start => block_left + left_margin + line.left,
                TextAnchor::Middle => {
                    block_left
                        + (block_width + left_margin - right_margin + line.left - line.right) / 2.0
                }
                TextAnchor::End => block_left + block_width - right_margin - line.right,
            };
            let (line, bullet) = split_bullet(line, anchor);
            let bullet = bullet.map(|bullet| {
                let x = block_left + left_margin + bullet.left;
                PlacedLine::new(bullet, TextAnchor::Start, x, local_y)
            });
            bullet
                .into_iter()
                .chain([PlacedLine::new(line, anchor, local_x, local_y)])
        })
        .collect();
    let pin = (
        text_cell(&shape.cells, "TxtPinX", width / 2.0),
        text_cell(&shape.cells, "TxtPinY", height / 2.0),
    );
    push_text_block(
        context,
        shape,
        placed,
        &formats,
        TextFrame {
            transform,
            angle,
            pin,
        },
        meta,
    );
}

fn local_transform_from_cells(
    cells: &HashMap<String, String>,
    width: f64,
    height: f64,
) -> Option<[f64; 6]> {
    local_transform(
        (
            cell_number(cells, "PinX", 0.0),
            cell_number(cells, "PinY", 0.0),
        ),
        (
            cell_number(cells, "LocPinX", width / 2.0),
            cell_number(cells, "LocPinY", height / 2.0),
        ),
        cell_number(cells, "Angle", 0.0),
        (
            cell_number(cells, "FlipX", 0.0) != 0.0,
            cell_number(cells, "FlipY", 0.0) != 0.0,
        ),
    )
}

/// Maps a shape's local coordinates into its parent's: the local pin moves to
/// the pin, after the flips and the counterclockwise rotation. Both systems
/// have Y pointing up.
fn local_transform(
    pin: (f64, f64),
    loc_pin: (f64, f64),
    angle: f64,
    flips: (bool, bool),
) -> Option<[f64; 6]> {
    let (pin_x, pin_y) = pin;
    let (loc_x, loc_y) = loc_pin;
    let (flip_x, flip_y) = flips;
    if [pin_x, pin_y, loc_x, loc_y, angle]
        .iter()
        .any(|value| !value.is_finite() || value.abs() > MAX_COORD_IN)
    {
        return None;
    }
    let (sin, cos) = angle.sin_cos();
    let mirror_x = if flip_x { -1.0 } else { 1.0 };
    let mirror_y = if flip_y { -1.0 } else { 1.0 };
    Some([
        cos * mirror_x,
        sin * mirror_x,
        -sin * mirror_y,
        cos * mirror_y,
        pin_x - cos * mirror_x * loc_x + sin * mirror_y * loc_y,
        pin_y - sin * mirror_x * loc_x - cos * mirror_y * loc_y,
    ])
}

#[cfg(test)]
fn shape_transform(
    page_height: f64,
    pin: (f64, f64),
    loc_pin: (f64, f64),
    angle: f64,
    flips: (bool, bool),
) -> Option<[f64; 6]> {
    if !page_height.is_finite() || page_height.abs() > MAX_COORD_IN {
        return None;
    }
    Some(compose(
        [72.0, 0.0, 0.0, -72.0, 0.0, 72.0 * page_height],
        local_transform(pin, loc_pin, angle, flips)?,
    ))
}

/// `outer ∘ inner`, in SVG matrix order `[a b c d e f]`.
fn compose(outer: [f64; 6], inner: [f64; 6]) -> [f64; 6] {
    let [a, b, c, d, e, f] = outer;
    let [ia, ib, ic, id, ie, if_] = inner;
    [
        a * ia + c * ib,
        b * ia + d * ib,
        a * ic + c * id,
        b * ic + d * id,
        a * ie + c * if_ + e,
        b * ie + d * if_ + f,
    ]
}

fn apply(matrix: [f64; 6], (x, y): (f64, f64)) -> (f64, f64) {
    let [a, b, c, d, e, f] = matrix;
    (a * x + c * y + e, b * x + d * y + f)
}

fn one_dimensional_path(cells: &HashMap<String, String>) -> Option<String> {
    let (begin_x, begin_y, end_x, end_y) = line_endpoints(cells)?;
    Some(format!(
        "M {} {} L {} {}",
        clean_number(begin_x),
        clean_number(begin_y),
        clean_number(end_x),
        clean_number(end_y)
    ))
}

/// Places a line of text at `(x, y)` in a shape's coordinates, turned by
/// `angle`. The text itself is in page points, not inches: renderers lay
/// out each run at its font size before the transform scales it, and runs
/// after the first drift when that size is a fraction of a unit.
fn shape_text_transform(path_transform: [f64; 6], angle: f64, x: f64, y: f64) -> [f64; 6] {
    let (sin, cos) = angle.sin_cos();
    let [a, b, c, d, e, f] = path_transform;
    [cos, -sin, sin, cos, e + a * x + c * y, f + b * x + d * y]
}

fn line_endpoints(cells: &HashMap<String, String>) -> Option<(f64, f64, f64, f64)> {
    let parse = |name: &str| {
        cells
            .get(name)
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && value.abs() <= MAX_COORD_IN)
    };
    Some((
        parse("BeginX")?,
        parse("BeginY")?,
        parse("EndX")?,
        parse("EndY")?,
    ))
}

fn fallback_shape_path(name: &str, width: f64, height: f64) -> Option<String> {
    if !width.is_finite()
        || !height.is_finite()
        || width <= 0.0
        || height <= 0.0
        || width > MAX_COORD_IN
        || height > MAX_COORD_IN
    {
        return None;
    }
    let w = clean_number(width);
    let h = clean_number(height);
    let normalized = name.to_ascii_lowercase();
    if normalized.contains("decision") || normalized.contains("diamond") {
        Some(format!(
            "M {} 0 L {w} {} L {} {h} L 0 {} Z",
            width / 2.0,
            height / 2.0,
            width / 2.0,
            height / 2.0
        ))
    } else if normalized.contains("ellipse")
        || normalized.contains("terminator")
        || normalized.contains("start/end")
    {
        let rx = width / 2.0;
        let ry = height / 2.0;
        let k = 0.5522847498307936;
        let kx = rx * k;
        let ky = ry * k;
        Some(format!(
            "M {} 0 C {} 0 {w} {} {w} {} C {w} {} {} {h} {} {h} C {} {h} 0 {} 0 {} C 0 {} {} 0 {} 0 Z",
            clean_number(rx),
            clean_number(rx + kx),
            clean_number(ry - ky),
            clean_number(ry),
            clean_number(ry + ky),
            clean_number(rx + kx),
            clean_number(rx),
            clean_number(rx - kx),
            clean_number(ry + ky),
            clean_number(ry),
            clean_number(ry - ky),
            clean_number(rx - kx),
            clean_number(rx)
        ))
    } else {
        Some(format!("M 0 0 L {w} 0 L {w} {h} L 0 {h} Z"))
    }
}

/// A shape's fill: its gradient when `FillGradientEnabled` is set, the
/// legacy gradient of `FillPattern` 25–40, otherwise the foreground color.
/// Hatch patterns 2–24 need a pattern definition on the page and are made
/// by [`hatch_fill`]. `width` and `height` are the shape's size in inches
/// and `page_angle` its rotation on the page, for gradients that keep their
/// direction when the shape turns.
fn fill_paint(cells: &HashMap<String, String>, width: f64, height: f64, page_angle: f64) -> Paint {
    let pattern = cell_number(cells, "FillPattern", 1.0);
    if pattern == 0.0 {
        return Paint::None;
    }
    let foreground = cells
        .get("FillForegnd")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#f3f4f6".into());
    let foreground_opacity = opacity(cells, "FillForegndTrans");
    let solid = Paint::Solid {
        color: foreground.clone(),
        opacity: foreground_opacity,
    };
    let sized = width.is_finite() && height.is_finite() && width.max(height) > 0.0;
    if !sized {
        return solid;
    }
    if cell_number(cells, "FillGradientEnabled", 0.0) != 0.0 {
        let stops = gradient_stops(cells);
        if stops.len() < 2 {
            return solid;
        }
        let direction = cell_number(cells, "FillGradientDir", 0.0);
        if direction == 0.0 {
            // The angle runs clockwise from left-to-right on the page, as in
            // Office: 90° goes from the top down. Local coordinates point up.
            let mut angle = cell_number(cells, "FillGradientAngle", std::f64::consts::FRAC_PI_2);
            if cell_number(cells, "RotateGradientWithShape", 1.0) == 0.0 {
                angle += page_angle;
            }
            return linear_across(width, height, (angle.cos(), -angle.sin()), stops);
        }
        // Radial gradients start at a corner, an edge's middle or the centre.
        // Rectangular and path gradients have no SVG counterpart and are drawn
        // as radial ones from the same point.
        let (w, h) = (width, height);
        let centre = match direction as i32 {
            1 | 8 => (w, 0.0),
            2 | 9 => (0.0, 0.0),
            4 => (w / 2.0, 0.0),
            5 => (w / 2.0, h),
            6 | 11 => (w, h),
            7 | 12 => (0.0, h),
            _ => (w / 2.0, h / 2.0),
        };
        return radial_from(width, height, centre, stops);
    }
    if !(25.0..41.0).contains(&pattern) {
        return solid;
    }
    // Visio 2003–2010 gradients run between the background and foreground
    // colors, as LibreOffice reads them.
    let background = cells
        .get("FillBkgnd")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#ffffff".into());
    let background_opacity = opacity(cells, "FillBkgndTrans");
    let stop = |offset: f64, foreground_stop: bool| GradientStop {
        offset,
        color: if foreground_stop {
            foreground.clone()
        } else {
            background.clone()
        },
        opacity: if foreground_stop {
            foreground_opacity
        } else {
            background_opacity
        },
    };
    let to_foreground = vec![stop(0.0, false), stop(1.0, true)];
    let from_foreground = vec![stop(0.0, true), stop(1.0, false)];
    let axial = vec![stop(0.0, true), stop(0.5, false), stop(1.0, true)];
    let diagonal = std::f64::consts::FRAC_1_SQRT_2;
    // Directions from the background toward the foreground, in the shape's
    // coordinates (y up).
    let (w, h) = (width, height);
    match pattern as i32 {
        25 => linear_across(w, h, (-1.0, 0.0), to_foreground),
        26 => linear_across(w, h, (1.0, 0.0), axial),
        27 => linear_across(w, h, (1.0, 0.0), to_foreground),
        28 => linear_across(w, h, (0.0, 1.0), to_foreground),
        29 => linear_across(w, h, (0.0, 1.0), axial),
        30 => linear_across(w, h, (0.0, -1.0), to_foreground),
        31 => linear_across(w, h, (-diagonal, diagonal), to_foreground),
        32 => linear_across(w, h, (diagonal, diagonal), to_foreground),
        33 => linear_across(w, h, (-diagonal, -diagonal), to_foreground),
        34 => linear_across(w, h, (diagonal, -diagonal), to_foreground),
        36 => radial_from(w, h, (0.0, h), from_foreground),
        37 => radial_from(w, h, (w, h), from_foreground),
        38 => radial_from(w, h, (0.0, 0.0), from_foreground),
        39 => radial_from(w, h, (w, 0.0), from_foreground),
        // 35 is rectangular from the centre, drawn as radial; 40 is radial.
        _ => radial_from(w, h, (w / 2.0, h / 2.0), from_foreground),
    }
}

/// A linear gradient across a `width` × `height` box along the unit vector
/// `(dx, dy)`, with the first stop at the box's first corner in that
/// direction and the last at the opposite one.
fn linear_across(width: f64, height: f64, (dx, dy): (f64, f64), stops: Vec<GradientStop>) -> Paint {
    let half = (width * dx.abs() + height * dy.abs()) / 2.0;
    let (cx, cy) = (width / 2.0, height / 2.0);
    Paint::LinearGradient(Box::new(LinearGradient {
        x1: cx - dx * half,
        y1: cy - dy * half,
        x2: cx + dx * half,
        y2: cy + dy * half,
        stops,
    }))
}

/// A radial gradient from `centre` that reaches the box's farthest corner.
fn radial_from(width: f64, height: f64, (cx, cy): (f64, f64), stops: Vec<GradientStop>) -> Paint {
    let radius = [(0.0, 0.0), (width, 0.0), (0.0, height), (width, height)]
        .iter()
        .map(|(x, y)| (x - cx).hypot(y - cy))
        .fold(0.0, f64::max);
    Paint::RadialGradient(Box::new(RadialGradient {
        fx: cx,
        fy: cy,
        fr: 0.0,
        cx,
        cy,
        radius,
        transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        stops,
    }))
}

/// How LibreOffice draws Visio's hatch patterns 2–24: lines in one, two or
/// three directions, turned by an angle in degrees, this far apart in inches.
const HATCHES: [(u8, f64, f64); 23] = [
    (1, 45.0, 0.1),
    (2, 0.0, 0.1),
    (2, 45.0, 0.1),
    (1, 315.0, 0.1),
    (1, 0.0, 0.1),
    (1, 90.0, 0.1),
    (3, 0.0, 0.05),
    (3, 0.0, 0.05),
    (3, 0.0, 0.05),
    (3, 0.0, 0.05),
    (3, 0.0, 0.05),
    (1, 0.0, 0.05),
    (1, 90.0, 0.05),
    (1, 315.0, 0.05),
    (1, 45.0, 0.05),
    (3, 0.0, 0.05),
    (3, 0.0, 0.05),
    (1, 0.0, 0.05),
    (1, 90.0, 0.05),
    (1, 315.0, 0.05),
    (1, 45.0, 0.05),
    (2, 0.0, 0.05),
    (3, 0.0, 0.05),
];

/// The hatch of `FillPattern` 2–24 as a tiling pattern on the page: lines
/// in the foreground color over the background color, unless the background
/// is fully transparent. Shapes with the same hatch share one pattern.
fn hatch_fill(context: &mut RenderContext<'_>, cells: &HashMap<String, String>) -> Option<Paint> {
    let pattern = cell_number(cells, "FillPattern", 1.0);
    if cell_number(cells, "FillGradientEnabled", 0.0) != 0.0 || !(2.0..25.0).contains(&pattern) {
        return None;
    }
    let (directions, rotation, distance) = HATCHES[pattern as usize - 2];
    let foreground = cells
        .get("FillForegnd")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#000000".into());
    let background = cells
        .get("FillBkgnd")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#ffffff".into());
    let foreground_opacity = opacity(cells, "FillForegndTrans");
    let background_opacity = opacity(cells, "FillBkgndTrans");
    let solid_background = background_opacity > 0.0;
    let fill_opacity = if solid_background {
        foreground_opacity.min(background_opacity)
    } else {
        foreground_opacity
    };
    let key = format!("{pattern}|{foreground}|{background}|{solid_background}");
    if let Some(id) = context.patterns.get(&key) {
        return Some(Paint::PatternRef {
            id: id.clone(),
            opacity: fill_opacity,
        });
    }
    if context.patterns.len() >= MAX_VSDX_PATTERNS {
        return None;
    }
    let id = format!(
        "visio-pattern-{}-{}",
        context.page.number,
        context.patterns.len() + 1
    );
    let d = context.paper(distance);
    let mut nodes = Vec::new();
    let path = |id: String, d: String, fill: Paint, stroke: Stroke| Node::Path {
        id,
        d,
        fill_rule: "nonzero".into(),
        fill,
        stroke,
        transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        clip_id: None,
        meta: SourceMeta::default(),
    };
    if solid_background {
        nodes.push(path(
            format!("{id}-background"),
            format!("M 0 0 L {d} 0 L {d} {d} L 0 {d} Z"),
            Paint::solid(background),
            Stroke::default(),
        ));
    }
    let half = d / 2.0;
    let mut lines = format!("M 0 {half} L {d} {half}");
    if directions >= 2 {
        lines.push_str(&format!(" M {half} 0 L {half} {d}"));
    }
    if directions >= 3 {
        lines.push_str(&format!(" M 0 0 L {d} {d}"));
    }
    nodes.push(path(
        format!("{id}-lines"),
        lines,
        Paint::None,
        Stroke {
            paint: Paint::solid(foreground),
            width: context.paper(0.75 / 72.0),
            line_cap: LineCap::Square,
            ..Stroke::default()
        },
    ));
    let (sin, cos) = rotation.to_radians().sin_cos();
    context.page.patterns.push(TilingPatternDefinition {
        id: id.clone(),
        x: 0.0,
        y: 0.0,
        width: d,
        height: d,
        transform: [cos, sin, -sin, cos, 0.0, 0.0],
        nodes,
    });
    context.patterns.insert(key, id.clone());
    Some(Paint::PatternRef {
        id,
        opacity: fill_opacity,
    })
}

/// Distinct hatch patterns defined on one page.
const MAX_VSDX_PATTERNS: usize = 4_096;

/// Prefix of the cells of `FillGradient` rows, which are kept with the
/// shape's other cells (`FillGradient.0.GradientStopColor`) so that masters
/// and styles supply them row by row.
const GRADIENT_PREFIX: &str = "FillGradient.";
const MAX_GRADIENT_STOPS: usize = 10;

fn gradient_stops(cells: &HashMap<String, String>) -> Vec<GradientStop> {
    let mut rows: BTreeMap<(u64, &str), HashMap<&str, &str>> = BTreeMap::new();
    for (name, value) in cells {
        let Some(rest) = name.strip_prefix(GRADIENT_PREFIX) else {
            continue;
        };
        let Some((ix, cell)) = rest.split_once('.') else {
            continue;
        };
        let order = ix.parse::<u64>().unwrap_or(u64::MAX);
        rows.entry((order, ix))
            .or_default()
            .insert(cell, value.as_str());
    }
    let mut stops: Vec<GradientStop> = rows
        .values()
        .filter(|row| row.get("Del") != Some(&"1"))
        .take(MAX_GRADIENT_STOPS)
        .filter_map(|row| {
            let color = parse_visio_color(row.get("GradientStopColor")?)?;
            let offset = fraction(row.get("GradientStopPosition").copied().unwrap_or("0"))?;
            let transparency = fraction(row.get("GradientStopColorTrans").copied().unwrap_or("0"))?;
            Some(GradientStop {
                offset: offset.clamp(0.0, 1.0),
                color,
                opacity: (1.0 - transparency).clamp(0.0, 1.0),
            })
        })
        .collect();
    stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    stops
}

/// A number written as a fraction (0.4) or a percentage (40%).
fn fraction(value: &str) -> Option<f64> {
    let value = value.trim();
    let number = match value.strip_suffix('%') {
        Some(percent) => percent.trim().parse::<f64>().ok()? / 100.0,
        None => value.parse::<f64>().ok()?,
    };
    number.is_finite().then_some(number)
}

/// Visio's page default shadow offset, in inches to the right and up.
const DEFAULT_SHADOW_OFFSET: (f64, f64) = (0.125, -0.125);

/// A shape's drop shadow: its geometry again, in one color, moved by an
/// offset given in page points.
struct Shadow {
    color: String,
    opacity: f64,
    dx: f64,
    dy: f64,
    /// `ShapeShdwBlur` in points; a blurred shadow is drawn with a filter.
    blur: f64,
}

impl Shadow {
    fn outer(&self) -> OuterShadow {
        OuterShadow {
            color: self.color.clone(),
            opacity: self.opacity,
            blur_radius: self.blur,
            distance: self.dx.hypot(self.dy),
            direction_degrees: self.dy.atan2(self.dx).to_degrees(),
        }
    }
}

/// The glow of `GlowSize`, in points, around the shape's outline.
fn shape_glow(cells: &HashMap<String, String>) -> Option<GlowEffect> {
    let radius = cell_number(cells, "GlowSize", 0.0) * 72.0;
    if !(radius.is_finite() && radius > 0.0) {
        return None;
    }
    let color = cells
        .get("GlowColor")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#ffffff".into());
    Some(GlowEffect {
        color,
        opacity: opacity(cells, "GlowColorTrans"),
        radius: radius.min(512.0),
    })
}

/// The shadow set by `ShdwPattern`. Shadow types 0 (the page's default)
/// take the page's offset; simple and oblique shadows take the shape's own.
/// Pattern and oblique shadows are drawn as simple solid ones.
fn shape_shadow(cells: &HashMap<String, String>, page_offset: (f64, f64)) -> Option<Shadow> {
    let pattern = cell_number(cells, "ShdwPattern", 0.0);
    if pattern < 1.0 {
        return None;
    }
    let color = cells
        .get("ShdwForegnd")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#000000".into());
    let (x, y) = if cell_number(cells, "ShapeShdwType", 0.0) == 0.0 {
        page_offset
    } else {
        (
            cell_number(cells, "ShapeShdwOffsetX", DEFAULT_SHADOW_OFFSET.0),
            cell_number(cells, "ShapeShdwOffsetY", DEFAULT_SHADOW_OFFSET.1),
        )
    };
    let (dx, dy) = (x * 72.0, -y * 72.0);
    if !(dx.is_finite() && dy.is_finite()) || dx.abs().max(dy.abs()) > 72.0 * 1000.0 {
        return None;
    }
    let blur = cell_number(cells, "ShapeShdwBlur", 0.0) * 72.0;
    Some(Shadow {
        color,
        opacity: opacity(cells, "ShdwForegndTrans"),
        dx,
        dy,
        blur: if blur.is_finite() {
            blur.clamp(0.0, 512.0)
        } else {
            0.0
        },
    })
}

/// `1 - transparency`, from a cell such as `FillForegndTrans` written as a
/// fraction (0.4) or a percentage (40%).
fn opacity(cells: &HashMap<String, String>, name: &str) -> f64 {
    let Some(value) = cells.get(name) else {
        return 1.0;
    };
    let value = value.trim();
    let transparency = match value.strip_suffix('%') {
        Some(percent) => percent.trim().parse::<f64>().map(|value| value / 100.0),
        None => value.parse::<f64>(),
    };
    match transparency {
        Ok(value) if value.is_finite() => (1.0 - value).clamp(0.0, 1.0),
        _ => 1.0,
    }
}

/// Dash patterns for Visio's line patterns, in multiples of the line width.
fn line_dashes(pattern: f64, width: f64) -> Vec<f64> {
    let unit = width.max(0.75 / 72.0);
    let pattern: &[f64] = match pattern as i32 {
        2 => &[4.0, 3.0],
        3 => &[1.0, 2.0],
        4 => &[4.0, 2.0, 1.0, 2.0],
        5 => &[4.0, 2.0, 1.0, 2.0, 1.0, 2.0],
        6 => &[4.0, 2.0, 4.0, 2.0, 1.0, 2.0],
        7 => &[8.0, 3.0],
        8 => &[8.0, 2.0, 3.0, 2.0],
        9 => &[6.0, 3.0],
        10 => &[1.0, 1.0],
        11..=23 => &[4.0, 3.0],
        _ => &[],
    };
    pattern.iter().map(|value| value * unit).collect()
}

/// The line of a shape. `LineWeight` is in paper inches; the stroke is in
/// drawing units, `scale` paper inches each.
fn line_stroke(cells: &HashMap<String, String>, scale: f64) -> Stroke {
    if cell_number(cells, "LinePattern", 1.0) == 0.0 {
        return Stroke::default();
    }
    let color = cells
        .get("LineColor")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#334155".into());
    let width = cell_number(cells, "LineWeight", 0.01);
    let width = if width.is_finite() && (0.0..=1.0).contains(&width) {
        width
    } else {
        0.01
    } / scale;
    Stroke {
        paint: Paint::Solid {
            color,
            opacity: opacity(cells, "LineColorTrans"),
        },
        width,
        // Visio's LineCap: 0 round (the default), 1 square, 2 extended.
        line_cap: match cell_number(cells, "LineCap", 0.0) as i32 {
            1 => LineCap::Butt,
            2 => LineCap::Square,
            _ => LineCap::Round,
        },
        line_join: LineJoin::Round,
        miter_limit: 4.0,
        dash_array: line_dashes(cell_number(cells, "LinePattern", 1.0), width),
        ..Stroke::default()
    }
}

/// Visio's built-in colors 0–23, which a color cell may name by index.
const STANDARD_COLORS: [&str; 24] = [
    "#000000", "#FFFFFF", "#FF0000", "#00FF00", "#0000FF", "#FFFF00", "#FF00FF", "#00FFFF",
    "#800000", "#008000", "#000080", "#808000", "#800080", "#008080", "#C0C0C0", "#E6E6E6",
    "#CDCDCD", "#B3B3B3", "#9A9A9A", "#808080", "#666666", "#4D4D4D", "#333333", "#1A1A1A",
];

fn parse_visio_color(value: &str) -> Option<String> {
    let value = value.trim();
    if let Ok(index) = value.parse::<usize>() {
        return STANDARD_COLORS.get(index).map(|color| (*color).to_owned());
    }
    if value.starts_with('#') {
        let color = value.trim_start_matches('#');
        if color.len() == 6 && color.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Some(format!("#{}", color.to_ascii_uppercase()));
        }
    }
    let inside = value
        .strip_prefix("RGB(")
        .or_else(|| value.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let values = inside
        .split(',')
        .map(|value| value.trim().parse::<u8>().ok())
        .collect::<Option<Vec<_>>>()?;
    if values.len() != 3 {
        return None;
    }
    Some(format!(
        "#{:02X}{:02X}{:02X}",
        values[0], values[1], values[2]
    ))
}

/// A cell that places or sizes a text block (`TxtPinX`, `TxtWidth`, a
/// margin), within the coordinate bound geometry is held to: a text pin
/// far outside every page would put the text where no number can say.
fn text_cell(cells: &HashMap<String, String>, name: &str, fallback: f64) -> f64 {
    let value = cell_number(cells, name, fallback);
    if value.abs() <= MAX_COORD_IN {
        value
    } else {
        fallback.clamp(-MAX_COORD_IN, MAX_COORD_IN)
    }
}

fn cell_number(cells: &HashMap<String, String>, name: &str, fallback: f64) -> f64 {
    cells
        .get(name)
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .unwrap_or(fallback)
}

fn clean_number(value: f64) -> String {
    let value = if value.abs() < 1e-12 { 0.0 } else { value };
    format!("{value:.6}")
}

fn safe_id(value: &str) -> String {
    if value.is_empty() {
        "unnamed".into()
    } else {
        value
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                    character
                } else {
                    '_'
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        fallback_shape_path, one_dimensional_path, parse_page, parse_page_refs, render_page,
        shape_transform,
    };

    #[test]
    fn parses_page_dimensions_geometry_styles_and_text() {
        let xml = br##"<PageContents xmlns="urn:visio"><PageSheet><Cell N="PageWidth" V="5"/><Cell N="PageHeight" V="4"/></PageSheet><Shapes><Shape ID="1" NameU="Process" Type="Shape"><Cell N="PinX" V="2.5"/><Cell N="PinY" V="2"/><Cell N="Width" V="2"/><Cell N="Height" V="1"/><Section N="Geometry"><Row T="RelMoveTo"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row><Row T="RelLineTo"><Cell N="X" V="1"/><Cell N="Y" V="0"/></Row><Row T="RelLineTo"><Cell N="X" V="1"/><Cell N="Y" V="1"/></Row></Section><Text>R&amp;D</Text><Section N="Character"><Row IX="0"><Cell N="Color" V="#112233"/><Cell N="Size" V="0.166667"/></Row></Section></Shape></Shapes></PageContents>"##;
        let parsed = parse_page(xml, 1_000, "visio/pages/page1.xml").unwrap();
        assert_eq!((parsed.width_in, parsed.height_in), (5.0, 4.0));
        assert_eq!(parsed.shapes.len(), 1);
        assert_eq!(parsed.shapes[0].text, "R&D");
        assert_eq!(parsed.shapes[0].geometry.len(), 1);
        assert_eq!(parsed.shapes[0].geometry[0].rows.len(), 3);
        let page = render_page(parsed, 1, "Main", "0");
        assert_eq!(page.nodes.len(), 2);
        assert_eq!(page.width, 360.0);
        assert_eq!(page.height, 288.0);
        match &page.nodes[1] {
            crate::ir::Node::Text {
                transform, runs, ..
            } => {
                assert_eq!(transform[3], 1.0);
                assert!((runs[0].font_size - 12.0).abs() < 1e-3);
            }
            other => panic!("expected editable text node, found {other:?}"),
        }
        let serialized = serde_json::to_string(&page).unwrap();
        assert!(serialized.contains("R&D"));
        assert!(serialized.contains("#112233"));
    }

    #[test]
    fn reads_page_relationship_and_dimensions_from_nested_pages_part_xml() {
        let xml = br#"<Pages xmlns="urn:visio" xmlns:r="urn:relationships"><Page ID="3" NameU="Landscape"><PageSheet><Cell N="PageWidth" V="32"/><Cell N="PageHeight" V="16.5"/></PageSheet><Rel r:id="rId3"/></Page></Pages>"#;
        let pages = parse_page_refs(xml, 1_000).unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].relationship_id, "rId3");
        assert_eq!(pages[0].page_sheet_cells.get("PageWidth").unwrap(), "32");
        assert_eq!(pages[0].page_sheet_cells.get("PageHeight").unwrap(), "16.5");

        let backgrounds = br#"<Pages xmlns="urn:visio" xmlns:r="urn:relationships"><Page ID="1" NameU="Background" IsBackground="1"><Rel r:id="rId1"/></Page><Page ID="2" NameU="Foreground" BackPage="1"><Rel r:id="rId2"/></Page></Pages>"#;
        let pages = parse_page_refs(backgrounds, 1_000).unwrap();
        assert!(pages[0].is_background);
        assert_eq!(pages[1].back_page.as_deref(), Some("1"));
    }

    #[test]
    fn transforms_local_coordinates_about_the_visio_pin() {
        let transform = shape_transform(11.0, (4.0, 5.5), (1.0, 0.5), 0.0, (false, false)).unwrap();
        assert_eq!(transform, [72.0, -0.0, -0.0, -72.0, 216.0, 432.0]);
        let rotated = shape_transform(
            11.0,
            (4.0, 5.5),
            (1.0, 0.5),
            std::f64::consts::FRAC_PI_2,
            (false, false),
        )
        .unwrap();
        assert!((rotated[0]).abs() < 1e-10);
        assert!((rotated[1] + 72.0).abs() < 1e-10);
        let flipped = shape_transform(11.0, (4.0, 5.5), (1.0, 0.5), 0.0, (true, false)).unwrap();
        assert_eq!(flipped[0], -72.0);
        assert_eq!(flipped[3], -72.0);
    }

    #[test]
    fn renders_bounded_geometry_rows_and_fallback_shapes() {
        let section = super::GeometrySection {
            rows: vec![
                super::GeometryRow {
                    kind: "RelMoveTo".into(),
                    values: [("X".into(), 0.0), ("Y".into(), 0.0)].into(),
                    ..Default::default()
                },
                super::GeometryRow {
                    kind: "RelLineTo".into(),
                    values: [("X".into(), 1.0), ("Y".into(), 1.0)].into(),
                    ..Default::default()
                },
                super::GeometryRow {
                    kind: "ArcTo".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut notes = super::GeometryNotes::default();
        let paths = super::section_paths(&[section], 2.0, 4.0, 0.0, &mut notes);
        assert_eq!(paths[0].d, "M 0.000000 0.000000 L 2.000000 4.000000");
        assert!(notes.invalid_rows);
        assert!(
            fallback_shape_path("Decision", 4.0, 2.0)
                .unwrap()
                .contains("Z")
        );
        assert!(
            fallback_shape_path("Ellipse", 4.0, 2.0)
                .unwrap()
                .contains("C")
        );
        assert!(
            fallback_shape_path("Process", 4.0, 2.0)
                .unwrap()
                .contains("L 4")
        );
        assert!(fallback_shape_path("Process", 0.0, 2.0).is_none());
        let endpoints = [
            ("BeginX".to_owned(), "1".to_owned()),
            ("BeginY".to_owned(), "2".to_owned()),
            ("EndX".to_owned(), "3".to_owned()),
            ("EndY".to_owned(), "4".to_owned()),
        ]
        .into();
        assert_eq!(
            one_dimensional_path(&endpoints).as_deref(),
            Some("M 1.000000 2.000000 L 3.000000 4.000000")
        );
    }

    #[test]
    fn renders_visio_one_dimensional_shape_endpoints_in_page_coordinates() {
        let shape = super::VisioShape {
            id: "connector-1".into(),
            name: "Dynamic connector".into(),
            cells: [
                ("BeginX".into(), "1".into()),
                ("BeginY".into(), "1".into()),
                ("EndX".into(), "4".into()),
                ("EndY".into(), "3".into()),
                ("LineColor".into(), "#334455".into()),
            ]
            .into(),
            text: "Connects".into(),
            ..Default::default()
        };
        let page = render_page(
            super::ParsedPage {
                width_in: 5.0,
                height_in: 4.0,
                has_width: true,
                has_height: true,
                shadow_offset: super::DEFAULT_SHADOW_OFFSET,
                hidden_layers: std::collections::HashSet::new(),
                scale: 1.0,
                shapes: vec![shape],
            },
            1,
            "Main",
            "0",
        );
        assert_eq!(page.nodes.len(), 2);
        let serialized = serde_json::to_string(&page).unwrap();
        assert!(serialized.contains("office:visio-connector"));
        assert!(serialized.contains("Connects"));
        assert!(serialized.contains("334455"));
    }

    #[test]
    fn wraps_shape_text_to_its_width_and_preserves_cjk_lines() {
        let wrap = |text: &str| -> Vec<String> {
            super::text::wrap(
                &super::text::paragraphs(text, &[]),
                1.0,
                &|_| 0.1667,
                &|_| super::text::ParagraphFormat::default(),
            )
            .into_iter()
            .map(|line| line.runs.into_iter().map(|(text, _)| text).collect())
            .collect()
        };
        let lines = wrap("Architecture review requires careful coordination");
        assert!(lines.len() > 2, "{lines:?}");
        assert!(lines.iter().all(|line| !line.is_empty()));
        let cjk = wrap("文書をページ幅に合わせて折り返す");
        assert!(cjk.len() > 2, "{cjk:?}");
        assert_eq!(cjk.concat(), "文書をページ幅に合わせて折り返す");
    }

    #[test]
    fn instance_rows_override_and_delete_master_rows_by_index() {
        let row = |ix: &str, kind: &str, x: f64| super::GeometryRow {
            ix: Some(ix.into()),
            kind: kind.into(),
            values: [("X".into(), x), ("Y".into(), 0.0)].into(),
            ..Default::default()
        };
        let base = vec![super::GeometrySection {
            ix: Some("0".into()),
            rows: vec![
                row("1", "MoveTo", 0.0),
                row("2", "LineTo", 1.0),
                row("3", "LineTo", 2.0),
            ],
            ..Default::default()
        }];
        let own = vec![super::GeometrySection {
            ix: Some("0".into()),
            rows: vec![
                super::GeometryRow {
                    ix: Some("2".into()),
                    values: [("X".into(), 5.0)].into(),
                    ..Default::default()
                },
                super::GeometryRow {
                    ix: Some("3".into()),
                    deleted: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        }];
        let merged = super::merge_geometry(&base, own);
        let rows = &merged[0].rows;
        assert_eq!(rows[1].kind, "LineTo");
        assert_eq!(rows[1].values["X"], 5.0);
        assert!(rows[2].deleted);
    }

    #[test]
    fn group_members_are_placed_in_their_group_coordinates() {
        // A group rotated a quarter turn about its pin at (4, 4); a member at
        // the group's local (1, 0.5) ends up above the pin.
        let group = super::local_transform(
            (4.0, 4.0),
            (1.0, 0.5),
            std::f64::consts::FRAC_PI_2,
            (false, false),
        )
        .unwrap();
        let member = super::local_transform((2.0, 0.5), (0.0, 0.0), 0.0, (false, false)).unwrap();
        let (x, y) = super::apply(super::compose(group, member), (0.0, 0.0));
        assert!((x - 4.0).abs() < 1e-9 && (y - 5.0).abs() < 1e-9, "{x} {y}");
    }

    #[test]
    fn a_master_of_several_shapes_is_placed_as_a_group() {
        let mut library = super::MasterLibrary::default();
        library.masters.insert(
            "4".into(),
            vec![
                super::VisioShape {
                    id: "1".into(),
                    ..Default::default()
                },
                super::VisioShape {
                    id: "2".into(),
                    ..Default::default()
                },
            ],
        );
        let instance = super::VisioShape {
            id: "9".into(),
            master: Some("4".into()),
            ..Default::default()
        };
        let mut budget = 100;
        let (resolved, resolution) = super::resolve_master(instance, &library, None, &mut budget);
        assert_eq!(resolution, super::Resolution::Applied);
        assert_eq!(resolved.children.len(), 2);
        let missing = super::VisioShape {
            id: "10".into(),
            master: Some("5".into()),
            ..Default::default()
        };
        assert_eq!(
            super::resolve_master(missing.clone(), &library, None, &mut budget).1,
            super::Resolution::Missing
        );
        let mut spent = 1;
        let over = super::VisioShape {
            master: Some("4".into()),
            ..missing
        };
        assert_eq!(
            super::resolve_master(over, &library, None, &mut spent).1,
            super::Resolution::OverBudget
        );
    }

    #[test]
    fn shapes_take_unset_line_fill_and_text_cells_from_their_style_sheets() {
        let document = br##"<VisioDocument xmlns="urn:visio"><StyleSheets><StyleSheet ID="0" NameU="No Style"><Cell N="LineWeight" V="0.01"/><Cell N="LineColor" V="#000000"/><Cell N="FillForegnd" V="#FFFFFF"/><Section N="Character"><Row IX="0"><Cell N="Size" V="0.1667"/><Cell N="Color" V="#000000"/></Row></Section></StyleSheet><StyleSheet ID="3" NameU="Flow" LineStyle="0" FillStyle="0" TextStyle="0"><Cell N="LineColor" V="#92400E"/><Section N="Character"><Row IX="0"><Cell N="Color" V="#7C2D12"/></Row></Section><Section N="Paragraph"><Row IX="0"><Cell N="HorzAlign" V="0"/></Row></Section></StyleSheet></StyleSheets></VisioDocument>"##;
        let mut library = super::MasterLibrary::default();
        super::add_style_sheets(
            &mut library,
            document,
            1_000,
            "document.xml",
            &Default::default(),
        )
        .unwrap();
        assert_eq!(library.styles.len(), 2);
        let page = br##"<PageContents xmlns="urn:visio"><Shapes><Shape ID="1" NameU="Process" LineStyle="3" FillStyle="3" TextStyle="3"><Cell N="PinX" V="2"/><Cell N="PinY" V="2"/><Cell N="Width" V="2"/><Cell N="Height" V="1"/><Text>Styled</Text></Shape></Shapes></PageContents>"##;
        let parsed = parse_page(page, 1_000, "page1.xml").unwrap();
        let page = super::render_page_with_masters(parsed, &library, 1, "Main", "0");
        let serialized = serde_json::to_string(&page).unwrap();
        // Line colour from style 3, fill and weight from its base style 0, text from both.
        assert!(serialized.contains("#92400E"), "{serialized}");
        assert!(serialized.contains("#FFFFFF"));
        assert!(serialized.contains("#7C2D12"));
        assert!(serialized.contains("\"anchor\":\"start\""), "{serialized}");
    }

    #[test]
    fn character_formats_alignment_dashes_and_transparency_are_read() {
        let cells = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect::<std::collections::HashMap<_, _>>()
        };
        let (family, bold, italic) =
            super::character_style(&cells(&[("Font", "Segoe UI"), ("Style", "3")]));
        assert!(family.starts_with("'Segoe UI', Arial"), "{family}");
        assert!(bold && italic);
        let (family, bold, _) =
            super::character_style(&cells(&[("Font", "Themed"), ("Style", "0")]));
        assert_eq!(family, super::VISIO_FONT_FAMILY);
        assert!(!bold);
        // A font name cannot break out of the attribute it is written into.
        let (family, ..) = super::character_style(&cells(&[("Font", "A'); x<y")]));
        assert!(family.starts_with("'A) xy', "), "{family}");

        let first_baseline = |cells: &std::collections::HashMap<String, String>| {
            let (top, ascent) = super::text_block_top(cells, 1.0, 0.12, 1.0);
            top - ascent * 0.1
        };
        let middle = first_baseline(&cells(&[]));
        let top = first_baseline(&cells(&[("VerticalAlign", "0")]));
        let bottom = first_baseline(&cells(&[("VerticalAlign", "2")]));
        assert!((middle - 0.465).abs() < 1e-9, "{middle}");
        assert!(top > middle && middle > bottom, "{top} {middle} {bottom}");

        assert_eq!(super::line_dashes(2.0, 0.02), vec![0.08, 0.06]);
        assert!(super::line_dashes(1.0, 0.01).is_empty());
        let stroke = super::line_stroke(
            &cells(&[
                ("LinePattern", "3"),
                ("LineColorTrans", "25%"),
                ("LineCap", "2"),
            ]),
            1.0,
        );
        assert_eq!(stroke.dash_array.len(), 2);
        assert_eq!(stroke.line_cap, crate::ir::LineCap::Square);
        match super::fill_paint(
            &cells(&[("FillForegnd", "#336699"), ("FillForegndTrans", "0.4")]),
            1.0,
            1.0,
            0.0,
        ) {
            crate::ir::Paint::Solid { opacity, .. } => assert!((opacity - 0.6).abs() < 1e-9),
            other => panic!("{other:?}"),
        }
        match stroke.paint {
            crate::ir::Paint::Solid { opacity, .. } => assert!((opacity - 0.75).abs() < 1e-9),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn text_runs_follow_character_and_paragraph_rows() {
        let xml = br##"<PageContents xmlns="urn:visio"><Shapes><Shape ID="1" NameU="Note" Type="Shape"><Cell N="PinX" V="2"/><Cell N="PinY" V="2"/><Cell N="Width" V="3"/><Cell N="Height" V="2"/><Section N="Character"><Row IX="0"><Cell N="Color" V="#111111"/><Cell N="Size" V="0.125"/></Row><Row IX="1"><Cell N="Color" V="#CC0000"/><Cell N="Size" V="0.25"/><Cell N="Style" V="1"/></Row></Section><Section N="Paragraph"><Row IX="0"><Cell N="HorzAlign" V="1"/></Row><Row IX="1"><Cell N="HorzAlign" V="0"/></Row></Section><Text><cp IX="1"/>Title<cp IX="0"/> line
<pp IX="1"/>Left body</Text></Shape></Shapes></PageContents>"##;
        let page = render_page(
            super::parse_page(xml, 10_000, "page1.xml").unwrap(),
            1,
            "Main",
            "0",
        );
        let texts: Vec<_> = page
            .nodes
            .iter()
            .filter_map(|node| match node {
                crate::ir::Node::Text { runs, anchor, .. } => Some((runs, *anchor)),
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 2, "{texts:?}");
        let (title, title_anchor) = &texts[0];
        assert_eq!(*title_anchor, crate::ir::TextAnchor::Middle);
        assert_eq!(title[0].text, "Title");
        assert!(title[0].bold);
        assert_eq!(title[0].font_size, 18.0);
        assert_eq!(title[0].fill, crate::ir::Paint::solid("#CC0000"));
        assert_eq!(title[1].text, " line");
        assert!(!title[1].bold);
        assert_eq!(title[1].fill, crate::ir::Paint::solid("#111111"));
        let (body, body_anchor) = &texts[1];
        assert_eq!(*body_anchor, crate::ir::TextAnchor::Start);
        assert_eq!(body[0].text, "Left body");
        assert_eq!(body[0].font_size, 9.0);
    }

    #[test]
    fn vdx_character_rows_by_index_format_their_runs() {
        let xml = br##"<PageContents xmlns="urn:visio"><Shapes><Shape ID="1" Type="Shape"><XForm><PinX>1</PinX><PinY>1</PinY><Width>2</Width><Height>1</Height></XForm><Char IX="0"><Color>#000000</Color><Size>0.1</Size></Char><Char IX="1"><Color>#00AA00</Color><Style>2</Style></Char><Text><cp IX="0"/>plain <cp IX="1"/>green</Text></Shape></Shapes></PageContents>"##;
        let page = render_page(
            super::parse_page(xml, 10_000, "page1.xml").unwrap(),
            1,
            "Main",
            "0",
        );
        let runs = page
            .nodes
            .iter()
            .find_map(|node| match node {
                crate::ir::Node::Text { runs, .. } => Some(runs),
                _ => None,
            })
            .unwrap();
        assert_eq!(runs.len(), 2, "{runs:?}");
        assert_eq!(runs[1].text, "green");
        assert!(runs[1].italic);
        assert_eq!(runs[1].fill, crate::ir::Paint::solid("#00AA00"));
        // Row 1 leaves its size to row 0.
        assert!((runs[1].font_size - 7.2).abs() < 1e-9);
    }

    #[test]
    fn text_pins_far_outside_the_page_stay_within_the_coordinate_bound() {
        let xml = br#"<PageContents xmlns="urn:visio"><Shapes><Shape ID="1" Type="Shape"><Cell N="PinX" V="1"/><Cell N="PinY" V="1"/><Cell N="Width" V="1"/><Cell N="Height" V="1"/><Cell N="TxtPinX" V="3.4e38"/><Cell N="TxtPinY" V="-1e300"/><Cell N="TopMargin" V="1e200"/><Text>Far</Text></Shape></Shapes></PageContents>"#;
        let page = render_page(
            parse_page(xml, 10_000, "page1.xml").unwrap(),
            1,
            "Main",
            "0",
        );
        for node in &page.nodes {
            if let crate::ir::Node::Text { transform, .. } = node {
                assert!(
                    transform.iter().all(|value| value.abs() <= 72.0 * 1e6),
                    "{transform:?}"
                );
            }
        }
    }

    #[test]
    fn vertical_text_stacks_cjk_upright_and_turns_latin_runs() {
        let xml = "<PageContents xmlns=\"urn:visio\"><PageSheet><Cell N=\"PageWidth\" V=\"4\"/><Cell N=\"PageHeight\" V=\"4\"/></PageSheet><Shapes><Shape ID=\"1\" Type=\"Shape\"><Cell N=\"PinX\" V=\"2\"/><Cell N=\"PinY\" V=\"2\"/><Cell N=\"Width\" V=\"1\"/><Cell N=\"Height\" V=\"3\"/><Cell N=\"TextDirection\" V=\"1\"/><Cell N=\"VerticalAlign\" V=\"0\"/><Section N=\"Paragraph\"><Row IX=\"0\"><Cell N=\"HorzAlign\" V=\"0\"/></Row></Section><Text>縦書きAB。</Text></Shape></Shapes></PageContents>";
        let page = render_page(
            parse_page(xml.as_bytes(), 10_000, "page1.xml").unwrap(),
            1,
            "Main",
            "0",
        );
        let texts: Vec<(String, [f64; 6])> = page
            .nodes
            .iter()
            .filter_map(|node| match node {
                crate::ir::Node::Text {
                    runs, transform, ..
                } => Some((runs[0].text.clone(), *transform)),
                _ => None,
            })
            .collect();
        let text: Vec<&str> = texts.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(text, ["縦", "書", "き", "AB", "\u{FE12}"], "{texts:?}");
        // Upright characters go down the column, at the block's right side.
        let (_, first) = &texts[0];
        let (_, second) = &texts[1];
        assert_eq!((first[0], first[1]), (1.0, 0.0));
        assert!(second[5] > first[5]);
        assert!((first[4] - second[4]).abs() < 1e-9);
        assert!(first[4] > 2.0 * 72.0, "right of the centre: {first:?}");
        // The Latin run reads downward, a quarter turn clockwise.
        let (_, latin) = &texts[3];
        assert!(
            latin[0].abs() < 1e-9 && (latin[1] - 1.0).abs() < 1e-9,
            "{latin:?}"
        );
    }

    #[test]
    fn paragraphs_keep_their_bullets_indents_and_spacing() {
        let xml = br##"<PageContents xmlns="urn:visio"><PageSheet><Cell N="PageWidth" V="4"/><Cell N="PageHeight" V="4"/></PageSheet><Shapes><Shape ID="1" Type="Shape"><Cell N="PinX" V="2"/><Cell N="PinY" V="2"/><Cell N="Width" V="3"/><Cell N="Height" V="3"/><Cell N="LeftMargin" V="0"/><Cell N="RightMargin" V="0"/><Section N="Paragraph"><Row IX="0"><Cell N="HorzAlign" V="0"/><Cell N="IndFirst" V="-0.25"/><Cell N="IndLeft" V="0.5"/><Cell N="Bullet" V="1"/><Cell N="SpAfter" V="0.5"/></Row><Row IX="1"><Cell N="HorzAlign" V="2"/><Cell N="IndRight" V="0.4"/><Cell N="IndFirst" V="0"/><Cell N="IndLeft" V="0"/><Cell N="Bullet" V="0"/><Cell N="SpAfter" V="0"/></Row></Section><Text><pp IX="0"/>First
<pp IX="1"/>Right</Text></Shape></Shapes></PageContents>"##;
        let page = render_page(
            parse_page(xml, 10_000, "page1.xml").unwrap(),
            1,
            "Main",
            "0",
        );
        let texts: Vec<(String, crate::ir::TextAnchor, [f64; 6])> = page
            .nodes
            .iter()
            .filter_map(|node| match node {
                crate::ir::Node::Text {
                    runs,
                    anchor,
                    transform,
                    ..
                } => Some((runs[0].text.clone(), *anchor, *transform)),
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 3, "{texts:?}");
        // The shape's left edge is at 0.5 in, 36 pt.
        let (bullet, _, at) = &texts[0];
        assert_eq!(bullet, "\u{2022}");
        assert!((at[4] - (36.0 + 0.25 * 72.0)).abs() < 1e-6, "{at:?}");
        let (first, _, at) = &texts[1];
        assert_eq!(first, "First");
        assert!((at[4] - (36.0 + 0.5 * 72.0)).abs() < 1e-6, "{at:?}");
        let first_baseline = at[5];
        let (right, anchor, at) = &texts[2];
        assert_eq!(right, "Right");
        assert!(matches!(anchor, crate::ir::TextAnchor::End));
        assert!((at[4] - (36.0 + 2.6 * 72.0)).abs() < 1e-6, "{at:?}");
        // 12 pt lines 1.2 apart, with 0.5 in after the first paragraph.
        assert!((at[5] - first_baseline - (0.2 + 0.5) * 72.0).abs() < 1e-6);
    }

    #[test]
    fn scaled_drawings_are_drawn_at_their_paper_size() {
        // 1/4 in on paper for 12 in: a 44 x 34 ft page on letter paper,
        // with a 10 ft wall drawn 1 pt wide and labelled in 12 pt text.
        let xml = br##"<PageContents xmlns="urn:visio"><PageSheet><Cell N="PageWidth" V="528"/><Cell N="PageHeight" V="408"/><Cell N="PageScale" V="0.25" U="IN"/><Cell N="DrawingScale" V="12" U="FT"/></PageSheet><Shapes><Shape ID="1" NameU="Wall" Type="Shape"><Cell N="PinX" V="264"/><Cell N="PinY" V="204"/><Cell N="Width" V="120"/><Cell N="Height" V="6"/><Cell N="LineWeight" V="0.013888889"/><Cell N="LinePattern" V="2"/><Section N="Geometry" IX="0"><Row T="MoveTo" IX="1"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row><Row T="LineTo" IX="2"><Cell N="X" V="120"/><Cell N="Y" V="0"/></Row><Row T="LineTo" IX="3"><Cell N="X" V="120"/><Cell N="Y" V="6"/></Row></Section><Text>Ten feet</Text><Section N="Character"><Row IX="0"><Cell N="Size" V="0.1666667"/></Row></Section></Shape></Shapes></PageContents>"##;
        let parsed = parse_page(xml, 10_000, "page1.xml").unwrap();
        let page = render_page(parsed, 1, "Plan", "0");
        assert!((page.width - 11.0 * 72.0).abs() < 1e-6, "{}", page.width);
        assert!((page.height - 8.5 * 72.0).abs() < 1e-6, "{}", page.height);
        let mut saw_text = false;
        for node in &page.nodes {
            match node {
                crate::ir::Node::Path {
                    stroke, transform, ..
                } if stroke.width > 0.0 => {
                    // The stroke, in drawing units, comes out 1 pt on paper.
                    assert!(
                        (stroke.width * transform[0] - 1.0).abs() < 1e-6,
                        "{stroke:?}"
                    );
                    assert!(
                        stroke
                            .dash_array
                            .iter()
                            .all(|dash| dash * transform[0] < 20.0)
                    );
                    // The 10 ft wall is 2.5 in on paper.
                    assert!((transform[0] * 120.0 - 2.5 * 72.0).abs() < 1e-6);
                }
                crate::ir::Node::Text { runs, .. } => {
                    saw_text = true;
                    assert!((runs[0].font_size - 12.0).abs() < 1e-3);
                    assert_eq!(runs[0].text, "Ten feet", "no wrapping at paper size");
                }
                _ => {}
            }
        }
        assert!(saw_text);
        // An 11 in sheet standing for 11,000 in is a scaled page, not an
        // oversized one.
        let site = br#"<PageContents xmlns="urn:visio"><PageSheet><Cell N="PageWidth" V="11000"/><Cell N="PageHeight" V="8500"/><Cell N="PageScale" V="1"/><Cell N="DrawingScale" V="1000"/></PageSheet><Shapes/></PageContents>"#;
        let page = render_page(
            parse_page(site, 1_000, "page1.xml").unwrap(),
            1,
            "Site",
            "0",
        );
        assert!((page.width - 11.0 * 72.0).abs() < 1e-6);
        let unscaled = br#"<PageContents xmlns="urn:visio"><PageSheet><Cell N="PageWidth" V="11000"/></PageSheet><Shapes/></PageContents>"#;
        assert!(parse_page(unscaled, 1_000, "page1.xml").is_err());
    }

    #[test]
    fn wmf_pictures_without_a_placeable_header_are_drawn_as_svg() {
        let record = |function: u16, params: &[i16]| {
            let mut bytes = (3 + params.len() as u32).to_le_bytes().to_vec();
            bytes.extend(function.to_le_bytes());
            bytes.extend(params.iter().flat_map(|param| param.to_le_bytes()));
            bytes
        };
        let mut records = [
            record(0x020B, &[0, 0]),
            record(0x020C, &[100, 200]),
            record(0x02FC, &[0, 0x00FF, 0, 0]),
            record(0x012D, &[0]),
            record(0x041B, &[90, 190, 10, 10]),
            record(0x0000, &[]),
        ]
        .concat();
        let words = ((18 + records.len()) / 2) as u32;
        let mut wmf = [1u16, 9, 0x0300]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect::<Vec<u8>>();
        wmf.extend(words.to_le_bytes());
        wmf.extend(1u16.to_le_bytes());
        wmf.extend(7u32.to_le_bytes());
        wmf.extend(0u16.to_le_bytes());
        wmf.append(&mut records);
        assert!(super::is_unplaceable_wmf(&wmf));
        let href = super::image_href(&wmf).unwrap();
        use base64::Engine as _;
        let svg = super::BASE64_STANDARD
            .decode(href.strip_prefix("data:image/svg+xml;base64,").unwrap())
            .unwrap();
        assert!(String::from_utf8_lossy(&svg).contains("#FF0000"));
        let problem = super::image_href(&wmf[..20]).unwrap_err();
        assert!(problem.contains("WMF"), "{problem}");
    }

    #[test]
    fn text_turns_by_its_angle_sits_on_its_background_and_connector_labels_at_their_pin() {
        let geometry = r#"<Section N="Geometry" IX="0"><Row T="MoveTo" IX="1"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row><Row T="LineTo" IX="2"><Cell N="X" V="1"/><Cell N="Y" V="0"/></Row></Section>"#;
        let xml = format!(
            r##"<PageContents xmlns="urn:visio"><PageSheet><Cell N="PageWidth" V="5"/><Cell N="PageHeight" V="4"/></PageSheet><Shapes><Shape ID="1" Type="Shape"><Cell N="PinX" V="1"/><Cell N="PinY" V="3"/><Cell N="Width" V="1"/><Cell N="Height" V="1"/><Cell N="TxtAngle" V="1.5707963267949"/><Cell N="TextBkgnd" V="2"/>{geometry}<Text>Up</Text></Shape><Shape ID="2" Type="Shape"><Cell N="BeginX" V="1"/><Cell N="BeginY" V="1"/><Cell N="EndX" V="4"/><Cell N="EndY" V="1"/><Cell N="PinX" V="2.5"/><Cell N="PinY" V="1"/><Cell N="Width" V="3"/><Cell N="Height" V="0"/><Cell N="TxtPinX" V="0.9"/><Cell N="TxtPinY" V="0"/><Text>Label</Text></Shape></Shapes></PageContents>"##
        );
        let page = render_page(
            super::parse_page(xml.as_bytes(), 10_000, "page1.xml").unwrap(),
            1,
            "Main",
            "0",
        );
        let text = |content: &str| {
            page.nodes
                .iter()
                .find_map(|node| match node {
                    crate::ir::Node::Text {
                        runs, transform, ..
                    } if runs.iter().any(|run| run.text.contains(content)) => Some(*transform),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no text {content}: {:?}", page.nodes))
        };
        // Turned a quarter turn about the text pin, which is the shape's centre.
        let up = text("Up");
        assert!((up[1] + 1.0).abs() < 1e-6 && up[0].abs() < 1e-6, "{up:?}");
        assert!((up[4] - 72.0).abs() < 12.0, "{up:?}");
        let background = page
            .nodes
            .iter()
            .position(|node| matches!(node, crate::ir::Node::Path { id, .. } if id.starts_with("visio-text-background-")))
            .expect("text background");
        let crate::ir::Node::Path { fill, .. } = &page.nodes[background] else {
            unreachable!()
        };
        assert_eq!(
            fill,
            &crate::ir::Paint::Solid {
                color: "#FFFFFF".into(),
                opacity: 1.0
            }
        );
        let up_index = page
            .nodes
            .iter()
            .position(|node| matches!(node, crate::ir::Node::Text { id, .. } if id.starts_with("visio-text-1")))
            .unwrap();
        assert!(background < up_index, "background under the text");
        // 0.9 in along the connector from its left end at x = 1 in.
        let label = text("Label");
        assert!((label[4] - 1.9 * 72.0).abs() < 1e-6, "{label:?}");
        assert!((label[0] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn blurred_shadows_and_glow_become_filters_on_a_group() {
        let xml = br##"<PageContents xmlns="urn:visio"><Shapes><Shape ID="1" Type="Shape"><Cell N="PinX" V="1"/><Cell N="PinY" V="1"/><Cell N="Width" V="1"/><Cell N="Height" V="1"/><Cell N="ShdwPattern" V="1"/><Cell N="ShapeShdwType" V="1"/><Cell N="ShapeShdwOffsetX" V="0.1"/><Cell N="ShapeShdwOffsetY" V="-0.1"/><Cell N="ShapeShdwBlur" V="0.05"/><Cell N="GlowSize" V="0.1"/><Cell N="GlowColor" V="#FF8800"/><Section N="Geometry" IX="0"><Row T="MoveTo" IX="1"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row><Row T="LineTo" IX="2"><Cell N="X" V="1"/><Cell N="Y" V="0"/></Row><Row T="LineTo" IX="3"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row></Section></Shape></Shapes></PageContents>"##;
        let page = render_page(
            super::parse_page(xml, 10_000, "page1.xml").unwrap(),
            1,
            "Main",
            "0",
        );
        assert_eq!(page.nodes.len(), 1, "{:?}", page.nodes);
        let crate::ir::Node::Group { nodes, meta, .. } = &page.nodes[0] else {
            panic!("{:?}", page.nodes[0]);
        };
        assert_eq!(nodes.len(), 1, "no sharp shadow copy");
        let shadow = meta.outer_shadow.as_ref().unwrap();
        assert!((shadow.blur_radius - 3.6).abs() < 1e-9);
        assert!((shadow.distance - 7.2f64.hypot(7.2)).abs() < 1e-9);
        assert!((shadow.direction_degrees - 45.0).abs() < 1e-9);
        let glow = meta.glow.as_ref().unwrap();
        assert_eq!(glow.color, "#FF8800");
        assert!((glow.radius - 7.2).abs() < 1e-9);
    }

    #[test]
    fn legacy_fill_patterns_become_gradients_and_shared_hatches() {
        let shape = |id: u32, pattern: u32| {
            format!(
                r##"<Shape ID="{id}" Type="Shape"><Cell N="PinX" V="1"/><Cell N="PinY" V="1"/><Cell N="Width" V="2"/><Cell N="Height" V="1"/><Cell N="FillPattern" V="{pattern}"/><Cell N="FillForegnd" V="#112233"/><Cell N="FillBkgnd" V="#FFEEDD"/><Section N="Geometry" IX="0"><Row T="MoveTo" IX="1"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row><Row T="LineTo" IX="2"><Cell N="X" V="2"/><Cell N="Y" V="0"/></Row><Row T="LineTo" IX="3"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row></Section></Shape>"##
            )
        };
        let xml = format!(
            r#"<PageContents xmlns="urn:visio"><Shapes>{}{}{}{}</Shapes></PageContents>"#,
            shape(1, 27),
            shape(2, 36),
            shape(3, 4),
            shape(4, 4)
        );
        let page = render_page(
            super::parse_page(xml.as_bytes(), 10_000, "page1.xml").unwrap(),
            1,
            "Main",
            "0",
        );
        let fills: Vec<_> = page
            .nodes
            .iter()
            .filter_map(|node| match node {
                crate::ir::Node::Path { fill, .. } => Some(fill),
                _ => None,
            })
            .collect();
        match fills[0] {
            crate::ir::Paint::LinearGradient(gradient) => {
                assert!(gradient.x1 < gradient.x2 && (gradient.y1 - gradient.y2).abs() < 1e-9);
                assert_eq!(gradient.stops[0].color, "#FFEEDD");
                assert_eq!(gradient.stops[1].color, "#112233");
            }
            other => panic!("{other:?}"),
        }
        match fills[1] {
            crate::ir::Paint::RadialGradient(gradient) => {
                assert_eq!((gradient.cx, gradient.cy), (0.0, 1.0));
                assert_eq!(gradient.stops[0].color, "#112233");
            }
            other => panic!("{other:?}"),
        }
        let (
            crate::ir::Paint::PatternRef { id: first, .. },
            crate::ir::Paint::PatternRef { id: second, .. },
        ) = (fills[2], fills[3])
        else {
            panic!("{:?} {:?}", fills[2], fills[3]);
        };
        assert_eq!(first, second);
        assert_eq!(page.patterns.len(), 1);
        assert_eq!(page.patterns[0].nodes.len(), 2);
    }

    #[test]
    fn gradient_fills_and_shadows_come_from_the_fill_cells_and_rows() {
        let xml = br##"<PageContents xmlns="urn:visio"><PageSheet><Cell N="PageWidth" V="4"/><Cell N="PageHeight" V="3"/><Cell N="ShdwOffsetX" V="0.1"/><Cell N="ShdwOffsetY" V="-0.2"/></PageSheet><Shapes><Shape ID="1" NameU="Box" Type="Shape"><Cell N="PinX" V="2"/><Cell N="PinY" V="1.5"/><Cell N="Width" V="2"/><Cell N="Height" V="1"/><Cell N="FillGradientEnabled" V="1"/><Cell N="FillGradientDir" V="0"/><Cell N="FillGradientAngle" V="0"/><Cell N="ShdwPattern" V="1"/><Cell N="ShdwForegnd" V="#222222"/><Cell N="ShdwForegndTrans" V="0.5"/><Section N="FillGradient"><Row IX="1"><Cell N="GradientStopColor" V="#0000FF"/><Cell N="GradientStopPosition" V="1"/></Row><Row IX="0"><Cell N="GradientStopColor" V="#FF0000"/><Cell N="GradientStopPosition" V="0"/><Cell N="GradientStopColorTrans" V="0.25"/></Row><Row IX="2" Del="1"><Cell N="GradientStopColor" V="#00FF00"/><Cell N="GradientStopPosition" V="0.5"/></Row></Section><Section N="Geometry" IX="0"><Row T="MoveTo" IX="1"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row><Row T="LineTo" IX="2"><Cell N="X" V="2"/><Cell N="Y" V="0"/></Row><Row T="LineTo" IX="3"><Cell N="X" V="2"/><Cell N="Y" V="1"/></Row><Row T="LineTo" IX="4"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row></Section></Shape><Shape ID="2" NameU="Spot" Type="Shape"><Cell N="PinX" V="1"/><Cell N="PinY" V="1"/><Cell N="Width" V="1"/><Cell N="Height" V="1"/><Cell N="FillGradientEnabled" V="1"/><Cell N="FillGradientDir" V="3"/><Section N="FillGradient"><Row IX="0"><Cell N="GradientStopColor" V="#FFFFFF"/><Cell N="GradientStopPosition" V="0"/></Row><Row IX="1"><Cell N="GradientStopColor" V="#000000"/><Cell N="GradientStopPosition" V="100%"/></Row></Section></Shape></Shapes></PageContents>"##;
        let parsed = super::parse_page(xml, 10_000, "page1.xml").unwrap();
        assert_eq!(parsed.shadow_offset, (0.1, -0.2));
        let page = render_page(parsed, 1, "Main", "0");
        let paths: Vec<_> = page
            .nodes
            .iter()
            .filter_map(|node| match node {
                crate::ir::Node::Path {
                    id,
                    fill,
                    transform,
                    ..
                } => Some((id.as_str(), fill, transform)),
                _ => None,
            })
            .collect();
        let (shadow_id, shadow_fill, shadow_transform) = paths[0];
        let (box_id, box_fill, box_transform) = paths[1];
        assert_eq!(shadow_id, "visio-shadow-1");
        assert_eq!(box_id, "visio-shape-1");
        assert!((shadow_transform[4] - box_transform[4] - 7.2).abs() < 1e-9);
        assert!((shadow_transform[5] - box_transform[5] - 14.4).abs() < 1e-9);
        match shadow_fill {
            crate::ir::Paint::Solid { color, opacity } => {
                assert_eq!(color, "#222222");
                assert!((opacity - 0.5).abs() < 1e-9);
            }
            other => panic!("{other:?}"),
        }
        match box_fill {
            crate::ir::Paint::LinearGradient(gradient) => {
                assert_eq!((gradient.x1, gradient.x2), (0.0, 2.0));
                assert!((gradient.y1 - 0.5).abs() < 1e-9 && (gradient.y2 - 0.5).abs() < 1e-9);
                let colors: Vec<_> = gradient
                    .stops
                    .iter()
                    .map(|stop| stop.color.as_str())
                    .collect();
                assert_eq!(colors, ["#FF0000", "#0000FF"]);
                assert!((gradient.stops[0].opacity - 0.75).abs() < 1e-9);
            }
            other => panic!("{other:?}"),
        }
        match paths[2].1 {
            crate::ir::Paint::RadialGradient(gradient) => {
                assert_eq!((gradient.cx, gradient.cy), (0.5, 0.5));
                assert!((gradient.radius - 0.5f64.hypot(0.5)).abs() < 1e-9);
                assert_eq!(gradient.stops[1].offset, 1.0);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn rejects_page_xml_with_a_doctype() {
        let xml = br#"<!DOCTYPE PageContents [<!ENTITY x "unsafe">]><PageContents/>"#;
        assert!(parse_page(xml, 100, "page1.xml").is_err());
    }

    #[test]
    fn warns_when_a_page_has_no_declared_dimensions() {
        let page = parse_page(b"<PageContents><Shapes/></PageContents>", 100, "page1.xml").unwrap();
        let page = render_page(page, 1, "Page", "0");
        assert!(
            page.warnings
                .iter()
                .any(|warning| warning.contains("dimensions"))
        );
    }
}
